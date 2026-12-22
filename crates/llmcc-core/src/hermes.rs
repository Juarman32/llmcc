//! «Enviar a Hermes»: registra modelos de LLMCC en el router local de Hermes
//! (`perfiles-ia.json`, que lee `ia-router.py`) y en el selector de modelos de
//! Hermes (`config.yaml`: `model_aliases` y `providers.<router>.models`).
//!
//! Reglas de seguridad:
//! - solo se añaden o quitan entradas propias (`llmcc-…`, marcadas con `"llmcc"`
//!   en el perfil del router); las del usuario nunca se tocan;
//! - cada cambio se calcula primero como un [`Plan`] (texto de antes y de
//!   después y su diff), se valida (el JSON/YAML resultante se vuelve a leer y,
//!   quitando lo añadido, es idéntico al original) y solo entonces se escribe;
//! - antes de escribir se guarda una copia fechada junto al original
//!   (`*.bak-llmcc-<hora>`) y se anota en la base de datos; «Deshacer» devuelve
//!   la copia byte a byte, solo si nadie ha tocado el archivo después.
//!
//! Los archivos se editan como texto (insertando o quitando bloques) para no
//! reordenar ni reformatear lo que ya hay.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::store::{HermesChange, Store, now};

#[derive(Debug, thiserror::Error)]
pub enum HermesError {
    #[error("no se encuentra la configuración del router de Hermes ({0})")]
    NoRouter(String),
    #[error("{0}")]
    Io(String),
    #[error("el archivo {0} no tiene el formato esperado: {1}")]
    Format(String, String),
    #[error("{0}")]
    Refused(String),
}

type Result<T> = std::result::Result<T, HermesError>;

fn io(path: &Path, e: std::io::Error) -> HermesError {
    HermesError::Io(format!("{}: {e}", path.display()))
}

/// Prefijo de los modelos que añade LLMCC.
pub const PREFIX: &str = "llmcc-";
/// Prompt de sistema + definiciones de tools de Hermes en el primer turno,
/// medido en los registros de su router (Qwen3.6, 06-12-2026): 17 233 tokens.
/// Se usa si no hay registros que leer.
pub const DEFAULT_OVERHEAD: u32 = 17_500;
/// Contexto mínimo que pide Hermes para un modelo.
pub const HERMES_MIN_CTX: u32 = 64_000;

// ---------------------------------------------------------------------------
// Rutas

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Paths {
    /// `perfiles-ia.json` del router.
    pub router_config: PathBuf,
    /// `ia-router.py` (para saber qué motor usa).
    pub router_script: Option<PathBuf>,
    /// `config.yaml` de Hermes.
    pub hermes_config: Option<PathBuf>,
    /// Carpeta de registros del router (`logs`).
    pub logs: Option<PathBuf>,
}

impl Paths {
    /// Busca el router en `dir` (`perfiles-ia.json` + `ia-router.py`).
    pub fn in_dir(dir: &Path, hermes_config: Option<PathBuf>) -> Option<Self> {
        let cfg = dir.join("perfiles-ia.json");
        if !cfg.is_file() {
            return None;
        }
        let script = dir.join("ia-router.py");
        let logs = dir.join("logs");
        Some(Self {
            router_config: cfg,
            router_script: script.is_file().then_some(script),
            hermes_config,
            logs: logs.is_dir().then_some(logs),
        })
    }

    /// Instalación típica (carpeta `AI`, `IA` o `hermes` en la raíz de un disco
    /// o en la carpeta personal) y el `config.yaml` de Hermes. `dir` fuerza la
    /// carpeta del router. Para lo demás está `scan()` (botón «Buscar»).
    pub fn detect(dir: Option<&Path>) -> Option<Self> {
        let yaml = hermes_config_path();
        if let Some(d) = dir {
            return Self::in_dir(d, yaml);
        }
        // `LLMCC_HERMES_ROUTER=none` desactiva la búsqueda (pruebas); con una
        // carpeta, se usa esa.
        if let Some(v) = std::env::var_os("LLMCC_HERMES_ROUTER") {
            return (v != "none")
                .then(|| Self::in_dir(Path::new(&v), yaml))
                .flatten();
        }
        let mut dirs: Vec<PathBuf> = Vec::new();
        for r in crate::paths::search_roots() {
            for n in ["AI", "IA", "hermes", "Hermes", "ia-router", "router"] {
                dirs.push(r.join(n));
            }
        }
        dirs.iter().find_map(|d| Self::in_dir(d, yaml.clone()))
    }

    /// Busca `perfiles-ia.json` en todo el equipo (hasta 6 niveles, 40 s).
    pub fn scan() -> Vec<Self> {
        if std::env::var_os("LLMCC_HERMES_ROUTER").is_some() {
            return Vec::new();
        }
        let yaml = hermes_config_path();
        crate::paths::find_files(
            &["perfiles-ia.json"],
            &crate::paths::search_roots(),
            6,
            std::time::Duration::from_secs(40),
        )
        .into_iter()
        .filter_map(|f| f.parent().and_then(|d| Self::in_dir(d, yaml.clone())))
        .collect()
    }
}

/// `config.yaml` de Hermes, si existe.
pub fn hermes_config_path() -> Option<PathBuf> {
    let mut c = Vec::new();
    if let Some(h) = std::env::var_os("HERMES_HOME") {
        c.push(PathBuf::from(h).join("config.yaml"));
    }
    if let Some(l) = std::env::var_os("LOCALAPPDATA") {
        c.push(PathBuf::from(l).join("hermes").join("config.yaml"));
    }
    if let Some(a) = std::env::var_os("APPDATA") {
        c.push(PathBuf::from(a).join("hermes").join("config.yaml"));
    }
    if let Some(b) = directories::BaseDirs::new() {
        c.push(b.home_dir().join(".hermes").join("config.yaml"));
    }
    c.into_iter().find(|p| p.is_file())
}

// ---------------------------------------------------------------------------
// Lo que hay

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RouterModel {
    /// Nombre en el selector (`local-14b-128k`, `llmcc-lfm3-64k`).
    pub id: String,
    /// Perfil interno del router.
    pub profile: String,
    pub model: String,
    pub description: String,
    pub args: Vec<String>,
    /// Contexto (`-c`) del perfil.
    pub ctx: Option<u32>,
    /// Lo añadió LLMCC (y por tanto LLMCC puede quitarlo).
    pub managed: bool,
    /// `context_length` en el proveedor de Hermes, si está.
    pub context_length: Option<u64>,
    /// Tiene alias en `model_aliases` de Hermes.
    pub in_aliases: bool,
    /// Último error de carga en `logs/llama-<perfil>.log` (si el último intento falló).
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Overhead {
    /// Tokens del primer turno de una sesión de Hermes (sistema + tools).
    pub tokens: u32,
    /// `measured` (de los registros) o `default`.
    pub source: String,
    /// Mediciones encontradas (perfil, tokens).
    pub samples: Vec<(String, u32)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct State {
    pub paths: Paths,
    /// Motor del router (`ENG` en `ia-router.py`).
    pub engine: Option<PathBuf>,
    pub router_port: u16,
    pub llama_port: u16,
    /// Clave que pide el router (`clave`), si escucha en la red: Hermes la manda
    /// como `api_key`.
    pub key: Option<String>,
    /// Argumentos que el router añade a todos los perfiles, DESPUÉS de los del
    /// perfil (ganan ellos si se repiten).
    pub common: Vec<String>,
    /// Proveedor de `config.yaml` que apunta al router (`ia-local`).
    pub provider: Option<String>,
    pub models: Vec<RouterModel>,
    pub overhead: Overhead,
    /// El router responde ahora (`/v1/models`).
    pub router_running: Option<bool>,
    /// Modelo que tiene cargado el router ahora y su memoria de GPU real.
    #[serde(default)]
    pub loaded: Option<Loaded>,
}

/// El llama-server que tiene en marcha el router (de `logs/router-estado.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Loaded {
    pub profile: String,
    pub pid: u32,
    /// VRAM dedicada del proceso (bytes).
    pub dedicated: u64,
    /// Memoria compartida del proceso. Vulkan siempre usa algo (búferes de
    /// transferencia, mmproj): 1,5-2 GiB con Gemma 4 12B a 128K yendo a 60-70 tok/s.
    pub shared: u64,
    /// VRAM dedicada libre en la GPU principal al medir.
    #[serde(default)]
    pub gpu_free: Option<u64>,
    /// Calculado con [`Loaded::spills`] para la interfaz.
    #[serde(default)]
    pub spill: bool,
}

impl Loaded {
    /// Desborda: usa memoria compartida **y** la VRAM dedicada está casi llena.
    /// Caso medido (06-12-2026): KV f32 a 128K → 3,9 GiB compartidos con 0,9 GiB
    /// libres y 13 tok/s; la misma entrada en f16 → 1,9 GiB compartidos con
    /// 2,4 GiB libres y 62-72 tok/s. Solo la memoria compartida no basta.
    pub fn spills(&self) -> bool {
        const GIB: u64 = 1024 * 1024 * 1024;
        self.shared > GIB / 2 && self.gpu_free.is_none_or(|f| f < 3 * GIB / 2)
    }
}

/// Lo que tiene cargado el router ahora mismo, con su memoria de GPU medida.
pub fn loaded(paths: &Paths) -> Option<Loaded> {
    let st: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(paths.logs.as_ref()?.join("router-estado.json")).ok()?,
    )
    .ok()?;
    if !st["vivo"].as_bool().unwrap_or(false) {
        return None;
    }
    let pid = st["pid"].as_u64()? as u32;
    let mem = crate::hardware::process_gpu_memory(pid)?;
    let hw = crate::hardware::detect();
    let gpu_free = hw.primary_gpu().and_then(|(_, g)| g.dedicated_available());
    let mut l = Loaded {
        profile: st["perfil"].as_str().unwrap_or_default().to_string(),
        pid,
        dedicated: mem.dedicated_total(),
        shared: mem.shared.values().sum(),
        gpu_free,
        spill: false,
    };
    l.spill = l.spills();
    Some(l)
}

/// Error de carga del último arranque registrado en un `llama-<perfil>.log`
/// (el router añade cada arranque al final). `None` si el último fue bien.
pub fn last_load_error(log: &Path) -> Option<String> {
    let text = std::fs::read(log).ok()?;
    let text = String::from_utf8_lossy(&text[text.len().saturating_sub(64 * 1024)..]).into_owned();
    // Último arranque: desde el último «loading model».
    let start = text.rfind("load_model: loading model").unwrap_or(0);
    load_error_in(&text[start..])
}

/// Primer error de carga del modelo en un registro de llama-server.
pub fn load_error_in(log: &str) -> Option<String> {
    log.lines().find_map(|l| {
        let i = l.find("error loading model: ")?;
        Some(l[i + "error loading model: ".len()..].trim().to_string())
    })
}

/// Explicación en castellano de un error de carga.
pub fn explain_load_error(err: &str, engine: Option<&Path>) -> String {
    let build = engine
        .and_then(|e| e.parent())
        .and_then(|d| d.file_name())
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_else(|| "el motor del router".into());
    if err.contains("unknown pre-tokenizer") || err.contains("unknown model architecture") {
        format!(
            "El motor del router ({build}) es anterior a este modelo y no lo reconoce ({err}). \
             No es la VRAM: el llama-server del router se cierra al empezar a cargar y Hermes \
             reintenta sin respuesta. Hay que actualizar el motor del router (cambio global)."
        )
    } else {
        format!("El motor del router ({build}) no carga este modelo: {err}")
    }
}

/// Prueba si el motor del router reconoce el modelo: lo arranca en un puerto
/// libre de LLMCC (18506), sin GPU, y lo para en cuanto pasa la lectura del
/// vocabulario y la arquitectura (antes de leer los pesos). `Ok(())` si
/// carga o si no se pudo decidir; `Err` con el error de llama.cpp si no.
/// Los resultados se guardan por (motor, modelo, tamaño) durante la sesión.
pub fn engine_loads(engine: &Path, model: &Path) -> std::result::Result<(), String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type Probes = HashMap<(PathBuf, PathBuf, u64), std::result::Result<(), String>>;
    static CACHE: OnceLock<Mutex<Probes>> = OnceLock::new();
    let size = std::fs::metadata(model).map(|m| m.len()).unwrap_or(0);
    let key = (engine.to_path_buf(), model.to_path_buf(), size);
    let cache = CACHE.get_or_init(Default::default);
    if let Some(r) = cache.lock().unwrap().get(&key) {
        return r.clone();
    }
    let r = probe_engine(engine, model);
    if let Some(r) = r.clone() {
        cache.lock().unwrap().insert(key, r);
    }
    r.unwrap_or(Ok(()))
}

/// Añade a `prep` un error si el motor del router no reconoce el modelo
/// (p. ej. Qwen4 con b12701: «unknown pre-tokenizer type: 'qwen4'»). Arranca
/// el motor un instante: llamarlo fuera de los tests con modelos de verdad.
pub fn check_engine(st: &State, model: &Path, prep: &mut Prepared) {
    let Some(engine) = st.engine.as_deref() else {
        return;
    };
    if let Err(e) = engine_loads(engine, model) {
        prep.notes
            .insert(0, note("error", explain_load_error(&e, Some(engine))));
        prep.engine_error = Some(e);
    }
}

/// `None`: no se pudo decidir (motor ausente, tiempo agotado…).
fn probe_engine(engine: &Path, model: &Path) -> Option<std::result::Result<(), String>> {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    if !engine.is_file() || !model.is_file() {
        return None;
    }
    let mut cmd = Command::new(engine);
    cmd.arg("-m")
        .arg(model)
        .args([
            "-ngl",
            "0",
            "-c",
            "512",
            "-np",
            "1",
            "--fit",
            "off",
            "--host",
            "127.0.0.1",
            "--port",
            "18506",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = engine.parent() {
        cmd.current_dir(d);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().ok()?;
    #[cfg(windows)]
    let _job = {
        use std::os::windows::io::AsRawHandle;
        crate::engine::win::Job::assign(child.as_raw_handle()).ok()
    };
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    for out in [
        child
            .stdout
            .take()
            .map(|o| Box::new(o) as Box<dyn std::io::Read + Send>),
        child
            .stderr
            .take()
            .map(|e| Box::new(e) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(|l| l.ok()) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut res = None;
    while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(l) => {
                if let Some(e) = load_error_in(&l) {
                    res = Some(Err(e));
                    break;
                }
                // Vocabulario y arquitectura leídos: ya va por los tensores o ha
                // cargado (los motores nuevos no imprimen load_tensors por defecto).
                if [
                    "load_tensors:",
                    "unused tensor",
                    "threadpool init",
                    "model loaded",
                    "listening on",
                ]
                .iter()
                .any(|k| l.contains(k))
                {
                    res = Some(Ok(()));
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    res
}

fn read(p: &Path) -> Result<String> {
    std::fs::read_to_string(p).map_err(|e| io(p, e))
}

pub fn sha256(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    crate::download::hex(&h.finalize())
}

/// `ENG = r"C:\AI\engines\b12701-vulkan"` → ruta de `llama-server.exe`.
pub fn router_engine(script: &str) -> Option<PathBuf> {
    script.lines().find_map(|l| {
        let l = l.trim();
        let rest = l
            .strip_prefix("ENG")?
            .trim_start()
            .strip_prefix('=')?
            .trim();
        let rest = rest.strip_prefix('r').unwrap_or(rest);
        let q = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let v = rest[1..].split(q).next()?;
        Some(PathBuf::from(v).join("llama-server.exe"))
    })
}

fn ctx_of(args: &[String]) -> Option<u32> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "-c" || a == "--ctx-size" {
            return it.next()?.parse().ok();
        }
    }
    None
}

/// Lee el router, Hermes y los registros (sin escribir nada).
pub fn state(paths: &Paths) -> Result<State> {
    let text = read(&paths.router_config)?;
    let cfg: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
        HermesError::Format(paths.router_config.display().to_string(), e.to_string())
    })?;
    let engine = paths
        .router_script
        .as_ref()
        .and_then(|s| std::fs::read_to_string(s).ok())
        .and_then(|s| router_engine(&s))
        .or_else(|| crate::router::engine_of(&cfg));
    let router_port = cfg["puerto_router"].as_u64().unwrap_or(8080) as u16;
    let llama_port = cfg["puerto_llama"].as_u64().unwrap_or(8081) as u16;
    let common = cfg["comun"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let yaml = paths
        .hermes_config
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok());
    let provider = yaml.as_ref().and_then(|y| router_provider(y, router_port));
    let mut models = Vec::new();
    if let Some(m) = cfg["modelos"].as_object() {
        for (id, prof) in m {
            let prof = prof.as_str().unwrap_or_default().to_string();
            let p = &cfg["perfiles"][&prof];
            let args: Vec<String> = p["args"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            let (context_length, in_aliases) = match yaml.as_ref() {
                Some(y) => (
                    provider.as_ref().and_then(|pv| {
                        y["providers"][pv.as_str()]["models"][id.as_str()]["context_length"]
                            .as_u64()
                    }),
                    !y["model_aliases"][id.as_str()].is_null(),
                ),
                None => (None, false),
            };
            let last_error = paths
                .logs
                .as_deref()
                .and_then(|l| last_load_error(&l.join(format!("llama-{prof}.log"))));
            models.push(RouterModel {
                id: id.clone(),
                ctx: ctx_of(&args),
                model: p["modelo"].as_str().unwrap_or_default().into(),
                description: p["descripcion"].as_str().unwrap_or_default().into(),
                managed: id.starts_with(PREFIX) && p.get("llmcc").is_some(),
                args,
                profile: prof,
                context_length,
                in_aliases,
                last_error,
            });
        }
    }
    Ok(State {
        overhead: paths
            .logs
            .as_deref()
            .map(measure_overhead)
            .unwrap_or_else(|| Overhead {
                tokens: DEFAULT_OVERHEAD,
                source: "default".into(),
                samples: vec![],
            }),
        paths: paths.clone(),
        engine,
        router_port,
        llama_port,
        key: cfg["clave"]
            .as_str()
            .filter(|k| !k.is_empty())
            .map(String::from),
        common,
        provider,
        models,
        router_running: None,
        loaded: loaded(paths),
    })
}

/// Proveedor de `config.yaml` cuyo `api` es el router (`http://127.0.0.1:8080/v1`).
fn router_provider(y: &serde_yaml::Value, port: u16) -> Option<String> {
    let want = format!(":{port}/v1");
    y["providers"].as_mapping()?.iter().find_map(|(k, v)| {
        let api = v["api"].as_str().or(v["base_url"].as_str())?;
        (api.contains("127.0.0.1") || api.contains("localhost"))
            .then_some(())
            .filter(|_| api.trim_end_matches('/').ends_with(&want))
            .and_then(|_| k.as_str().map(String::from))
    })
}

/// Tokens del primer turno de Hermes, sacados de los registros de llama-server
/// del router (`llama-<perfil>.log`): el primer «prompt eval» grande tras cada
/// carga es una sesión nueva (sistema + tools + mensaje). Se toma la mediana.
pub fn measure_overhead(logs: &Path) -> Overhead {
    let mut samples = Vec::new();
    if let Ok(rd) = std::fs::read_dir(logs) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(prof) = name
                .strip_prefix("llama-")
                .and_then(|n| n.strip_suffix(".log"))
            else {
                continue;
            };
            let Ok(bytes) = std::fs::read(e.path()) else {
                continue;
            };
            for n in first_turns(&String::from_utf8_lossy(&bytes)) {
                samples.push((prof.to_string(), n));
            }
        }
    }
    samples.sort();
    let mut v: Vec<u32> = samples.iter().map(|s| s.1).collect();
    v.sort_unstable();
    match v.get(v.len() / 2) {
        Some(&m) => Overhead {
            tokens: m,
            source: "measured".into(),
            samples,
        },
        None => Overhead {
            tokens: DEFAULT_OVERHEAD,
            source: "default".into(),
            samples,
        },
    }
}

/// Qué ocupa el primer turno de una sesión de Hermes, por partes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionPart {
    pub name: String,
    /// `system` (prompt de sistema) o `tools` (esquemas de herramientas).
    pub kind: String,
    pub chars: u64,
    /// Tokens estimados: el primer turno medido repartido según los caracteres.
    pub tokens: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionBreakdown {
    /// Volcado de petición de Hermes del que sale (`sessions/request_dump_*.json`).
    pub source: String,
    /// Fecha del volcado (ISO, la que escribe Hermes).
    pub at: String,
    pub tools: u32,
    pub parts: Vec<SessionPart>,
    pub total_chars: u64,
    /// Tokens del primer turno (medidos en los registros del router, o por defecto).
    pub total_tokens: u32,
}

/// Carpeta de datos de Hermes (la de `config.yaml`).
fn hermes_home(paths: &Paths) -> Option<PathBuf> {
    paths
        .hermes_config
        .as_ref()?
        .parent()
        .map(Path::to_path_buf)
}

/// Desglosa el primer turno de una sesión de Hermes a partir del volcado de
/// petición más reciente que guarda Hermes (`sessions/request_dump_*.json`,
/// lo escribe cuando una petición falla). Solo cuenta tamaños: no copia el
/// texto de las memorias ni del prompt.
pub fn session_breakdown(paths: &Paths, overhead_tokens: u32) -> Option<SessionBreakdown> {
    let dir = hermes_home(paths)?.join("sessions");
    let newest = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("request_dump_") && n.ends_with(".json")
        })
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())?;
    let d: serde_json::Value = serde_json::from_slice(&std::fs::read(newest.path()).ok()?).ok()?;
    let soul = std::fs::read_to_string(hermes_home(paths)?.join("SOUL.md")).ok();
    let mut b = breakdown_from_request(&d["request"]["body"], soul.as_deref(), overhead_tokens)?;
    b.source = newest.path().display().to_string();
    b.at = d["timestamp"].as_str().unwrap_or_default().to_string();
    Some(b)
}

/// Partes de una petición `chat/completions` de Hermes (cuerpo JSON).
pub fn breakdown_from_request(
    body: &serde_json::Value,
    soul: Option<&str>,
    overhead_tokens: u32,
) -> Option<SessionBreakdown> {
    let len = |s: &str| s.chars().count() as u64;
    let system = body["messages"]
        .as_array()?
        .iter()
        .find(|m| m["role"] == "system")?;
    let sys = match &system["content"] {
        serde_json::Value::String(s) => s.clone(),
        v => v.to_string(),
    };
    let mut parts: Vec<(String, &str, u64)> = Vec::new();
    // Tramos del prompt de sistema por marcas de Hermes.
    let skills = sys
        .find("## Skills")
        .or_else(|| sys.find("<available_skills>"));
    let memory = sys.find("══");
    let runtime = sys.find("# Hermes runtime environment");
    let mut cuts: Vec<(usize, &str)> = vec![(0, "Instrucciones y estilo")];
    if let Some(i) = skills {
        cuts.push((i, "Índice de skills"));
    }
    if let Some(i) = memory {
        cuts.push((i, "Memorias (MEMORY.md y USER.md)"));
    }
    if let Some(i) = runtime {
        cuts.push((i, "Entorno de Hermes (sistema, carpetas)"));
    }
    cuts.sort_by_key(|c| c.0);
    cuts.dedup_by_key(|c| c.0);
    for (k, (start, name)) in cuts.iter().enumerate() {
        let end = cuts.get(k + 1).map(|c| c.0).unwrap_or(sys.len());
        let mut n = len(&sys[*start..end]);
        // La personalidad (SOUL.md) va dentro de las instrucciones.
        if k == 0
            && let Some(soul) = soul
                .map(str::trim)
                .filter(|s| !s.is_empty() && sys.contains(*s))
        {
            let sl = len(soul);
            parts.push(("Personalidad (SOUL.md)".into(), "system", sl));
            n = n.saturating_sub(sl);
        }
        parts.push((name.to_string(), "system", n));
    }
    // Herramientas: agrupadas por prefijo cuando hay varias (kanban_*).
    let tools = body["tools"].as_array().cloned().unwrap_or_default();
    let name_of = |t: &serde_json::Value| {
        t["function"]["name"]
            .as_str()
            .or(t["name"].as_str())
            .unwrap_or("?")
            .to_string()
    };
    let mut groups: std::collections::BTreeMap<String, (u32, u64)> = Default::default();
    let prefix_count = |p: &str| {
        tools
            .iter()
            .filter(|t| name_of(t).starts_with(&format!("{p}_")))
            .count()
    };
    for t in &tools {
        let n = name_of(t);
        let key = match n.split_once('_') {
            Some((p, _)) if prefix_count(p) >= 3 => format!("{p}_*"),
            _ => n,
        };
        let g = groups.entry(key).or_default();
        g.0 += 1;
        g.1 += len(&t.to_string());
    }
    let mut tl: Vec<_> = groups.into_iter().collect();
    tl.sort_by_key(|g| std::cmp::Reverse(g.1.1));
    for (name, (count, chars)) in tl {
        let label = if count > 1 {
            format!("Tools {name} ({count})")
        } else {
            format!("Tool {name}")
        };
        parts.push((label, "tools", chars));
    }
    let total: u64 = parts.iter().map(|p| p.2).sum::<u64>().max(1);
    Some(SessionBreakdown {
        source: String::new(),
        at: String::new(),
        tools: tools.len() as u32,
        parts: parts
            .into_iter()
            .filter(|p| p.2 > 0)
            .map(|(name, kind, chars)| SessionPart {
                name,
                kind: kind.into(),
                chars,
                tokens: ((overhead_tokens as u64 * chars) / total) as u32,
            })
            .collect(),
        total_chars: total,
        total_tokens: overhead_tokens,
    })
}

/// Primer «prompt eval» de más de 4000 tokens después de cada arranque.
fn first_turns(log: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let mut armed = true;
    for l in log.lines() {
        if l.contains("server is listening") || l.contains("main: model loaded") {
            armed = true;
        }
        if armed && l.contains("prompt eval time") {
            let n = l
                .rsplit('/')
                .next()
                .and_then(|t| t.split_whitespace().next())
                .and_then(|t| t.parse::<u32>().ok());
            if let Some(n) = n.filter(|&n| n >= 4000) {
                out.push(n);
                armed = false;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Entrada nueva

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub id: String,
    pub description: String,
    pub model: String,
    pub args: Vec<String>,
    pub context_length: u32,
    /// Datos para la marca `"llmcc"` del perfil.
    pub llmcc_profile: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Note {
    /// `error`, `warning` o `info`.
    pub severity: String,
    pub text: String,
}

fn note(sev: &str, text: impl Into<String>) -> Note {
    Note {
        severity: sev.into(),
        text: text.into(),
    }
}

/// Alias de flags de llama-server, para comparar con `comun`.
fn canon(flag: &str) -> &str {
    match flag {
        "-ngl" | "--gpu-layers" | "--n-gpu-layers" => "--n-gpu-layers",
        "-fa" | "--flash-attn" => "--flash-attn",
        "-ub" | "--ubatch-size" => "--ubatch-size",
        "-b" | "--batch-size" => "--batch-size",
        "-t" | "--threads" => "--threads",
        "-np" | "--parallel" => "--parallel",
        "-c" | "--ctx-size" => "--ctx-size",
        "-ctk" | "--cache-type-k" => "--cache-type-k",
        "-ctv" | "--cache-type-v" => "--cache-type-v",
        "-m" | "--model" => "--model",
        "-md" | "--model-draft" => "--model-draft",
        "-mm" | "--mmproj" => "--mmproj",
        "-ncmoe" | "--n-cpu-moe" => "--n-cpu-moe",
        f => f,
    }
}

/// `[flag, valor?]` de una lista de argumentos (un valor es lo que no empieza
/// por `-`, o un número negativo).
fn pairs(args: &[String]) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let f = args[i].clone();
        let v = args
            .get(i + 1)
            .filter(|v| !v.starts_with('-') || v.parse::<f64>().is_ok())
            .cloned();
        i += if v.is_some() { 2 } else { 1 };
        out.push((f, v));
    }
    out
}

/// Nombre corto para el selector: `llmcc-<modelo>-<ctx>k`.
pub fn entry_id(name: &str, ctx: u32) -> String {
    // Lo que va entre paréntesis es una nota ("(smart Q4_0, …)"): fuera.
    let base = match name.find('(') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    };
    let mut slug = String::new();
    for c in base.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || c == '.' {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    // Se corta en un guion para no dejar palabras a medias.
    let mut slug = slug.trim_matches('-').to_string();
    if slug.len() > 28 {
        let cut = slug[..28].rfind('-').filter(|&i| i >= 12).unwrap_or(28);
        slug.truncate(cut);
    }
    format!(
        "{PREFIX}{}-{}k",
        slug.trim_end_matches('-'),
        (ctx as f64 / 1024.0).round() as u32
    )
}

/// Arma la entrada del router a partir de los argumentos con los que LLMCC lanza
/// el modelo (`LaunchConfig::args`). Quita lo que pone el router (`--model`,
/// `--host`, `--port`) y lo que repite `comun` con el mismo valor; avisa de lo
/// que `comun` pisaría (va después) y de los flags que el motor del router no
/// conoce (se quitan).
pub fn build_entry(
    name: &str,
    model_path: &Path,
    launch_args: &[String],
    common: &[String],
    engine_flags: Option<&std::collections::BTreeSet<String>>,
    llmcc_profile: Option<&str>,
) -> (Entry, Vec<Note>) {
    let mut notes = Vec::new();
    let common_pairs: Vec<(String, Option<String>)> = pairs(common)
        .into_iter()
        .map(|(f, v)| (canon(&f).to_string(), v))
        .collect();
    let mut args = Vec::new();
    for (f, v) in pairs(launch_args) {
        let c = canon(&f);
        if matches!(c, "--model" | "--host" | "--port") {
            continue;
        }
        if let Some(flags) = engine_flags
            && f.starts_with("--")
            && !flags.contains(&f)
            && !flags.contains(c)
        {
            notes.push(note(
                "warning",
                format!(
                    "El motor del router no conoce {f}: se quita (es más antiguo que el de LLMCC)."
                ),
            ));
            continue;
        }
        if let Some((_, cv)) = common_pairs.iter().find(|(cf, _)| cf == c) {
            if cv == &v {
                continue; // ya lo pone el router
            }
            notes.push(note(
                if c == "--n-gpu-layers" || c == "--parallel" {
                    "error"
                } else {
                    "warning"
                },
                format!(
                    "El router añade {} {} a todos sus modelos después del perfil, así que gana sobre {} {} de LLMCC.",
                    c,
                    cv.as_deref().unwrap_or(""),
                    f,
                    v.as_deref().unwrap_or("")
                ),
            ));
            continue;
        }
        args.push(f);
        if let Some(v) = v {
            args.push(v);
        }
    }
    let ctx = ctx_of(&args).unwrap_or(0);
    let id = entry_id(name, ctx);
    if ctx < HERMES_MIN_CTX {
        notes.push(note(
            "warning",
            format!(
                "Contexto de {} tokens: Hermes pide al menos 64K y puede rechazar el modelo («The model request failed»).",
                ctx
            ),
        ));
    }
    (
        Entry {
            description: format!(
                "{name} desde LLMCC ({}K de contexto)",
                (ctx as f64 / 1024.0).round() as u32
            ),
            model: model_path.display().to_string(),
            context_length: ctx,
            id,
            args,
            llmcc_profile: llmcc_profile.map(String::from),
        },
        notes,
    )
}

/// Lo que hay que saber antes de mandar un modelo a Hermes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Prepared {
    pub entry: Entry,
    pub notes: Vec<Note>,
    /// Contexto configurado (`-c`).
    pub ctx: u32,
    /// Prompt de sistema + tools de Hermes en el primer turno.
    pub overhead: u32,
    /// Contexto que queda para la conversación.
    pub usable_ctx: u32,
    /// Estimación con lo que de verdad lanzará el router (sus `comun` incluidos).
    pub estimate: crate::Estimate,
    pub assessment: crate::Assessment,
    /// Cabe en la VRAM (cómodo o justo).
    pub fits: bool,
    /// Propuestas si no cabe.
    pub suggestions: Vec<String>,
    /// El motor del router no carga el modelo (error de llama.cpp).
    #[serde(default)]
    pub engine_error: Option<String>,
    pub plan: Plan,
}

/// Valor de un flag (con sus alias) en una lista de argumentos (el último gana).
fn arg_value(args: &[String], flag: &str) -> Option<String> {
    pairs(args)
        .into_iter()
        .rfind(|(f, _)| canon(f) == canon(flag))
        .and_then(|(_, v)| v)
}

/// Los parámetros que de verdad usará el router: los del perfil con lo que
/// fija `comun` encima.
pub fn router_params(p: &crate::EstimateParams, common: &[String]) -> crate::EstimateParams {
    let mut p = p.clone();
    let num = |f: &str| arg_value(common, f).and_then(|v| v.parse::<u64>().ok());
    if let Some(n) = num("--n-gpu-layers") {
        p.gpu_layers = if n >= 999 {
            crate::GpuLayers::All
        } else {
            crate::GpuLayers::Count(n as u32)
        };
    }
    if let Some(n) = num("--ubatch-size") {
        p.n_ubatch = n;
    }
    if let Some(n) = num("--batch-size") {
        p.n_batch = n;
    }
    if let Some(n) = num("--parallel") {
        p.n_parallel = n;
    }
    if let Some(v) = arg_value(common, "--flash-attn") {
        p.flash_attn = v != "off";
    }
    p
}

/// Argumentos con los que LLMCC lanzaría este modelo (los de la Biblioteca y el
/// Simulador), con el mmproj emparejado si el perfil no trae otro.
pub fn launch_args(
    path: &Path,
    m: &crate::ModelInfo,
    p: &crate::EstimateParams,
    options: &crate::params::Options,
    est: &crate::Estimate,
    mmproj: Option<&Path>,
    caps: Option<&crate::engine::ServerCapabilities>,
) -> Vec<String> {
    let mut cfg = crate::engine::LaunchConfig::from_params(
        PathBuf::from("llama-server"),
        path.to_path_buf(),
        8081,
        p,
        m.llama_ngl(est.gpu_layers),
    );
    if est.no_host && caps.is_none_or(|c| c.supports("--no-host")) {
        cfg.extra_args.push("--no-host".into());
    }
    cfg.options = options.clone();
    if let Some(c) = caps {
        cfg.pin_fit(&c.flags);
    }
    let mut a = cfg.args();
    if let Some(mm) = mmproj
        && !a.iter().any(|x| canon(x) == "--mmproj")
    {
        a.push("--mmproj".into());
        a.push(mm.display().to_string());
    }
    a
}

/// Prepara el envío de un modelo de la biblioteca a Hermes: entrada, avisos,
/// contexto útil, si cabe con lo que fija el router y el plan (sin escribir).
#[allow(clippy::too_many_arguments)]
pub fn prepare(
    st: &State,
    name: &str,
    path: &Path,
    m: &crate::ModelInfo,
    params: &crate::EstimateParams,
    options: &crate::params::Options,
    mmproj: Option<&Path>,
    profile_name: Option<&str>,
    budget: &crate::Budget,
    assume: &crate::Assumptions,
    vulkan: bool,
    caps: Option<&crate::engine::ServerCapabilities>,
) -> Result<Prepared> {
    use crate::ggml::CacheType;
    use crate::{Verdict, estimate};
    let mut p = params.clone();
    if p.n_ctx == 0 {
        p.n_ctx = m.context_length.unwrap_or(8192);
    }
    let mut pre_notes = Vec::new();
    // KV en f32: el doble que f16 sin mejor calidad y, en Vulkan, sin Flash
    // Attention para ese tipo. Con Gemma 4 a 128K pasó de ~10 a ~16 GiB y se
    // desbordó a memoria compartida (7-13 tok/s). Al router va siempre en f16.
    if p.cache_type_k == CacheType::F32 || p.cache_type_v == CacheType::F32 {
        p.cache_type_k = if p.cache_type_k == CacheType::F32 {
            CacheType::F16
        } else {
            p.cache_type_k
        };
        p.cache_type_v = if p.cache_type_v == CacheType::F32 {
            CacheType::F16
        } else {
            p.cache_type_v
        };
        pre_notes.push(note(
            "warning",
            "La caché KV venía en f32: se manda en f16. f32 ocupa el doble, no mejora las respuestas y con contexto largo desborda la VRAM.",
        ));
    }
    // La VRAM que ocupa ahora el modelo del router se libera al cambiar a este,
    // y el proyector de visión también va a la GPU.
    let mut budget = budget.clone();
    if let (Some(l), Some(avail)) = (&st.loaded, budget.vram_available) {
        let total = budget.vram_total.unwrap_or(u64::MAX);
        budget.vram_available = Some((avail + l.dedicated).min(total));
    }
    let mmproj_bytes = mmproj
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|md| md.len() + 128 * 1024 * 1024)
        .unwrap_or(0);
    let budget = &budget;
    let rp = router_params(&p, &st.common);
    let eval = |q: &crate::EstimateParams| {
        let mut e = estimate::estimate(m, q, budget, assume);
        crate::advise::apply_pinned_limit(&mut e, budget, vulkan);
        if mmproj_bytes > 0 && e.gpu_layers > 0 {
            e.total.vram += mmproj_bytes;
            e.notes.push(format!(
                "Incluye el proyector de visión (mmproj): {:.2} GiB.",
                mmproj_bytes as f64 / (1u64 << 30) as f64
            ));
        }
        let a = estimate::assess(m, q, &e, budget, assume);
        let ok = matches!(a.verdict, Verdict::Comfortable | Verdict::Tight);
        (e, a, ok)
    };
    let (est, assessment, fits) = eval(&rp);
    let args = launch_args(path, m, &p, options, &est, mmproj, caps);
    let (entry, mut notes) = build_entry(
        name,
        path,
        &args,
        &st.common,
        caps.map(|c| &c.flags).filter(|f| !f.is_empty()),
        profile_name,
    );
    notes.splice(0..0, pre_notes);
    if let Some(l) = &st.loaded
        && l.spills()
    {
        notes.push(note(
            "warning",
            format!(
                "Ahora el router tiene «{}» usando {:.1} GiB de memoria compartida: no le cabe en la VRAM y va lento. Al cambiar de modelo se libera.",
                l.profile,
                l.shared as f64 / (1u64 << 30) as f64
            ),
        ));
    }
    let ctx = entry.context_length;
    let usable = usable_ctx(ctx, st.overhead.tokens);
    let mut suggestions = Vec::new();
    if !fits {
        // Lo que lo haría caber sin tocar el router.
        if rp.cache_type_k != crate::ggml::CacheType::Q8_0 {
            let mut q = rp.clone();
            q.cache_type_k = crate::ggml::CacheType::Q8_0;
            q.cache_type_v = crate::ggml::CacheType::Q8_0;
            if eval(&q).2 {
                suggestions.push("KV en q8_0 (--cache-type-k/v q8_0): así cabe.".into());
            }
        }
        if m.is_moe()
            && let Some(n) = (1..=m.n_layer).find(|&n| {
                let mut q = rp.clone();
                q.n_cpu_moe = n;
                eval(&q).2
            })
        {
            suggestions.push(format!(
                "--n-cpu-moe {n}: los expertos de {n} capas van a la CPU; así cabe y el router lo respeta."
            ));
        }
        if p.n_ctx > HERMES_MIN_CTX as u64 {
            let mut q = rp.clone();
            q.n_ctx = 65_536;
            if eval(&q).2 {
                suggestions
                    .push("Contexto de 64K: así cabe y es lo mínimo que pide Hermes.".into());
            }
        }
        suggestions.push(
            "Una cuantización más pequeña del mismo modelo (Biblioteca → Hugging Face).".into(),
        );
        notes.push(note(
            "error",
            format!(
                "Con lo que fija el router ({}) no cabe en la VRAM: {}",
                st.common.join(" "),
                assessment.summary
            ),
        ));
    }
    if usable < 32_768 {
        notes.push(note(
            "warning",
            format!(
                "Solo quedan {usable} tokens para la conversación: Hermes gasta unos {} en su prompt y sus tools en cada sesión.",
                st.overhead.tokens
            ),
        ));
    }
    // Si LLMCC ya lo había mandado con el mismo nombre, se actualiza su perfil.
    let plan = if st.models.iter().any(|x| x.id == entry.id && x.managed) {
        notes.push(note("info", "Ya estaba en Hermes: se actualiza su configuración (el router la usa la próxima vez que cargue el modelo)."));
        plan_update(st, &entry)?
    } else {
        plan_add(st, &entry)?
    };
    notes.extend(plan.notes.iter().cloned());
    Ok(Prepared {
        ctx,
        overhead: st.overhead.tokens,
        usable_ctx: usable,
        estimate: est,
        assessment,
        fits,
        suggestions,
        entry,
        notes,
        plan,
        engine_error: None,
    })
}

// ---------------------------------------------------------------------------
// Edición de texto JSON (sin reordenar)

/// Miembros de un objeto JSON: (clave, inicio de la clave, fin del valor).
#[derive(Debug, Clone, Copy)]
struct Member {
    key_start: usize,
    value_start: usize,
    value_end: usize,
}

struct Scanner<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Scanner<'a> {
    fn ws(&mut self) {
        while self.i < self.b.len() && (self.b[self.i] as char).is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn string(&mut self) -> Option<String> {
        if self.b.get(self.i) != Some(&b'"') {
            return None;
        }
        let start = self.i;
        self.i += 1;
        while self.i < self.b.len() {
            match self.b[self.i] {
                b'\\' => self.i += 2,
                b'"' => {
                    self.i += 1;
                    return serde_json::from_slice(&self.b[start..self.i]).ok();
                }
                _ => self.i += 1,
            }
        }
        None
    }
    /// Salta un valor cualquiera.
    fn value(&mut self) -> Option<()> {
        self.ws();
        match *self.b.get(self.i)? {
            b'"' => self.string().map(|_| ()),
            b'{' | b'[' => {
                let mut depth = 0i32;
                while self.i < self.b.len() {
                    match self.b[self.i] {
                        b'"' => {
                            self.string()?;
                            continue;
                        }
                        b'{' | b'[' => depth += 1,
                        b'}' | b']' => {
                            depth -= 1;
                            if depth == 0 {
                                self.i += 1;
                                return Some(());
                            }
                        }
                        _ => {}
                    }
                    self.i += 1;
                }
                None
            }
            _ => {
                while self.i < self.b.len() && !b",}] \r\n\t".contains(&self.b[self.i]) {
                    self.i += 1;
                }
                Some(())
            }
        }
    }
    /// Miembros del objeto que empieza en `self.i` (`{`), y posición de su `}`.
    fn members(&mut self) -> Option<(Vec<(String, Member)>, usize)> {
        self.ws();
        if self.b.get(self.i) != Some(&b'{') {
            return None;
        }
        self.i += 1;
        let mut out = Vec::new();
        loop {
            self.ws();
            match *self.b.get(self.i)? {
                b'}' => return Some((out, self.i)),
                b',' => {
                    self.i += 1;
                    continue;
                }
                _ => {}
            }
            let key_start = self.i;
            let key = self.string()?;
            self.ws();
            if self.b.get(self.i) != Some(&b':') {
                return None;
            }
            self.i += 1;
            self.ws();
            let value_start = self.i;
            self.value()?;
            out.push((
                key,
                Member {
                    key_start,
                    value_start,
                    value_end: self.i,
                },
            ));
        }
    }
}

/// Objeto `key` del nivel superior: (miembros, posición de su `}`).
fn top_object(text: &str, key: &str) -> Option<(Vec<(String, Member)>, usize)> {
    let mut s = Scanner {
        b: text.as_bytes(),
        i: 0,
    };
    let (top, _) = s.members()?;
    let m = top.iter().find(|(k, _)| k == key)?.1;
    let mut s = Scanner {
        b: text.as_bytes(),
        i: m.value_start,
    };
    s.members()
}

fn line_indent(text: &str, pos: usize) -> String {
    let start = text[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    text[start..pos]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

/// Añade `"key": value` al final del objeto `obj` del nivel superior, con la
/// sangría de sus miembros.
fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// Perfil del router en JSON con el orden y el formato de los del usuario
/// (`descripcion`, `modelo`, `args` uno por línea) y la marca `llmcc`.
fn profile_json(e: &Entry) -> String {
    let args: Vec<String> = e
        .args
        .iter()
        .map(|a| format!("    {}", json_str(a)))
        .collect();
    format!(
        "{{\n  \"descripcion\": {},\n  \"modelo\": {},\n  \"args\": [\n{}\n  ],\n  \"llmcc\": {{\n    \"añadido\": {},\n    \"perfil\": {},\n    \"nota\": \"Añadido por LLMCC («Enviar a Hermes»). Quítalo desde LLMCC.\"\n  }}\n}}",
        json_str(&e.description),
        json_str(&e.model),
        args.join(",\n"),
        now(),
        e.llmcc_profile
            .as_deref()
            .map(json_str)
            .unwrap_or_else(|| "null".into()),
    )
}

/// Añade `"key": <json ya formateado>` al final del objeto `obj` del nivel superior.
fn json_insert(text: &str, obj: &str, key: &str, pretty: &str) -> Option<String> {
    let (members, close) = top_object(text, obj)?;
    let indent = match members.first() {
        Some((_, m)) => line_indent(text, m.key_start),
        None => format!("{}  ", line_indent(text, close)),
    };
    let pretty = pretty.replace('\n', &format!("\n{indent}"));
    let item = format!("\"{key}\": {pretty}", key = key.replace('"', "\\\""));
    Some(match members.last() {
        Some((_, last)) => format!(
            "{}{}\n{indent}{item}{}",
            &text[..last.value_end],
            ",",
            &text[last.value_end..]
        ),
        None => {
            let close_indent = line_indent(text, close);
            format!(
                "{}\n{indent}{item}\n{close_indent}{}",
                text[..close].trim_end(),
                &text[close..]
            )
        }
    })
}

/// Quita el miembro `key` del objeto `obj` del nivel superior (con su coma y
/// su línea).
fn json_remove(text: &str, obj: &str, key: &str) -> Option<String> {
    let (members, _) = top_object(text, obj)?;
    let idx = members.iter().position(|(k, _)| k == key)?;
    let m = members[idx].1;
    let (start, end) = if idx > 0 {
        // desde el final del anterior (incluye su coma) hasta el final de este
        (members[idx - 1].1.value_end, m.value_end)
    } else if let Some((_, next)) = members.get(1) {
        // primero: desde su clave hasta la clave del siguiente
        (m.key_start, next.key_start)
    } else {
        // único: deja el objeto vacío
        let open = text[..m.key_start].rfind('{')? + 1;
        let close = text[m.value_end..].find('}')? + m.value_end;
        return Some(format!("{}{}{}", &text[..open], "", &text[close..]));
    };
    Some(format!("{}{}", &text[..start], &text[end..]))
}

// ---------------------------------------------------------------------------
// Edición de texto YAML (bloques por sangría)

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

fn is_content(l: &str) -> bool {
    let t = l.trim();
    !t.is_empty() && !t.starts_with('#')
}

/// Línea de `key:` con sangría `indent` dentro de [from, to).
fn find_key(lines: &[&str], from: usize, to: usize, indent: usize, key: &str) -> Option<usize> {
    (from..to).find(|&i| {
        let l = lines[i];
        indent_of(l) == indent && is_content(l) && {
            let t = l.trim_start();
            let k = t
                .split(':')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches(|c| c == '"' || c == '\'');
            k == key
                && t[t.find(':').map(|p| p + 1).unwrap_or(0)..]
                    .trim()
                    .is_empty()
        }
    })
}

/// Fin del bloque que abre la línea `at` (primera línea con contenido y
/// sangría ≤ la suya), ignorando comentarios y blancos finales.
fn block_end(lines: &[&str], at: usize) -> usize {
    let ind = indent_of(lines[at]);
    let mut last = at;
    for (i, l) in lines.iter().enumerate().skip(at + 1) {
        if is_content(l) {
            if indent_of(l) <= ind {
                break;
            }
            last = i;
        }
    }
    last + 1
}

/// Sangría de los hijos de la línea `at` (o la suya + 2).
fn child_indent(lines: &[&str], at: usize) -> usize {
    let end = block_end(lines, at);
    (at + 1..end)
        .find(|&i| is_content(lines[i]))
        .map(|i| indent_of(lines[i]))
        .unwrap_or(indent_of(lines[at]) + 2)
}

fn yaml_scalar(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_.:/".contains(c))
    {
        s.into()
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

fn eol(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// Añade el alias y el `context_length` del modelo en `config.yaml`.
pub(crate) fn yaml_add(
    text: &str,
    provider: &str,
    id: &str,
    base_url: &str,
    ctx: u32,
) -> Result<String> {
    let nl = eol(text);
    let lines: Vec<&str> = text.lines().collect();
    let bad = |m: &str| HermesError::Format("config.yaml".into(), m.into());
    let mut out: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
    // providers.<provider>.models
    let prov =
        find_key(&lines, 0, lines.len(), 0, "providers").ok_or_else(|| bad("sin «providers:»"))?;
    let pi = child_indent(&lines, prov);
    let p = find_key(&lines, prov + 1, block_end(&lines, prov), pi, provider)
        .ok_or_else(|| bad(&format!("sin el proveedor «{provider}»")))?;
    let mi = child_indent(&lines, p);
    // Un proveedor sin «models:» (p. ej. uno hecho a mano que usa
    // `discover_models`) recibe uno nuevo al final de su bloque.
    let (ci, at_models, models_header) = match find_key(
        &lines,
        p + 1,
        block_end(&lines, p),
        mi,
        "models",
    ) {
        Some(models) => (
            child_indent(&lines, models),
            block_end(&lines, models),
            None,
        ),
        None => {
            if lines[p].trim_end().ends_with('}') {
                return Err(bad(&format!(
                    "el proveedor «{provider}» está escrito en una sola línea; ponle «models:» a mano"
                )));
            }
            (
                mi + 2,
                block_end(&lines, p),
                Some(format!("{}models:", " ".repeat(mi))),
            )
        }
    };
    // model_aliases (al final, si no existe se crea)
    let aliases = find_key(&lines, 0, lines.len(), 0, "model_aliases");
    let alias_block = |ind: usize| {
        vec![
            format!("{}{}:", " ".repeat(ind), yaml_scalar(id)),
            format!("{}model: {}", " ".repeat(ind + 2), yaml_scalar(id)),
            format!("{}provider: custom", " ".repeat(ind + 2)),
            format!("{}base_url: {}", " ".repeat(ind + 2), yaml_scalar(base_url)),
        ]
    };
    let mut model_block: Vec<String> = models_header.into_iter().collect();
    model_block.extend([
        format!("{}{}:", " ".repeat(ci), yaml_scalar(id)),
        format!("{}context_length: {ctx}", " ".repeat(ci + 2)),
    ]);
    // Se inserta de abajo arriba para no mover los índices.
    let mut inserts: Vec<(usize, Vec<String>)> = vec![(at_models, model_block)];
    match aliases {
        Some(a) => {
            let ai = child_indent(&lines, a);
            inserts.push((block_end(&lines, a), alias_block(ai)));
        }
        None => {
            let mut b = vec!["model_aliases:".to_string()];
            b.extend(alias_block(2));
            inserts.push((lines.len(), b));
        }
    }
    // A igual posición (los dos bloques al final del archivo), primero el de
    // `model_aliases` para que el del proveedor quede encima, dentro de su sitio.
    inserts.sort_by_key(|(i, b)| (std::cmp::Reverse(*i), !b[0].starts_with("model_aliases")));
    for (i, block) in inserts {
        for (k, l) in block.into_iter().enumerate() {
            out.insert(i + k, l);
        }
    }
    let mut s = out.join(nl);
    if text.ends_with('\n') {
        s.push_str(nl);
    }
    Ok(s)
}

/// Quita el alias y el modelo `id` de `config.yaml` (si están).
pub(crate) fn yaml_remove(text: &str, provider: Option<&str>, id: &str) -> String {
    let nl = eol(text);
    let lines: Vec<&str> = text.lines().collect();
    let mut drop: Vec<(usize, usize)> = Vec::new();
    if let Some(a) = find_key(&lines, 0, lines.len(), 0, "model_aliases") {
        let ai = child_indent(&lines, a);
        if let Some(k) = find_key(&lines, a + 1, block_end(&lines, a), ai, id) {
            drop.push((k, block_end(&lines, k)));
        }
    }
    if let (Some(prov), Some(pname)) = (find_key(&lines, 0, lines.len(), 0, "providers"), provider)
    {
        let pi = child_indent(&lines, prov);
        if let Some(p) = find_key(&lines, prov + 1, block_end(&lines, prov), pi, pname) {
            let mi = child_indent(&lines, p);
            if let Some(m) = find_key(&lines, p + 1, block_end(&lines, p), mi, "models") {
                let ci = child_indent(&lines, m);
                if let Some(k) = find_key(&lines, m + 1, block_end(&lines, m), ci, id) {
                    drop.push((k, block_end(&lines, k)));
                }
            }
        }
    }
    let keep: Vec<&str> = lines
        .iter()
        .enumerate()
        .filter(|(i, _)| !drop.iter().any(|(a, b)| i >= a && i < b))
        .map(|(_, l)| *l)
        .collect();
    let mut s = keep.join(nl);
    if text.ends_with('\n') {
        s.push_str(nl);
    }
    s
}

// ---------------------------------------------------------------------------
// Diff

/// Diff unificado sencillo (LCS por líneas, con 2 líneas de contexto).
pub fn diff(before: &str, after: &str, name: &str) -> String {
    const CTX: usize = 2;
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    // Solo se recorta lo común del principio: recortar también el final puede
    // «deslizar» un bloque insertado que repite líneas vecinas.
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let (am, bm) = (&a[pre..], &b[pre..]);
    let (n, m) = (am.len(), bm.len());
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if am[i] == bm[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    // (tipo, línea, número de línea en «antes» y en «después», desde 1)
    let mut ops: Vec<(char, &str, usize, usize)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && am[i] == bm[j] {
            ops.push((' ', am[i], pre + i + 1, pre + j + 1));
            i += 1;
            j += 1;
        } else if i < n && (j == m || dp[i + 1][j] >= dp[i][j + 1]) {
            ops.push(('-', am[i], pre + i + 1, pre + j + 1));
            i += 1;
        } else {
            ops.push(('+', bm[j], pre + i + 1, pre + j + 1));
            j += 1;
        }
    }
    let changed: Vec<usize> = (0..ops.len()).filter(|&k| ops[k].0 != ' ').collect();
    if changed.is_empty() {
        return String::new();
    }
    // Grupos de cambios separados por más de 2·CTX líneas iguales.
    let mut hunks: Vec<(usize, usize)> = Vec::new();
    for &k in &changed {
        match hunks.last_mut() {
            Some(h) if k <= h.1 + 2 * CTX + 1 => h.1 = k,
            _ => hunks.push((k, k)),
        }
    }
    let mut out = format!("--- {name}\n+++ {name}\n");
    for (s, e) in hunks {
        // Contexto anterior: viene del prefijo común o de las operaciones.
        let first = ops[s];
        let before_ctx = CTX.saturating_sub(s);
        let from_line = first.2.saturating_sub(CTX).max(1);
        out.push_str(&format!("@@ línea {from_line} @@\n"));
        let pre_start = pre.saturating_sub(before_ctx);
        if s < CTX {
            for l in &a[pre_start..pre] {
                out.push_str(&format!(" {l}\n"));
            }
        }
        let lo = s.saturating_sub(CTX);
        let hi = (e + CTX + 1).min(ops.len());
        for op in &ops[lo..hi] {
            out.push_str(&format!("{}{}\n", op.0, op.1));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Plan, aplicar y deshacer

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Plan {
    /// `add` o `remove`.
    pub kind: String,
    pub id: String,
    pub router_path: PathBuf,
    pub router_before: String,
    pub router_after: String,
    pub router_diff: String,
    pub yaml_path: Option<PathBuf>,
    pub yaml_before: Option<String>,
    pub yaml_after: Option<String>,
    pub yaml_diff: String,
    /// Proveedor de config.yaml que se toca.
    #[serde(default)]
    pub provider: Option<String>,
    pub notes: Vec<Note>,
}

fn json_parse(text: &str, what: &str) -> Result<serde_json::Value> {
    serde_json::from_str(text).map_err(|e| HermesError::Format(what.into(), e.to_string()))
}

pub(crate) fn yaml_parse(text: &str) -> Result<serde_yaml::Value> {
    serde_yaml::from_str(text).map_err(|e| HermesError::Format("config.yaml".into(), e.to_string()))
}

/// Comprueba que `after` es `before` más (o menos) exactamente lo de `id`.
fn verify_router(before: &str, after: &str, id: &str, added: bool) -> Result<()> {
    let b = json_parse(before, "perfiles-ia.json")?;
    let a = json_parse(after, "perfiles-ia.json (nuevo)")?;
    let (mut big, small) = if added { (a, b) } else { (b, a) };
    for obj in ["modelos", "perfiles"] {
        big[obj]
            .as_object_mut()
            .and_then(|o| o.remove(id))
            .ok_or_else(|| {
                HermesError::Format("perfiles-ia.json".into(), format!("falta {obj}.{id}"))
            })?;
    }
    if big != small {
        return Err(HermesError::Format(
            "perfiles-ia.json".into(),
            "el cambio tocaría algo más que la entrada de LLMCC".into(),
        ));
    }
    Ok(())
}

fn verify_yaml(before: &str, after: &str, provider: &str, id: &str, added: bool) -> Result<()> {
    let b = yaml_parse(before)?;
    let a = yaml_parse(after)?;
    let (mut big, small) = if added { (a, b) } else { (b, a) };
    let take = |v: &mut serde_yaml::Value, path: &[&str]| -> bool {
        let mut cur = v;
        for p in &path[..path.len() - 1] {
            match cur.get_mut(*p) {
                Some(x) => cur = x,
                None => return false,
            }
        }
        cur.as_mapping_mut()
            .and_then(|m| m.remove(path[path.len() - 1]))
            .is_some()
    };
    let had_alias = take(&mut big, &["model_aliases", id]);
    let had_model = take(&mut big, &["providers", provider, "models", id]);
    if if added {
        !(had_alias && had_model)
    } else {
        !(had_alias || had_model)
    } {
        return Err(HermesError::Format(
            "config.yaml".into(),
            format!("falta el alias o el modelo {id}"),
        ));
    }
    // Si el proveedor no tenía «models:» y se le añadió para este modelo, sobra.
    if big["providers"][provider]["models"]
        .as_mapping()
        .is_some_and(|m| m.is_empty())
        && small["providers"]
            .get(provider)
            .is_some_and(|p| p.get("models").is_none())
        && let Some(p) = big
            .get_mut("providers")
            .and_then(|p| p.get_mut(provider))
            .and_then(|p| p.as_mapping_mut())
    {
        p.remove("models");
    }
    // «models:» sin hijos se lee como nulo: es lo mismo que vacío.
    if big["providers"][provider]["models"]
        .as_mapping()
        .is_some_and(|m| m.is_empty())
        && small["providers"]
            .get(provider)
            .is_some_and(|p| p["models"].is_null())
        && let Some(m) = big
            .get_mut("providers")
            .and_then(|p| p.get_mut(provider))
            .and_then(|p| p.get_mut("models"))
    {
        *m = serde_yaml::Value::Null;
    }
    // Si el proveedor se creó para este modelo (Strata), su bloque también sobra.
    if small["providers"].get(provider).is_none()
        && big["providers"][provider]["models"]
            .as_mapping()
            .is_some_and(|m| m.is_empty())
        && let Some(m) = big.get_mut("providers").and_then(|p| p.as_mapping_mut())
    {
        m.remove(provider);
    }
    // Y si «providers» se creó solo para él (config.yaml sin proveedores).
    if big["providers"].as_mapping().is_some_and(|m| m.is_empty())
        && small.get("providers").is_none()
        && let Some(m) = big.as_mapping_mut()
    {
        m.remove("providers");
    }
    // Si «model_aliases» se creó vacío para este modelo, también sobra.
    if big["model_aliases"]
        .as_mapping()
        .is_some_and(|m| m.is_empty())
        && small.get("model_aliases").is_none()
        && let Some(m) = big.as_mapping_mut()
    {
        m.remove("model_aliases");
    }
    // «model_aliases:» que se queda sin hijos al quitar se lee como nulo.
    if big["model_aliases"]
        .as_mapping()
        .is_some_and(|m| m.is_empty())
        && small.get("model_aliases").is_some_and(|v| v.is_null())
        && let Some(m) = big.get_mut("model_aliases")
    {
        *m = serde_yaml::Value::Null;
    }
    if big != small {
        return Err(HermesError::Format(
            "config.yaml".into(),
            "el cambio tocaría algo más que la entrada de LLMCC".into(),
        ));
    }
    Ok(())
}

/// Añade al final de `providers:` un proveedor `name` (vacío, con una línea de
/// relleno en `models:` que quita [`strip_tmp`] tras añadir el modelo). Si
/// `config.yaml` no tiene `providers:`, la crea al final.
pub(crate) fn add_provider_block(
    before: &str,
    y: &serde_yaml::Value,
    name: &str,
    url: &str,
) -> Result<String> {
    let base_name = name;
    let mut name = name.to_string();
    let mut k = 2;
    while y["providers"].get(name.as_str()).is_some() {
        name = format!("{base_name}-{k}");
        k += 1;
    }
    let nl = eol(before);
    let mut base = before.to_string();
    if find_key(
        &before.lines().collect::<Vec<_>>(),
        0,
        before.lines().count(),
        0,
        "providers",
    )
    .is_none()
    {
        if !base.is_empty() && !base.ends_with('\n') {
            base.push_str(nl);
        }
        base.push_str("providers:");
        base.push_str(nl);
        base.push_str("  __llmcc_tmp_prov__: {}");
        base.push_str(nl);
    }
    let lines: Vec<&str> = base.lines().collect();
    let pr = find_key(&lines, 0, lines.len(), 0, "providers")
        .ok_or_else(|| HermesError::Format("config.yaml".into(), "sin «providers:»".into()))?;
    let pi = child_indent(&lines, pr).max(2);
    let at = block_end(&lines, pr);
    let pad = |n: usize| " ".repeat(n);
    let block = [
        format!("{}{name}:", pad(pi)),
        format!("{}api: {url}", pad(pi + 2)),
        format!("{}discover_models: false", pad(pi + 2)),
        format!("{}request_timeout_seconds: 900", pad(pi + 2)),
        format!("{}models:", pad(pi + 2)),
        format!("{}{}:", pad(pi + 4), yaml_scalar("__llmcc_tmp__")),
    ];
    let mut out: Vec<String> = lines
        .iter()
        .filter(|l| l.trim() != "__llmcc_tmp_prov__: {}")
        .map(|s| s.to_string())
        .collect();
    let at = at.min(out.len());
    for (k, l) in block.into_iter().enumerate() {
        out.insert(at + k, l);
    }
    let mut t = out.join(nl);
    if base.ends_with('\n') {
        t.push_str(nl);
    }
    Ok(t)
}

/// Quita la línea de relleno de [`add_provider_block`].
pub(crate) fn strip_tmp(text: &str) -> String {
    let nl = eol(text);
    let keep: Vec<&str> = text
        .lines()
        .filter(|l| l.trim() != "__llmcc_tmp__:")
        .collect();
    let mut t = keep.join(nl);
    if text.ends_with('\n') {
        t.push_str(nl);
    }
    t
}

/// Plan para añadir `entry` (no escribe nada).
pub fn plan_add(st: &State, entry: &Entry) -> Result<Plan> {
    if st.models.iter().any(|m| m.id == entry.id) {
        return Err(HermesError::Refused(format!(
            "ya hay un modelo «{}» en el router",
            entry.id
        )));
    }
    let router_before = read(&st.paths.router_config)?;
    let profile = profile_json(entry);
    let bad = |m: &str| HermesError::Format("perfiles-ia.json".into(), m.into());
    let r1 = json_insert(&router_before, "modelos", &entry.id, &json_str(&entry.id))
        .ok_or_else(|| bad("sin el objeto «modelos»"))?;
    let router_after = json_insert(&r1, "perfiles", &entry.id, &profile)
        .ok_or_else(|| bad("sin el objeto «perfiles»"))?;
    verify_router(&router_before, &router_after, &entry.id, true)?;

    let mut notes = Vec::new();
    let mut new_provider: Option<String> = None;
    let (yaml_path, yaml_before, yaml_after) = match (&st.paths.hermes_config, &st.provider) {
        (Some(p), Some(prov)) => {
            let before = read(p)?;
            let url = format!("http://127.0.0.1:{}/v1", st.router_port);
            let after = yaml_add(&before, prov, &entry.id, &url, entry.context_length)?;
            verify_yaml(&before, &after, prov, &entry.id, true)?;
            (Some(p.clone()), Some(before), Some(after))
        }
        (Some(p), None) => {
            // Sin proveedor que apunte al router (router nuevo): se crea «ia-llmcc».
            let before = read(p)?;
            let y = yaml_parse(&before)?;
            let url = format!("http://127.0.0.1:{}/v1", st.router_port);
            let with_prov = add_provider_block(&before, &y, "ia-llmcc", &url)?;
            let prov = yaml_parse(&with_prov)?["providers"]
                .as_mapping()
                .and_then(|m| {
                    m.keys()
                        .filter_map(|k| k.as_str())
                        .filter(|k| k.starts_with("ia-llmcc"))
                        .last()
                        .map(String::from)
                })
                .unwrap_or_else(|| "ia-llmcc".into());
            let after = strip_tmp(&yaml_add(
                &with_prov,
                &prov,
                &entry.id,
                &url,
                entry.context_length,
            )?);
            verify_yaml(&before, &after, &prov, &entry.id, true)?;
            notes.push(note(
                "info",
                format!(
                    "Se crea en config.yaml el proveedor «{prov}», que apunta al router ({url})."
                ),
            ));
            new_provider = Some(prov);
            (Some(p.clone()), Some(before), Some(after))
        }
        (None, _) => {
            notes.push(note("warning", "No se encuentra config.yaml de Hermes."));
            (None, None, None)
        }
    };
    Ok(Plan {
        kind: "add".into(),
        id: entry.id.clone(),
        router_diff: diff(&router_before, &router_after, "perfiles-ia.json"),
        provider: yaml_after
            .as_ref()
            .and(st.provider.clone().or(new_provider)),
        yaml_diff: match (&yaml_before, &yaml_after) {
            (Some(b), Some(a)) => diff(b, a, "config.yaml"),
            _ => String::new(),
        },
        router_path: st.paths.router_config.clone(),
        router_before,
        router_after,
        yaml_path,
        yaml_before,
        yaml_after,
        notes,
    })
}

/// Plan para cambiar los argumentos de un modelo que añadió LLMCC (mismo nombre,
/// así que `config.yaml` no cambia).
pub fn plan_update(st: &State, entry: &Entry) -> Result<Plan> {
    let m = st.models.iter().find(|m| m.id == entry.id).ok_or_else(|| {
        HermesError::Refused(format!("no hay ningún modelo «{}» en el router", entry.id))
    })?;
    if !m.managed || m.profile != entry.id {
        return Err(HermesError::Refused(format!(
            "«{}» no lo añadió LLMCC: no se toca",
            entry.id
        )));
    }
    let router_before = read(&st.paths.router_config)?;
    let bad = |m: &str| HermesError::Format("perfiles-ia.json".into(), m.into());
    let r1 = json_remove(&router_before, "perfiles", &entry.id)
        .ok_or_else(|| bad("no se pudo quitar de «perfiles»"))?;
    let router_after = json_insert(&r1, "perfiles", &entry.id, &profile_json(entry))
        .ok_or_else(|| bad("sin el objeto «perfiles»"))?;
    verify_router_update(&router_before, &router_after, &entry.id)?;
    Ok(Plan {
        kind: "update".into(),
        id: entry.id.clone(),
        router_diff: diff(&router_before, &router_after, "perfiles-ia.json"),
        provider: None,
        yaml_diff: String::new(),
        router_path: st.paths.router_config.clone(),
        router_before,
        router_after,
        yaml_path: None,
        yaml_before: None,
        yaml_after: None,
        notes: vec![],
    })
}

/// Una actualización solo cambia `perfiles.<id>` de una entrada de LLMCC.
fn verify_router_update(before: &str, after: &str, id: &str) -> Result<()> {
    let mut b = json_parse(before, "perfiles-ia.json")?;
    let mut a = json_parse(after, "perfiles-ia.json (nuevo)")?;
    let fail = |m: &str| HermesError::Format("perfiles-ia.json".into(), m.into());
    let pb = b["perfiles"]
        .as_object_mut()
        .and_then(|o| o.remove(id))
        .ok_or_else(|| fail("falta la entrada de antes"))?;
    let pa = a["perfiles"]
        .as_object_mut()
        .and_then(|o| o.remove(id))
        .ok_or_else(|| fail("falta la entrada nueva"))?;
    if pb.get("llmcc").is_none() || pa.get("llmcc").is_none() {
        return Err(HermesError::Refused(format!(
            "«{id}» no lo añadió LLMCC: no se toca"
        )));
    }
    if a != b {
        return Err(fail("el cambio tocaría algo más que la entrada de LLMCC"));
    }
    Ok(())
}

/// Plan para quitar un modelo que añadió LLMCC.
pub fn plan_remove(st: &State, id: &str) -> Result<Plan> {
    let m =
        st.models.iter().find(|m| m.id == id).ok_or_else(|| {
            HermesError::Refused(format!("no hay ningún modelo «{id}» en el router"))
        })?;
    if !m.managed {
        return Err(HermesError::Refused(format!(
            "«{id}» no lo añadió LLMCC: no se toca"
        )));
    }
    let router_before = read(&st.paths.router_config)?;
    let bad = |m: &str| HermesError::Format("perfiles-ia.json".into(), m.into());
    let r1 = json_remove(&router_before, "modelos", id)
        .ok_or_else(|| bad("no se pudo quitar de «modelos»"))?;
    let router_after = json_remove(&r1, "perfiles", &m.profile)
        .ok_or_else(|| bad("no se pudo quitar de «perfiles»"))?;
    verify_router(&router_before, &router_after, id, false)?;
    let (yaml_path, yaml_before, yaml_after) = match &st.paths.hermes_config {
        Some(p) if m.in_aliases || m.context_length.is_some() => {
            let before = read(p)?;
            let after = yaml_remove(&before, st.provider.as_deref(), id);
            if let Some(prov) = &st.provider {
                verify_yaml(&before, &after, prov, id, false)?;
            }
            (Some(p.clone()), Some(before), Some(after))
        }
        _ => (None, None, None),
    };
    Ok(Plan {
        kind: "remove".into(),
        id: id.into(),
        router_diff: diff(&router_before, &router_after, "perfiles-ia.json"),
        provider: yaml_after.as_ref().and(st.provider.clone()),
        yaml_diff: match (&yaml_before, &yaml_after) {
            (Some(b), Some(a)) => diff(b, a, "config.yaml"),
            _ => String::new(),
        },
        router_path: st.paths.router_config.clone(),
        router_before,
        router_after,
        yaml_path,
        yaml_before,
        yaml_after,
        notes: vec![],
    })
}

fn backup_path(p: &Path, at: i64) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(format!(".bak-llmcc-{at}"));
    PathBuf::from(s)
}

/// Escribe con un archivo temporal y lo renombra (no deja medio archivo).
fn write_atomic(p: &Path, text: &str) -> Result<()> {
    let mut tmp = p.as_os_str().to_owned();
    tmp.push(".llmcc-tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, text).map_err(|e| io(&tmp, e))?;
    std::fs::rename(&tmp, p).map_err(|e| io(p, e))
}

/// Aplica un plan: comprueba que los archivos siguen como al calcularlo, hace
/// las copias, escribe y lo anota (si hay base de datos).
pub fn apply(plan: &Plan, store: Option<&Store>) -> Result<HermesChange> {
    // El plan puede venir de la interfaz: se vuelve a comprobar que solo toca
    // la entrada de LLMCC y que los archivos no han cambiado.
    if plan.kind.starts_with("strata-") {
        return apply_strata(plan, store);
    }
    let added = match plan.kind.as_str() {
        "add" => true,
        "remove" => false,
        "update" => {
            if !plan.id.starts_with(PREFIX) || plan.yaml_after.is_some() {
                return Err(HermesError::Refused(
                    "una actualización solo cambia el perfil del router".into(),
                ));
            }
            verify_router_update(&plan.router_before, &plan.router_after, &plan.id)?;
            true
        }
        k => {
            return Err(HermesError::Refused(format!(
                "tipo de cambio desconocido: {k}"
            )));
        }
    };
    if !plan.id.starts_with(PREFIX) {
        return Err(HermesError::Refused(format!(
            "«{}» no es un modelo de LLMCC",
            plan.id
        )));
    }
    if plan.kind != "update" {
        verify_router(&plan.router_before, &plan.router_after, &plan.id, added)?;
    }
    if let (Some(b), Some(a)) = (&plan.yaml_before, &plan.yaml_after) {
        let prov = plan.provider.as_deref().ok_or_else(|| {
            HermesError::Refused("el plan no dice qué proveedor de config.yaml toca".into())
        })?;
        if added || b != a {
            verify_yaml(b, a, prov, &plan.id, added)?;
        }
    }
    if read(&plan.router_path)? != plan.router_before {
        return Err(HermesError::Refused(
            "perfiles-ia.json ha cambiado desde que se preparó el cambio: vuelve a prepararlo"
                .into(),
        ));
    }
    if let (Some(p), Some(b)) = (&plan.yaml_path, &plan.yaml_before)
        && &read(p)? != b
    {
        return Err(HermesError::Refused(
            "config.yaml ha cambiado desde que se preparó el cambio: vuelve a prepararlo".into(),
        ));
    }
    let at = now();
    let rb = backup_path(&plan.router_path, at);
    std::fs::write(&rb, &plan.router_before).map_err(|e| io(&rb, e))?;
    let yb = match (&plan.yaml_path, &plan.yaml_before) {
        (Some(p), Some(b)) => {
            let yb = backup_path(p, at);
            std::fs::write(&yb, b).map_err(|e| io(&yb, e))?;
            Some(yb)
        }
        _ => None,
    };
    write_atomic(&plan.router_path, &plan.router_after)?;
    if let (Some(p), Some(a)) = (&plan.yaml_path, &plan.yaml_after)
        && let Err(e) = write_atomic(p, a)
    {
        // Sin el YAML no se deja el router a medias.
        let _ = write_atomic(&plan.router_path, &plan.router_before);
        return Err(e);
    }
    let mut c = HermesChange {
        id: 0,
        at,
        kind: plan.kind.clone(),
        model_id: plan.id.clone(),
        router_path: plan.router_path.display().to_string(),
        router_backup: rb.display().to_string(),
        router_after: sha256(&plan.router_after),
        yaml_path: plan.yaml_path.as_ref().map(|p| p.display().to_string()),
        yaml_backup: yb.map(|p| p.display().to_string()),
        yaml_after: plan.yaml_after.as_deref().map(sha256),
        undone_at: None,
    };
    if let Some(s) = store {
        c.id = s
            .add_hermes_change(&c)
            .map_err(|e| HermesError::Io(e.to_string()))?;
    }
    Ok(c)
}

// ---------------------------------------------------------------------------
// Strata en Hermes: un alias de `config.yaml` que apunta al servidor de Strata
// (no pasa por el router: Strata ya es un servidor OpenAI). En el plan,
// `router_*` es `config.yaml` (el único archivo que se toca).

/// Prefijo de los alias de Strata que añade LLMCC.
pub const STRATA_PREFIX: &str = "llmcc-strata-";

/// Alias de Strata en `config.yaml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StrataAlias {
    pub id: String,
    pub base_url: String,
    pub context_length: Option<u64>,
    /// Lo añadió LLMCC (se puede quitar desde aquí).
    pub managed: bool,
}

/// Id del alias: `llmcc-strata-<modelo>-<ctx>k`.
pub fn strata_alias_id(model: &str, ctx: u32) -> String {
    entry_id(model, ctx).replacen(PREFIX, STRATA_PREFIX, 1)
}

fn strata_base_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/v1")
}

/// Alias que apuntan a un servidor de Strata (los de LLMCC y los que ya hubiera,
/// p. ej. `strata-qwen36`), con su contexto si está declarado.
pub fn strata_aliases(config: &Path) -> Result<Vec<StrataAlias>> {
    let y = yaml_parse(&read(config)?)?;
    let mut out = Vec::new();
    let Some(al) = y["model_aliases"].as_mapping() else {
        return Ok(out);
    };
    for (k, v) in al {
        let Some(id) = k.as_str() else { continue };
        let url = v["base_url"].as_str().unwrap_or("");
        let managed = id.starts_with(STRATA_PREFIX);
        if !(managed || id.contains("strata")) {
            continue;
        }
        let ctx = y["providers"].as_mapping().and_then(|ps| {
            ps.values()
                .find_map(|p| p["models"][id]["context_length"].as_u64())
        });
        out.push(StrataAlias {
            id: id.into(),
            base_url: url.into(),
            context_length: ctx,
            managed,
        });
    }
    Ok(out)
}

/// Proveedor donde va el `context_length`: el que apunta a ese puerto, si no
/// `ia-strata`; `None` si hay que crearlo.
fn strata_provider(y: &serde_yaml::Value, base_url: &str) -> Option<String> {
    let ps = y["providers"].as_mapping()?;
    ps.iter()
        .find(|(_, p)| p["api"].as_str().map(|a| a.trim_end_matches('/')) == Some(base_url))
        .or_else(|| ps.iter().find(|(k, _)| k.as_str() == Some("ia-strata")))
        .and_then(|(k, _)| k.as_str().map(String::from))
}

/// Plan para dar de alta en Hermes el modelo que sirve Strata en `port`.
pub fn strata_plan_add(config: &Path, model: &str, port: u16, ctx: u32) -> Result<Plan> {
    let id = strata_alias_id(model, ctx);
    let before = read(config)?;
    let y = yaml_parse(&before)?;
    if y["model_aliases"].get(id.as_str()).is_some() {
        return Err(HermesError::Refused(format!(
            "ya hay un alias «{id}» en config.yaml"
        )));
    }
    let url = strata_base_url(port);
    let mut notes = Vec::new();
    let (with_prov, prov) = match strata_provider(&y, &url) {
        Some(p) => (before.clone(), p),
        None => {
            notes.push(note(
                "info",
                "Se crea el proveedor «ia-strata» en config.yaml.",
            ));
            (
                add_provider_block(&before, &y, "ia-strata", &url)?,
                "ia-strata".to_string(),
            )
        }
    };
    let mut after = yaml_add(&with_prov, &prov, &id, &url, ctx)?;
    if with_prov != before {
        after = strip_tmp(&after);
    }
    verify_yaml(&before, &after, &prov, &id, true)?;
    if ctx < HERMES_MIN_CTX {
        notes.push(note(
            "warning",
            "Hermes pide 64K de contexto o más: con menos, puede rechazar el modelo. Arranca Strata con 64K o 128K.",
        ));
    }
    Ok(Plan {
        kind: "strata-add".into(),
        id: id.clone(),
        router_diff: diff(&before, &after, "config.yaml"),
        router_path: config.to_path_buf(),
        router_before: before,
        router_after: after,
        yaml_path: None,
        yaml_before: None,
        yaml_after: None,
        yaml_diff: String::new(),
        provider: Some(prov),
        notes,
    })
}

/// Plan para quitar un alias de Strata que añadió LLMCC.
pub fn strata_plan_remove(config: &Path, id: &str) -> Result<Plan> {
    if !id.starts_with(STRATA_PREFIX) {
        return Err(HermesError::Refused(format!(
            "«{id}» no lo añadió LLMCC: no se toca"
        )));
    }
    let before = read(config)?;
    let y = yaml_parse(&before)?;
    let prov = y["providers"]
        .as_mapping()
        .and_then(|ps| ps.iter().find(|(_, p)| p["models"].get(id).is_some()))
        .and_then(|(k, _)| k.as_str().map(String::from));
    let after = yaml_remove(&before, prov.as_deref(), id);
    if after == before {
        return Err(HermesError::Refused(format!(
            "no hay ningún alias «{id}» en config.yaml"
        )));
    }
    verify_yaml(&before, &after, prov.as_deref().unwrap_or(""), id, false)?;
    Ok(Plan {
        kind: "strata-remove".into(),
        id: id.into(),
        router_diff: diff(&before, &after, "config.yaml"),
        router_path: config.to_path_buf(),
        router_before: before,
        router_after: after,
        yaml_path: None,
        yaml_before: None,
        yaml_after: None,
        yaml_diff: String::new(),
        provider: prov,
        notes: vec![],
    })
}

fn apply_strata(plan: &Plan, store: Option<&Store>) -> Result<HermesChange> {
    let added = match plan.kind.as_str() {
        "strata-add" => true,
        "strata-remove" => false,
        k => {
            return Err(HermesError::Refused(format!(
                "tipo de cambio desconocido: {k}"
            )));
        }
    };
    if !plan.id.starts_with(STRATA_PREFIX) || plan.yaml_path.is_some() {
        return Err(HermesError::Refused(format!(
            "«{}» no es un alias de Strata de LLMCC",
            plan.id
        )));
    }
    let is_config = plan
        .router_path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("config.yaml"));
    if !is_config {
        return Err(HermesError::Refused(
            "un cambio de Strata solo toca config.yaml".into(),
        ));
    }
    let prov = plan.provider.as_deref().unwrap_or("");
    verify_yaml(
        &plan.router_before,
        &plan.router_after,
        prov,
        &plan.id,
        added,
    )?;
    if read(&plan.router_path)? != plan.router_before {
        return Err(HermesError::Refused(
            "config.yaml ha cambiado desde que se preparó el cambio: vuelve a prepararlo".into(),
        ));
    }
    let at = now();
    let bak = backup_path(&plan.router_path, at);
    std::fs::write(&bak, &plan.router_before).map_err(|e| io(&bak, e))?;
    write_atomic(&plan.router_path, &plan.router_after)?;
    let mut c = HermesChange {
        id: 0,
        at,
        kind: plan.kind.clone(),
        model_id: plan.id.clone(),
        router_path: plan.router_path.display().to_string(),
        router_backup: bak.display().to_string(),
        router_after: sha256(&plan.router_after),
        yaml_path: None,
        yaml_backup: None,
        yaml_after: None,
        undone_at: None,
    };
    if let Some(s) = store {
        c.id = s
            .add_hermes_change(&c)
            .map_err(|e| HermesError::Io(e.to_string()))?;
    }
    Ok(c)
}

/// Deshace un cambio: devuelve las copias, solo si los archivos siguen tal como
/// los dejó LLMCC.
pub fn undo(c: &HermesChange, store: Option<&Store>) -> Result<()> {
    if c.undone_at.is_some() {
        return Err(HermesError::Refused("ese cambio ya se deshizo".into()));
    }
    let rp = PathBuf::from(&c.router_path);
    if sha256(&read(&rp)?) != c.router_after {
        return Err(HermesError::Refused(
            "perfiles-ia.json ha cambiado después (¿otro cambio o una edición a mano?): deshaz antes los cambios posteriores o quítalo con «Quitar»".into(),
        ));
    }
    if let (Some(p), Some(h)) = (&c.yaml_path, &c.yaml_after)
        && sha256(&read(Path::new(p))?) != *h
    {
        return Err(HermesError::Refused(
            "config.yaml ha cambiado después: no se deshace para no perder esos cambios".into(),
        ));
    }
    let rb = read(Path::new(&c.router_backup))?;
    let yb = match &c.yaml_backup {
        Some(b) => Some(read(Path::new(b))?),
        None => None,
    };
    write_atomic(&rp, &rb)?;
    if let (Some(p), Some(t)) = (&c.yaml_path, yb) {
        write_atomic(Path::new(p), &t)?;
    }
    if let Some(s) = store {
        s.set_hermes_undone(c.id)
            .map_err(|e| HermesError::Io(e.to_string()))?;
    }
    Ok(())
}

/// ¿Responde el router? (lista de `/v1/models`).
pub async fn router_models(port: u16) -> Option<Vec<String>> {
    let url = format!("http://127.0.0.1:{port}/v1/models");
    let r = crate::http_client()
        .get(url)
        .timeout(std::time::Duration::from_secs(3))
        .send()
        .await
        .ok()?;
    let v: serde_json::Value = r.json().await.ok()?;
    Some(
        v["data"]
            .as_array()?
            .iter()
            .filter_map(|m| m["id"].as_str().map(String::from))
            .collect(),
    )
}

/// Contexto útil en Hermes: el configurado menos lo que ocupan su prompt de
/// sistema y sus tools en el primer turno.
pub fn usable_ctx(ctx: u32, overhead: u32) -> u32 {
    ctx.saturating_sub(overhead)
}

#[cfg(test)]
mod strata_tests {
    use super::*;

    const CFG: &str = "model:\n  default: x\nmodel_aliases:\n  local-a:\n    model: local-a\n    provider: custom\n    base_url: http://127.0.0.1:8080/v1\nproviders:\n  ia-local:\n    api: http://127.0.0.1:8080/v1\n    models:\n      local-a:\n        context_length: 65536\nother: 1\n";

    fn tmp(name: &str, text: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("llmcc-strata-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("config.yaml");
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn add_creates_provider_and_alias_then_undo() {
        let p = tmp("add", CFG);
        let plan = strata_plan_add(&p, "qwen4-35b-a3b-ud-iq4_xs", 8090, 65536).unwrap();
        assert_eq!(plan.provider.as_deref(), Some("ia-strata"));
        assert!(
            plan.router_after
                .contains("base_url: http://127.0.0.1:8090/v1")
        );
        assert!(!plan.router_after.contains("__llmcc_tmp__"));
        let y: serde_yaml::Value = serde_yaml::from_str(&plan.router_after).unwrap();
        assert_eq!(
            y["providers"]["ia-strata"]["models"][plan.id.as_str()]["context_length"].as_u64(),
            Some(65536)
        );
        assert_eq!(y["other"].as_u64(), Some(1));
        let c = apply(&plan, None).unwrap();
        let list = strata_aliases(&p).unwrap();
        assert!(
            list.iter()
                .any(|a| a.id == plan.id && a.managed && a.context_length == Some(65536))
        );
        // deshacer el alta devuelve el original
        undo(&c, None).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), CFG);
        // y quitarlo deja config.yaml sin el alias
        apply(&plan, None).unwrap();
        let rm = strata_plan_remove(&p, &plan.id).unwrap();
        apply(&rm, None).unwrap();
        let back = std::fs::read_to_string(&p).unwrap();
        let yb: serde_yaml::Value = serde_yaml::from_str(&back).unwrap();
        assert!(yb["model_aliases"].get(plan.id.as_str()).is_none());
        assert!(yb["model_aliases"].get("local-a").is_some());
    }

    #[test]
    fn add_reuses_provider_on_port() {
        let cfg = CFG.replace("other: 1\n", "") + "";
        let cfg = cfg.replace("providers:\n", "providers:\n  ia-strata:\n    api: http://127.0.0.1:8090/v1\n    models:\n      strata-qwen36:\n        context_length: 32768\n");
        let p = tmp("reuse", &cfg);
        let plan = strata_plan_add(&p, "Qwen4 35B", 8090, 131072).unwrap();
        assert_eq!(plan.provider.as_deref(), Some("ia-strata"));
        assert!(plan.id.starts_with(STRATA_PREFIX) && plan.id.ends_with("-128k"));
        assert!(strata_plan_remove(&p, "local-a").is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::entry_id as eid;

    #[test]
    fn entry_id_legible() {
        assert_eq!(
            eid("Gemma-4 12B IT (smart Q4_0, QAT-lossless)", 65536),
            "llmcc-gemma-4-12b-it-64k"
        );
        assert_eq!(eid("LFM3 1.7B", 65536), "llmcc-lfm3-1.7b-64k");
        let largo = eid("Qwen3.8 27B GSQ RCO Instruct Thinking Extended", 32768);
        assert!(
            largo.len() <= "llmcc-".len() + 28 + 4 && !largo.contains("--"),
            "{largo}"
        );
    }

    use super::*;

    const ROUTER: &str = r#"{
  "_nota": "x",
  "activo": "14b",
  "puerto_router": 8080,
  "puerto_llama": 8081,
  "modelos": {
    "local-14b": "14b"
  },
  "perfiles": {
    "14b": {
      "descripcion": "Qwen",
      "modelo": "C:\\AI\\models\\q.gguf",
      "args": [
        "-c",
        "65536"
      ]
    }
  },
  "comun": [
    "-ngl",
    "999",
    "-fa",
    "on",
    "-ub",
    "2048",
    "-np",
    "1",
    "--jinja"
  ]
}
"#;

    const YAML: &str = "model:\n  provider: auto\n# comentario\nmodel_aliases:\n  local-14b:\n    model: local-14b\n    provider: custom\n    base_url: http://127.0.0.1:8080/v1\n  otro:\n    model: x\nproviders:\n  ia-local:\n    api: http://127.0.0.1:8080/v1\n    discover_models: false\n    models:\n      local-14b:\n        context_length: 65536\n  ia-otro:\n    api: http://127.0.0.1:18445/v1\n    models:\n      q4:\n        context_length: 98304\nonboarding:\n  seen: true\n";

    fn setup() -> (tempfile::TempDir, Paths) {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("perfiles-ia.json"), ROUTER).unwrap();
        std::fs::write(
            d.path().join("ia-router.py"),
            "BASE = r\"D:\\AI\"\nENG = r\"C:\\AI\\engines\\b12701-vulkan\"\n",
        )
        .unwrap();
        std::fs::write(d.path().join("config.yaml"), YAML).unwrap();
        let p = Paths::in_dir(d.path(), Some(d.path().join("config.yaml"))).unwrap();
        (d, p)
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// Gemma 4 a 128K con KV f32 llegó al router y se desbordó a memoria
    /// compartida. Ahora: KV a f16, el mmproj cuenta y la VRAM del modelo que el
    /// router tiene cargado se da por liberada.
    #[test]
    fn prepare_fixes_f32_kv_and_counts_mmproj_and_loaded_model() {
        const MIB: u64 = 1024 * 1024;
        const GIB: u64 = 1024 * MIB;
        let (d, p) = setup();
        let mut st = state(&p).unwrap();
        let m = crate::ModelInfo {
            architecture: "llama".into(),
            name: Some("Prueba 12B".into()),
            n_layer: 8,
            n_embd: 1024,
            n_head: vec![16; 8],
            n_head_kv: vec![2; 8],
            context_length: Some(131_072),
            has_chat_template: true,
            has_output_tensor: true,
            split_count: 1,
            files: vec![d.path().join("m.gguf")],
            weights: crate::gguf::WeightBreakdown {
                per_layer_dense: vec![256 * MIB; 8],
                per_layer_experts: vec![0; 8],
                total: 2048 * MIB,
                ..Default::default()
            },
            file_size_bytes: 2048 * MIB,
            ..Default::default()
        };
        let mmproj = d.path().join("mmproj.gguf");
        std::fs::write(&mmproj, vec![0u8; 4 * MIB as usize]).unwrap();
        let params = crate::EstimateParams {
            n_ctx: 131_072,
            cache_type_k: crate::ggml::CacheType::F32,
            cache_type_v: crate::ggml::CacheType::F32,
            gpu_layers: crate::GpuLayers::All,
            ..Default::default()
        };
        let budget = crate::Budget {
            ram_total: 32 * GIB,
            ram_available: 16 * GIB,
            vram_total: Some(16 * GIB),
            vram_available: Some(GIB),
            unified_memory: false,
        };
        let assume = crate::Assumptions::default();
        let opts = crate::params::Options::new();
        let run = |st: &State| {
            prepare(
                st,
                "Prueba 12B",
                &m.files[0],
                &m,
                &params,
                &opts,
                Some(&mmproj),
                None,
                &budget,
                &assume,
                true,
                None,
            )
            .unwrap()
        };
        // Sin modelo cargado y con 1 GiB libre no cabe.
        let r = run(&st);
        assert!(!r.fits);
        // El router tiene cargado otro modelo con 12 GiB (y desbordando): se libera al cambiar.
        st.loaded = Some(Loaded {
            profile: "otro".into(),
            pid: 1,
            dedicated: 12 * GIB,
            shared: 3 * GIB,
            gpu_free: Some(GIB),
            spill: true,
        });
        let r = run(&st);
        assert!(r.fits, "{:?}", r.assessment.summary);
        let args = r.entry.args.join(" ");
        assert!(!args.contains("f32"), "{args}");
        assert!(r.notes.iter().any(|n| n.text.contains("f32")));
        assert!(
            r.notes
                .iter()
                .any(|n| n.text.contains("memoria compartida"))
        );
        assert!(r.estimate.notes.iter().any(|n| n.contains("mmproj")));
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "usa rutas o programas de Windows")]
    fn reads_router_and_hermes() {
        let (_d, p) = setup();
        let st = state(&p).unwrap();
        assert_eq!(
            st.engine.as_deref(),
            Some(Path::new(r"C:\AI\engines\b12701-vulkan\llama-server.exe"))
        );
        assert_eq!(st.provider.as_deref(), Some("ia-local"));
        assert_eq!(st.models.len(), 1);
        let m = &st.models[0];
        assert_eq!(m.ctx, Some(65536));
        assert_eq!(m.context_length, Some(65536));
        assert!(m.in_aliases && !m.managed);
    }

    #[test]
    fn entry_drops_router_flags_and_flags_conflicts() {
        let launch = s(&[
            "--model",
            "m.gguf",
            "--host",
            "127.0.0.1",
            "--port",
            "18500",
            "--ctx-size",
            "65536",
            "--n-gpu-layers",
            "999",
            "--flash-attn",
            "on",
            "--cache-type-k",
            "q8_0",
            "--ubatch-size",
            "512",
            "--parallel",
            "1",
            "--temp",
            "0.7",
            "--fit",
            "off",
        ]);
        let common = s(&[
            "-ngl", "999", "-fa", "on", "-ub", "2048", "-np", "1", "--jinja",
        ]);
        let flags: std::collections::BTreeSet<String> = [
            "--ctx-size",
            "--cache-type-k",
            "--temp",
            "--n-gpu-layers",
            "--ubatch-size",
            "--flash-attn",
            "--parallel",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let (e, notes) = build_entry(
            "LFM3 1.7B",
            Path::new("m.gguf"),
            &launch,
            &common,
            Some(&flags),
            None,
        );
        assert_eq!(e.id, "llmcc-lfm3-1.7b-64k");
        assert_eq!(
            e.args,
            s(&[
                "--ctx-size",
                "65536",
                "--cache-type-k",
                "q8_0",
                "--temp",
                "0.7"
            ])
        );
        assert_eq!(e.context_length, 65536);
        // -ub 512 lo pisa el router; --fit no existe en su motor.
        assert!(notes.iter().any(|n| n.text.contains("--ubatch-size 2048")));
        assert!(notes.iter().any(|n| n.text.contains("--fit")));
        // Con -ngl parcial, error: el router fuerza 999.
        let partial = s(&["--ctx-size", "65536", "--n-gpu-layers", "20"]);
        let (_, n2) = build_entry("x", Path::new("m"), &partial, &common, None, None);
        assert!(n2.iter().any(|n| n.severity == "error"));
    }

    /// Router nuevo creado por LLMCC y un config.yaml sin proveedor para él (o
    /// sin «providers:»): «Enviar a Hermes» crea «ia-llmcc» y el alias; deshacer
    /// deja los archivos como estaban.
    #[test]
    fn router_created_by_llmcc_gets_its_provider() {
        for yaml in [
            "model:\n  provider: auto\nproviders:\n  ia-otro:\n    api: http://127.0.0.1:18445/v1\n    models:\n      q4:\n        context_length: 98304\n",
            "model:\n  provider: auto\n",
        ] {
            let d = tempfile::tempdir().unwrap();
            crate::router::create(d.path(), Path::new(r"C:\x\llama-server.exe"), 8095, 8096)
                .unwrap();
            std::fs::write(d.path().join("config.yaml"), yaml).unwrap();
            let p = Paths::in_dir(d.path(), Some(d.path().join("config.yaml"))).unwrap();
            let st = state(&p).unwrap();
            assert_eq!(st.engine, Some(PathBuf::from(r"C:\x\llama-server.exe")));
            assert_eq!((st.router_port, st.provider.clone()), (8095, None));
            let (e, _) = build_entry(
                "LFM3",
                Path::new(r"C:\m\LFM3.gguf"),
                &s(&["--ctx-size", "65536"]),
                &st.common,
                None,
                None,
            );
            let plan = plan_add(&st, &e).unwrap();
            assert_eq!(plan.provider.as_deref(), Some("ia-llmcc"));
            let ch = apply(&plan, None).unwrap();
            let st2 = state(&p).unwrap();
            assert_eq!(st2.provider.as_deref(), Some("ia-llmcc"));
            let m = st2.models.iter().find(|m| m.id == e.id).unwrap();
            assert!(m.managed && m.in_aliases && m.context_length == Some(65536));
            let y: serde_yaml::Value = serde_yaml::from_str(
                &std::fs::read_to_string(d.path().join("config.yaml")).unwrap(),
            )
            .unwrap();
            assert_eq!(
                y["providers"]["ia-llmcc"]["api"].as_str(),
                Some("http://127.0.0.1:8095/v1")
            );
            assert!(y["providers"].get("__llmcc_tmp_prov__").is_none());
            undo(&ch, None).unwrap();
            assert_eq!(
                std::fs::read_to_string(d.path().join("config.yaml")).unwrap(),
                yaml
            );
        }
    }

    /// El proveedor que apunta al router existe pero no tiene «models:» (hecho
    /// a mano, como «qwen4-local»): se le añade y deshacer deja los bytes igual.
    #[test]
    fn provider_without_models_gets_one() {
        let yaml = "model:\n  provider: qwen4-local\nproviders:\n  qwen4-local:\n    api: http://127.0.0.1:8095/v1\n    discover_models: true\n  otro:\n    api: http://x/v1\n";
        let d = tempfile::tempdir().unwrap();
        crate::router::create(d.path(), Path::new(r"C:\x\llama-server.exe"), 8095, 8096).unwrap();
        std::fs::write(d.path().join("config.yaml"), yaml).unwrap();
        let p = Paths::in_dir(d.path(), Some(d.path().join("config.yaml"))).unwrap();
        let st = state(&p).unwrap();
        assert_eq!(st.provider.as_deref(), Some("qwen4-local"));
        let (e, _) = build_entry(
            "Inkling-2-Mini",
            Path::new(r"C:\m\I.gguf"),
            &s(&["--ctx-size", "69632"]),
            &st.common,
            None,
            None,
        );
        let plan = plan_add(&st, &e).unwrap();
        let ch = apply(&plan, None).unwrap();
        let y: serde_yaml::Value =
            serde_yaml::from_str(&std::fs::read_to_string(d.path().join("config.yaml")).unwrap())
                .unwrap();
        assert_eq!(
            y["providers"]["qwen4-local"]["models"][e.id.as_str()]["context_length"].as_u64(),
            Some(69632)
        );
        assert_eq!(
            y["providers"]["qwen4-local"]["discover_models"].as_bool(),
            Some(true)
        );
        assert_eq!(y["providers"]["otro"]["api"].as_str(), Some("http://x/v1"));
        let st2 = state(&p).unwrap();
        let rm = plan_remove(&st2, &e.id).unwrap();
        assert!(rm.yaml_after.is_some());
        undo(&ch, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(d.path().join("config.yaml")).unwrap(),
            yaml
        );
    }

    #[test]
    fn add_then_remove_and_undo_restore_exact_bytes() {
        let (_d, p) = setup();
        let st = state(&p).unwrap();
        let (e, _) = build_entry(
            "LFM3",
            Path::new(r"C:\AI\models\LFM3.gguf"),
            &s(&["--ctx-size", "65536", "--cache-type-k", "q8_0"]),
            &st.common,
            None,
            Some("Agente 64K"),
        );
        let plan = plan_add(&st, &e).unwrap();
        assert!(
            plan.router_diff
                .contains("+    \"llmcc-lfm3-64k\": \"llmcc-lfm3-64k\""),
            "{}",
            plan.router_diff
        );
        assert!(
            plan.yaml_diff.contains("+      llmcc-lfm3-64k:"),
            "{}",
            plan.yaml_diff
        );
        let ch = apply(&plan, None).unwrap();
        // Lo nuevo se lee como gestionado por LLMCC, con su contexto en Hermes.
        let st2 = state(&p).unwrap();
        let m = st2.models.iter().find(|m| m.id == e.id).unwrap();
        assert!(m.managed && m.in_aliases);
        assert_eq!(m.context_length, Some(65536));
        // Lo del usuario sigue igual y en su sitio (texto).
        let y = std::fs::read_to_string(p.hermes_config.as_ref().unwrap()).unwrap();
        assert!(
            y.starts_with("model:\n  provider: auto\n# comentario\nmodel_aliases:\n  local-14b:")
        );
        assert!(y.contains("  ia-otro:\n    api: http://127.0.0.1:18445/v1"));
        // Quitar deja el contenido igual que antes (semánticamente y en texto).
        let rm = plan_remove(&st2, &e.id).unwrap();
        assert_eq!(rm.router_after, ROUTER);
        assert_eq!(rm.yaml_after.as_deref(), Some(YAML));
        // Deshacer devuelve los bytes exactos.
        undo(&ch, None).unwrap();
        assert_eq!(std::fs::read_to_string(&p.router_config).unwrap(), ROUTER);
        assert_eq!(
            std::fs::read_to_string(p.hermes_config.as_ref().unwrap()).unwrap(),
            YAML
        );
    }

    /// Corregir una entrada de LLMCC (p. ej. KV f32 → f16) sin tocar nada más; se deshace.
    #[test]
    #[cfg_attr(not(windows), ignore = "usa rutas o programas de Windows")]
    fn load_errors_from_router_logs() {
        // Dos arranques: el primero falló, el último también (Qwen4 con b12701).
        let log = "\
0.00.116 I srv    load_model: loading model 'C:/m/q.gguf'
0.00.233 E llama_model_load: error loading model: error loading model vocabulary: unknown pre-tokenizer type: 'qwen4'
0.00.234 E srv  server_run_i: exiting due to model loading error
0.00.110 I srv    load_model: loading model 'C:/m/q.gguf'
0.00.232 E llama_model_load: error loading model: error loading model vocabulary: unknown pre-tokenizer type: 'qwen4'
";
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("llama-x.log");
        std::fs::write(&f, log).unwrap();
        let e = last_load_error(&f).unwrap();
        assert_eq!(
            e,
            "error loading model vocabulary: unknown pre-tokenizer type: 'qwen4'"
        );
        let x = explain_load_error(
            &e,
            Some(Path::new(r"C:\AI\engines\b12701-vulkan\llama-server.exe")),
        );
        assert!(
            x.contains("b12701-vulkan") && x.contains("No es la VRAM"),
            "{x}"
        );
        // Si el último arranque fue bien, no hay error.
        std::fs::write(&f, format!("{log}0.1 I srv    load_model: loading model 'C:/m/g.gguf'\n0.2 I load_tensors: offloaded 49/49 layers to GPU\n")).unwrap();
        assert_eq!(last_load_error(&f), None);
    }

    /// Con motores reales: uno antiguo que no carga el modelo y uno nuevo que sí.
    /// `LLMCC_PROBE_MODEL=… LLMCC_PROBE_OLD=… LLMCC_PROBE_NEW=… cargo test -p llmcc-core engine_probe -- --ignored`
    #[test]
    #[ignore]
    fn engine_probe_real_qwen4() {
        let var = |k: &str| {
            std::env::var_os(k)
                .map(std::path::PathBuf::from)
                .unwrap_or_default()
        };
        let (model, old, new) = (
            var("LLMCC_PROBE_MODEL"),
            var("LLMCC_PROBE_OLD"),
            var("LLMCC_PROBE_NEW"),
        );
        let (model, old, new) = (model.as_path(), old.as_path(), new.as_path());
        if !model.is_file() || !old.is_file() || !new.is_file() {
            return;
        }
        let t = std::time::Instant::now();
        let e = probe_engine(old, model).expect("decide").unwrap_err();
        assert!(e.contains("qwen4"), "{e}");
        assert_eq!(probe_engine(new, model), Some(Ok(())));
        assert!(t.elapsed().as_secs() < 30, "{:?}", t.elapsed());
    }

    #[test]
    fn session_breakdown_splits_prompt_and_tools() {
        let sys = format!(
            "Soy tu asistente.\n## Estilo\nbreve\n## Skills\n<available_skills>a, b</available_skills>\n{bar}\nMEMORY [x]\n{bar}\nnotas privadas\n{bar}\nUSER PROFILE\n{bar}\nusuario\n# Hermes runtime environment\nHost: Windows",
            bar = "══════"
        );
        let tool = |n: &str| serde_json::json!({"type": "function", "function": {"name": n, "description": "d", "parameters": {}}});
        let body = serde_json::json!({
            "messages": [{"role": "system", "content": sys}, {"role": "user", "content": "hola"}],
            "tools": [tool("kanban_a"), tool("kanban_b"), tool("kanban_c"), tool("terminal")],
        });
        let b = breakdown_from_request(&body, Some("Soy tu asistente."), 1000).unwrap();
        let names: Vec<&str> = b.parts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names[..5],
            [
                "Personalidad (SOUL.md)",
                "Instrucciones y estilo",
                "Índice de skills",
                "Memorias (MEMORY.md y USER.md)",
                "Entorno de Hermes (sistema, carpetas)"
            ]
        );
        assert!(
            names.contains(&"Tools kanban_* (3)") && names.contains(&"Tool terminal"),
            "{names:?}"
        );
        assert_eq!(b.tools, 4);
        let sum: u32 = b.parts.iter().map(|p| p.tokens).sum();
        assert!((995..=1000).contains(&sum), "{sum}");
        // Nada del texto de las memorias en el resultado.
        assert!(
            !serde_json::to_string(&b)
                .unwrap()
                .contains("notas privadas")
        );
    }

    /// Con el volcado real de Hermes de este PC (si existe).
    #[test]
    fn session_breakdown_real() {
        let Some(p) = Paths::detect(None) else { return };
        let Some(b) = session_breakdown(&p, 17234) else {
            return;
        };
        assert!(b.tools > 0 && b.parts.len() > 4, "{b:?}");
        for x in &b.parts {
            println!("{:>6} tok  {:>6} car  {}", x.tokens, x.chars, x.name);
        }
    }

    #[test]
    fn spill_needs_full_vram_not_just_shared() {
        const GIB: u64 = 1 << 30;
        let l = |shared: u64, free: Option<u64>| Loaded {
            profile: "x".into(),
            pid: 1,
            dedicated: 11 * GIB,
            shared,
            gpu_free: free,
            spill: false,
        };
        // Gemma 4 12B, 128K, KV f32: 3,9 GiB compartidos, 0,9 libres, 13 tok/s.
        assert!(l(39 * GIB / 10, Some(9 * GIB / 10)).spills());
        // La misma en f16: 1,9 GiB compartidos, 2,4 libres, 62-72 tok/s.
        assert!(!l(19 * GIB / 10, Some(24 * GIB / 10)).spills());
        assert!(!l(GIB / 4, Some(0)).spills());
        assert!(l(2 * GIB, None).spills());
    }

    #[test]
    fn update_changes_only_llmcc_profile_and_undoes() {
        let (_d, p) = setup();
        let st = state(&p).unwrap();
        let entry = |kv: &str| {
            build_entry(
                "Gemma",
                Path::new(r"C:\AI\models\g.gguf"),
                &s(&[
                    "--ctx-size",
                    "131072",
                    "--cache-type-k",
                    kv,
                    "--cache-type-v",
                    kv,
                ]),
                &st.common,
                None,
                None,
            )
            .0
        };
        let bad = entry("f32");
        apply(&plan_add(&st, &bad).unwrap(), None).unwrap();
        let st2 = state(&p).unwrap();
        let after_add = std::fs::read_to_string(&p.router_config).unwrap();
        let good = entry("f16");
        assert_eq!(good.id, bad.id);
        assert!(plan_add(&st2, &good).is_err());
        let plan = plan_update(&st2, &good).unwrap();
        assert!(
            plan.router_diff.contains("-        \"f32\"")
                && plan.router_diff.contains("+        \"f16\""),
            "{}",
            plan.router_diff
        );
        assert!(plan.yaml_after.is_none());
        let ch = apply(&plan, None).unwrap();
        let now = std::fs::read_to_string(&p.router_config).unwrap();
        assert!(now.contains("\"f16\"") && !now.contains("\"f32\""));
        // Las entradas del usuario no se pueden «actualizar».
        let mut user = good.clone();
        user.id = st2.models.iter().find(|m| !m.managed).unwrap().id.clone();
        assert!(plan_update(&st2, &user).is_err());
        // Un plan de actualización manipulado para tocar otra cosa se rechaza.
        let mut evil = plan_update(&state(&p).unwrap(), &bad).unwrap();
        evil.router_after = evil.router_after.replace("\"comun\"", "\"comun2\"");
        assert!(apply(&evil, None).is_err());
        undo(&ch, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(&p.router_config).unwrap(),
            after_add
        );
    }

    #[test]
    fn refuses_user_entries_and_stale_files() {
        let (_d, p) = setup();
        let st = state(&p).unwrap();
        assert!(matches!(
            plan_remove(&st, "local-14b"),
            Err(HermesError::Refused(_))
        ));
        let (e, _) = build_entry(
            "A",
            Path::new("a.gguf"),
            &s(&["--ctx-size", "65536"]),
            &st.common,
            None,
            None,
        );
        let plan = plan_add(&st, &e).unwrap();
        // Alguien edita el archivo entre preparar y aplicar: no se escribe.
        std::fs::write(&p.router_config, ROUTER.replace("\"x\"", "\"y\"")).unwrap();
        assert!(matches!(apply(&plan, None), Err(HermesError::Refused(_))));
    }

    #[test]
    fn apply_refuses_tampered_plan() {
        let (_d, p) = setup();
        let st = state(&p).unwrap();
        let (e, _) = build_entry(
            "A",
            Path::new("a.gguf"),
            &s(&["--ctx-size", "65536"]),
            &st.common,
            None,
            None,
        );
        let mut plan = plan_add(&st, &e).unwrap();
        // Un plan que además borra un modelo del usuario no se escribe.
        plan.router_after = plan
            .router_after
            .replace("\"local-14b\": \"14b\"", "\"local-14b\": \"otro\"");
        assert!(apply(&plan, None).is_err());
        let mut plan = plan_add(&st, &e).unwrap();
        plan.yaml_after = plan.yaml_after.map(|y| {
            y.replace(
                "q4:
        context_length: 98304",
                "q4:
        context_length: 1",
            )
        });
        assert!(apply(&plan, None).is_err());
        assert_eq!(std::fs::read_to_string(&p.router_config).unwrap(), ROUTER);
    }

    #[test]
    fn undo_refused_after_later_edit() {
        let (_d, p) = setup();
        let st = state(&p).unwrap();
        let (e, _) = build_entry(
            "A",
            Path::new("a.gguf"),
            &s(&["--ctx-size", "65536"]),
            &st.common,
            None,
            None,
        );
        let ch = apply(&plan_add(&st, &e).unwrap(), None).unwrap();
        let t = std::fs::read_to_string(&p.router_config).unwrap();
        std::fs::write(&p.router_config, t.replace("\"x\"", "\"z\"")).unwrap();
        assert!(matches!(undo(&ch, None), Err(HermesError::Refused(_))));
    }

    #[test]
    fn overhead_from_logs() {
        let d = tempfile::tempdir().unwrap();
        let log = "main: server is listening\nslot print_timing: id 0 | task 0 | prompt eval time = 100 ms / 17233 tokens (x)\nprompt eval time = 1 ms / 9000 tokens\nmain: server is listening\nprompt eval time = 1 ms / 30 tokens\nprompt eval time = 1 ms / 17240 tokens\n";
        std::fs::write(d.path().join("llama-14b-64k.log"), log).unwrap();
        std::fs::write(
            d.path().join("otro.log"),
            "prompt eval time = 1 ms / 99999 tokens",
        )
        .unwrap();
        let o = measure_overhead(d.path());
        assert_eq!(o.source, "measured");
        assert_eq!(o.samples.len(), 2);
        assert_eq!(o.tokens, 17240);
        assert_eq!(usable_ctx(65536, o.tokens), 48296);
    }

    #[test]
    fn empty_object_insert_and_crlf_yaml() {
        let t = "{\n  \"modelos\": {},\n  \"perfiles\": {}\n}\n";
        let a = json_insert(t, "modelos", "k", "\"v\"").unwrap();
        let v: serde_json::Value = serde_json::from_str(&a).unwrap();
        assert_eq!(v["modelos"]["k"], "v");
        let back = json_remove(&a, "modelos", "k").unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&back).unwrap(),
            serde_json::from_str::<serde_json::Value>(t).unwrap()
        );
        let y = YAML.replace('\n', "\r\n");
        let a = yaml_add(
            &y,
            "ia-local",
            "llmcc-x-64k",
            "http://127.0.0.1:8080/v1",
            65536,
        )
        .unwrap();
        assert!(a.contains("\r\n      llmcc-x-64k:\r\n        context_length: 65536\r\n"));
        assert_eq!(yaml_remove(&a, Some("ia-local"), "llmcc-x-64k"), y);
    }

    #[test]
    fn real_hermes_config_roundtrip_is_exact() {
        // Solo lectura, si existe en este equipo: añadir y quitar en memoria
        // deja el texto idéntico.
        let Some(p) = Paths::detect(None) else { return };
        let st = state(&p).unwrap();
        let (e, _) = build_entry(
            "Prueba",
            Path::new("x.gguf"),
            &s(&["--ctx-size", "65536"]),
            &st.common,
            None,
            None,
        );
        let plan = plan_add(&st, &e).unwrap();
        let back = json_remove(
            &json_remove(&plan.router_after, "modelos", &e.id).unwrap(),
            "perfiles",
            &e.id,
        )
        .unwrap();
        assert_eq!(back, plan.router_before);
        if let (Some(b), Some(a)) = (&plan.yaml_before, &plan.yaml_after) {
            assert_eq!(&yaml_remove(a, st.provider.as_deref(), &e.id), b);
        }
    }
}
