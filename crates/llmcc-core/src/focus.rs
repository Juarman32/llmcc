//! Soft Focus: liberar memoria cerrando aplicaciones del usuario **con su
//! permiso** antes de cargar un modelo, y volver a dejarlo todo como estaba.
//!
//! - [`preview`] lista los procesos de la sesión del usuario agrupados por
//!   aplicación, con RAM (working set y privada), VRAM (PDH), ruta y si tienen
//!   ventana. Solo lee.
//! - Hay una lista protegida que nunca se toca: Windows, seguridad,
//!   controladores, LLMCC y su llama-server, quien lanzó LLMCC, Hermes y los
//!   proxies de Qwen, y cualquier otro llama-server.
//! - [`activate`] pide cierre con `WM_CLOSE` a las ventanas principales y
//!   espera; lo que siga abierto solo se termina con [`terminate`], que es una
//!   confirmación aparte.
//! - [`restore`] reabre solo lo que cerró Focus y deshace el plan de energía y
//!   la prioridad. Las pestañas y documentos sin guardar no se recuperan.
//!
//! Todo queda en la base de datos (sesiones, lo cerrado y un registro).
//!
//! Niveles ([`Level`]):
//! - **Soft**: cerrar aplicaciones; plan de alto rendimiento y prioridad si se
//!   piden.
//! - **Deep**: además para los servicios de usuario **autorizados uno a uno**
//!   (nunca los del sistema, ver [`crate::services`]), sube la prioridad de
//!   llama-server por encima de lo normal, afinidad opcional y vuelve a medir.
//! - **Maximum**: como Deep, con prioridad alta, el plan de máximo rendimiento
//!   si existe (si no, el de alto rendimiento) y aviso de los procesos que
//!   siguen usando la GPU.
//!
//! Cada cambio se anota **antes** de hacerlo, para que [`restore`] pueda
//! deshacerlo aunque LLMCC caiga a medias; al arrancar, [`stale_session`] dice
//! si quedó una sesión abierta de un proceso que ya no existe.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::ModelInfo;
use crate::estimate::{self, Assessment, Assumptions, Budget, EstimateParams, Verdict};
use crate::services::{self, ServiceControl, SvcState};
use crate::store::{FocusSession, Store};

/// Nivel de Focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Soft,
    Deep,
    Maximum,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Soft => "soft",
            Level::Deep => "deep",
            Level::Maximum => "maximum",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "soft" | "suave" => Some(Level::Soft),
            "deep" | "profundo" => Some(Level::Deep),
            "maximum" | "max" | "maximo" | "máximo" => Some(Level::Maximum),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Level::Soft => "Soft Focus",
            Level::Deep => "Deep Focus",
            Level::Maximum => "Maximum Focus",
        }
    }
}

/// Qué hacer con una aplicación al activar Focus (regla guardada por el usuario).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Close,
    Keep,
    Ask,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Close => "close",
            Action::Keep => "keep",
            Action::Ask => "ask",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "close" | "cerrar" => Some(Action::Close),
            "keep" | "mantener" => Some(Action::Keep),
            "ask" | "preguntar" => Some(Action::Ask),
            _ => None,
        }
    }
}

/// Por qué un proceso está protegido.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protection {
    Windows,
    Security,
    Driver,
    Llmcc,
    /// Un antecesor de LLMCC (el terminal o la app que lo lanzó).
    Launcher,
    Hermes,
    LlamaServer,
}

impl Protection {
    pub fn label(self) -> &'static str {
        match self {
            Protection::Windows => "Windows",
            Protection::Security => "Seguridad",
            Protection::Driver => "Controladores",
            Protection::Llmcc => "LLMCC",
            Protection::Launcher => "Lanzó LLMCC",
            Protection::Hermes => "Hermes / proxies de Qwen",
            Protection::LlamaServer => "Otro llama-server",
        }
    }
}

/// Un proceso tal como lo ve Focus.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Proc {
    pub pid: u32,
    pub parent: Option<u32>,
    /// Nombre del ejecutable (`chrome.exe`).
    pub name: String,
    pub exe: Option<PathBuf>,
    pub cmd: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Working set (RAM física).
    pub ws: u64,
    /// Bytes privados (commit).
    pub private: u64,
    /// VRAM dedicada (todas las GPU).
    pub vram: u64,
    /// Tiene una ventana principal visible.
    pub window: bool,
    /// Títulos de sus ventanas principales (para ver documentos sin guardar).
    #[serde(default)]
    pub titles: Vec<String>,
    /// Sesión de Windows (0 = servicios).
    pub session: Option<u32>,
}

/// Procesos de LLMCC: el propio y el llama-server que gestiona.
#[derive(Debug, Clone, Default)]
pub struct Ctx {
    pub self_pid: u32,
    pub managed: HashSet<u32>,
}

impl Ctx {
    pub fn current(managed: Option<u32>) -> Self {
        Ctx {
            self_pid: std::process::id(),
            managed: managed.into_iter().collect(),
        }
    }
}

/// Procesos de Windows que nunca se cierran.
const WINDOWS: &[&str] = &[
    "system",
    "registry",
    "smss",
    "csrss",
    "wininit",
    "winlogon",
    "services",
    "lsass",
    "lsaiso",
    "svchost",
    "dwm",
    "explorer",
    "fontdrvhost",
    "sihost",
    "ctfmon",
    "taskhostw",
    "runtimebroker",
    "dllhost",
    "conhost",
    "audiodg",
    "spoolsv",
    "searchhost",
    "searchindexer",
    "searchapp",
    "shellexperiencehost",
    "startmenuexperiencehost",
    "textinputhost",
    "lockapp",
    "applicationframehost",
    "systemsettings",
    "systemsettingsbroker",
    "widgets",
    "widgetservice",
    "phoneexperiencehost",
    "useroobebroker",
    "wmiprvse",
    "smartscreen",
    "securityhealthsystray",
    "crossdeviceresume",
    "shellhost",
    "openconsole",
    "windowsterminal",
    "userinit",
    "taskmgr",
    "backgroundtaskhost",
    "gamebar",
    "gamebarftserver",
    "dashost",
    "wudfhost",
    "memory compression",
];

/// Antivirus y seguridad.
const SECURITY: &[&str] = &[
    "msmpeng",
    "nissrv",
    "mpdefendercoreservice",
    "securityhealthservice",
    "mpcmdrun",
    "avp",
    "avpui",
    "avastsvc",
    "avastui",
    "avgsvc",
    "avgui",
    "bdagent",
    "bdservicehost",
    "vsserv",
    "ekrn",
    "egui",
    "mbamservice",
    "mbamtray",
    "mcshield",
    "mfemms",
    "norton",
    "nortonsecurity",
    "ccsvchost",
    "sophoshealth",
    "sentinelagent",
    "csfalconservice",
    "wrsa",
];

/// Controladores y utilidades de hardware.
const DRIVERS: &[&str] = &[
    "radeonsoftware",
    "amdrsserv",
    "amdrssrcext",
    "atieclxx",
    "atiesrxx",
    "amdow",
    "amdfendrsr",
    "amdppmservice",
    "nvcontainer",
    "nvdisplay.container",
    "nvidia share",
    "nvidia web helper",
    "nvsphelper64",
    "rtkauduservice64",
    "rtkaudioservice",
    "igfxem",
    "igfxcuiservice",
    "igfxtray",
    "lms",
    "jhi_service",
    "esif_uf",
    "ibtsiva",
    "realtek",
    "wavessvc64",
    "nahimicsvc64",
    "nahimicsvc32",
    "dax3api",
];

fn stem(name: &str) -> String {
    name.to_ascii_lowercase()
        .trim_end_matches(".exe")
        .to_string()
}

fn is_llama_server(stem: &str) -> bool {
    stem.starts_with("llama-server") || stem.starts_with("llama_server")
}

/// Procesos de LLMCC (el propio, el motor y sus hijos) y antecesores de LLMCC.
fn family(procs: &[Proc], ctx: &Ctx) -> (HashSet<u32>, HashSet<u32>) {
    let parent: HashMap<u32, Option<u32>> = procs.iter().map(|p| (p.pid, p.parent)).collect();
    // Descendientes: subir por los padres hasta dar con uno de LLMCC.
    let roots: HashSet<u32> = std::iter::once(ctx.self_pid)
        .chain(ctx.managed.iter().copied())
        .collect();
    let mut ours = HashSet::new();
    for p in procs {
        let mut cur = Some(p.pid);
        let mut steps = 0;
        while let Some(c) = cur {
            if roots.contains(&c) {
                ours.insert(p.pid);
                break;
            }
            steps += 1;
            if steps > 64 {
                break;
            }
            cur = parent.get(&c).copied().flatten().filter(|&x| x != c);
        }
    }
    let mut ancestors = HashSet::new();
    let mut cur = parent.get(&ctx.self_pid).copied().flatten();
    while let Some(c) = cur {
        if !ancestors.insert(c) || c == 0 {
            break;
        }
        cur = parent.get(&c).copied().flatten();
    }
    (ours, ancestors)
}

/// Clasifica un proceso. `ours` y `ancestors` salen de [`family`].
pub fn protection(p: &Proc, ours: &HashSet<u32>, ancestors: &HashSet<u32>) -> Option<Protection> {
    let s = stem(&p.name);
    let exe = p
        .exe
        .as_ref()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let cmd = p.cmd.join(" ").to_ascii_lowercase();
    if ours.contains(&p.pid) || s == "llmcc-app" || s == "llmcc" {
        return Some(Protection::Llmcc);
    }
    if ancestors.contains(&p.pid) {
        return Some(Protection::Launcher);
    }
    if s.contains("hermes") || exe.contains("hermes") || cmd.contains("hermes") {
        return Some(Protection::Hermes);
    }
    if s == "node"
        && ["qwen", "llama", "18435", "18445", "18446"]
            .iter()
            .any(|k| cmd.contains(k))
    {
        return Some(Protection::Hermes);
    }
    if is_llama_server(&s) {
        return Some(Protection::LlamaServer);
    }
    if p.pid <= 4 || p.session == Some(0) || WINDOWS.contains(&s.as_str()) {
        return Some(Protection::Windows);
    }
    if SECURITY.contains(&s.as_str())
        || exe.contains("\\windows defender\\")
        || exe.contains("\\microsoft\\windows defender")
    {
        return Some(Protection::Security);
    }
    if DRIVERS.contains(&s.as_str())
        || exe.contains("\\driverstore\\")
        || exe.contains("\\program files\\amd\\")
        || exe.contains("\\nvidia corporation\\")
        || exe.contains("\\realtek\\")
        || exe.contains("\\intel\\")
    {
        return Some(Protection::Driver);
    }
    // Lo que vive en la carpeta de Windows (salvo apps de la tienda) es del sistema.
    let windir = std::env::var("SystemRoot")
        .unwrap_or_else(|_| "C:\\Windows".into())
        .to_ascii_lowercase();
    if !exe.is_empty() && exe.starts_with(&format!("{windir}\\")) {
        return Some(Protection::Windows);
    }
    None
}

/// Una aplicación (procesos con el mismo ejecutable y la misma protección).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppGroup {
    /// Clave de la regla: el ejecutable en minúsculas (`chrome.exe`).
    pub key: String,
    /// Nombre para mostrar (`chrome`).
    pub name: String,
    pub exe: Option<PathBuf>,
    pub pids: Vec<u32>,
    pub ws: u64,
    pub private: u64,
    pub vram: u64,
    /// RAM que se liberaría al cerrarla: por proceso, lo menor entre working
    /// set y privada (lo compartido no se libera).
    pub freeable_ram: u64,
    pub windows: usize,
    pub protected: Option<Protection>,
    pub protected_label: Option<String>,
    /// Regla guardada por el usuario.
    pub rule: Option<Action>,
    /// Lo que se hará: `keep` si está protegida, si no la regla o `ask`.
    pub action: Action,
    /// Recomendación de LLMCC: si conviene cerrarla y desde qué nivel.
    pub advice: Option<Advice>,
    /// Alguna ventana parece tener un documento sin guardar (`*` o `●` en el título).
    pub unsaved: bool,
}

/// Por qué LLMCC recomienda (o no) cerrar una aplicación.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Advice {
    /// Se marca al activar Focus desde `min_level`.
    pub recommend: bool,
    pub category: String,
    pub reason: String,
    pub min_level: Level,
}

/// Categorías conocidas: (categoría, nivel desde el que se marca, motivo, ejecutables).
const RECOMMEND: &[(&str, Level, &str, &[&str])] = &[
    (
        "Navegador",
        Level::Soft,
        "Cada pestaña es un proceso con RAM y, con aceleración por hardware, VRAM. Al reabrirlo puedes recuperar las pestañas con Ctrl+Mayús+T.",
        &[
            "chrome",
            "msedge",
            "firefox",
            "brave",
            "opera",
            "opera_gx",
            "vivaldi",
            "arc",
            "zen",
            "librewolf",
            "waterfox",
            "thorium",
            "chromium",
        ],
    ),
    (
        "Chat y voz",
        Level::Soft,
        "No hace falta para el modelo; vuelve a abrirse al restaurar.",
        &[
            "discord", "telegram", "slack", "teams", "ms-teams", "whatsapp", "signal", "zoom",
            "skype", "element", "viber",
        ],
    ),
    (
        "Launcher de juegos",
        Level::Soft,
        "Se queda en segundo plano con su propio navegador incrustado.",
        &[
            "steam",
            "steamwebhelper",
            "epicgameslauncher",
            "epicwebhelper",
            "battle.net",
            "eadesktop",
            "eabackgroundservice",
            "origin",
            "upc",
            "ubisoftconnect",
            "galaxyclient",
            "riotclientservices",
            "riotclientux",
            "rockstarservice",
            "socialclubhelper",
            "playnite.desktopapp",
            "xboxpcapp",
            "xboxpcappft",
        ],
    ),
    (
        "Música y vídeo",
        Level::Soft,
        "Reproducción y descodificación de vídeo (usa la GPU).",
        &[
            "spotify",
            "vlc",
            "stremio",
            "itunes",
            "applemusic",
            "tidal",
            "deezer",
            "mpc-hc64",
            "mpc-be64",
            "potplayermini64",
            "mpv",
            "foobar2000",
            "aimp",
            "netflix",
            "primevideo",
        ],
    ),
    (
        "Sincronización en la nube",
        Level::Soft,
        "Indexa y sube archivos en segundo plano (disco y CPU).",
        &[
            "onedrive",
            "dropbox",
            "googledrivefs",
            "megasync",
            "icloudservices",
            "icloudphotos",
            "nextcloud",
            "pcloud",
            "boxsync",
        ],
    ),
    (
        "Overlay y fondos animados",
        Level::Soft,
        "Dibuja encima de todo con la GPU de forma continua.",
        &[
            "wallpaper32",
            "wallpaper64",
            "webwallpaper32",
            "lively",
            "rainmeter",
            "overwolf",
            "medal",
            "losslessscaling",
        ],
    ),
    (
        "Descargas",
        Level::Deep,
        "Puede estar descargando: se marca solo desde Deep. Al restaurar sigue donde iba.",
        &[
            "qbittorrent",
            "utorrent",
            "bittorrent",
            "transmission-qt",
            "jdownloader2",
            "idman",
        ],
    ),
];

/// Lo que LLMCC aconseja no cerrar aunque se pueda: (categoría, motivo, ejecutables).
const KEEP: &[(&str, &str, &[&str])] = &[
    (
        "Ventiladores y temperatura",
        "Controla ventiladores o curvas de la GPU: cerrarlo puede dejarlos en su valor por defecto mientras el modelo calienta la GPU.",
        &[
            "fancontrol",
            "nzxt cam",
            "cam",
            "msiafterburner",
            "rtss",
            "ryzenmaster",
            "amdryzenmaster",
            "hwinfo64",
            "hwinfo32",
            "argusmonitor",
            "icue",
            "lghub",
            "armourycrate",
            "signalrgb",
            "openrgb",
        ],
    ),
    (
        "Asistente en uso",
        "Es la aplicación desde la que se trabaja con LLMCC.",
        &["claude"],
    ),
    (
        "Editor o terminal",
        "Puede tener trabajo sin guardar: decide tú.",
        &[
            "code",
            "cursor",
            "devenv",
            "idea64",
            "pycharm64",
            "rider64",
            "sublime_text",
            "notepad++",
            "notepad",
            "obsidian",
            "winword",
            "excel",
            "powerpnt",
            "wezterm-gui",
            "alacritty",
            "opencode",
            "antigravity",
        ],
    ),
    (
        "Seguridad y red",
        "Gestor de contraseñas o VPN.",
        &[
            "1password",
            "bitwarden",
            "keepass",
            "keepassxc",
            "nordvpn",
            "protonvpn",
            "wireguard",
            "openvpn-gui",
            "tailscale-ipn",
        ],
    ),
    (
        "Audio",
        "Mezclador o cadena de audio en uso.",
        &[
            "voicemeeter",
            "voicemeeter8x64",
            "voicemeeterpro",
            "sounddeck",
        ],
    ),
];

/// Recomendación para una aplicación (por el nombre del ejecutable).
pub fn advise_app(key: &str, exe: Option<&Path>) -> Option<Advice> {
    let s = stem(key);
    let path = exe
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    for (cat, level, why, list) in RECOMMEND {
        // `launcher.exe` es demasiado genérico: solo el de Rockstar.
        if list.contains(&s.as_str())
            || (s == "launcher" && path.contains("rockstar") && *cat == "Launcher de juegos")
        {
            return Some(Advice {
                recommend: true,
                category: (*cat).into(),
                reason: (*why).into(),
                min_level: *level,
            });
        }
    }
    for (cat, why, list) in KEEP {
        if list.contains(&s.as_str()) {
            return Some(Advice {
                recommend: false,
                category: (*cat).into(),
                reason: (*why).into(),
                min_level: Level::Maximum,
            });
        }
    }
    None
}

/// Título de ventana que suele indicar un documento sin guardar.
pub fn looks_unsaved(title: &str) -> bool {
    let t = title.trim();
    t.starts_with('*')
        || t.ends_with('*')
        || t.contains(" *")
        || t.starts_with('●')
        || t.contains("● ")
}

/// ¿Se marca esta aplicación al activar `level`? La regla del usuario manda.
pub fn preselected(g: &AppGroup, level: Level) -> bool {
    if g.protected.is_some() {
        return false;
    }
    match g.rule {
        Some(Action::Close) => true,
        Some(Action::Keep) => false,
        _ => {
            !g.unsaved
                && g.advice
                    .as_ref()
                    .is_some_and(|a| a.recommend && level >= a.min_level)
        }
    }
}

/// Lo que se ve antes de activar Focus.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Preview {
    /// Aplicaciones que se pueden cerrar, de más a menos RAM liberable.
    pub apps: Vec<AppGroup>,
    /// Aplicaciones protegidas (no se tocan).
    pub protected: Vec<AppGroup>,
    /// Procesos de servicios (sesión 0) que no se listan.
    pub services: usize,
    /// Hay una sesión de Focus activa (se puede restaurar).
    pub session: Option<FocusSession>,
    /// Modo prueba: solo se actúa sobre estos PID.
    pub test_pids: Option<Vec<u32>>,
    /// Lo que Maximum cambiaría en los efectos visuales (valor actual → nuevo).
    pub visual_plan: Vec<crate::tweaks::PlanItem>,
    /// Lo que no se toca y por qué.
    pub not_touched: Vec<(String, String)>,
    /// LLMCC corre como administrador.
    pub elevated: bool,
    /// Lo que necesita administrador.
    pub needs_admin: Vec<String>,
}

/// Agrupa por aplicación aplicando las reglas. Puro, para poder probarlo.
pub fn group(procs: &[Proc], ctx: &Ctx, rules: &HashMap<String, Action>) -> (Vec<AppGroup>, usize) {
    let (ours, ancestors) = family(procs, ctx);
    let mut map: HashMap<(String, Option<Protection>), AppGroup> = HashMap::new();
    let mut services = 0;
    for p in procs {
        let prot = protection(p, &ours, &ancestors);
        // Servicios y procesos que no se pueden leer (de otro usuario o
        // elevados): no se listan ni se pueden cerrar.
        if (p.session == Some(0) && prot == Some(Protection::Windows))
            || (p.exe.is_none() && p.ws == 0)
        {
            services += 1;
            continue;
        }
        let key = p.name.to_ascii_lowercase();
        let g = map.entry((key.clone(), prot)).or_insert_with(|| AppGroup {
            name: p
                .name
                .trim_end_matches(".exe")
                .trim_end_matches(".EXE")
                .to_string(),
            key: key.clone(),
            exe: p.exe.clone(),
            pids: Vec::new(),
            ws: 0,
            private: 0,
            vram: 0,
            freeable_ram: 0,
            windows: 0,
            protected: prot,
            protected_label: prot.map(|x| x.label().to_string()),
            rule: rules.get(&key).copied(),
            action: match prot {
                Some(_) => Action::Keep,
                None => rules.get(&key).copied().unwrap_or(Action::Ask),
            },
            advice: match prot {
                Some(_) => None,
                None => advise_app(&key, p.exe.as_deref()),
            },
            unsaved: false,
        });
        g.unsaved |= p.titles.iter().any(|t| looks_unsaved(t));
        g.pids.push(p.pid);
        g.ws += p.ws;
        g.private += p.private;
        g.vram += p.vram;
        g.freeable_ram += p.ws.min(p.private);
        g.windows += p.window as usize;
        if g.exe.is_none() {
            g.exe = p.exe.clone();
        }
    }
    let mut out: Vec<AppGroup> = map.into_values().collect();
    for g in &mut out {
        g.pids.sort_unstable();
    }
    out.sort_by(|a, b| {
        b.freeable_ram
            .cmp(&a.freeable_ram)
            .then_with(|| a.key.cmp(&b.key))
    });
    (out, services)
}

/// PID permitidos en modo prueba (`LLMCC_FOCUS_TEST_PIDS=1,2,3`). Con modo
/// prueba, Focus no actúa sobre ningún otro proceso.
pub fn test_allowlist() -> Option<HashSet<u32>> {
    let v = std::env::var("LLMCC_FOCUS_TEST_PIDS").ok()?;
    Some(
        v.split([',', ' ', ';'])
            .filter_map(|x| x.trim().parse().ok())
            .collect(),
    )
}

fn rules_of(store: Option<&Store>) -> HashMap<String, Action> {
    store
        .and_then(|s| s.focus_rules().ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| Some((k, Action::parse(&v)?)))
        .collect()
}

/// Lista de aplicaciones (solo lectura).
pub fn preview(store: Option<&Store>, ctx: &Ctx) -> Preview {
    let procs = sys::snapshot();
    let (groups, services) = group(&procs, ctx, &rules_of(store));
    let (protected, apps) = groups.into_iter().partition(|g| g.protected.is_some());
    Preview {
        apps,
        protected,
        services,
        session: store.and_then(|s| s.open_focus_session().ok().flatten()),
        test_pids: test_allowlist().map(|s| {
            let mut v: Vec<u32> = s.into_iter().collect();
            v.sort_unstable();
            v
        }),
        visual_plan: crate::tweaks::plan(),
        not_touched: crate::tweaks::NOT_TOUCHED
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
        elevated: crate::tweaks::is_elevated(),
        needs_admin: crate::tweaks::NEEDS_ADMIN
            .iter()
            .map(|x| x.to_string())
            .collect(),
    }
}

/// Efecto de liberar memoria en el veredicto de un modelo.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Impact {
    pub before: Assessment,
    pub after: Assessment,
    pub freed_ram: u64,
    pub freed_vram: u64,
}

impl Impact {
    pub fn changes(&self) -> bool {
        self.before.verdict != self.after.verdict
    }
}

/// "Si cierras esto, el modelo pasa de A a B".
pub fn impact(
    m: &ModelInfo,
    p: &EstimateParams,
    b: &Budget,
    a: &Assumptions,
    freed_ram: u64,
    freed_vram: u64,
) -> Impact {
    let e = estimate::estimate(m, p, b, a);
    let before = estimate::assess(m, p, &e, b, a);
    let mut b2 = b.clone();
    b2.ram_available = (b.ram_available + freed_ram).min(b.ram_total);
    b2.vram_available = b
        .vram_available
        .map(|v| (v + freed_vram).min(b.vram_total.unwrap_or(u64::MAX)));
    let e2 = estimate::estimate(m, p, &b2, a);
    let after = estimate::assess(m, p, &e2, &b2, a);
    Impact {
        before,
        after,
        freed_ram,
        freed_vram,
    }
}

pub fn verdict_label(v: Verdict) -> &'static str {
    match v {
        Verdict::Comfortable => "Cabe cómodamente",
        Verdict::Tight => "Cabe justo",
        Verdict::NeedsFocus => "Necesita liberar RAM",
        Verdict::VramOverflow => "Desborda la VRAM",
        Verdict::NotRecommended => "No recomendado",
    }
}

// --- Activar, terminar, restaurar ---------------------------------------------

/// Plan de energía de alto rendimiento (y "máximo rendimiento" si no está).
pub const HIGH_PERFORMANCE: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
pub const ULTIMATE_PERFORMANCE: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Options {
    /// Segundos a esperar a que las aplicaciones se cierren.
    pub wait_secs: u64,
    /// Poner el plan de energía de alto rendimiento (Maximum lo pone siempre).
    pub power: bool,
    /// Subir la prioridad de este proceso (el llama-server de LLMCC).
    pub raise_pid: Option<u32>,
    pub level: Level,
    /// Máscara de afinidad para `raise_pid` (Deep y Maximum).
    pub affinity: Option<u64>,
    /// Servicios a parar (Deep y Maximum); `None` = todos los autorizados.
    pub services: Option<Vec<String>>,
    /// "app" o "cli": quién abrió la sesión.
    pub origin: String,
    /// Efectos visuales al mínimo (Maximum). `None` = sí en Maximum.
    #[serde(default)]
    pub visual: Option<bool>,
}

/// Un proceso que usa la GPU y Focus no cerró.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GpuUser {
    pub pid: u32,
    pub name: String,
    pub vram: u64,
    pub protected: Option<String>,
}

/// RAM y VRAM disponibles en un momento.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct Measure {
    pub ram_available: u64,
    pub vram_available: Option<u64>,
}

/// Mide ahora mismo la RAM y la VRAM libres (GPU principal).
pub fn measure() -> Measure {
    let hw = crate::hardware::detect();
    let b = hw.budget(None);
    Measure {
        ram_available: b.ram_available,
        vram_available: b.vram_available,
    }
}

/// VRAM mínima para avisar de un proceso que usa la GPU.
pub const GPU_USER_MIN: u64 = 256 << 20;

/// Procesos (que no son de LLMCC) que usan al menos [`GPU_USER_MIN`] de VRAM.
pub fn gpu_users(procs: &[Proc], ctx: &Ctx) -> Vec<GpuUser> {
    let (ours, ancestors) = family(procs, ctx);
    let mut v: Vec<GpuUser> = procs
        .iter()
        .filter(|p| p.vram >= GPU_USER_MIN && !ours.contains(&p.pid))
        .map(|p| GpuUser {
            pid: p.pid,
            name: p.name.clone(),
            vram: p.vram,
            protected: protection(p, &ours, &ancestors).map(|x| x.label().to_string()),
        })
        .collect();
    v.sort_by_key(|g| std::cmp::Reverse(g.vram));
    v
}

/// Máscara para `pid` que deja el primer núcleo físico al sistema.
pub fn reserve_first_core_for(pid: u32) -> Result<u64, String> {
    let (_, system) = sys::affinity(pid).ok_or("no se pudo leer la afinidad del proceso")?;
    let cpu = crate::hardware::detect().cpu;
    let tpc = cpu
        .physical_cores
        .filter(|&c| c > 0)
        .map(|c| (cpu.logical_cores / c).max(1))
        .unwrap_or(1) as u32;
    reserve_first_core(system, tpc)
        .ok_or_else(|| "no hay núcleos suficientes para reservar uno".into())
}

/// Máscara que deja libre el primer núcleo físico para el sistema
/// (`threads_per_core` CPU lógicas). `None` si no queda nada útil.
pub fn reserve_first_core(system_mask: u64, threads_per_core: u32) -> Option<u64> {
    let n = threads_per_core.clamp(1, 4);
    let mut m = system_mask;
    for _ in 0..n {
        if m == 0 {
            return None;
        }
        m &= m - 1; // quita el bit más bajo
    }
    (m.count_ones() >= 2).then_some(m)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Target {
    pub pid: u32,
    pub app: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Report {
    pub session_id: Option<i64>,
    /// Procesos que se cerraron.
    pub closed: Vec<Target>,
    /// Siguen abiertos tras la espera: solo se pueden terminar con confirmación.
    pub remaining: Vec<Target>,
    /// No se tocaron (protegidos, fuera del modo prueba o ya cerrados).
    pub refused: Vec<(u32, String)>,
    pub power: Option<String>,
    pub priority: Option<String>,
    pub level: Level,
    pub affinity: Option<String>,
    /// Servicios parados.
    pub services_stopped: Vec<String>,
    /// Servicios que no se pararon y por qué.
    pub services_refused: Vec<(String, String)>,
    /// Procesos que siguen usando la GPU (Deep y Maximum).
    pub gpu_users: Vec<GpuUser>,
    pub measure_before: Option<Measure>,
    pub measure_after: Option<Measure>,
    /// Efectos visuales cambiados (etiquetas).
    #[serde(default)]
    pub visual: Vec<String>,
    /// Punto de restauración en JSON.
    #[serde(default)]
    pub snapshot: Option<String>,
    pub log: Vec<String>,
}

fn log(store: Option<&Store>, session: Option<i64>, r: &mut Vec<String>, msg: String) {
    if let Some(s) = store {
        let _ = s.focus_log(session, &msg);
    }
    r.push(msg);
}

/// Filtra los PID pedidos contra la foto actual: fuera los protegidos y, en
/// modo prueba, los que no estén en la lista.
fn vet(
    pids: &[u32],
    procs: &[Proc],
    ctx: &Ctx,
    allow: Option<&HashSet<u32>>,
) -> (Vec<Proc>, Vec<(u32, String)>) {
    let (ours, ancestors) = family(procs, ctx);
    let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut ok = Vec::new();
    let mut refused = Vec::new();
    for &pid in pids {
        let Some(p) = by_pid.get(&pid) else {
            refused.push((pid, "ya no existe".into()));
            continue;
        };
        if let Some(a) = allow
            && !a.contains(&pid)
        {
            refused.push((pid, format!("{}: fuera del modo prueba", p.name)));
            continue;
        }
        if let Some(prot) = protection(p, &ours, &ancestors) {
            refused.push((pid, format!("{}: protegido ({})", p.name, prot.label())));
            continue;
        }
        ok.push((*p).clone());
    }
    (ok, refused)
}

fn ensure_session(store: Option<&Store>, level: Level, origin: &str) -> Option<i64> {
    let s = store?;
    let origin = if origin.is_empty() { "app" } else { origin };
    match s.open_focus_session().ok().flatten() {
        Some(x) => {
            let _ = s.set_focus_level(x.id, level.as_str());
            Some(x.id)
        }
        None => s
            .start_focus_session_as(level.as_str(), std::process::id(), origin)
            .ok(),
    }
}

/// Activa Focus: `WM_CLOSE` a las ventanas principales de los procesos pedidos,
/// espera hasta `wait_secs` y anota lo que se cerró para poder reabrirlo.
/// Nunca termina procesos: lo que quede abierto va en `remaining`.
pub fn activate(
    store: Option<&Store>,
    ctx: &Ctx,
    pids: &[u32],
    opts: &Options,
    allow: Option<&HashSet<u32>>,
) -> Report {
    let svc_allow = services::test_allowlist();
    // En modo prueba de procesos, sin lista de servicios de prueba no se para ninguno.
    let svc_allow = match (allow, svc_allow) {
        (Some(_), None) => Some(Vec::new()),
        (_, x) => x,
    };
    activate_with(
        store,
        ctx,
        pids,
        opts,
        allow,
        &services::Scm,
        svc_allow.as_deref(),
    )
}

/// [`activate`] con un SCM concreto (los tests usan [`services::FakeScm`]).
pub fn activate_with(
    store: Option<&Store>,
    ctx: &Ctx,
    pids: &[u32],
    opts: &Options,
    allow: Option<&HashSet<u32>>,
    svc: &dyn ServiceControl,
    svc_allow: Option<&[String]>,
) -> Report {
    let deep = opts.level >= Level::Deep;
    let measure_before = deep.then(measure);
    let procs = sys::snapshot();
    let (targets, refused) = vet(pids, &procs, ctx, allow);
    let session = ensure_session(store, opts.level, &opts.origin);
    let mut r = Report {
        session_id: session,
        refused,
        level: opts.level,
        measure_before,
        ..Default::default()
    };
    log(
        store,
        session,
        &mut r.log,
        format!("{} activado", opts.level.label()),
    );
    for (pid, why) in r.refused.clone() {
        log(
            store,
            session,
            &mut r.log,
            format!("No se toca PID {pid}: {why}"),
        );
    }

    // Punto de restauración: el estado de todo lo que se va a tocar, en JSON.
    let visual =
        opts.visual.unwrap_or(opts.level == Level::Maximum) && opts.level == Level::Maximum;
    if let (Some(st), Some(id)) = (store, session) {
        match write_snapshot(st, id, opts, &procs, &targets, ctx) {
            Ok(path) => {
                let _ = st.set_focus_snapshot(id, &path);
                log(
                    store,
                    session,
                    &mut r.log,
                    format!("Punto de restauración guardado en {}", path.display()),
                );
                r.snapshot = Some(path.display().to_string());
            }
            Err(e) => log(
                store,
                session,
                &mut r.log,
                format!("No se pudo escribir el punto de restauración en JSON: {e}"),
            ),
        }
    }

    // Efectos visuales (Maximum): se anota el estado anterior antes de cambiar nada.
    if visual {
        apply_visual(store, session, &mut r);
    }

    // Servicios autorizados (Deep y Maximum), antes que nada: es lo que más tarda.
    if deep {
        stop_services(store, session, opts, svc, svc_allow, &mut r);
    }

    // Plan de energía y prioridad (se guarda lo anterior para restaurarlo).
    let maximum = opts.level == Level::Maximum;
    if opts.power || maximum {
        let open = store.and_then(|s| s.open_focus_session().ok().flatten());
        let already = open.as_ref().and_then(|s| s.power_before.clone()).is_some();
        if !already {
            match (sys::active_scheme(), sys::performance_scheme(maximum)) {
                (Some(before), Some(perf)) if before != perf => {
                    if let (Some(s), Some(id)) = (store, session) {
                        let _ = s.set_focus_power(id, &before, &perf);
                    }
                    match sys::set_scheme(&perf) {
                        Ok(()) => {
                            r.power = Some(perf.clone());
                            log(
                                store,
                                session,
                                &mut r.log,
                                format!("Plan de energía: {before} → {perf}"),
                            );
                        }
                        Err(e) => log(
                            store,
                            session,
                            &mut r.log,
                            format!("No se pudo cambiar el plan de energía: {e}"),
                        ),
                    }
                }
                (Some(_), Some(_)) => log(
                    store,
                    session,
                    &mut r.log,
                    "El plan de energía ya era de alto rendimiento".into(),
                ),
                (_, None) => log(
                    store,
                    session,
                    &mut r.log,
                    "Este equipo no tiene plan de alto rendimiento: no se cambia".into(),
                ),
                (None, _) => log(
                    store,
                    session,
                    &mut r.log,
                    "No se pudo leer el plan de energía: no se cambia".into(),
                ),
            }
        }
    }
    if let Some(pid) = opts.raise_pid {
        let (ours, _) = family(&procs, ctx);
        if ctx.managed.contains(&pid) || ours.contains(&pid) {
            let (class, what) = if maximum {
                (sys::HIGH, "alta")
            } else {
                (sys::ABOVE_NORMAL, "por encima de lo normal")
            };
            let open = store.and_then(|s| s.open_focus_session().ok().flatten());
            let recorded = open.as_ref().is_some_and(|s| s.prio_pid == Some(pid));
            match sys::priority(pid) {
                Some(before) => {
                    // Se anota antes de cambiarla (si ya estaba anotada, se conserva la original).
                    if !recorded && let (Some(s), Some(id)) = (store, session) {
                        let _ = s.set_focus_priority(id, pid, before);
                    }
                    match sys::set_priority(pid, class) {
                        Ok(()) => {
                            r.priority = Some(format!("PID {pid}: prioridad {what}"));
                            log(
                                store,
                                session,
                                &mut r.log,
                                format!("Prioridad de llama-server (PID {pid}) {what}"),
                            );
                        }
                        Err(e) => log(
                            store,
                            session,
                            &mut r.log,
                            format!("No se pudo subir la prioridad: {e}"),
                        ),
                    }
                }
                None => log(
                    store,
                    session,
                    &mut r.log,
                    format!("No se pudo leer la prioridad de PID {pid}"),
                ),
            }
        } else {
            log(
                store,
                session,
                &mut r.log,
                format!("PID {pid} no es el llama-server de LLMCC: no se cambia su prioridad"),
            );
        }
        if deep && let Some(mask) = opts.affinity.filter(|m| *m != 0) {
            set_affinity(store, session, ctx, &ours, pid, mask, &mut r);
        }
    }

    // Cierre amable.
    let target_set: HashSet<u32> = targets.iter().map(|p| p.pid).collect();
    for p in &targets {
        let n = sys::post_close(p.pid);
        if n > 0 {
            log(
                store,
                session,
                &mut r.log,
                format!("WM_CLOSE a {} (PID {}, {n} ventana(s))", p.name, p.pid),
            );
        }
    }
    let deadline = Instant::now() + Duration::from_secs(opts.wait_secs);
    loop {
        if targets.iter().all(|p| !sys::alive(p.pid)) || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    for p in &targets {
        let t = Target {
            pid: p.pid,
            app: p.name.to_ascii_lowercase(),
            name: p.name.clone(),
        };
        if sys::alive(p.pid) {
            r.remaining.push(t);
        } else {
            record(store, session, p, &target_set, "close");
            log(
                store,
                session,
                &mut r.log,
                format!("Cerrado {} (PID {})", p.name, p.pid),
            );
            r.closed.push(t);
        }
    }
    if !r.remaining.is_empty() {
        let list: Vec<String> = r
            .remaining
            .iter()
            .map(|t| format!("{} ({})", t.name, t.pid))
            .collect();
        log(
            store,
            session,
            &mut r.log,
            format!("Siguen abiertos: {}", list.join(", ")),
        );
    }
    if deep {
        let after = sys::snapshot();
        r.gpu_users = gpu_users(&after, ctx);
        if !r.gpu_users.is_empty() {
            let list: Vec<String> = r
                .gpu_users
                .iter()
                .map(|g| format!("{} ({} MiB)", g.name, g.vram >> 20))
                .collect();
            log(
                store,
                session,
                &mut r.log,
                format!("Siguen usando la GPU: {}", list.join(", ")),
            );
        }
        let m = measure();
        if let Some(b) = r.measure_before {
            log(
                store,
                session,
                &mut r.log,
                format!(
                    "RAM libre: {} → {} MiB{}",
                    b.ram_available >> 20,
                    m.ram_available >> 20,
                    match (b.vram_available, m.vram_available) {
                        (Some(x), Some(y)) =>
                            format!("; VRAM libre: {} → {} MiB", x >> 20, y >> 20),
                        _ => String::new(),
                    }
                ),
            );
        }
        r.measure_after = Some(m);
    }
    r
}

/// Para los servicios autorizados. Cada uno se anota antes de pararlo.
fn stop_services(
    store: Option<&Store>,
    session: Option<i64>,
    opts: &Options,
    svc: &dyn ServiceControl,
    svc_allow: Option<&[String]>,
    r: &mut Report,
) {
    let Some(st) = store else {
        log(
            None,
            session,
            &mut r.log,
            "Sin base de datos no se paran servicios (no habría forma de restaurarlos)".into(),
        );
        return;
    };
    let auth = st.service_auth().unwrap_or_default();
    let wanted: Vec<String> = match &opts.services {
        Some(v) => v.clone(),
        None => auth.iter().map(|a| a.name.clone()).collect(),
    };
    let already: HashSet<String> = st
        .open_focus_session()
        .ok()
        .flatten()
        .map(|s| {
            s.services
                .iter()
                .filter(|x| x.restored_at.is_none() && x.state != "failed")
                .map(|x| x.name.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let wd = services::windir();
    for name in wanted {
        let refuse = |why: String, r: &mut Report| {
            log(
                store,
                session,
                &mut r.log,
                format!("Servicio {name}: no se para ({why})"),
            );
            r.services_refused.push((name.clone(), why));
        };
        let Some(a) = auth.iter().find(|a| a.name.eq_ignore_ascii_case(&name)) else {
            refuse("no está autorizado".into(), r);
            continue;
        };
        if let Some(list) = svc_allow
            && !list.iter().any(|x| x.eq_ignore_ascii_case(&name))
        {
            refuse("fuera del modo prueba".into(), r);
            continue;
        }
        if already.contains(&name.to_ascii_lowercase()) {
            continue;
        }
        let info = match svc.query(&name) {
            Ok(i) => i,
            Err(e) => {
                refuse(e, r);
                continue;
            }
        };
        if let Some(why) = services::system_reason(&info, &wd) {
            refuse(format!("es del sistema: {why}"), r);
            continue;
        }
        if info.state != SvcState::Running {
            refuse("no estaba en marcha".into(), r);
            continue;
        }
        if !info.can_stop {
            refuse("no admite que se pare".into(), r);
            continue;
        }
        let Some(sid) = session else {
            refuse("sin sesión de Focus".into(), r);
            continue;
        };
        let display = if info.display.is_empty() || info.display == info.name {
            a.display.clone()
        } else {
            info.display.clone()
        };
        let Ok(row) = st.add_focus_service(sid, &info.name, &display) else {
            refuse("no se pudo anotar en la base de datos".into(), r);
            continue;
        };
        match svc.stop(&info.name, 15_000) {
            Ok(()) => {
                let _ = st.set_focus_service_state(row, "stopped", None);
                log(
                    store,
                    session,
                    &mut r.log,
                    format!("Servicio parado: {display} ({})", info.name),
                );
                r.services_stopped.push(info.name.clone());
            }
            Err(e) => {
                // Si quedó a medio parar, restaurar lo arrancará igualmente.
                let now = svc.query(&info.name).map(|i| i.state).ok();
                let state = if now == Some(SvcState::Running) {
                    "failed"
                } else {
                    "stopped"
                };
                let _ = st.set_focus_service_state(row, state, Some(&e));
                refuse(e, r);
            }
        }
    }
}

fn set_affinity(
    store: Option<&Store>,
    session: Option<i64>,
    ctx: &Ctx,
    ours: &HashSet<u32>,
    pid: u32,
    mask: u64,
    r: &mut Report,
) {
    if !(ctx.managed.contains(&pid) || ours.contains(&pid)) {
        return;
    }
    let Some((before, system)) = sys::affinity(pid) else {
        log(
            store,
            session,
            &mut r.log,
            format!("No se pudo leer la afinidad de PID {pid}"),
        );
        return;
    };
    let mask = mask & system;
    if mask == 0 || mask == before {
        return;
    }
    let open = store.and_then(|s| s.open_focus_session().ok().flatten());
    if !open.as_ref().is_some_and(|s| s.affinity_pid == Some(pid))
        && let (Some(s), Some(id)) = (store, session)
    {
        let _ = s.set_focus_affinity(id, pid, before);
    }
    match sys::set_affinity(pid, mask) {
        Ok(()) => {
            let msg = format!(
                "Afinidad de llama-server (PID {pid}): {} de {} CPU lógicas",
                mask.count_ones(),
                system.count_ones()
            );
            log(store, session, &mut r.log, msg.clone());
            r.affinity = Some(msg);
        }
        Err(e) => log(
            store,
            session,
            &mut r.log,
            format!("No se pudo cambiar la afinidad: {e}"),
        ),
    }
}

/// Sesión de Focus abierta por un proceso que ya no existe (LLMCC cayó o se
/// cerró con Focus activo). Las sesiones de la CLI también cuentan: la CLI
/// termina enseguida y su sesión sigue abierta hasta `llmcc focus restore`.
pub fn stale_session(store: &Store) -> Option<FocusSession> {
    let s = store.open_focus_session().ok().flatten()?;
    let me = std::process::id();
    let owner_alive = s
        .owner_pid
        .is_some_and(|p| p != me && sys::alive(p) && sys::is_llmcc(p));
    (!owner_alive && s.owner_pid != Some(me)).then_some(s)
}

/// Anota un proceso cerrado. Solo se reabre el principal de cada aplicación
/// (el que no es hijo de otro de los cerrados): los procesos auxiliares los
/// vuelve a crear la propia aplicación.
fn record(store: Option<&Store>, session: Option<i64>, p: &Proc, closed: &HashSet<u32>, how: &str) {
    let (Some(s), Some(id)) = (store, session) else {
        return;
    };
    if p.parent.is_some_and(|pp| closed.contains(&pp)) {
        return;
    }
    let _ = s.add_focus_closed(
        id,
        &p.name.to_ascii_lowercase(),
        p.pid,
        p.exe.as_deref(),
        p.cmd.get(1..).unwrap_or_default(),
        p.cwd.as_deref(),
        how,
    );
}

/// Termina procesos (segunda confirmación, explícita). Mismas protecciones.
pub fn terminate(
    store: Option<&Store>,
    ctx: &Ctx,
    pids: &[u32],
    allow: Option<&HashSet<u32>>,
) -> Report {
    let procs = sys::snapshot();
    let (targets, refused) = vet(pids, &procs, ctx, allow);
    let open_level = store
        .and_then(|s| s.open_focus_session().ok().flatten())
        .and_then(|s| Level::parse(&s.level))
        .unwrap_or_default();
    let session = ensure_session(store, open_level, "app");
    let mut r = Report {
        session_id: session,
        refused,
        level: open_level,
        ..Default::default()
    };
    let set: HashSet<u32> = targets.iter().map(|p| p.pid).collect();
    for p in &targets {
        let t = Target {
            pid: p.pid,
            app: p.name.to_ascii_lowercase(),
            name: p.name.clone(),
        };
        match sys::terminate(p.pid) {
            Ok(()) => {
                record(store, session, p, &set, "terminate");
                log(
                    store,
                    session,
                    &mut r.log,
                    format!("Terminado {} (PID {}) con confirmación", p.name, p.pid),
                );
                r.closed.push(t);
            }
            Err(e) => {
                log(
                    store,
                    session,
                    &mut r.log,
                    format!("No se pudo terminar {} (PID {}): {e}", p.name, p.pid),
                );
                r.remaining.push(t);
            }
        }
    }
    r
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Restored {
    pub app: String,
    pub exe: Option<PathBuf>,
    /// PID del proceso reabierto.
    pub pid: Option<u32>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RestoreReport {
    pub session_id: Option<i64>,
    pub reopened: Vec<Restored>,
    pub power: Option<String>,
    pub priority: Option<String>,
    pub affinity: Option<String>,
    /// Servicios arrancados otra vez.
    pub services: Vec<Restored>,
    /// Efectos visuales: «restaurados» o lo que no quedó igual.
    #[serde(default)]
    pub visual: Option<String>,
    pub log: Vec<String>,
    pub warning: String,
}

pub const RESTORE_WARNING: &str = "Se reabren los programas, pero no las pestañas, documentos sin guardar ni el estado que tenían.";

/// Deshace la sesión de Focus abierta: reabre solo lo que cerró Focus y
/// restaura el plan de energía y la prioridad.
pub fn restore(store: &Store) -> RestoreReport {
    restore_with(store, &services::Scm)
}

/// [`restore`] con un SCM concreto.
pub fn restore_with(store: &Store, svc: &dyn ServiceControl) -> RestoreReport {
    let mut r = RestoreReport {
        warning: RESTORE_WARNING.into(),
        ..Default::default()
    };
    let Some(sess) = store.open_focus_session().ok().flatten() else {
        r.log
            .push("No hay ninguna sesión de Focus que restaurar".into());
        return r;
    };
    let sid = Some(sess.id);
    r.session_id = sid;
    // Servicios primero: las aplicaciones reabiertas pueden depender de ellos.
    for x in sess
        .services
        .iter()
        .filter(|x| x.restored_at.is_none() && x.state != "failed")
    {
        let mut item = Restored {
            app: x.display.clone(),
            ..Default::default()
        };
        let res = match svc.query(&x.name) {
            Ok(i) if matches!(i.state, SvcState::Running | SvcState::Starting) => {
                log(
                    Some(store),
                    sid,
                    &mut r.log,
                    format!("Servicio {} ya estaba en marcha", x.display),
                );
                Ok(())
            }
            Ok(_) => svc.start(&x.name).inspect(|_| {
                log(
                    Some(store),
                    sid,
                    &mut r.log,
                    format!("Servicio arrancado: {} ({})", x.display, x.name),
                );
            }),
            Err(e) => Err(e),
        };
        if let Err(e) = res {
            log(
                Some(store),
                sid,
                &mut r.log,
                format!("No se pudo arrancar el servicio {}: {e}", x.display),
            );
            item.error = Some(e);
        }
        let _ = store.mark_focus_service_restored(x.id, item.error.as_deref());
        r.services.push(item);
    }
    let mut seen = HashSet::new();
    for c in sess.closed.iter().filter(|c| c.restored_at.is_none()) {
        let mut item = Restored {
            app: c.app.clone(),
            exe: c.exe.clone(),
            ..Default::default()
        };
        // La misma aplicación con los mismos argumentos se abre una vez.
        if !seen.insert((c.exe.clone(), c.args.clone())) {
            let _ = store.mark_focus_restored(c.id, None);
            continue;
        }
        match &c.exe {
            Some(exe) => match sys::launch(exe, &c.args, c.cwd.as_deref()) {
                Ok(pid) => {
                    item.pid = Some(pid);
                    log(
                        Some(store),
                        sid,
                        &mut r.log,
                        format!("Reabierto {} (PID {pid})", exe.display()),
                    );
                }
                Err(e) => {
                    log(
                        Some(store),
                        sid,
                        &mut r.log,
                        format!("No se pudo reabrir {}: {e}", exe.display()),
                    );
                    item.error = Some(e);
                }
            },
            None => item.error = Some("no se conoce la ruta del ejecutable".into()),
        }
        let _ = store.mark_focus_restored(c.id, item.error.as_deref());
        r.reopened.push(item);
    }
    if let Some(before) = &sess.power_before {
        match sys::set_scheme(before) {
            Ok(()) => {
                r.power = Some(before.clone());
                log(
                    Some(store),
                    sid,
                    &mut r.log,
                    format!("Plan de energía restaurado a {before}"),
                );
            }
            Err(e) => log(
                Some(store),
                sid,
                &mut r.log,
                format!("No se pudo restaurar el plan de energía {before}: {e}"),
            ),
        }
    }
    if let (Some(pid), Some(before)) = (sess.prio_pid, sess.prio_before) {
        if sys::alive(pid) {
            match sys::set_priority(pid, before) {
                Ok(()) => {
                    r.priority = Some(format!("PID {pid}"));
                    log(
                        Some(store),
                        sid,
                        &mut r.log,
                        format!("Prioridad de PID {pid} restaurada"),
                    );
                }
                Err(e) => log(
                    Some(store),
                    sid,
                    &mut r.log,
                    format!("No se pudo restaurar la prioridad de PID {pid}: {e}"),
                ),
            }
        } else {
            log(
                Some(store),
                sid,
                &mut r.log,
                format!("PID {pid} ya no existe: no hay prioridad que restaurar"),
            );
        }
    }
    if let (Some(pid), Some(before)) = (sess.affinity_pid, sess.affinity_before)
        && sys::alive(pid)
    {
        match sys::set_affinity(pid, before) {
            Ok(()) => {
                r.affinity = Some(format!("PID {pid}"));
                log(
                    Some(store),
                    sid,
                    &mut r.log,
                    format!("Afinidad de PID {pid} restaurada"),
                );
            }
            Err(e) => log(
                Some(store),
                sid,
                &mut r.log,
                format!("No se pudo restaurar la afinidad de PID {pid}: {e}"),
            ),
        }
    }
    if let Some(before) = sess.visual_before.as_deref().and_then(|j| {
        serde_json::from_str::<std::collections::BTreeMap<String, crate::tweaks::Val>>(j).ok()
    }) {
        let errs = crate::tweaks::apply(&before);
        let left = crate::tweaks::diff(&before, &crate::tweaks::read_all());
        for (k, e) in &errs {
            log(
                Some(store),
                sid,
                &mut r.log,
                format!("No se pudo restaurar el efecto visual {k}: {e}"),
            );
        }
        if left.is_empty() {
            log(
                Some(store),
                sid,
                &mut r.log,
                "Efectos visuales restaurados (idénticos a antes)".into(),
            );
            r.visual = Some("restaurados".into());
        } else {
            let list: Vec<String> = left.iter().map(|(k, _, _)| k.clone()).collect();
            log(
                Some(store),
                sid,
                &mut r.log,
                format!(
                    "Efectos visuales que no quedaron igual: {}",
                    list.join(", ")
                ),
            );
            r.visual = Some(format!("no quedaron igual: {}", list.join(", ")));
        }
    }
    let _ = store.end_focus_session(sess.id);
    log(
        Some(store),
        sid,
        &mut r.log,
        "Sesión de Focus terminada".into(),
    );
    r
}

/// Aplica los efectos visuales de Maximum (anotando antes lo que había).
fn apply_visual(store: Option<&Store>, session: Option<i64>, r: &mut Report) {
    let open = store.and_then(|s| s.open_focus_session().ok().flatten());
    let already = open
        .as_ref()
        .and_then(|s| s.visual_before.clone())
        .is_some();
    let before = crate::tweaks::read_all();
    if !already {
        let (Some(st), Some(id)) = (store, session) else {
            log(store, session, &mut r.log, "Sin base de datos no se cambian los efectos visuales (no habría forma de restaurarlos)".into());
            return;
        };
        if st
            .set_focus_visual(id, &serde_json::to_string(&before).unwrap_or_default())
            .is_err()
        {
            log(
                store,
                session,
                &mut r.log,
                "No se pudo anotar el estado visual: no se cambia".into(),
            );
            return;
        }
    }
    let target = crate::tweaks::performance_target();
    let changes: Vec<String> = crate::tweaks::TWEAKS
        .iter()
        .filter(|t| before.get(t.key) != target.get(t.key))
        .map(|t| t.label.to_string())
        .collect();
    let errs = crate::tweaks::apply(&target);
    for (k, e) in &errs {
        log(
            store,
            session,
            &mut r.log,
            format!("No se pudo cambiar el efecto visual {k}: {e}"),
        );
    }
    if !changes.is_empty() {
        log(
            store,
            session,
            &mut r.log,
            format!("Efectos visuales al mínimo: {}", changes.join(", ")),
        );
    }
    r.visual = changes;
}

/// Una aplicación abierta en el punto de restauración.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapApp {
    pub name: String,
    pub pid: u32,
    pub exe: Option<PathBuf>,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Se va a cerrar.
    pub closing: bool,
}

/// «Punto de restauración LLMCC»: el estado exacto de lo que Focus puede tocar.
/// No es un punto de restauración de Windows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub session: i64,
    pub created_at: i64,
    pub level: Level,
    pub power_scheme: Option<String>,
    pub visual: std::collections::BTreeMap<String, crate::tweaks::Val>,
    /// llama-server de LLMCC: (pid, prioridad, afinidad).
    pub engine: Option<(u32, Option<u32>, Option<u64>)>,
    /// Servicios autorizados y su estado.
    pub services: Vec<(String, String)>,
    pub apps: Vec<SnapApp>,
}

/// Carpeta de los puntos de restauración.
pub fn snapshot_dir() -> PathBuf {
    crate::paths::data_dir().join("focus")
}

fn write_snapshot(
    st: &Store,
    session: i64,
    opts: &Options,
    procs: &[Proc],
    targets: &[Proc],
    ctx: &Ctx,
) -> std::io::Result<PathBuf> {
    let closing: HashSet<u32> = targets.iter().map(|p| p.pid).collect();
    let (ours, ancestors) = family(procs, ctx);
    let mut apps: Vec<SnapApp> = procs
        .iter()
        .filter(|p| {
            (p.window || closing.contains(&p.pid)) && protection(p, &ours, &ancestors).is_none()
        })
        .map(|p| SnapApp {
            name: p.name.clone(),
            pid: p.pid,
            exe: p.exe.clone(),
            args: p.cmd.get(1..).unwrap_or_default().to_vec(),
            cwd: p.cwd.clone(),
            closing: closing.contains(&p.pid),
        })
        .collect();
    apps.sort_by_key(|a| a.name.to_ascii_lowercase());
    let services = st
        .service_auth()
        .unwrap_or_default()
        .into_iter()
        .map(|a| {
            let state = services::Scm
                .query(&a.name)
                .map(|i| format!("{:?}", i.state).to_lowercase())
                .unwrap_or_else(|e| format!("desconocido: {e}"));
            (a.name, state)
        })
        .collect();
    let snap = Snapshot {
        session,
        created_at: crate::store::now(),
        level: opts.level,
        power_scheme: sys::active_scheme(),
        visual: crate::tweaks::read_all(),
        engine: opts
            .raise_pid
            .map(|p| (p, sys::priority(p), sys::affinity(p).map(|a| a.0))),
        services,
        apps,
    };
    let dir = snapshot_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("punto-{session}-{}.json", snap.created_at));
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&snap).map_err(std::io::Error::other)?,
    )?;
    Ok(path)
}

/// Historial de puntos de restauración (las sesiones de Focus).
pub fn history(store: &Store, limit: usize) -> Vec<FocusSession> {
    store.focus_sessions(limit).unwrap_or_default()
}

// --- Sistema ------------------------------------------------------------------

#[cfg(windows)]
pub mod sys {
    use std::collections::{HashMap, HashSet};
    use std::os::windows::process::CommandExt;
    use std::path::Path;

    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WAIT_TIMEOUT, WPARAM};
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows::Win32::System::Threading::{
        GetPriorityClass, GetProcessAffinityMask, OpenProcess, PROCESS_CREATION_FLAGS,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SYNCHRONIZE,
        PROCESS_TERMINATE, SetPriorityClass, SetProcessAffinityMask, TerminateProcess,
        WaitForSingleObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetWindow, GetWindowTextLengthW, GetWindowThreadProcessId,
        IsWindowVisible, PostMessageW, WM_CLOSE,
    };
    use windows::core::BOOL;

    use super::Proc;

    pub const ABOVE_NORMAL: u32 = 0x0000_8000;
    pub const HIGH: u32 = 0x0000_0080;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// Ventanas principales visibles (sin dueño y con título), por PID.
    pub fn main_windows() -> HashMap<u32, Vec<isize>> {
        unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
            unsafe {
                let out = &mut *(lp.0 as *mut Vec<(u32, isize)>);
                if IsWindowVisible(hwnd).as_bool()
                    && GetWindow(hwnd, GW_OWNER)
                        .map(|h| h.0.is_null())
                        .unwrap_or(true)
                    && GetWindowTextLengthW(hwnd) > 0
                {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    out.push((pid, hwnd.0 as isize));
                }
            }
            BOOL(1)
        }
        let mut v: Vec<(u32, isize)> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
        }
        let mut m: HashMap<u32, Vec<isize>> = HashMap::new();
        for (pid, h) in v {
            m.entry(pid).or_default().push(h);
        }
        m
    }

    fn session(pid: u32) -> Option<u32> {
        let mut s = 0u32;
        unsafe { ProcessIdToSessionId(pid, &mut s).ok().map(|_| s) }
    }

    /// Títulos de las ventanas principales, por PID.
    pub fn window_titles(wins: &HashMap<u32, Vec<isize>>) -> HashMap<u32, Vec<String>> {
        use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;
        wins.iter()
            .map(|(pid, hs)| {
                let t = hs
                    .iter()
                    .filter_map(|h| {
                        let mut buf = [0u16; 512];
                        let n = unsafe { GetWindowTextW(HWND(*h as *mut _), &mut buf) };
                        (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
                    })
                    .collect();
                (*pid, t)
            })
            .collect()
    }

    pub fn snapshot() -> Vec<Proc> {
        let gpu = crate::hardware::all_process_gpu_memory();
        let wins = main_windows();
        let titles = window_titles(&wins);
        let Ok(mut sys) = System::new() else {
            return Vec::new();
        };
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_memory()
                .with_exe(UpdateKind::Always)
                .with_cmd(UpdateKind::Always)
                .with_cwd(UpdateKind::Always),
        );
        sys.processes()
            .iter()
            .map(|(pid, p)| {
                let pid = pid.as_u32();
                Proc {
                    pid,
                    parent: p.parent().map(|x| x.as_u32()),
                    name: p.name().to_string_lossy().into_owned(),
                    exe: p.exe().map(|e| e.to_path_buf()),
                    cmd: p
                        .cmd()
                        .iter()
                        .map(|c| c.to_string_lossy().into_owned())
                        .collect(),
                    cwd: p.cwd().map(|c| c.to_path_buf()),
                    ws: p.memory(),
                    private: p.virtual_memory(),
                    vram: gpu.get(&pid).map(|g| g.dedicated_total()).unwrap_or(0),
                    window: wins.contains_key(&pid),
                    titles: titles.get(&pid).cloned().unwrap_or_default(),
                    session: session(pid),
                }
            })
            .collect()
    }

    /// Pide el cierre de las ventanas principales del proceso. Devuelve cuántas.
    pub fn post_close(pid: u32) -> usize {
        let wins = main_windows();
        let list = wins.get(&pid).cloned().unwrap_or_default();
        for h in &list {
            unsafe {
                let _ = PostMessageW(Some(HWND(*h as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        list.len()
    }

    pub fn alive(pid: u32) -> bool {
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
                return false;
            };
            let r = WaitForSingleObject(h, 0);
            let _ = CloseHandle(h);
            r == WAIT_TIMEOUT
        }
    }

    pub fn terminate(pid: u32) -> Result<(), String> {
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid)
                .map_err(|e| e.to_string())?;
            let r = TerminateProcess(h, 1).map_err(|e| e.to_string());
            let _ = WaitForSingleObject(h, 5000);
            let _ = CloseHandle(h);
            r
        }
    }

    pub fn priority(pid: u32) -> Option<u32> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let c = GetPriorityClass(h);
            let _ = CloseHandle(h);
            (c != 0).then_some(c)
        }
    }

    pub fn set_priority(pid: u32, class: u32) -> Result<(), String> {
        unsafe {
            let h = OpenProcess(PROCESS_SET_INFORMATION, false, pid).map_err(|e| e.to_string())?;
            let r = SetPriorityClass(h, PROCESS_CREATION_FLAGS(class)).map_err(|e| e.to_string());
            let _ = CloseHandle(h);
            r
        }
    }

    fn powercfg(args: &[&str]) -> Result<String, String> {
        let out = std::process::Command::new("powercfg")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stdout).trim().to_string());
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn active_scheme() -> Option<String> {
        super::guids(&powercfg(&["/getactivescheme"]).ok()?)
            .into_iter()
            .next()
    }

    /// El plan de alto rendimiento (o el de máximo, si `maximum` y existe).
    pub fn performance_scheme(maximum: bool) -> Option<String> {
        let list: HashSet<String> = super::guids(&powercfg(&["/list"]).ok()?)
            .into_iter()
            .collect();
        super::pick_scheme(&list, maximum)
    }

    /// Máscara de afinidad del proceso y la del sistema.
    pub fn affinity(pid: u32) -> Option<(u64, u64)> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut p = 0usize;
            let mut s = 0usize;
            let r = GetProcessAffinityMask(h, &mut p, &mut s);
            let _ = CloseHandle(h);
            r.ok().map(|_| (p as u64, s as u64))
        }
    }

    pub fn set_affinity(pid: u32, mask: u64) -> Result<(), String> {
        unsafe {
            let h = OpenProcess(
                PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            )
            .map_err(|e| e.to_string())?;
            let r = SetProcessAffinityMask(h, mask as usize).map_err(|e| e.to_string());
            let _ = CloseHandle(h);
            r
        }
    }

    /// El proceso es un ejecutable de LLMCC (para no confundir un PID reutilizado).
    pub fn is_llmcc(pid: u32) -> bool {
        let Ok(mut sys) = System::new() else {
            return false;
        };
        let p = sysinfo::Pid::from_u32(pid);
        sys.refresh_processes(ProcessesToUpdate::Some(&[p]), true);
        sys.process(p).is_some_and(|x| {
            x.name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("llmcc")
        })
    }

    pub fn set_scheme(guid: &str) -> Result<(), String> {
        if super::guids(guid).len() != 1 {
            return Err(format!("GUID no válido: {guid}"));
        }
        powercfg(&["/setactive", guid]).map(|_| ())
    }

    /// Reabre un programa sin consola y sin atarlo a LLMCC.
    pub fn launch(exe: &Path, args: &[String], cwd: Option<&Path>) -> Result<u32, String> {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        let mut c = std::process::Command::new(exe);
        c.args(args)
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Some(d) = cwd.filter(|d| d.is_dir()) {
            c.current_dir(d);
        }
        c.spawn().map(|ch| ch.id()).map_err(|e| e.to_string())
    }
}

#[cfg(not(windows))]
pub mod sys {
    //! Fuera de Windows, Focus solo lista (sin ventanas ni planes de energía).
    use std::path::Path;

    use super::Proc;

    pub const ABOVE_NORMAL: u32 = 0;
    pub const HIGH: u32 = 0;
    pub fn affinity(_: u32) -> Option<(u64, u64)> {
        None
    }
    pub fn set_affinity(_: u32, _: u64) -> Result<(), String> {
        Err("no disponible en este sistema".into())
    }
    pub fn is_llmcc(_: u32) -> bool {
        false
    }
    pub fn snapshot() -> Vec<Proc> {
        Vec::new()
    }
    pub fn post_close(_: u32) -> usize {
        0
    }
    pub fn alive(_: u32) -> bool {
        false
    }
    pub fn terminate(_: u32) -> Result<(), String> {
        Err("no disponible en este sistema".into())
    }
    pub fn priority(_: u32) -> Option<u32> {
        None
    }
    pub fn set_priority(_: u32, _: u32) -> Result<(), String> {
        Err("no disponible en este sistema".into())
    }
    pub fn active_scheme() -> Option<String> {
        None
    }
    pub fn performance_scheme(_: bool) -> Option<String> {
        None
    }
    pub fn set_scheme(_: &str) -> Result<(), String> {
        Err("no disponible en este sistema".into())
    }
    pub fn launch(_: &Path, _: &[String], _: Option<&Path>) -> Result<u32, String> {
        Err("no disponible en este sistema".into())
    }
}

/// Plan a usar: con `maximum`, el de máximo rendimiento si existe; si no, el de alto.
#[cfg_attr(not(windows), allow(dead_code))]
fn pick_scheme(list: &HashSet<String>, maximum: bool) -> Option<String> {
    let order: &[&str] = if maximum {
        &[ULTIMATE_PERFORMANCE, HIGH_PERFORMANCE]
    } else {
        &[HIGH_PERFORMANCE, ULTIMATE_PERFORMANCE]
    };
    order
        .iter()
        .find(|g| list.contains(**g))
        .map(|g| g.to_string())
}

/// GUIDs (en minúsculas) que aparecen en un texto, en orden.
#[cfg_attr(not(windows), allow(dead_code))]
fn guids(s: &str) -> Vec<String> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let shape = [8, 4, 4, 4, 12];
    let mut i = 0;
    while i + 36 <= b.len() {
        let mut ok = true;
        let mut j = i;
        for (k, n) in shape.iter().enumerate() {
            if !b[j..j + n].iter().all(|c| c.is_ascii_hexdigit()) {
                ok = false;
                break;
            }
            j += n;
            if k < 4 {
                if b[j] != b'-' {
                    ok = false;
                    break;
                }
                j += 1;
            }
        }
        let bounded = (i == 0 || !b[i - 1].is_ascii_hexdigit())
            && (i + 36 == b.len() || !b[i + 36].is_ascii_hexdigit());
        if ok && bounded {
            out.push(s[i..i + 36].to_ascii_lowercase());
            i += 36;
        } else {
            i += 1;
        }
    }
    out
}

/// Ruta para mostrar.
pub fn display_path(p: Option<&Path>) -> String {
    p.map(|p| p.display().to_string())
        .unwrap_or_else(|| "—".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::estimate::{GpuLayers, MIB};

    const GIB: u64 = 1 << 30;

    fn p(pid: u32, parent: u32, name: &str, exe: &str) -> Proc {
        Proc {
            pid,
            parent: Some(parent),
            name: name.into(),
            exe: (!exe.is_empty()).then(|| PathBuf::from(exe)),
            session: Some(1),
            ws: 100 * MIB,
            private: 80 * MIB,
            ..Default::default()
        }
    }

    fn world() -> (Vec<Proc>, Ctx) {
        let mut v = vec![
            p(4, 0, "System", ""),
            p(700, 600, "explorer.exe", r"C:\Windows\explorer.exe"),
            p(
                800,
                700,
                "WindowsTerminal.exe",
                r"C:\Program Files\WindowsApps\Terminal\WindowsTerminal.exe",
            ),
            p(
                810,
                800,
                "pwsh.exe",
                r"C:\Program Files\PowerShell\7\pwsh.exe",
            ),
            p(900, 810, "llmcc-app.exe", r"C:\Users\j\llmcc\llmcc-app.exe"),
            p(
                901,
                900,
                "msedgewebview2.exe",
                r"C:\Program Files (x86)\Microsoft\EdgeWebView\msedgewebview2.exe",
            ),
            p(
                950,
                900,
                "llama-server.exe",
                r"C:\Users\j\AppData\Local\LLMCC\engines\b1\llama-server.exe",
            ),
            p(
                1000,
                700,
                "chrome.exe",
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            ),
            p(
                1001,
                1000,
                "chrome.exe",
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            ),
            p(
                1100,
                700,
                "Hermes.exe",
                r"C:\Users\j\AppData\Local\Programs\Hermes\Hermes.exe",
            ),
            p(1200, 1100, "node.exe", r"C:\Program Files\nodejs\node.exe"),
            p(1201, 700, "node.exe", r"C:\Program Files\nodejs\node.exe"),
            p(
                1300,
                700,
                "llama-server.exe",
                r"C:\Users\x\llama-otro\llama-server.exe",
            ),
            p(
                1400,
                700,
                "MsMpEng.exe",
                r"C:\ProgramData\Microsoft\Windows Defender\Platform\MsMpEng.exe",
            ),
            p(
                1500,
                700,
                "RadeonSoftware.exe",
                r"C:\Program Files\AMD\CNext\CNext\RadeonSoftware.exe",
            ),
            p(1600, 700, "notepad.exe", r"C:\Windows\System32\notepad.exe"),
            p(1700, 600, "svchost.exe", r"C:\Windows\System32\svchost.exe"),
            p(
                1800,
                700,
                "Discord.exe",
                r"C:\Users\j\AppData\Local\Discord\app-1\Discord.exe",
            ),
        ];
        v[16].session = Some(0);
        v[10].cmd = vec![
            "node".into(),
            "proxy.js".into(),
            "--port".into(),
            "18435".into(),
        ];
        v[11].cmd = vec!["node".into(), "vite".into()];
        v[7].window = true;
        v[7].ws = 900 * MIB;
        v[7].private = 700 * MIB;
        v[8].ws = 300 * MIB;
        v[8].private = 400 * MIB;
        v[8].vram = 200 * MIB;
        (
            v,
            Ctx {
                self_pid: 900,
                managed: [950].into(),
            },
        )
    }

    fn app_group(key: &str, rule: Option<Action>, unsaved: bool) -> AppGroup {
        AppGroup {
            key: key.into(),
            name: stem(key),
            exe: None,
            pids: vec![1],
            ws: 0,
            private: 0,
            vram: 0,
            freeable_ram: 0,
            windows: 1,
            protected: None,
            protected_label: None,
            rule,
            action: rule.unwrap_or(Action::Ask),
            advice: advise_app(key, None),
            unsaved,
        }
    }

    #[test]
    fn advice_and_preselection() {
        // Categorías conocidas: recomendadas o «mejor no cerrar».
        assert!(advise_app("chrome.exe", None).unwrap().recommend);
        assert!(advise_app("wallpaper64.exe", None).unwrap().recommend);
        assert!(advise_app("xboxpcappft.exe", None).unwrap().recommend);
        assert!(!advise_app("fancontrol.exe", None).unwrap().recommend);
        assert!(!advise_app("claude.exe", None).unwrap().recommend);
        assert!(advise_app("notepad.exe", None).is_none_or(|a| !a.recommend));
        // launcher.exe solo si es el de Rockstar.
        assert!(advise_app("launcher.exe", None).is_none());
        assert!(
            advise_app(
                "launcher.exe",
                Some(Path::new(
                    r"C:\Program Files\Rockstar Games\Launcher\Launcher.exe"
                ))
            )
            .is_some()
        );

        // Recomendada → marcada en todos los niveles desde su mínimo.
        let chrome = app_group("chrome.exe", None, false);
        assert!(preselected(&chrome, Level::Soft));
        assert!(preselected(&chrome, Level::Maximum));
        // Con un documento sin guardar no se marca sola.
        assert!(!preselected(
            &app_group("chrome.exe", None, true),
            Level::Maximum
        ));
        // La regla del usuario manda.
        assert!(!preselected(
            &app_group("chrome.exe", Some(Action::Keep), false),
            Level::Maximum
        ));
        assert!(preselected(
            &app_group("fancontrol.exe", Some(Action::Close), false),
            Level::Soft
        ));
        assert!(!preselected(
            &app_group("fancontrol.exe", None, false),
            Level::Maximum
        ));
        // Protegidas nunca, aunque tengan regla de cerrar.
        let mut h = app_group("hermes.exe", Some(Action::Close), false);
        h.protected = Some(Protection::Hermes);
        assert!(!preselected(&h, Level::Maximum));
        // Categorías de Deep no se marcan en Soft.
        if let Some(a) = app_group("qbittorrent.exe", None, false).advice {
            assert_eq!(a.min_level, Level::Deep);
            assert!(!preselected(
                &app_group("qbittorrent.exe", None, false),
                Level::Soft
            ));
            assert!(preselected(
                &app_group("qbittorrent.exe", None, false),
                Level::Deep
            ));
        }

        assert!(looks_unsaved("*Sin título: Bloc de notas"));
        assert!(looks_unsaved("informe.docx * - Word"));
        assert!(looks_unsaved("● main.rs - VS Code"));
        assert!(!looks_unsaved("YouTube - Google Chrome"));
    }

    #[test]
    fn protected_list() {
        let (v, ctx) = world();
        let (ours, anc) = family(&v, &ctx);
        let prot = |pid: u32| protection(v.iter().find(|x| x.pid == pid).unwrap(), &ours, &anc);
        assert_eq!(prot(900), Some(Protection::Llmcc));
        assert_eq!(prot(901), Some(Protection::Llmcc));
        assert_eq!(prot(950), Some(Protection::Llmcc));
        assert_eq!(prot(810), Some(Protection::Launcher));
        assert_eq!(prot(800), Some(Protection::Launcher));
        assert_eq!(prot(700), Some(Protection::Launcher));
        assert_eq!(prot(1100), Some(Protection::Hermes));
        assert_eq!(
            prot(1200),
            Some(Protection::Hermes),
            "hijo de Hermes con proxy"
        );
        assert_eq!(prot(1201), None, "otro node cualquiera");
        assert_eq!(prot(1300), Some(Protection::LlamaServer));
        assert_eq!(prot(1400), Some(Protection::Security));
        assert_eq!(prot(1500), Some(Protection::Driver));
        assert_eq!(prot(1600), Some(Protection::Windows));
        assert_eq!(prot(1700), Some(Protection::Windows));
        assert_eq!(prot(4), Some(Protection::Windows));
        assert_eq!(prot(1000), None);
        assert_eq!(prot(1800), None);
    }

    #[test]
    fn groups_rules_and_freeable_ram() {
        let (v, ctx) = world();
        let rules: HashMap<String, Action> = [
            ("discord.exe".to_string(), Action::Close),
            ("explorer.exe".to_string(), Action::Close),
        ]
        .into();
        let (g, services) = group(&v, &ctx, &rules);
        assert_eq!(services, 1);
        let chrome = g.iter().find(|x| x.key == "chrome.exe").unwrap();
        assert_eq!(chrome.pids, vec![1000, 1001]);
        assert_eq!(chrome.ws, 1200 * MIB);
        assert_eq!(chrome.freeable_ram, 700 * MIB + 300 * MIB);
        assert_eq!(chrome.vram, 200 * MIB);
        assert_eq!(chrome.windows, 1);
        assert_eq!(chrome.action, Action::Ask);
        assert_eq!(g[0].key, "chrome.exe", "la que más libera, primero");
        let discord = g.iter().find(|x| x.key == "discord.exe").unwrap();
        assert_eq!(discord.action, Action::Close);
        // Una regla no desprotege nada.
        let explorer = g.iter().find(|x| x.key == "explorer.exe").unwrap();
        assert_eq!(explorer.action, Action::Keep);
        assert!(explorer.protected.is_some());
        // node se parte en dos: el proxy de Qwen (protegido) y el resto.
        let nodes: Vec<_> = g.iter().filter(|x| x.key == "node.exe").collect();
        assert_eq!(nodes.len(), 2);
        assert!(
            nodes
                .iter()
                .any(|n| n.protected == Some(Protection::Hermes) && n.pids == vec![1200])
        );
        assert!(
            nodes
                .iter()
                .any(|n| n.protected.is_none() && n.pids == vec![1201])
        );
    }

    #[test]
    fn vet_refuses_protected_and_outside_allowlist() {
        let (v, ctx) = world();
        let (ok, refused) = vet(&[1000, 1100, 950, 1800, 4242], &v, &ctx, None);
        assert_eq!(
            ok.iter().map(|p| p.pid).collect::<Vec<_>>(),
            vec![1000, 1800]
        );
        assert_eq!(refused.len(), 3);
        let allow: HashSet<u32> = [1800].into();
        let (ok, refused) = vet(&[1000, 1800], &v, &ctx, Some(&allow));
        assert_eq!(ok.iter().map(|p| p.pid).collect::<Vec<_>>(), vec![1800]);
        assert!(refused[0].1.contains("modo prueba"));
    }

    #[test]
    fn freeing_ram_changes_the_verdict() {
        let m = crate::estimate::tests::llama3_8b();
        let params = EstimateParams {
            n_ctx: 8192,
            gpu_layers: GpuLayers::Count(0),
            ..Default::default()
        };
        let a = Assumptions::default();
        let b = Budget {
            ram_total: 32 * GIB,
            ram_available: 3 * GIB,
            vram_total: None,
            vram_available: None,
            unified_memory: false,
        };
        let i = impact(&m, &params, &b, &a, 8 * GIB, 0);
        assert_eq!(i.before.verdict, Verdict::NeedsFocus);
        assert!(matches!(
            i.after.verdict,
            Verdict::Comfortable | Verdict::Tight
        ));
        assert!(i.changes());
        let none = impact(&m, &params, &b, &a, 0, 0);
        assert!(!none.changes());
    }

    #[test]
    fn parses_power_scheme_guids() {
        let out = "GUID del plan de energía: 381b4222-f694-41f0-9685-ff5bb260df2e  (Equilibrado)";
        assert_eq!(guids(out), vec!["381b4222-f694-41f0-9685-ff5bb260df2e"]);
        let list = "Existing Power Schemes (* Active)\n-----\nPower Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced) *\nPower Scheme GUID: 8C5E7FDA-E8BF-4A96-9A85-A6E23A8C635C  (High performance)";
        assert_eq!(guids(list).len(), 2);
        assert_eq!(guids(list)[1], HIGH_PERFORMANCE);
        assert!(guids("no-guid 1234").is_empty());
        assert!(guids("x381b4222-f694-41f0-9685-ff5bb260df2ef").is_empty());
    }

    #[test]
    fn store_keeps_sessions_rules_and_log() {
        let s = Store::open_in_memory().unwrap();
        s.set_focus_rule("chrome.exe", Some("close")).unwrap();
        s.set_focus_rule("discord.exe", Some("keep")).unwrap();
        s.set_focus_rule("discord.exe", None).unwrap();
        assert_eq!(
            rules_of(Some(&s)),
            [("chrome.exe".to_string(), Action::Close)].into()
        );
        let id = ensure_session(Some(&s), Level::Soft, "app").unwrap();
        assert_eq!(
            ensure_session(Some(&s), Level::Soft, "app"),
            Some(id),
            "reutiliza la sesión abierta"
        );
        s.set_focus_power(id, "a", "b").unwrap();
        let (v, _) = world();
        let closed: HashSet<u32> = [1000, 1001].into();
        record(Some(&s), Some(id), &v[7], &closed, "close");
        record(Some(&s), Some(id), &v[8], &closed, "close");
        let sess = s.open_focus_session().unwrap().unwrap();
        assert_eq!(sess.closed.len(), 1, "solo el proceso principal");
        assert_eq!(sess.power_before.as_deref(), Some("a"));
        s.focus_log(Some(id), "hola").unwrap();
        assert_eq!(s.focus_logs(10).unwrap()[0].message, "hola");
        s.end_focus_session(id).unwrap();
        assert!(s.open_focus_session().unwrap().is_none());
        assert_eq!(s.focus_sessions(5).unwrap().len(), 1);
    }

    // --- Deep / Maximum -----------------------------------------------------

    use crate::services::{FakeScm, SvcState as S, svc};

    fn deep() -> Options {
        Options {
            level: Level::Deep,
            origin: "cli".into(),
            ..Default::default()
        }
    }

    fn scm() -> FakeScm {
        let mut f = FakeScm::with(vec![
            svc("DummyA", r"C:\tools\a.exe", S::Running),
            svc("DummyB", r"C:\tools\b.exe", S::Running),
            svc("DummyOff", r"C:\tools\c.exe", S::Stopped),
            svc(
                "Dnscache",
                r"C:\Windows\system32\svchost.exe -k NetworkService",
                S::Running,
            ),
            svc("DummyDenied", r"C:\tools\d.exe", S::Running),
        ]);
        f.deny = vec!["DummyDenied".into()];
        f
    }

    #[test]
    fn deep_stops_only_authorized_user_services_and_restores_them() {
        let st = Store::open_in_memory().unwrap();
        let f = scm();
        for n in ["DummyA", "DummyOff", "Dnscache", "DummyDenied"] {
            st.set_service_auth(n, n, true).unwrap();
        }
        let r = activate_with(Some(&st), &Ctx::current(None), &[], &deep(), None, &f, None);
        assert_eq!(r.level, Level::Deep);
        assert_eq!(r.services_stopped, ["DummyA"]);
        assert_eq!(f.state("DummyA"), Some(S::Stopped));
        // No autorizado, del sistema, ya parado o sin permisos: no se para.
        assert_eq!(f.state("DummyB"), Some(S::Running));
        assert_eq!(f.state("Dnscache"), Some(S::Running));
        let why: HashMap<_, _> = r.services_refused.iter().cloned().collect();
        assert!(why["Dnscache"].contains("del sistema"), "{why:?}");
        assert!(why["DummyOff"].contains("no estaba en marcha"));
        assert!(why["DummyDenied"].contains("Acceso denegado"));
        assert!(
            !why.contains_key("DummyB"),
            "DummyB no se pidió (no autorizado)"
        );
        assert!(r.measure_before.is_some() && r.measure_after.is_some());

        let sess = st.open_focus_session().unwrap().unwrap();
        assert_eq!(sess.level, "deep");
        assert_eq!(sess.origin, "cli");
        let states: Vec<_> = sess
            .services
            .iter()
            .map(|x| (x.name.as_str(), x.state.as_str()))
            .collect();
        assert_eq!(states, [("DummyA", "stopped"), ("DummyDenied", "failed")]);

        // Pedir uno no autorizado de forma explícita también se rechaza.
        let mut o = deep();
        o.services = Some(vec!["DummyB".into()]);
        let r2 = activate_with(Some(&st), &Ctx::current(None), &[], &o, None, &f, None);
        assert!(r2.services_refused[0].1.contains("no está autorizado"));

        let rr = restore_with(&st, &f);
        assert_eq!(rr.services.len(), 1);
        assert_eq!(f.state("DummyA"), Some(S::Running));
        assert!(
            !f.calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c == "start DummyDenied")
        );
        assert!(st.open_focus_session().unwrap().is_none());
    }

    #[test]
    fn test_mode_limits_services() {
        let st = Store::open_in_memory().unwrap();
        let f = scm();
        st.set_service_auth("DummyA", "A", true).unwrap();
        st.set_service_auth("DummyB", "B", true).unwrap();
        let allow = vec!["DummyB".to_string()];
        let r = activate_with(
            Some(&st),
            &Ctx::current(None),
            &[],
            &deep(),
            None,
            &f,
            Some(&allow),
        );
        assert_eq!(r.services_stopped, ["DummyB"]);
        assert_eq!(f.state("DummyA"), Some(S::Running));
        restore_with(&st, &f);
    }

    #[test]
    fn soft_never_touches_services() {
        let st = Store::open_in_memory().unwrap();
        let f = scm();
        st.set_service_auth("DummyA", "A", true).unwrap();
        let o = Options {
            level: Level::Soft,
            ..Default::default()
        };
        let r = activate_with(Some(&st), &Ctx::current(None), &[], &o, None, &f, None);
        assert!(r.services_stopped.is_empty() && r.measure_before.is_none());
        assert!(f.calls.lock().unwrap().is_empty());
        restore_with(&st, &f);
    }

    /// LLMCC cae a mitad de parar un servicio: el registro anotado antes de
    /// pararlo basta para volver a arrancarlo al iniciar.
    #[test]
    fn crash_mid_stop_is_restored_on_next_start() {
        let st = Store::open_in_memory().unwrap();
        let f = scm();
        // Sesión de un proceso que ya no existe, con un servicio a medio parar.
        let id = st
            .start_focus_session_as("maximum", 0xFFFF_FFF0, "app")
            .unwrap();
        st.add_focus_service(id, "DummyA", "Dummy A").unwrap();
        f.stop("DummyA", 0).unwrap();
        let stale = stale_session(&st).expect("sesión huérfana");
        assert_eq!(stale.level, "maximum");
        assert_eq!(stale.services[0].state, "stopping");
        let rr = restore_with(&st, &f);
        assert_eq!(f.state("DummyA"), Some(S::Running));
        assert!(rr.services[0].error.is_none());
        assert!(stale_session(&st).is_none());
    }

    #[test]
    fn own_session_is_not_stale() {
        let st = Store::open_in_memory().unwrap();
        st.start_focus_session_as("deep", std::process::id(), "app")
            .unwrap();
        assert!(stale_session(&st).is_none());
    }

    #[test]
    fn levels_and_helpers() {
        assert!(Level::Maximum > Level::Deep && Level::Deep > Level::Soft);
        assert_eq!(Level::parse("max"), Some(Level::Maximum));
        let st = Store::open_in_memory().unwrap();
        let id = st.start_focus_session_as("deep", 1, "app").unwrap();
        st.set_focus_level(id, "soft").unwrap();
        assert_eq!(st.open_focus_session().unwrap().unwrap().level, "deep");
        st.set_focus_level(id, "maximum").unwrap();
        assert_eq!(st.open_focus_session().unwrap().unwrap().level, "maximum");

        let all: HashSet<String> = [HIGH_PERFORMANCE, ULTIMATE_PERFORMANCE]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let high: HashSet<String> = [HIGH_PERFORMANCE.to_string()].into();
        assert_eq!(
            pick_scheme(&all, true).as_deref(),
            Some(ULTIMATE_PERFORMANCE)
        );
        assert_eq!(pick_scheme(&all, false).as_deref(), Some(HIGH_PERFORMANCE));
        assert_eq!(pick_scheme(&high, true).as_deref(), Some(HIGH_PERFORMANCE));
        assert_eq!(pick_scheme(&HashSet::new(), true), None);

        // 16 CPU lógicas con SMT: se reservan la 0 y la 1.
        assert_eq!(reserve_first_core(0xFFFF, 2), Some(0xFFFC));
        assert_eq!(reserve_first_core(0b11, 2), None);
        assert_eq!(reserve_first_core(0b111, 1), Some(0b110));

        let (procs, ctx) = world();
        let mut procs = procs;
        procs.push(Proc {
            vram: 2 * GIB,
            ..p(5000, 700, "game.exe", r"C:\Games\game.exe")
        });
        procs.push(Proc {
            vram: 10 * MIB,
            ..p(5001, 700, "small.exe", r"C:\x\small.exe")
        });
        let g = gpu_users(&procs, &ctx);
        assert!(g.iter().any(|x| x.name == "game.exe"));
        assert!(!g.iter().any(|x| x.name == "small.exe"));
    }

    /// Prioridad y afinidad reales sobre un proceso propio (un `ping` lanzado
    /// por el test, que hace de llama-server): se cambian y se restauran.
    #[cfg(windows)]
    #[test]
    fn deep_priority_and_affinity_on_own_child() {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let st = Store::open_in_memory().unwrap();
        let f = FakeScm::default();
        let ctx = Ctx::current(Some(pid));
        let (before_mask, system) = sys::affinity(pid).unwrap();
        let before_prio = sys::priority(pid).unwrap();
        let mask = reserve_first_core_for(pid).unwrap();
        let o = Options {
            level: Level::Deep,
            raise_pid: Some(pid),
            affinity: Some(mask),
            ..Default::default()
        };
        let r = activate_with(Some(&st), &ctx, &[], &o, None, &f, None);
        assert!(r.priority.is_some(), "{:?}", r.log);
        assert_eq!(sys::priority(pid), Some(sys::ABOVE_NORMAL));
        assert_eq!(sys::affinity(pid).unwrap().0, mask & system);
        assert!(r.affinity.is_some());
        let rr = restore_with(&st, &f);
        assert!(
            rr.priority.is_some() && rr.affinity.is_some(),
            "{:?}",
            rr.log
        );
        assert_eq!(sys::priority(pid), Some(before_prio));
        assert_eq!(sys::affinity(pid).unwrap().0, before_mask);
        let _ = child.kill();
        let _ = child.wait();
    }
}
