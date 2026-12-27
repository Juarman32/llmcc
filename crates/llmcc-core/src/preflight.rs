//! Comprobaciones antes de lanzar un modelo: quién ocupa la GPU, si hay otro
//! llama-server en marcha y si el puerto está libre.
//!
//! La VRAM libre del presupuesto ya descuenta todo lo que usan los demás
//! procesos (contadores del sistema); esto sirve para decir **quién** la usa,
//! para que el usuario decida si cerrar algo.

use std::collections::HashMap;

use serde::Serialize;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::estimate::MIB;
use crate::hardware::{ProcessGpuMemory, all_process_gpu_memory};

/// Por debajo de esto un proceso no se menciona (navegadores, el escritorio…).
pub const MIN_REPORTED: u64 = 256 * MIB;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GpuProcess {
    pub pid: u32,
    pub name: String,
    /// VRAM dedicada en la GPU elegida (o en todas si no se indica).
    pub dedicated: u64,
    pub shared: u64,
    pub llama_server: bool,
    /// Puerto de `--port` si es un llama-server.
    pub port: Option<u16>,
    /// Es el motor que gestiona LLMCC.
    pub managed: bool,
    /// Proceso de Windows que no se puede cerrar (el escritorio, el Explorador…).
    pub system: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Preflight {
    /// Procesos con más de [`MIN_REPORTED`] en la GPU, de más a menos.
    pub gpu_processes: Vec<GpuProcess>,
    /// Todos los llama-server en marcha (usen o no la GPU), salvo el propio.
    pub other_servers: Vec<GpuProcess>,
    pub port_free: bool,
    /// Vigilantes de IA local en marcha (`pythonw …watchdog.py`): algunos
    /// cierran cualquier llama-server que no hayan lanzado ellos.
    #[serde(default)]
    pub watchdogs: Vec<String>,
    pub warnings: Vec<String>,
    /// Avisos informativos que no piden hacer nada (p. ej. un vigilante que
    /// solo cierra sus propios motores).
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Qué cierra un vigilante de IA local, según su código.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogScope {
    /// Filtra por ruta del motor, puerto o PID anotado: no toca los de LLMCC.
    OwnOnly,
    /// Cierra llama-server por nombre: también los de LLMCC.
    AnyByName,
    /// No se pudo leer o no se reconoce el criterio.
    Unknown,
}

/// Clasifica el código de un vigilante (solo lectura del texto). Cuenta como
/// selectivo si, además de nombrar llama-server, comprueba la ruta del
/// ejecutable (`startswith`, `commonpath`, `QueryFullProcessImageName`,
/// `.Path -like`) o el puerto (`--port`). Matar por imagen (`/IM llama-server`)
/// o sin ningún filtro cuenta como «cualquiera».
pub fn watchdog_scope(code: &str) -> WatchdogScope {
    let t = code.to_ascii_lowercase();
    if !t.contains("llama-server") && !t.contains("llama_server") {
        return WatchdogScope::Unknown;
    }
    let by_image = [
        "/im llama",
        "/im \"llama",
        "-name llama-server",
        "-processname llama",
    ]
    .iter()
    .any(|m| t.contains(m));
    let filters = [
        "startswith(",
        "commonpath",
        "queryfullprocessimagename",
        ".path -like",
        "--port",
    ]
    .iter()
    .any(|m| t.contains(m));
    if filters && !by_image {
        WatchdogScope::OwnOnly
    } else {
        WatchdogScope::AnyByName
    }
}

/// Lee el script de un vigilante (hasta 2 MiB) y lo clasifica.
pub fn watchdog_scope_of(cmd: &[String]) -> WatchdogScope {
    let Some(script) = cmd.iter().skip(1).find(|a| {
        let a = a.to_ascii_lowercase();
        a.contains("watchdog") || a.contains("vigilante")
    }) else {
        return WatchdogScope::Unknown;
    };
    let path = std::path::Path::new(script.trim_matches('"'));
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() && m.len() <= 2 << 20 => std::fs::read(path)
            .map(|b| watchdog_scope(&String::from_utf8_lossy(&b)))
            .unwrap_or(WatchdogScope::Unknown),
        _ => WatchdogScope::Unknown,
    }
}

/// Procesos del sistema: se muestran, pero no se sugiere cerrarlos.
const SYSTEM: &[&str] = &[
    "dwm",
    "csrss",
    "explorer",
    "system",
    "winlogon",
    "fontdrvhost",
    "svchost",
    "searchhost",
    "shellexperiencehost",
    "startmenuexperiencehost",
    "textinputhost",
    "searchapp",
    "lockapp",
    "applicationframehost",
    "systemsettings",
    "widgets",
    "phoneexperiencehost",
    // Linux: servidor gráfico, compositores y escritorios.
    "xorg",
    "xwayland",
    "gnome-shell",
    "mutter",
    "kwin_wayland",
    "kwin_x11",
    "kwin",
    "plasmashell",
    "sddm-greeter",
    "gdm-wayland-session",
    "gdm-x-session",
    "sway",
    "hyprland",
    "weston",
    "cosmic-comp",
    "xfwm4",
    "marco",
    "muffin",
    "cinnamon",
    "budgie-wm",
    "systemd",
    "pipewire",
    "wireplumber",
];

fn is_system(name: &str) -> bool {
    SYSTEM.contains(&name.to_ascii_lowercase().trim_end_matches(".exe"))
}

/// Un script que vigila la IA local: intérprete + «watchdog» en la línea de
/// comandos (p. ej. `pythonw C:\AI\hermes-watchdog.py`).
pub fn watchdog_label(name: &str, cmd: &[String]) -> Option<String> {
    let n = name.to_ascii_lowercase();
    let interp = [
        "python",
        "pythonw",
        "node",
        "powershell",
        "pwsh",
        "cmd",
        "wscript",
        "cscript",
        "bash",
        "sh",
    ];
    if !interp.iter().any(|i| n == *i || n.starts_with("python3")) {
        return None;
    }
    let script = cmd.iter().skip(1).find(|a| {
        let a = a.to_ascii_lowercase();
        a.contains("watchdog") || a.contains("vigilante")
    })?;
    let file = std::path::Path::new(script)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| script.clone());
    Some(format!("{name} {file}"))
}

fn is_llama_server(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("llama-server") || n.starts_with("llama_server")
}

/// `--port N` o `--port=N` en una línea de comandos.
pub fn port_from_args<S: AsRef<str>>(args: &[S]) -> Option<u16> {
    let mut it = args.iter().map(|a| a.as_ref());
    while let Some(a) = it.next() {
        if a == "--port" {
            return it.next()?.parse().ok();
        }
        if let Some(v) = a.strip_prefix("--port=") {
            return v.parse().ok();
        }
    }
    None
}

fn gib(b: u64) -> String {
    format!("{:.1} GiB", b as f64 / (1u64 << 30) as f64)
}

/// Junta memoria por PID y datos de proceso. Separado para poder probarlo.
fn build(
    scope_of: &dyn Fn(&[String]) -> WatchdogScope,
    mem: &HashMap<u32, ProcessGpuMemory>,
    procs: &[(u32, String, Vec<String>)],
    luid: Option<&str>,
    managed_pid: Option<u32>,
    port: u16,
    port_free: bool,
) -> Preflight {
    let mut pf = Preflight {
        port_free,
        ..Default::default()
    };
    let info: HashMap<u32, (&String, &Vec<String>)> =
        procs.iter().map(|(p, n, c)| (*p, (n, c))).collect();
    let entry = |pid: u32, m: Option<&ProcessGpuMemory>| {
        let (name, cmd) = info
            .get(&pid)
            .map(|(n, c)| ((*n).clone(), Some(*c)))
            .unwrap_or((format!("PID {pid}"), None));
        let pick = |map: &HashMap<String, u64>| match luid {
            Some(l) => map.get(l).copied().unwrap_or(0),
            None => map.values().sum(),
        };
        let llama = is_llama_server(&name);
        GpuProcess {
            pid,
            dedicated: m.map(|m| pick(&m.dedicated)).unwrap_or(0),
            shared: m.map(|m| pick(&m.shared)).unwrap_or(0),
            llama_server: llama,
            port: if llama {
                cmd.and_then(|c| port_from_args(c))
            } else {
                None
            },
            managed: Some(pid) == managed_pid,
            system: is_system(&name),
            name,
        }
    };

    for (pid, m) in mem {
        let p = entry(*pid, Some(m));
        if p.dedicated >= MIN_REPORTED {
            pf.gpu_processes.push(p);
        }
    }
    pf.gpu_processes
        .sort_by_key(|p| std::cmp::Reverse(p.dedicated));

    for (pid, name, _) in procs {
        if is_llama_server(name) && Some(*pid) != managed_pid {
            pf.other_servers.push(entry(*pid, mem.get(pid)));
        }
    }
    pf.other_servers.sort_by_key(|p| p.pid);
    let (mut own, mut any, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
    for (pid, name, cmd) in procs {
        if let Some(l) = watchdog_label(name, cmd) {
            let l = format!("{l} (PID {pid})");
            pf.watchdogs.push(l.clone());
            match scope_of(cmd) {
                WatchdogScope::OwnOnly => own.push(l),
                WatchdogScope::AnyByName => any.push(l),
                WatchdogScope::Unknown => unknown.push(l),
            }
        }
    }
    if !any.is_empty() {
        pf.warnings.push(format!(
            "Hay un vigilante de IA local que cierra cualquier llama-server por su nombre: {}. Cerrará también el de LLMCC; páusalo mientras usas LLMCC.",
            any.join(", ")
        ));
    }
    if !unknown.is_empty() {
        pf.warnings.push(format!(
            "Hay un vigilante de IA local en marcha: {}. Algunos cierran cualquier llama-server que no hayan lanzado ellos; si la carga se corta sin error, páusalo mientras usas LLMCC.",
            unknown.join(", ")
        ));
    }
    if !own.is_empty() {
        pf.notes.push(format!(
            "Vigilante de IA local en marcha ({}): solo cierra sus propios motores (filtra por ruta o puerto), no los de LLMCC.",
            own.join(", ")
        ));
    }

    for s in &pf.other_servers {
        let port = s
            .port
            .map(|p| format!(" en el puerto {p}"))
            .unwrap_or_default();
        if s.dedicated >= MIN_REPORTED {
            pf.warnings.push(format!(
                "Hay otro llama-server en marcha (PID {}{port}) que ocupa {} de VRAM: ya está descontado de la memoria libre.",
                s.pid,
                gib(s.dedicated)
            ));
        } else {
            pf.warnings.push(format!(
                "Hay otro llama-server en marcha (PID {}{port}).",
                s.pid
            ));
        }
    }
    let others: Vec<&GpuProcess> = pf
        .gpu_processes
        .iter()
        .filter(|p| !p.llama_server && !p.managed && !p.system && p.dedicated >= 1 << 30)
        .collect();
    if !others.is_empty() {
        let list: Vec<String> = others
            .iter()
            .map(|p| format!("{} ({})", p.name, gib(p.dedicated)))
            .collect();
        pf.warnings.push(format!(
            "Usan bastante VRAM: {}. Cerrarlos deja más sitio al modelo.",
            list.join(", ")
        ));
    }
    if !port_free {
        let who = pf.other_servers.iter().find(|s| s.port == Some(port));
        pf.warnings.push(match who {
            Some(s) => format!(
                "El puerto {port} lo usa otro llama-server (PID {}): elige otro.",
                s.pid
            ),
            None => format!("El puerto {port} está ocupado: elige otro."),
        });
    }
    pf
}

/// Hace las comprobaciones. `luid` limita la VRAM a una GPU ([`crate::hardware::GpuInfo::luid`]);
/// `managed_pid` es el llama-server que ya gestiona LLMCC (no cuenta como "otro").
pub fn check(luid: Option<&str>, port: u16, managed_pid: Option<u32>) -> Preflight {
    let mem = all_process_gpu_memory();
    let mut sys = match System::new() {
        Ok(s) => s,
        Err(_) => {
            return build(
                &watchdog_scope_of,
                &mem,
                &[],
                luid,
                managed_pid,
                port,
                port_free(port),
            );
        }
    };
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let procs: Vec<(u32, String, Vec<String>)> = sys
        .processes()
        .iter()
        .map(|(pid, p)| {
            (
                pid.as_u32(),
                p.name()
                    .to_string_lossy()
                    .trim_end_matches(".exe")
                    .to_string(),
                p.cmd()
                    .iter()
                    .map(|c| c.to_string_lossy().into_owned())
                    .collect(),
            )
        })
        .collect();
    build(
        &watchdog_scope_of,
        &mem,
        &procs,
        luid,
        managed_pid,
        port,
        port_free(port),
    )
}

pub fn port_free(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(pairs: &[(u32, &str, u64)]) -> HashMap<u32, ProcessGpuMemory> {
        let mut out: HashMap<u32, ProcessGpuMemory> = HashMap::new();
        for (pid, luid, v) in pairs {
            out.entry(*pid)
                .or_default()
                .dedicated
                .insert(luid.to_string(), *v);
        }
        out
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "usa rutas o programas de Windows")]
    fn detects_ai_watchdog_scripts() {
        let c = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            watchdog_label(
                "pythonw",
                &c(&[r"C:\py\pythonw.exe", r"C:\AI\hermes-watchdog.py"])
            )
            .as_deref(),
            Some("pythonw hermes-watchdog.py")
        );
        assert!(watchdog_label("pythonw", &c(&["pythonw.exe", "ia-router.py"])).is_none());
        assert!(watchdog_label("Code", &c(&["code.exe", "--watchdog"])).is_none());
    }

    #[test]
    fn watchdog_scope_by_code() {
        // Antes del parche: cierra por nombre.
        let old = r#"
II = ["llama-server.exe", "llama-bench.exe"]
def ia_pids():
    return [(pid, n) for pid, n, _ in procesos() if n.lower() in [x.lower() for x in II]]
"#;
        assert_eq!(watchdog_scope(old), WatchdogScope::AnyByName);
        // Después: filtra por la carpeta de los motores y el puerto.
        let new = r#"
II = ["llama-server.exe"]
MOTORES_HERMES = [r"C:\AI\engines"]
def es_de_hermes(pid):
    exe = QueryFullProcessImageNameW(pid)
    return any(exe.startswith(d) for d in MOTORES_HERMES) or "--port 8081" in cmd
"#;
        assert_eq!(watchdog_scope(new), WatchdogScope::OwnOnly);
        assert_eq!(
            watchdog_scope("taskkill /F /IM llama-server.exe --port 8081"),
            WatchdogScope::AnyByName
        );
        assert_eq!(watchdog_scope("print('hola')"), WatchdogScope::Unknown);

        // En la comprobación previa: aviso o nota según el código.
        let c = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let procs = vec![(
            7u32,
            "pythonw".to_string(),
            c(&["pythonw.exe", r"C:\AI\hermes-watchdog.py"]),
        )];
        let m = HashMap::new();
        let pf = build(
            &|_| WatchdogScope::OwnOnly,
            &m,
            &procs,
            None,
            None,
            18500,
            true,
        );
        assert!(pf.warnings.is_empty(), "{:?}", pf.warnings);
        assert_eq!(pf.notes.len(), 1);
        let pf = build(
            &|_| WatchdogScope::AnyByName,
            &m,
            &procs,
            None,
            None,
            18500,
            true,
        );
        assert!(pf.warnings[0].contains("por su nombre"));
        assert!(pf.notes.is_empty());
    }

    #[test]
    fn port_parsing() {
        assert_eq!(port_from_args(&["x", "--port", "18446"]), Some(18446));
        assert_eq!(port_from_args(&["--port=9000"]), Some(9000));
        assert_eq!(port_from_args(&["--host", "x"]), None);
    }

    #[test]
    fn reports_other_server_and_big_users_on_the_chosen_gpu() {
        let m = mem(&[
            (10, "luid_a", 9 << 30),
            (11, "luid_a", 2 << 30),
            (12, "luid_b", 3 << 30),
            (13, "luid_a", 10 * MIB),
            (20, "luid_a", 1 << 30),
        ]);
        let procs = vec![
            (
                10,
                "llama-server".to_string(),
                vec!["llama-server".into(), "--port".into(), "18446".into()],
            ),
            (11, "Game".to_string(), vec![]),
            (12, "OtherGpuApp".to_string(), vec![]),
            (13, "dwm".to_string(), vec![]),
            (14, "dwm".to_string(), vec![]),
            (
                20,
                "llama-server".to_string(),
                vec!["--port".into(), "18503".into()],
            ),
        ];
        let pf = build(
            &|_| WatchdogScope::Unknown,
            &m,
            &procs,
            Some("luid_a"),
            Some(20),
            18446,
            false,
        );
        let names: Vec<&str> = pf.gpu_processes.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            ["llama-server", "Game", "llama-server"],
            "orden por VRAM, sin la otra GPU ni los pequeños"
        );
        assert!(pf.gpu_processes[2].managed);
        assert_eq!(pf.other_servers.len(), 1);
        assert_eq!(pf.other_servers[0].port, Some(18446));
        assert!(
            pf.warnings
                .iter()
                .any(|w| w.contains("PID 10 en el puerto 18446") && w.contains("9.0 GiB"))
        );
        assert!(pf.warnings.iter().any(|w| w.contains("Game (2.0 GiB)")));
        assert!(
            pf.warnings
                .iter()
                .any(|w| w.contains("El puerto 18446 lo usa otro llama-server"))
        );
    }

    #[test]
    fn live_check_does_not_fail() {
        let pf = check(None, 18509, None);
        assert!(pf.gpu_processes.iter().all(|p| p.dedicated >= MIN_REPORTED));
    }
}
