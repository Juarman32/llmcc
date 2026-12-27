//! Lanzar programas desde LLMCC.
//!
//! En Windows, `cmd`/`tcmd` son exactamente `Command::new`. En Linux, dentro de
//! un AppImage, el paquete cambia variables como `LD_LIBRARY_PATH`, `PATH` o las
//! de GTK/GIO para sus propias librerías; un programa del sistema que las herede
//! (xdg-open, el navegador, bash, ssh, llama-server, un servidor MCP…) puede
//! fallar. Aquí se les quita lo que apunta dentro del AppImage y se deja el resto
//! como lo tenía el usuario.

use std::ffi::{OsStr, OsString};
use std::path::Path;

/// `std::process::Command` con el entorno del sistema (fuera del AppImage).
pub fn cmd(program: impl AsRef<OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(program);
    #[cfg(unix)]
    for (k, v) in env_fixes() {
        match v {
            Some(v) => c.env(k, v),
            None => c.env_remove(k),
        };
    }
    c
}

/// `tokio::process::Command` con el entorno del sistema (fuera del AppImage).
pub fn tcmd(program: impl AsRef<OsStr>) -> tokio::process::Command {
    #[allow(unused_mut)]
    let mut c = tokio::process::Command::new(program);
    #[cfg(unix)]
    for (k, v) in env_fixes() {
        match v {
            Some(v) => c.env(k, v),
            None => c.env_remove(k),
        };
    }
    c
}

/// Abre una URL, archivo o carpeta con la aplicación predeterminada
/// (Explorador en Windows, `xdg-open` en Linux, `open` en macOS).
pub fn open(target: impl AsRef<OsStr>) -> std::io::Result<()> {
    #[cfg(windows)]
    let prog = "explorer.exe";
    #[cfg(target_os = "macos")]
    let prog = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let prog = "xdg-open";
    let mut c = cmd(prog);
    c.arg(target.as_ref())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    detach(&mut c);
    c.spawn().map(|_| ())
}

/// Lanza un proceso que debe morir con LLMCC (llama-server, servidores MCP).
///
/// En Windows lo hace el Job Object de quien llama. En Linux se pide al kernel
/// `PR_SET_PDEATHSIG`: si LLMCC muere (aunque sea con `kill -9`), el hijo
/// recibe SIGTERM. Esa señal va ligada al *hilo* que lanzó el proceso, no al
/// proceso; por eso se lanza desde un hilo propio que no termina nunca (un hilo
/// de tokio puede acabar y se llevaría por delante al motor).
pub fn spawn_tied(cmd: tokio::process::Command) -> std::io::Result<tokio::process::Child> {
    #[cfg(target_os = "linux")]
    {
        linux_tied::spawn(cmd)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut cmd = cmd;
        cmd.spawn()
    }
}

#[cfg(target_os = "linux")]
mod linux_tied {
    use std::sync::mpsc;

    type Reply = mpsc::SyncSender<std::io::Result<tokio::process::Child>>;
    type Job = (
        tokio::process::Command,
        Option<tokio::runtime::Handle>,
        Reply,
    );

    fn spawner() -> &'static std::sync::Mutex<mpsc::Sender<Job>> {
        static TX: std::sync::OnceLock<std::sync::Mutex<mpsc::Sender<Job>>> =
            std::sync::OnceLock::new();
        TX.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Job>();
            std::thread::Builder::new()
                .name("llmcc-spawner".into())
                .spawn(move || {
                    for (mut cmd, rt, reply) in rx {
                        let _g = rt.as_ref().map(|h| h.enter());
                        let _ = reply.send(cmd.spawn());
                    }
                })
                .expect("hilo para lanzar procesos");
            std::sync::Mutex::new(tx)
        })
    }

    pub fn spawn(mut cmd: tokio::process::Command) -> std::io::Result<tokio::process::Child> {
        // SAFETY: getpid es async-signal-safe.
        let parent = unsafe { libc::getpid() };
        // SAFETY: prctl, getppid y kill son async-signal-safe.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(
                    libc::PR_SET_PDEATHSIG,
                    libc::SIGTERM as libc::c_ulong,
                    0,
                    0,
                    0,
                ) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                // LLMCC murió entre el fork y aquí: no arrancar huérfano.
                if libc::getppid() != parent {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
        let (rtx, rrx) = mpsc::sync_channel(1);
        let rt = tokio::runtime::Handle::try_current().ok();
        spawner()
            .lock()
            .map_err(|_| std::io::Error::other("lanzador bloqueado"))?
            .send((cmd, rt, rtx))
            .map_err(|_| std::io::Error::other("lanzador cerrado"))?;
        rrx.recv()
            .map_err(|_| std::io::Error::other("lanzador cerrado"))?
    }
}

/// En Linux, el hijo va en su propia sesión: sigue vivo si LLMCC se cierra y
/// no recibe el Ctrl+C de su terminal. En Windows no cambia nada.
pub fn detach(_c: &mut std::process::Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid es async-signal-safe y no toca memoria del padre.
        unsafe {
            _c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
}

/// Ejecutable que hay que relanzar para abrir LLMCC otra vez (router,
/// arranque con el sistema…). Dentro de un AppImage, `current_exe()` apunta a
/// un montaje temporal en /tmp que desaparece al cerrar: se usa el AppImage.
pub fn self_exe() -> std::io::Result<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(a) = std::env::var_os("APPIMAGE").filter(|a| Path::new(a).is_file()) {
        return Ok(a.into());
    }
    std::env::current_exe()
}

/// Valor de una variable tal como la verán los hijos (sin lo del AppImage).
pub fn host_var(k: &str) -> Option<OsString> {
    match env_fixes().iter().find(|(n, _)| n == k) {
        Some((_, v)) => v.clone(),
        None => std::env::var_os(k),
    }
}

/// Variables que pone el AppImage y su valor para los hijos (`None` = quitarla).
/// Vacío fuera de un AppImage.
pub fn env_fixes() -> &'static [(String, Option<OsString>)] {
    static FIXES: std::sync::OnceLock<Vec<(String, Option<OsString>)>> = std::sync::OnceLock::new();
    FIXES.get_or_init(|| match std::env::var_os("APPDIR") {
        Some(dir) if cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_some() => {
            let vars: Vec<(String, OsString)> = std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v)))
                .collect();
            compute_fixes(Path::new(&dir), &vars)
        }
        _ => Vec::new(),
    })
}

/// Listas de rutas (separadas por `:`) que el AppImage antepone.
const PATH_LISTS: &[&str] = &[
    "LD_LIBRARY_PATH",
    "PATH",
    "XDG_DATA_DIRS",
    "XDG_CONFIG_DIRS",
    "GIO_EXTRA_MODULES",
    "GTK_PATH",
    "GSETTINGS_SCHEMA_DIR",
    "GST_PLUGIN_PATH",
    "GST_PLUGIN_PATH_1_0",
    "GST_PLUGIN_SYSTEM_PATH",
    "GST_PLUGIN_SYSTEM_PATH_1_0",
    "PYTHONPATH",
    "PERLLIB",
    "QT_PLUGIN_PATH",
];
fn compute_fixes(appdir: &Path, vars: &[(String, OsString)]) -> Vec<(String, Option<OsString>)> {
    let root = appdir.to_string_lossy().trim_end_matches('/').to_string();
    if root.is_empty() || root == "/" {
        return Vec::new();
    }
    let get = |k: &str| {
        vars.iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.to_string_lossy())
    };
    let inside = |s: &str| s == root || s.starts_with(&format!("{root}/"));
    let mut out = Vec::new();
    for k in PATH_LISTS {
        let Some(v) = get(k) else { continue };
        let kept: Vec<&str> = v
            .split(':')
            .filter(|p| !p.is_empty() && !inside(p))
            .collect();
        if kept.len() == v.split(':').filter(|p| !p.is_empty()).count() {
            continue;
        }
        let val = if kept.is_empty() {
            // PATH vacío dejaría a los hijos sin nada que ejecutar.
            (*k == "PATH").then(|| OsString::from("/usr/local/bin:/usr/bin:/bin"))
        } else {
            Some(OsString::from(kept.join(":")))
        };
        out.push((k.to_string(), val));
    }
    // Cualquier otra variable que apunte dentro del AppImage (GIO_MODULE_DIR,
    // GDK_PIXBUF_MODULE_FILE, PYTHONHOME…): sobra fuera de él.
    for (k, v) in vars {
        if PATH_LISTS.contains(&k.as_str()) {
            continue;
        }
        if inside(v.to_string_lossy().split(':').next().unwrap_or("")) {
            out.push((k.clone(), None));
        }
    }
    // El tema que fija el arranque del AppImage (gancho GTK de linuxdeploy):
    // GTK_THEME = APPIMAGE_GTK_THEME. Si coinciden, no lo puso el usuario.
    if let (Some(t), Some(a)) = (get("GTK_THEME"), get("APPIMAGE_GTK_THEME"))
        && t == a
    {
        out.push(("GTK_THEME".into(), None));
    }
    for k in ["APPDIR", "APPIMAGE", "ARGV0", "OWD", "APPIMAGE_GTK_THEME"] {
        if get(k).is_some() && !out.iter().any(|(n, _)| n == k) {
            out.push((k.to_string(), None));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appimage_env_is_cleaned_for_children() {
        let vars = |l: &[(&str, &str)]| -> Vec<(String, OsString)> {
            l.iter()
                .map(|(k, v)| (k.to_string(), OsString::from(v)))
                .collect()
        };
        let env = vars(&[
            ("APPDIR", "/tmp/.mount_LLMCCx"),
            ("APPIMAGE", "/home/u/Apps/LLMCC.AppImage"),
            (
                "LD_LIBRARY_PATH",
                "/tmp/.mount_LLMCCx/usr/lib:/tmp/.mount_LLMCCx/usr/lib/x86_64",
            ),
            ("PATH", "/tmp/.mount_LLMCCx/usr/bin:/usr/local/bin:/usr/bin"),
            ("XDG_DATA_DIRS", "/tmp/.mount_LLMCCx/usr/share:/usr/share"),
            (
                "GDK_PIXBUF_MODULE_FILE",
                "/tmp/.mount_LLMCCx/usr/lib/loaders.cache",
            ),
            ("GIO_MODULE_DIR", "/tmp/.mount_LLMCCx/usr/lib/gio/modules"),
            ("GTK_THEME", "Adwaita:dark"),
            ("HOME", "/home/u"),
        ]);
        let f = compute_fixes(Path::new("/tmp/.mount_LLMCCx"), &env);
        let get = |k: &str| f.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("LD_LIBRARY_PATH"), Some(None));
        assert_eq!(get("PATH"), Some(Some("/usr/local/bin:/usr/bin".into())));
        assert_eq!(get("XDG_DATA_DIRS"), Some(Some("/usr/share".into())));
        assert_eq!(get("GDK_PIXBUF_MODULE_FILE"), Some(None));
        assert_eq!(get("GIO_MODULE_DIR"), Some(None));
        assert_eq!(get("APPIMAGE"), Some(None));
        // Lo que no viene del AppImage no se toca.
        assert_eq!(get("GTK_THEME"), None);
        assert_eq!(get("HOME"), None);
        // Un prefijo parecido no cuenta como dentro.
        let f = compute_fixes(
            Path::new("/tmp/.mount_LLMCCx"),
            &vars(&[("PATH", "/tmp/.mount_LLMCCxyz/bin:/usr/bin")]),
        );
        assert!(f.is_empty());
        // El tema que pone el arranque del AppImage se quita; el del usuario no.
        let f = compute_fixes(
            Path::new("/tmp/.mount_LLMCCx"),
            &vars(&[
                ("GTK_THEME", "Adwaita:light"),
                ("APPIMAGE_GTK_THEME", "Adwaita:light"),
            ]),
        );
        assert!(f.contains(&("GTK_THEME".into(), None)));
        assert!(f.contains(&("APPIMAGE_GTK_THEME".into(), None)));
    }

    #[test]
    fn no_fixes_outside_appimage() {
        let v = vec![("PATH".to_string(), OsString::from("/usr/bin"))];
        assert!(compute_fixes(Path::new("/"), &v).is_empty());
    }
}
