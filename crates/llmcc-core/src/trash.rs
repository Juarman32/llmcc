//! Papelera de freedesktop.org (Linux): mover a la papelera, nunca borrar.
//!
//! Especificación: <https://specifications.freedesktop.org/trash-spec/latest/>.
//! El archivo va a `$XDG_DATA_HOME/Trash` (por defecto `~/.local/share/Trash`)
//! si está en el mismo disco; si no, a `.Trash-$UID` en la raíz de su disco.
//! Si no se puede mover a ninguna, se devuelve un error y el archivo se queda
//! donde estaba.

use std::io::Write;
use std::path::{Path, PathBuf};

/// Carpeta de papelera del usuario.
pub fn home_trash() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join(".local/share")))
        .map(|d| d.join("Trash"))
}

/// Mueve `p` (absoluta) a la papelera. Devuelve dónde ha quedado.
pub fn trash(p: &Path) -> Result<PathBuf, String> {
    let meta = std::fs::symlink_metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if !p.is_absolute() {
        return Err(format!("{} no es una ruta absoluta", p.display()));
    }
    let _ = meta;
    let home = home_trash().ok_or("no se encuentra la carpeta personal")?;
    match move_into(&home, p, None) {
        Ok(d) => Ok(d),
        Err(MoveErr::OtherDevice) => {
            // Otro disco: `.Trash-$UID` en su raíz (sin copiar entre discos).
            let top = mount_root(p).ok_or("no se encuentra la raíz del disco")?;
            #[cfg(unix)]
            let uid = unsafe { libc::getuid() };
            #[cfg(not(unix))]
            let uid = 0;
            let t = top.join(format!(".Trash-{uid}"));
            match move_into(&t, p, Some(&top)) {
                Ok(d) => Ok(d),
                Err(MoveErr::OtherDevice) => Err(format!(
                    "no se pudo enviar {} a la papelera (otro disco)",
                    p.display()
                )),
                Err(MoveErr::Io(e)) => Err(e),
            }
        }
        Err(MoveErr::Io(e)) => Err(e),
    }
}

enum MoveErr {
    OtherDevice,
    Io(String),
}

fn move_into(trash: &Path, p: &Path, topdir: Option<&Path>) -> Result<PathBuf, MoveErr> {
    let files = trash.join("files");
    let info = trash.join("info");
    for d in [&files, &info] {
        create_private_dir(d).map_err(|e| MoveErr::Io(format!("{}: {e}", d.display())))?;
    }
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| MoveErr::Io(format!("{} no tiene nombre", p.display())))?;
    // Ruta que se guarda: absoluta en la del usuario, relativa a la raíz en la del disco.
    let recorded = match topdir {
        Some(t) => p.strip_prefix(t).unwrap_or(p).to_path_buf(),
        None => p.to_path_buf(),
    };
    let body = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        percent_encode(&recorded.to_string_lossy()),
        local_timestamp()
    );
    for i in 1..10_000u32 {
        let n = if i == 1 {
            name.clone()
        } else {
            match name.rsplit_once('.') {
                Some((a, b)) if !a.is_empty() => format!("{a}.{i}.{b}"),
                _ => format!("{name}.{i}"),
            }
        };
        let info_file = info.join(format!("{n}.trashinfo"));
        // El .trashinfo se crea primero y en exclusiva: reserva el nombre.
        let mut f = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&info_file)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(MoveErr::Io(format!("{}: {e}", info_file.display()))),
        };
        if let Err(e) = f.write_all(body.as_bytes()) {
            let _ = std::fs::remove_file(&info_file);
            return Err(MoveErr::Io(e.to_string()));
        }
        drop(f);
        let dest = files.join(&n);
        if dest.exists() {
            let _ = std::fs::remove_file(&info_file);
            continue;
        }
        return match std::fs::rename(p, &dest) {
            Ok(()) => Ok(dest),
            Err(e) => {
                let _ = std::fs::remove_file(&info_file);
                if e.raw_os_error() == Some(EXDEV) {
                    Err(MoveErr::OtherDevice)
                } else {
                    Err(MoveErr::Io(format!("{}: {e}", p.display())))
                }
            }
        };
    }
    Err(MoveErr::Io(
        "demasiados archivos con ese nombre en la papelera".into(),
    ))
}

#[cfg(unix)]
const EXDEV: i32 = libc::EXDEV;
#[cfg(not(unix))]
const EXDEV: i32 = 17;

fn create_private_dir(d: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(d)
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(d)
}

/// Raíz del disco donde está `p` (sube mientras no cambie de dispositivo).
fn mount_root(p: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let dev = std::fs::symlink_metadata(p.parent()?).ok()?.dev();
        let mut cur = p.parent()?.to_path_buf();
        while let Some(up) = cur.parent() {
            match std::fs::metadata(up) {
                Ok(m) if m.dev() == dev => cur = up.to_path_buf(),
                _ => break,
            }
        }
        Some(cur)
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        None
    }
}

/// Codificación de `Path=`: `%XX` para lo que no sea seguro en una URL (el
/// separador `/` se deja).
fn percent_encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// `AAAA-MM-DDThh:mm:ss` en hora local.
#[allow(deprecated)] // libc::time_t en musl
fn local_timestamp() -> String {
    #[cfg(unix)]
    {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as libc::time_t)
            .unwrap_or(0);
        // SAFETY: localtime_r escribe en `tm`, que es nuestra.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if !unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
            return format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
                tm.tm_year + 1900,
                tm.tm_mon + 1,
                tm.tm_mday,
                tm.tm_hour,
                tm.tm_min,
                tm.tm_sec
            );
        }
    }
    "1970-01-01T00:00:00".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_paths_like_the_spec() {
        assert_eq!(
            percent_encode("/home/u/mis cosas/año 100%.txt"),
            "/home/u/mis%20cosas/a%C3%B1o%20100%25.txt"
        );
    }

    #[cfg(unix)]
    #[test]
    fn moves_to_trash_and_keeps_both_on_collision() {
        let d = tempfile::tempdir().unwrap();
        let t = d.path().join("Trash");
        for content in ["uno", "dos"] {
            let f = d.path().join("nota.txt");
            std::fs::write(&f, content).unwrap();
            move_into(&t, &f, None).ok().unwrap();
            assert!(!f.exists());
        }
        assert_eq!(
            std::fs::read_to_string(t.join("files/nota.txt")).unwrap(),
            "uno"
        );
        assert_eq!(
            std::fs::read_to_string(t.join("files/nota.2.txt")).unwrap(),
            "dos"
        );
        let info = std::fs::read_to_string(t.join("info/nota.2.txt.trashinfo")).unwrap();
        assert!(info.starts_with("[Trash Info]\nPath=/"));
        assert!(info.contains("/nota.txt\nDeletionDate="));
        // Carpetas también.
        let dir = d.path().join("carpeta");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a"), "a").unwrap();
        move_into(&t, &dir, None).ok().unwrap();
        assert!(t.join("files/carpeta/a").is_file());
    }
}
