//! Carpetas de LLMCC.
//!
//! * Datos (base de datos y ajustes): `%APPDATA%\LLMCC` en Windows,
//!   `~/.local/share/LLMCC` en Linux.
//! * Archivos grandes (modelos y motores descargados): `%LOCALAPPDATA%\LLMCC`,
//!   que no viaja con el perfil itinerante de Windows.
//!
//! `LLMCC_HOME` sustituye ambas (pruebas y instalaciones portables).

use std::path::{Path, PathBuf};

fn home_override() -> Option<PathBuf> {
    std::env::var_os("LLMCC_HOME").map(PathBuf::from)
}

/// Carpeta de datos: `llmcc.db`.
pub fn data_dir() -> PathBuf {
    home_override()
        .or_else(|| directories::BaseDirs::new().map(|b| b.data_dir().join("LLMCC")))
        .unwrap_or_else(|| PathBuf::from("LLMCC"))
}

/// Carpeta local para archivos grandes.
pub fn local_dir() -> PathBuf {
    home_override()
        .or_else(|| directories::BaseDirs::new().map(|b| b.data_local_dir().join("LLMCC")))
        .unwrap_or_else(|| PathBuf::from("LLMCC"))
}

pub fn database_path() -> PathBuf {
    data_dir().join("llmcc.db")
}

/// Donde LLMCC guarda los modelos que descarga.
pub fn models_dir() -> PathBuf {
    local_dir().join("models")
}

/// Donde LLMCC instala las versiones de llama.cpp que descarga.
pub fn engines_dir() -> PathBuf {
    local_dir().join("engines")
}

/// Carpetas de modelos por defecto: la propia de LLMCC y las habituales de
/// otras herramientas que existan en este equipo.
pub fn default_model_dirs() -> Vec<PathBuf> {
    let mut v = vec![models_dir()];
    let candidates: Vec<PathBuf> = {
        let mut c = vec![PathBuf::from(r"C:\AI\models")];
        if let Some(b) = directories::BaseDirs::new() {
            c.push(b.home_dir().join(".lmstudio").join("models"));
            c.push(b.cache_dir().join("llama.cpp"));
            if cfg!(unix) {
                // Habituales en Linux.
                c.push(b.home_dir().join("models"));
                c.push(b.home_dir().join("Models"));
                c.push(b.home_dir().join("llama.cpp").join("models"));
                c.push(b.data_dir().join("llama.cpp"));
                c.push(b.cache_dir().join("lm-studio").join("models"));
            }
        }
        if cfg!(unix) {
            c.push(PathBuf::from("/opt/models"));
            c.push(PathBuf::from("/srv/models"));
        }
        if let Some(d) = std::env::var_os("LLAMA_CACHE") {
            c.push(PathBuf::from(d));
        }
        c
    };
    for c in candidates {
        if c.is_dir() && !v.contains(&c) {
            v.push(c);
        }
    }
    v
}

// ---------------------------------------------------------------------------
// Búsqueda en todo el equipo

/// Carpetas que nunca se recorren al buscar (sistema, papeleras, cachés de
/// desarrollo): no contienen lo que buscamos y son enormes.
fn skip_dir(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with('$')
        || n.starts_with('.') && n != ".lmstudio" && n != ".hermes" && n != ".ollama"
        || matches!(
            n.as_str(),
            "windows"
                | "system volume information"
                | "recovery"
                | "perflogs"
                | "msocache"
                | "node_modules"
                | "winsxs"
                | "__pycache__"
                | "site-packages"
                | "target"
                | "microsoft"
                | "packages"
                | "temp"
                | "inetcache"
                | "servicing"
                | "windowsapps"
                | "steamapps"
                | "epic games"
                | "riot games"
        )
}

/// Linux: carpetas del sistema virtuales o enormes y montajes de red, de
/// contenedores o de snaps, que nunca se recorren.
fn skip_path(p: &Path) -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    const FIXED: &[&str] = &[
        "/proc",
        "/sys",
        "/dev",
        "/run",
        "/snap",
        "/boot",
        "/lost+found",
        "/var/lib/docker",
        "/var/lib/containers",
        "/var/lib/lxcfs",
        "/var/lib/flatpak",
        "/var/lib/snapd",
        "/var/cache",
        "/var/log",
        "/usr/share",
        "/usr/include",
        "/usr/src",
    ];
    FIXED.iter().any(|f| p == Path::new(f)) || skipped_mounts().iter().any(|m| m == p)
}

/// Puntos de montaje que no se recorren (red, contenedores, imágenes de solo
/// lectura y sistemas de archivos virtuales), leídos de /proc/mounts.
fn skipped_mounts() -> &'static [PathBuf] {
    static M: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    M.get_or_init(|| {
        std::fs::read_to_string("/proc/mounts")
            .map(|t| parse_skipped_mounts(&t))
            .unwrap_or_default()
    })
}

fn parse_skipped_mounts(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let _dev = it.next()?;
            let mnt = it.next()?.replace("\\040", " ");
            let fs = it.next()?;
            let skip = matches!(
                fs,
                "nfs"
                    | "nfs4"
                    | "cifs"
                    | "smb3"
                    | "smbfs"
                    | "9p"
                    | "afs"
                    | "ceph"
                    | "glusterfs"
                    | "overlay"
                    | "squashfs"
                    | "proc"
                    | "sysfs"
                    | "tmpfs"
                    | "devtmpfs"
                    | "devpts"
                    | "cgroup"
                    | "cgroup2"
                    | "securityfs"
                    | "debugfs"
                    | "tracefs"
                    | "pstore"
                    | "bpf"
                    | "autofs"
                    | "mqueue"
                    | "hugetlbfs"
                    | "fusectl"
                    | "configfs"
                    | "binfmt_misc"
                    | "efivarfs"
                    | "nsfs"
                    | "ramfs"
                    | "iso9660"
                    | "udf"
            ) || fs.starts_with("fuse.") && fs != "fuse.mergerfs";
            (skip && mnt != "/").then(|| PathBuf::from(mnt))
        })
        .collect()
}

/// Raíces donde buscar: cada disco fijo (C:\, D:\…) o `/` y la carpeta personal.
pub fn search_roots() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() {
        for d in disks.iter() {
            if d.is_removable() || skip_path(d.mount_point()) {
                continue;
            }
            // Un disco montado dentro de otro ya se recorre desde el de arriba.
            if cfg!(unix) && v.iter().any(|r| d.mount_point().starts_with(r)) {
                continue;
            }
            let m = d.mount_point().to_path_buf();
            if !v.contains(&m) {
                v.push(m);
            }
        }
    }
    if let Some(b) = directories::BaseDirs::new() {
        let h = b.home_dir().to_path_buf();
        if !v.iter().any(|r| h.starts_with(r)) {
            v.push(h);
        }
    }
    v
}

/// Busca archivos con alguno de estos nombres (sin distinguir mayúsculas) en
/// `roots`, hasta `max_depth` niveles y como mucho `budget`. Un hilo por raíz.
/// Devuelve las rutas encontradas, ordenadas y sin repetir.
pub fn find_files(
    names: &[&str],
    roots: &[PathBuf],
    max_depth: usize,
    budget: std::time::Duration,
) -> Vec<PathBuf> {
    let want: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let deadline = std::time::Instant::now() + budget;
    let found = std::sync::Mutex::new(Vec::<PathBuf>::new());
    std::thread::scope(|sc| {
        for r in roots {
            let (want, found) = (&want, &found);
            sc.spawn(move || {
                let mut stack = vec![(r.clone(), 0usize)];
                while let Some((dir, depth)) = stack.pop() {
                    if std::time::Instant::now() > deadline {
                        break;
                    }
                    let Ok(rd) = std::fs::read_dir(&dir) else {
                        continue;
                    };
                    for e in rd.flatten() {
                        let Ok(ft) = e.file_type() else { continue };
                        let name = e.file_name().to_string_lossy().to_string();
                        if ft.is_dir() {
                            if depth < max_depth && !skip_dir(&name) && !skip_path(&e.path()) {
                                stack.push((e.path(), depth + 1));
                            }
                        } else if ft.is_file() && want.contains(&name.to_ascii_lowercase()) {
                            found.lock().unwrap().push(e.path());
                        }
                    }
                }
            });
        }
    });
    let mut v = found.into_inner().unwrap();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod find_tests {
    use super::*;

    #[test]
    fn linux_mounts_to_skip() {
        let m = parse_skipped_mounts(
            "/dev/nvme0n1p2 / ext4 rw 0 0\nproc /proc proc rw 0 0\nnas:/vol /mnt/nas nfs4 rw 0 0\n//srv/x /mnt/mis\\040cosas cifs rw 0 0\n/dev/sdb1 /mnt/modelos ext4 rw 0 0\noverlay /var/lib/docker/overlay2/x/merged overlay rw 0 0\nsshfs#u@h: /home/u/remoto fuse.sshfs rw 0 0\n",
        );
        assert_eq!(
            m,
            vec![
                PathBuf::from("/proc"),
                PathBuf::from("/mnt/nas"),
                PathBuf::from("/mnt/mis cosas"),
                PathBuf::from("/var/lib/docker/overlay2/x/merged"),
                PathBuf::from("/home/u/remoto"),
            ]
        );
    }

    #[test]
    fn finds_nested_and_skips_system_dirs() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("tools").join("llama-b1").join("bin");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(a.join("llama-server.exe"), b"x").unwrap();
        let skip = d.path().join("node_modules").join("x");
        std::fs::create_dir_all(&skip).unwrap();
        std::fs::write(skip.join("llama-server.exe"), b"x").unwrap();
        let deep = d.path().join("1").join("2").join("3").join("4");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("LLAMA-SERVER.EXE"), b"x").unwrap();
        let r = find_files(
            &["llama-server.exe"],
            &[d.path().to_path_buf()],
            3,
            std::time::Duration::from_secs(10),
        );
        assert_eq!(r, vec![a.join("llama-server.exe")]);
        let r = find_files(
            &["llama-server.exe"],
            &[d.path().to_path_buf()],
            6,
            std::time::Duration::from_secs(10),
        );
        assert_eq!(r.len(), 2);
    }
}

#[cfg(test)]
mod find_real {
    /// En este PC: `cargo test -p llmcc-core find_real -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn scan_this_pc() {
        let t = std::time::Instant::now();
        let s = crate::installs::scan_all();
        println!("llama-server ({:?}): {s:#?}", t.elapsed());
        let t = std::time::Instant::now();
        let h = crate::hermes::Paths::scan();
        println!(
            "router ({:?}): {:#?}",
            t.elapsed(),
            h.iter().map(|p| &p.router_config).collect::<Vec<_>>()
        );
        println!(
            "detect: {:?}",
            crate::hermes::Paths::detect(None).map(|p| p.router_config)
        );
    }
}
