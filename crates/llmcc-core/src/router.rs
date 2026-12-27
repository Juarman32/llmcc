//! Router de modelos para Hermes, incluido en LLMCC (`LLMCC.exe --router <carpeta>`).
//!
//! Hace lo mismo que el `ia-router.py` original y lee el mismo `perfiles-ia.json`:
//! escucha en `127.0.0.1:<puerto_router>` y publica en `/v1/models` los nombres
//! de `modelos`, que aparecen en el selector de Hermes. Cuando llega una petición
//! con `"model": "<nombre>"`, carga ese perfil en llama-server
//! (`127.0.0.1:<puerto_llama>`) si no estaba ya, espera a que esté listo y le
//! reenvía la petición (con streaming). Solo hay un llama-server vivo a la vez.
//!
//! Escribe los mismos registros: `logs/router.log`, `logs/llama-<perfil>.log`,
//! `logs/router-estado.json` y `logs/router.pid`.
//!
//! Lo que el script original tenía fijo en el código va en `perfiles-ia.json`:
//! `llama_server` (ruta del ejecutable) y `entorno` (variables de entorno).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

/// Archivo de configuración del router dentro de su carpeta.
pub const CONFIG: &str = "perfiles-ia.json";

/// `perfiles-ia.json` vacío para un router nuevo.
pub fn new_config(llama_server: &Path, router_port: u16, llama_port: u16) -> String {
    // `LLMCC_ROUTER_LISTEN` (lo pone `llmcc-server`): escuchar fuera de este equipo.
    let listen = std::env::var("LLMCC_ROUTER_LISTEN").ok();
    new_config_on(llama_server, router_port, llama_port, listen.as_deref())
}

fn new_config_on(
    llama_server: &Path,
    router_port: u16,
    llama_port: u16,
    listen: Option<&str>,
) -> String {
    let mut v = json!({
        "_nota": "Router de Hermes creado por LLMCC. «modelos» es lo que sale en el selector de Hermes; cada uno apunta a un perfil de «perfiles». Se edita desde LLMCC («Enviar a Hermes»).",
        "llmcc_router": true,
        "precargar": false,
        "puerto_router": router_port,
        "puerto_llama": llama_port,
        "llama_server": llama_server,
        "comun": [],
        "modelos": {},
        "perfiles": {}
    });
    if let Some(h) = listen.filter(|h| !h.is_empty()) {
        v["escuchar"] = json!(h);
    }
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}

/// Crea la carpeta del router con su `perfiles-ia.json` y `logs`. No pisa un
/// `perfiles-ia.json` que ya exista.
/// Arranque con Windows (`HKCU\...\Run`), escrito con la API del registro.
/// Antes se usaba `reg.exe add ...\Run`, y algunos antivirus bloquean esa
/// línea de comandos como maliciosa.
pub mod autostart {
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    #[cfg(windows)]
    fn open(path: &str, write: bool) -> Result<windows::Win32::System::Registry::HKEY, String> {
        use windows::Win32::System::Registry::*;
        use windows::core::{HSTRING, PCWSTR};
        let mut key = HKEY::default();
        let access = if write {
            KEY_SET_VALUE | KEY_QUERY_VALUE
        } else {
            KEY_QUERY_VALUE
        };
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(path),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                access,
                None,
                &mut key,
                None,
            )
            .ok()
            .map_err(|e| e.message().to_string())?;
        }
        Ok(key)
    }

    /// Valor de `name`, si existe.
    pub fn get(name: &str) -> Option<String> {
        get_in(RUN, name)
    }

    /// Escribe (`Some`) o borra (`None`) el valor `name`.
    pub fn set(name: &str, command: Option<&str>) -> Result<(), String> {
        set_in(RUN, name, command)
    }

    fn get_in(path: &str, name: &str) -> Option<String> {
        #[cfg(windows)]
        {
            use windows::Win32::System::Registry::*;
            use windows::core::HSTRING;
            let key = open(path, false).ok()?;
            let mut buf = vec![0u16; 2048];
            let mut len = (buf.len() * 2) as u32;
            let r = unsafe {
                RegGetValueW(
                    key,
                    None,
                    &HSTRING::from(name),
                    RRF_RT_REG_SZ,
                    None,
                    Some(buf.as_mut_ptr().cast()),
                    Some(&mut len),
                )
            };
            unsafe {
                let _ = RegCloseKey(key);
            }
            if r.is_err() {
                return None;
            }
            let n = (len as usize / 2).saturating_sub(1);
            Some(String::from_utf16_lossy(&buf[..n.min(buf.len())]))
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            desktop_get(&autostart_dir()?, name)
        }
    }

    fn set_in(path: &str, name: &str, command: Option<&str>) -> Result<(), String> {
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
            use windows::Win32::System::Registry::*;
            use windows::core::HSTRING;
            let key = open(path, true)?;
            let r = unsafe {
                match command {
                    Some(c) => {
                        let w: Vec<u16> = c.encode_utf16().chain(std::iter::once(0)).collect();
                        let bytes =
                            std::slice::from_raw_parts(w.as_ptr().cast::<u8>(), w.len() * 2);
                        RegSetValueExW(key, &HSTRING::from(name), None, REG_SZ, Some(bytes))
                    }
                    None => RegDeleteValueW(key, &HSTRING::from(name)),
                }
            };
            unsafe {
                let _ = RegCloseKey(key);
            }
            if command.is_none() && r == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            r.ok().map_err(|e| e.message().to_string())
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            let dir = autostart_dir().ok_or("no se encuentra la carpeta de configuración")?;
            desktop_set(&dir, name, command)
        }
    }

    /// `Exec=` de un .desktop para arrancar `args` (el primero es el programa),
    /// con las comillas de la especificación de freedesktop.
    #[cfg(not(windows))]
    pub fn command_line(args: &[&std::ffi::OsStr]) -> String {
        args.iter()
            .map(|a| exec_quote(&a.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Un argumento de `Exec=`: entre comillas si hace falta, con `"`, `` ` ``,
    /// `$` y `\` escapados, y `%` doblado (si no, sería un código de campo).
    #[cfg_attr(windows, allow(dead_code))]
    fn exec_quote(a: &str) -> String {
        let plain = !a.is_empty()
            && a.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_./:=+,@".contains(c));
        if plain {
            return a.to_string();
        }
        let mut o = String::from("\"");
        for c in a.chars() {
            match c {
                '"' | '`' | '$' | '\\' => {
                    o.push('\\');
                    o.push(c);
                }
                '%' => o.push_str("%%"),
                c => o.push(c),
            }
        }
        o.push('"');
        o
    }

    /// `$XDG_CONFIG_HOME/autostart` (por defecto `~/.config/autostart`).
    #[cfg(not(windows))]
    fn autostart_dir() -> Option<std::path::PathBuf> {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join(".config")))
            .map(|c| c.join("autostart"))
    }

    #[cfg_attr(windows, allow(dead_code))]
    fn desktop_file(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
        let slug: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        dir.join(format!("{}.desktop", slug.trim_matches('-')))
    }

    /// Escapes de un valor de archivo .desktop (`\\`, `\n`, `\t`, `\s`, `\r`).
    #[cfg_attr(windows, allow(dead_code))]
    fn keyfile_escape(v: &str) -> String {
        let mut o = String::new();
        for c in v.chars() {
            match c {
                '\\' => o.push_str("\\\\"),
                '\n' => o.push_str("\\n"),
                '\t' => o.push_str("\\t"),
                '\r' => o.push_str("\\r"),
                c => o.push(c),
            }
        }
        o
    }

    #[cfg_attr(windows, allow(dead_code))]
    fn keyfile_unescape(v: &str) -> String {
        let mut o = String::new();
        let mut it = v.chars();
        while let Some(c) = it.next() {
            if c != '\\' {
                o.push(c);
                continue;
            }
            match it.next() {
                Some('s') => o.push(' '),
                Some('n') => o.push('\n'),
                Some('t') => o.push('\t'),
                Some('r') => o.push('\r'),
                Some(x) => o.push(x),
                None => o.push('\\'),
            }
        }
        o
    }

    #[cfg_attr(windows, allow(dead_code))]
    fn desktop_get(dir: &std::path::Path, name: &str) -> Option<String> {
        let text = std::fs::read_to_string(desktop_file(dir, name)).ok()?;
        let mut in_entry = false;
        for line in text.lines() {
            let l = line.trim();
            if l.starts_with('[') {
                in_entry = l == "[Desktop Entry]";
            } else if in_entry && let Some(v) = l.strip_prefix("Exec=") {
                return Some(keyfile_unescape(v));
            }
        }
        None
    }

    #[cfg_attr(windows, allow(dead_code))]
    fn desktop_set(dir: &std::path::Path, name: &str, command: Option<&str>) -> Result<(), String> {
        let f = desktop_file(dir, name);
        let Some(c) = command else {
            return match std::fs::remove_file(&f) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        };
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let body = format!(
            "[Desktop Entry]\nType=Application\nName={}\nComment=LLMCC\nExec={}\nTerminal=false\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n",
            keyfile_escape(name),
            keyfile_escape(c)
        );
        let tmp = f.with_extension("desktop.tmp");
        std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &f).map_err(|e| e.to_string())
    }

    /// Ida y vuelta del .desktop con espacios, comillas, `$`, `%` y `\` en
    /// las rutas.
    #[test]
    fn desktop_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("autostart");
        let args = [
            "/home/u/Apps/LLMCC 0.2.AppImage",
            "--router",
            "/home/u/mis \"modelos\"/router $HOME 100% a\\b",
        ];
        let exec: String = args
            .iter()
            .map(|a| exec_quote(a))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(
            exec,
            r#""/home/u/Apps/LLMCC 0.2.AppImage" --router "/home/u/mis \"modelos\"/router \$HOME 100%% a\\b""#
        );
        desktop_set(&dir, "LLMCC router de Hermes", Some(&exec)).unwrap();
        let f = dir.join("llmcc-router-de-hermes.desktop");
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.starts_with("[Desktop Entry]\nType=Application\n"));
        assert_eq!(
            desktop_get(&dir, "LLMCC router de Hermes").as_deref(),
            Some(exec.as_str())
        );
        // Un argumento normal no se entrecomilla.
        assert_eq!(exec_quote("--router"), "--router");
        desktop_set(&dir, "LLMCC router de Hermes", None).unwrap();
        desktop_set(&dir, "LLMCC router de Hermes", None).unwrap();
        assert!(!f.exists());
        assert_eq!(desktop_get(&dir, "LLMCC router de Hermes"), None);
    }

    /// En una clave de prueba (no en `Run`): escribe, lee con comillas y
    /// espacios, y borra (dos veces: borrar lo que no está no es error).
    #[cfg(all(test, windows))]
    #[test]
    fn roundtrip() {
        let path = r"Software\LLMCC-prueba-borrar";
        let cmd = r#""C:\Program Files\LLMCC\LLMCC.exe" --router "C:\Users\x y\router hermes""#;
        set_in(path, "v", Some(cmd)).unwrap();
        assert_eq!(get_in(path, "v").as_deref(), Some(cmd));
        set_in(path, "v", None).unwrap();
        set_in(path, "v", None).unwrap();
        assert_eq!(get_in(path, "v"), None);
        let _ = crate::proc::cmd("reg")
            .args(["delete", r"HKCU\Software\LLMCC-prueba-borrar", "/f"])
            .output();
    }
}

pub fn create(
    dir: &Path,
    llama_server: &Path,
    router_port: u16,
    llama_port: u16,
) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir.join("logs"))?;
    let cfg = dir.join(CONFIG);
    if cfg.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("ya hay un {CONFIG} en {}", dir.display()),
        ));
    }
    std::fs::write(&cfg, new_config(llama_server, router_port, llama_port))?;
    Ok(cfg)
}

/// llama-server que usa el router: `llama_server` de la configuración.
pub fn engine_of(cfg: &Value) -> Option<PathBuf> {
    cfg["llama_server"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// PID del router en marcha según `logs/router.pid`, si ese proceso sigue vivo.
pub fn running_pid(dir: &Path) -> Option<u32> {
    let pid: u32 = std::fs::read_to_string(dir.join("logs").join("router.pid"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let mut sys = sysinfo::System::new().ok()?;
    let p = sysinfo::Pid::from_u32(pid);
    sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[p]), true);
    // Que sea de verdad un router (el PID puede haberse reutilizado).
    let name = sys
        .process(p)?
        .name()
        .to_string_lossy()
        .to_ascii_lowercase();
    (name.contains("llmcc") || name.contains("python")).then_some(pid)
}

// ---------------------------------------------------------------------------

struct Loaded {
    child: tokio::process::Child,
    profile: String,
}

struct Router {
    dir: PathBuf,
    logs: PathBuf,
    /// llama-server cargado (uno a la vez).
    cur: Mutex<Option<Loaded>>,
    /// Perfil que se está cargando (para el estado).
    loading: std::sync::Mutex<Option<String>>,
    /// Una petición con modelo a la vez: no se cambia de perfil a media respuesta.
    req: Mutex<()>,
    http: reqwest::Client,
}

impl Router {
    fn cfg(&self) -> Value {
        std::fs::read_to_string(self.dir.join(CONFIG))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null)
    }

    fn log(&self, msg: &str) {
        let line = format!("[{}] {msg}\n", now_text());
        let _ = std::fs::create_dir_all(&self.logs);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.logs.join("router.log"))
        {
            use std::io::Write;
            let _ = f.write_all(line.as_bytes());
        }
    }

    fn llama_port(cfg: &Value) -> u16 {
        cfg["puerto_llama"].as_u64().unwrap_or(8081) as u16
    }

    /// Nombre del selector → perfil interno.
    fn resolve(cfg: &Value, name: &str) -> Option<String> {
        if let Some(p) = cfg["modelos"][name].as_str() {
            return Some(p.to_string());
        }
        if cfg["perfiles"].get(name).is_some() {
            return Some(name.to_string());
        }
        cfg["activo"]
            .as_str()
            .map(String::from)
            .or_else(|| cfg["perfiles"].as_object()?.keys().next().cloned())
    }

    fn publish(&self, cur: Option<&Loaded>, error: Option<&str>) {
        let cfg = self.cfg();
        let mut st = json!({
            "perfil": cur.map(|l| l.profile.clone()),
            "cargando": self.loading.lock().ok().and_then(|g| g.clone()),
            "pid": cur.and_then(|l| l.child.id()),
            "vivo": cur.is_some(),
            "puerto_router": cfg["puerto_router"].as_u64().unwrap_or(8080),
            "puerto_llama": Self::llama_port(&cfg),
            "modelos": cfg["modelos"],
            "actualizado": now_text(),
        });
        if let Some(e) = error {
            st["error"] = json!(e);
        }
        let _ = std::fs::write(
            self.logs.join("router-estado.json"),
            serde_json::to_string_pretty(&st).unwrap_or_default(),
        );
    }

    async fn healthy(&self, port: u16) -> bool {
        matches!(
            self.http
                .get(format!("http://127.0.0.1:{port}/health"))
                .timeout(Duration::from_secs(3))
                .send()
                .await,
            Ok(r) if r.status().is_success()
        )
    }

    async fn kill(&self, l: &mut Loaded) {
        if let Some(pid) = l.child.id() {
            kill_tree(pid);
        }
        let _ = l.child.kill().await;
        let _ = tokio::time::timeout(Duration::from_secs(8), l.child.wait()).await;
        self.log(&format!("cerrado llama-server (perfil {})", l.profile));
    }

    /// Deja `profile` sirviendo (cargándolo si hace falta).
    async fn ensure(&self, profile: &str) -> Result<(), String> {
        let mut cur = self.cur.lock().await;
        if let Some(l) = cur.as_mut() {
            let alive = matches!(l.child.try_wait(), Ok(None));
            if alive && l.profile == profile {
                return Ok(());
            }
            if alive {
                self.log(&format!("cambio de perfil: {} -> {profile}", l.profile));
            }
            self.kill(l).await;
            *cur = None;
            self.publish(None, None);
        }
        let cfg = self.cfg();
        let p = &cfg["perfiles"][profile];
        let model = p["modelo"]
            .as_str()
            .ok_or_else(|| format!("el perfil «{profile}» no tiene modelo"))?;
        let exe = engine_of(&cfg)
            .ok_or("perfiles-ia.json no dice qué llama-server usar («llama_server»)")?;
        if !exe.is_file() {
            return Err(format!("no existe {}", exe.display()));
        }
        let port = Self::llama_port(&cfg);
        let strs = |v: &Value| -> Vec<String> {
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut args = vec!["-m".to_string(), model.to_string()];
        args.extend(strs(&p["args"]));
        args.extend(strs(&cfg["comun"]));
        args.extend([
            "--host".into(),
            "127.0.0.1".into(),
            "--port".into(),
            port.to_string(),
        ]);
        let log_path = self.logs.join(format!("llama-{profile}.log"));
        let out = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|e| format!("{}: {e}", log_path.display()))?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        let mut c = crate::proc::tcmd(&exe);
        crate::engine::lib_dir_env(c.as_std_mut());
        c.args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(out)
            .stderr(err)
            .kill_on_drop(true);
        if let Some(d) = exe.parent() {
            c.current_dir(d);
        }
        if let Some(env) = cfg["entorno"].as_object() {
            for (k, v) in env {
                if let Some(v) = v.as_str() {
                    c.env(k, v);
                }
            }
        }
        #[cfg(windows)]
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        *self.loading.lock().unwrap() = Some(profile.to_string());
        self.publish(None, None);
        self.log(&format!(
            "cargando perfil '{profile}' ({})",
            file_name(model)
        ));
        let child = crate::proc::spawn_tied(c)
            .map_err(|e| format!("no se pudo arrancar {}: {e}", exe.display()))?;
        let mut l = Loaded {
            child,
            profile: profile.to_string(),
        };
        let t0 = Instant::now();
        let result = loop {
            if let Ok(Some(st)) = l.child.try_wait() {
                if st.code() == Some(crate::engine::STATUS_DLL_NOT_FOUND) {
                    break Err(crate::engine::missing_dll_hint(&exe));
                }
                break Err(format!(
                    "llama-server se cerró al cargar «{profile}» ({st}). Mira {}",
                    log_path.display()
                ));
            }
            if self.healthy(port).await {
                break Ok(());
            }
            if t0.elapsed() > Duration::from_secs(300) {
                break Err(format!("«{profile}» no terminó de cargar en 5 minutos"));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        *self.loading.lock().unwrap() = None;
        match result {
            Ok(()) => {
                self.log(&format!(
                    "perfil '{profile}' listo en {:.1} s (PID {})",
                    t0.elapsed().as_secs_f32(),
                    l.child.id().unwrap_or(0)
                ));
                if let Some(pid) = l.child.id() {
                    let _ = std::fs::write(self.logs.join("llama.pid"), pid.to_string());
                }
                self.publish(Some(&l), None);
                *cur = Some(l);
                Ok(())
            }
            Err(e) => {
                self.kill(&mut l).await;
                self.log(&format!("FALLO: {e}"));
                self.publish(None, Some(&e));
                Err(e)
            }
        }
    }

    async fn stop_all(&self) {
        let mut cur = self.cur.lock().await;
        if let Some(l) = cur.as_mut() {
            self.kill(l).await;
        }
        *cur = None;
        self.publish(None, None);
    }
}

fn file_name(p: &str) -> &str {
    p.rsplit(['\\', '/']).next().unwrap_or(p)
}

fn now_text() -> String {
    let s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Hora UTC sencilla (sin dependencias de fecha).
    let (h, m, sec) = ((s / 3600) % 24, (s / 60) % 60, s % 60);
    format!("{:02}:{:02}:{:02} UTC", h, m, sec)
}

fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = crate::proc::cmd("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(0x0800_0000)
            .output();
    }
    #[cfg(not(windows))]
    {
        let _ = crate::proc::cmd("kill").arg(pid.to_string()).output();
    }
}

// ---------------------------------------------------------------------------
// HTTP mínimo (una petición por conexión, como el router original)

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

async fn read_request(s: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut line = String::new();
    s.read_line(&mut line).await.ok()?;
    let mut it = line.split_whitespace();
    let method = it.next()?.to_string();
    let path = it.next()?.to_string();
    let mut headers = Vec::new();
    let mut len = 0usize;
    loop {
        let mut h = String::new();
        if s.read_line(&mut h).await.ok()? == 0 {
            break;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            let (k, v) = (k.trim().to_string(), v.trim().to_string());
            if k.eq_ignore_ascii_case("content-length") {
                len = v.parse().unwrap_or(0);
            }
            headers.push((k, v));
        }
        if headers.len() > 200 {
            return None;
        }
    }
    if len > 256 * 1024 * 1024 {
        return None;
    }
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).await.ok()?;
    Some(Request {
        method,
        path,
        headers,
        body,
    })
}

async fn write_json(s: &mut TcpStream, code: u16, v: &Value) {
    let body = v.to_string();
    let reason = match code {
        200 => "OK",
        404 => "Not Found",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes()).await;
    let _ = s.write_all(body.as_bytes()).await;
    let _ = s.flush().await;
}

const HOP: [&str; 8] = [
    "host",
    "content-length",
    "connection",
    "accept-encoding",
    "keep-alive",
    "te",
    "upgrade",
    "transfer-encoding",
];

async fn forward(r: &Router, s: &mut TcpStream, req: &Request, body: Vec<u8>) {
    let port = Router::llama_port(&r.cfg());
    let method = reqwest::Method::from_bytes(req.method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut b = r
        .http
        .request(method, format!("http://127.0.0.1:{port}{}", req.path));
    for (k, v) in &req.headers {
        if !HOP.iter().any(|h| k.eq_ignore_ascii_case(h)) {
            b = b.header(k.as_str(), v.as_str());
        }
    }
    if !body.is_empty() || req.method == "POST" {
        b = b.body(body);
    }
    let mut resp = match b.send().await {
        Ok(x) => x,
        Err(e) => {
            r.log(&format!("error reenviando: {e}"));
            write_json(s, 503, &json!({"error": {"message": format!("llama-server no responde: {e}"), "type": "upstream_error"}})).await;
            return;
        }
    };
    let st = resp.status();
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        st.as_u16(),
        st.canonical_reason().unwrap_or("")
    );
    for (k, v) in resp.headers() {
        if HOP.iter().any(|h| k.as_str().eq_ignore_ascii_case(h)) {
            continue;
        }
        if let Ok(v) = v.to_str() {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    head.push_str("Connection: close\r\n\r\n");
    if s.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    loop {
        match resp.chunk().await {
            Ok(Some(c)) => {
                if s.write_all(&c).await.is_err() || s.flush().await.is_err() {
                    break;
                }
            }
            Ok(None) => break,
            Err(e) => {
                r.log(&format!("corte durante el streaming: {e}"));
                break;
            }
        }
    }
    let _ = s.shutdown().await;
}

async fn handle(r: Arc<Router>, stream: TcpStream) {
    let mut rd = BufReader::new(stream);
    let Some(req) = read_request(&mut rd).await else {
        return;
    };
    let mut s = rd.into_inner();
    r.log(&format!("{} {}", req.method, req.path));
    // `clave` (opcional): si está, se pide `Authorization: Bearer <clave>`.
    if let Some(key) = r.cfg()["clave"].as_str().filter(|k| !k.is_empty()) {
        let ok = req.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("authorization")
                && v.trim()
                    .strip_prefix("Bearer ")
                    .is_some_and(|t| t.trim() == key)
        });
        if !ok {
            write_json(&mut s, 401, &json!({"error": {"message": "falta la clave del router de LLMCC", "type": "auth"}})).await;
            return;
        }
    }
    if req.method == "GET" {
        if req.path.starts_with("/v1/models") {
            let cfg = r.cfg();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let data: Vec<Value> = cfg["modelos"]
                .as_object()
                .map(|m| {
                    m.keys()
                        .map(|k| json!({"id": k, "object": "model", "created": now, "owned_by": "llmcc-router"}))
                        .collect()
                })
                .unwrap_or_default();
            write_json(&mut s, 200, &json!({"object": "list", "data": data})).await;
            return;
        }
        if req.path.starts_with("/health") || req.path.starts_with("/estado") {
            let cur = r.cur.lock().await;
            let profile = cur.as_ref().map(|l| l.profile.clone());
            let live = cur.is_some();
            drop(cur);
            let code = if live || req.path.starts_with("/estado") {
                200
            } else {
                503
            };
            write_json(&mut s, code, &json!({"status": if live { "ok" } else { "sin modelo" }, "perfil": profile, "router": "llmcc"})).await;
            return;
        }
        forward(&r, &mut s, &req, Vec::new()).await;
        return;
    }
    // POST: elegir el perfil por «model».
    let mut body = req.body.clone();
    let mut profile = None;
    if let Ok(mut v) = serde_json::from_slice::<Value>(&req.body) {
        let asked = v["model"].as_str().unwrap_or_default().to_string();
        let cfg = r.cfg();
        profile = Router::resolve(&cfg, &asked);
        if let Some(p) = &profile {
            v["model"] = json!(p);
            body = serde_json::to_vec(&v).unwrap_or(body);
        }
    }
    match profile {
        Some(p) => {
            let _turn = r.req.lock().await;
            if let Err(e) = r.ensure(&p).await {
                write_json(
                    &mut s,
                    503,
                    &json!({"error": {"message": e, "type": "router_error"}}),
                )
                .await;
                return;
            }
            forward(&r, &mut s, &req, body).await;
        }
        None => forward(&r, &mut s, &req, body).await,
    }
}

/// Arranca el router de `dir` y atiende hasta que el proceso termine.
pub async fn serve(dir: PathBuf) -> Result<(), String> {
    let text = std::fs::read_to_string(dir.join(CONFIG))
        .map_err(|e| format!("{}: {e}", dir.join(CONFIG).display()))?;
    let cfg: Value = serde_json::from_str(&text).map_err(|e| format!("{CONFIG}: {e}"))?;
    let port = cfg["puerto_router"].as_u64().unwrap_or(8080) as u16;
    // `escuchar` (opcional): dirección en la que escucha. Por defecto solo este
    // equipo; `llmcc-server` pone `0.0.0.0` para que llegue Hermes desde otra máquina.
    let host = cfg["escuchar"].as_str().unwrap_or("127.0.0.1").to_string();
    let listener = TcpListener::bind((host.as_str(), port))
        .await
        .map_err(|e| format!("el puerto {port} está ocupado ({e})"))?;
    let logs = dir.join("logs");
    let _ = std::fs::create_dir_all(&logs);
    let _ = std::fs::write(logs.join("router.pid"), std::process::id().to_string());
    let r = Arc::new(Router {
        dir: dir.clone(),
        logs,
        cur: Mutex::new(None),
        loading: std::sync::Mutex::new(None),
        req: Mutex::new(()),
        http: crate::http_builder()
            .no_proxy()
            .build()
            .map_err(|e| e.to_string())?,
    });
    r.log(&format!(
        "router de LLMCC iniciado (PID {}) en :{port} -> llama en :{}",
        std::process::id(),
        Router::llama_port(&cfg)
    ));
    r.publish(None, None);
    if cfg["precargar"].as_bool().unwrap_or(false)
        && let Some(p) = Router::resolve(&cfg, "")
    {
        let r2 = r.clone();
        tokio::spawn(async move {
            let _ = r2.ensure(&p).await;
        });
    }
    let stop = r.clone();
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            match signal(SignalKind::terminate()) {
                Ok(mut term) => {
                    tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
                }
                Err(_) => {
                    let _ = tokio::signal::ctrl_c().await;
                }
            }
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
        stop.stop_all().await;
        stop.log("router detenido");
        std::process::exit(0);
    });
    loop {
        let (sock, _) = listener.accept().await.map_err(|e| e.to_string())?;
        tokio::spawn(handle(r.clone(), sock));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_and_new_config() {
        let t = new_config(Path::new(r"C:\x\llama-server.exe"), 8099, 8098);
        let mut v: Value = serde_json::from_str(&t).unwrap();
        assert_eq!(v["puerto_router"], 8099);
        assert_eq!(engine_of(&v), Some(PathBuf::from(r"C:\x\llama-server.exe")));
        assert_eq!(Router::resolve(&v, "nada"), None);
        v["modelos"]["llmcc-a-64k"] = json!("pa");
        v["perfiles"]["pa"] = json!({"modelo": "a.gguf", "args": []});
        assert_eq!(Router::resolve(&v, "llmcc-a-64k").as_deref(), Some("pa"));
        assert_eq!(Router::resolve(&v, "pa").as_deref(), Some("pa"));
        assert_eq!(Router::resolve(&v, "otro").as_deref(), Some("pa"));
        let a: Value =
            serde_json::from_str(&new_config_on(Path::new("x"), 1, 2, Some("0.0.0.0"))).unwrap();
        assert_eq!(a["escuchar"], "0.0.0.0");
    }
}
