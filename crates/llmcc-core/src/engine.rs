//! Lanzamiento y supervisión de `llama-server`.
//!
//! * Antes de lanzar: comprueba que el binario existe, que el puerto está libre
//!   y que cada flag que vamos a pasar existe en **esa** versión (`--help`).
//! * Durante la carga: sondea `GET /health` (503 = cargando, 200 = listo) y
//!   guarda las últimas líneas de log.
//! * Lee del log los tamaños reales de buffers (`model/KV/compute buffer size`)
//!   para compararlos con la estimación previa.
//! * En Windows el proceso hijo va en un Job Object con
//!   `KILL_ON_JOB_CLOSE`: si LLMCC se cierra o falla, llama-server muere con él
//!   y no deja VRAM ocupada.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::{oneshot, watch};

use crate::estimate::{EstimateParams, GpuLayers, MIB, Split};
use crate::ggml::CacheType;
use crate::params::{Options, option_args};

const LOG_CAPACITY: usize = 2000;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("no se encuentra llama-server en {0}")]
    BinaryNotFound(PathBuf),
    #[error("no se encuentra el modelo {0}")]
    ModelNotFound(PathBuf),
    #[error("el puerto {0} ya está en uso")]
    PortInUse(u16),
    #[error("esta versión de llama-server no admite: {0}")]
    UnsupportedFlags(String),
    #[error("no se pudo lanzar llama-server: {0}")]
    Spawn(std::io::Error),
    #[error("llama-server terminó durante la carga (código {code:?}). Últimas líneas:\n{tail}")]
    ExitedDuringLoad { code: Option<i32>, tail: String },
    #[error("llama-server no estuvo listo en {0:?}")]
    Timeout(Duration),
    /// Windows no pudo arrancarlo porque le falta una DLL (STATUS_DLL_NOT_FOUND).
    #[error("{0}")]
    MissingDll(String),
}

/// Código de salida de Windows cuando a un ejecutable le falta una DLL.
pub const STATUS_DLL_NOT_FOUND: i32 = 0xC000_0135_u32 as i32;

/// Explica qué le falta a un llama-server que Windows no pudo arrancar.
pub fn missing_dll_hint(bin: &Path) -> String {
    let dir = bin.parent().unwrap_or(Path::new("."));
    let names: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let has = |p: &str| {
        names
            .iter()
            .any(|n| n.starts_with(p) && n.ends_with(".dll"))
    };
    let vendors = crate::hardware::gpu_vendors();
    let nvidia = vendors.contains(&crate::hardware::GpuVendor::Nvidia);
    if has("ggml-cuda") && !nvidia && !vendors.is_empty() {
        let amd = vendors.contains(&crate::hardware::GpuVendor::Amd);
        format!(
            "Este llama-server ({}) es la versión CUDA, que solo sirve con tarjetas NVIDIA, y en este equipo no hay ninguna{}. \
             Descarga desde «Motor» en LLMCC la versión Vulkan{} y pulsa «Usar»; este llama-server ya no hace falta.",
            bin.display(),
            if amd { " (la gráfica es AMD)" } else { "" },
            if amd {
                " (la recomendada para AMD)"
            } else {
                ""
            }
        )
    } else if has("ggml-cuda") && !has("cudart64_") {
        format!(
            "Este llama-server ({}) es la versión CUDA y le faltan las DLL de CUDA (cudart64_*.dll, cublas64_*.dll). \
             Descarga también «cudart-llama-bin-win-cu…-x64.zip» de la misma versión y descomprímelo en su carpeta, \
             o descarga un motor desde «Motor» en LLMCC (Vulkan funciona con cualquier GPU).",
            bin.display()
        )
    } else {
        format!(
            "Windows no puede arrancar {}: le falta una DLL en su carpeta. Copia la carpeta entera del zip de llama.cpp \
             (no solo el .exe) o descarga un motor desde «Motor» en LLMCC.",
            bin.display()
        )
    }
}

/// Que Windows no saque ventanas de error del sistema (p. ej. «no se encontró
/// cudart64_110.dll») en este proceso ni en los que lance: el fallo llega como
/// código de salida y LLMCC lo explica.
pub fn quiet_system_errors() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetErrorMode(mode: u32) -> u32;
        }
        // SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX
        unsafe {
            SetErrorMode(0x0001 | 0x0002 | 0x8000);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlashAttn {
    On,
    Off,
    Auto,
}

/// Parámetros de lanzamiento. Los `None` no se pasan y llama-server usa su valor
/// por defecto (que puede cambiar entre versiones).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchConfig {
    pub server_bin: PathBuf,
    pub model: PathBuf,
    pub host: String,
    pub port: u16,
    pub ctx_size: Option<u64>,
    pub gpu_layers: Option<GpuLayers>,
    pub flash_attn: Option<FlashAttn>,
    pub cache_type_k: Option<CacheType>,
    pub cache_type_v: Option<CacheType>,
    pub batch_size: Option<u64>,
    pub ubatch_size: Option<u64>,
    pub threads: Option<u32>,
    pub parallel: Option<u32>,
    pub n_cpu_moe: Option<u32>,
    /// `--log-verbosity`. Desde b13007 aprox. llama-server solo escribe los tamaños de
    /// buffer (`model/KV/compute buffer size`) con verbosidad 4; [`Engine::start`] la
    /// pone sola si el binario admite el flag y aquí está a `None`.
    #[serde(default)]
    pub log_verbosity: Option<u32>,
    /// Cargar sin mmap: `--load-mode none` (o `--no-mmap` en versiones
    /// anteriores, ver [`Engine::start`]).
    #[serde(default)]
    pub no_mmap: bool,
    /// La versión instalada solo conoce `--no-mmap`.
    #[serde(default)]
    pub legacy_no_mmap: bool,
    /// Activar `/metrics` (velocidad en vivo).
    #[serde(default)]
    pub metrics: bool,
    /// `--swa-full` (caché SWA completa).
    #[serde(default)]
    pub swa_full: bool,
    /// `--no-kv-offload`: la KV cache se queda en RAM.
    #[serde(default)]
    pub no_kv_offload: bool,
    /// Opciones del configurador avanzado (servidor, carga, generación, agente).
    #[serde(default)]
    pub options: Options,
    pub extra_args: Vec<String>,
    /// Variables de entorno extra (p. ej. `CUDA_VISIBLE_DEVICES`).
    #[serde(default)]
    pub env: Vec<(String, String)>,
}

impl LaunchConfig {
    pub fn new(server_bin: impl Into<PathBuf>, model: impl Into<PathBuf>) -> Self {
        Self {
            server_bin: server_bin.into(),
            model: model.into(),
            host: "127.0.0.1".into(),
            port: 8080,
            ctx_size: None,
            gpu_layers: None,
            flash_attn: None,
            cache_type_k: None,
            cache_type_v: None,
            batch_size: None,
            ubatch_size: None,
            threads: None,
            parallel: None,
            n_cpu_moe: None,
            log_verbosity: None,
            no_mmap: false,
            legacy_no_mmap: false,
            metrics: false,
            swa_full: false,
            no_kv_offload: false,
            options: Options::new(),
            extra_args: vec![],
            env: vec![],
        }
    }

    /// Configuración que corresponde a unos parámetros de estimación, para que lo
    /// que se lanza sea exactamente lo que se ha estimado.
    pub fn from_params(
        server_bin: impl Into<PathBuf>,
        model: impl Into<PathBuf>,
        port: u16,
        p: &EstimateParams,
        ngl: u32,
    ) -> Self {
        let mut c = Self::new(server_bin, model);
        c.port = port;
        c.ctx_size = Some(p.n_ctx).filter(|&n| n > 0);
        // "Todo en GPU" se pasa como 999 y no como n_layer + 1: en modelos con bucle
        // de capas (Inkling) llama.cpp cuenta más capas que el GGUF (49 frente a 25).
        c.gpu_layers = Some(if p.gpu_layers == GpuLayers::All {
            GpuLayers::All
        } else {
            GpuLayers::Count(ngl)
        });
        c.flash_attn = Some(if p.flash_attn {
            FlashAttn::On
        } else {
            FlashAttn::Off
        });
        c.cache_type_k = Some(p.cache_type_k).filter(|&t| t != CacheType::F16);
        c.cache_type_v = Some(p.cache_type_v).filter(|&t| t != CacheType::F16);
        c.batch_size = Some(p.n_batch);
        c.ubatch_size = Some(p.n_ubatch);
        // Siempre explícito: sin él, llama-server elige 4 secuencias ("auto") y el
        // estado recurrente de los híbridos se multiplica por 4 respecto a lo estimado.
        c.parallel = Some(p.n_parallel.max(1) as u32);
        c.n_cpu_moe = Some(p.n_cpu_moe).filter(|&n| n > 0);
        c.no_mmap = !p.mmap;
        c.swa_full = p.swa_full;
        c.no_kv_offload = !p.kv_offload;
        c
    }

    pub fn args(&self) -> Vec<String> {
        let mut a: Vec<String> = vec![
            "--model".into(),
            self.model.to_string_lossy().into_owned(),
            "--host".into(),
            self.host.clone(),
            "--port".into(),
            self.port.to_string(),
        ];
        let mut push = |k: &str, v: String| {
            a.push(k.into());
            a.push(v);
        };
        if let Some(v) = self.ctx_size {
            push("--ctx-size", v.to_string());
        }
        match self.gpu_layers {
            Some(GpuLayers::Count(n)) => push("--n-gpu-layers", n.to_string()),
            Some(GpuLayers::All) => push("--n-gpu-layers", "999".into()),
            Some(GpuLayers::Auto) | None => {}
        }
        if let Some(fa) = self.flash_attn {
            let v = match fa {
                FlashAttn::On => "on",
                FlashAttn::Off => "off",
                FlashAttn::Auto => "auto",
            };
            push("--flash-attn", v.into());
        }
        if let Some(t) = self.cache_type_k {
            push("--cache-type-k", t.as_arg().into());
        }
        if let Some(t) = self.cache_type_v {
            push("--cache-type-v", t.as_arg().into());
        }
        if let Some(v) = self.batch_size {
            push("--batch-size", v.to_string());
        }
        if let Some(v) = self.ubatch_size {
            push("--ubatch-size", v.to_string());
        }
        if let Some(v) = self.threads {
            push("--threads", v.to_string());
        }
        if let Some(v) = self.parallel {
            push("--parallel", v.to_string());
        }
        if let Some(v) = self.n_cpu_moe {
            push("--n-cpu-moe", v.to_string());
        }
        if let Some(v) = self.log_verbosity {
            push("--log-verbosity", v.to_string());
        }
        if self.metrics {
            a.push("--metrics".into());
        }
        if self.no_mmap {
            if self.legacy_no_mmap {
                a.push("--no-mmap".into());
            } else {
                a.push("--load-mode".into());
                a.push("none".into());
            }
        }
        if self.swa_full {
            a.push("--swa-full".into());
        }
        if self.no_kv_offload {
            a.push("--no-kv-offload".into());
        }
        a.extend(option_args(&self.options));
        a.extend(self.extra_args.iter().cloned());
        a
    }

    /// `--fit off` si el motor tiene `--fit` (activo por defecto desde b12xxx) y no
    /// se ha elegido otra cosa: así llama-server no cambia por su cuenta lo simulado.
    pub fn pin_fit(&mut self, flags: &BTreeSet<String>) {
        let set = |a: &String| a == "--fit" || a == "-fit";
        if flags.contains("--fit")
            && !self.options.keys().any(set)
            && !self.extra_args.iter().any(set)
        {
            self.extra_args.push("--fit".into());
            self.extra_args.push("off".into());
        }
    }

    /// Comando equivalente, listo para copiar en una terminal.
    pub fn command_line(&self) -> String {
        std::iter::once(self.server_bin.to_string_lossy().into_owned())
            .chain(self.args())
            .map(|s| shell_quote(&s))
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn base_url(&self) -> String {
        let host = if self.host == "0.0.0.0" {
            "127.0.0.1"
        } else {
            &self.host
        };
        format!("http://{host}:{}", self.port)
    }
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=\\".contains(c))
    {
        s.to_string()
    } else {
        format!("\"{}\"", s.replace('"', "\\\""))
    }
}

// ---------------------------------------------------------------------------
// Capacidades del binario instalado
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ServerCapabilities {
    pub version: Option<String>,
    /// Flags largos (`--ctx-size`) y cortos (`-c`) que aparecen en `--help`.
    pub flags: BTreeSet<String>,
}

impl ServerCapabilities {
    pub fn supports(&self, flag: &str) -> bool {
        self.flags.is_empty() || self.flags.contains(flag)
    }

    /// Flags de la configuración que esta versión no reconoce.
    pub fn unsupported(&self, cfg: &LaunchConfig) -> Vec<String> {
        cfg.args()
            .into_iter()
            .filter(|a| {
                a.starts_with('-')
                    && a.len() > 1
                    && !a[1..].starts_with(|c: char| c.is_ascii_digit())
            })
            .filter(|a| !self.supports(a))
            .collect()
    }
}

pub fn parse_help_flags(help: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in help.lines() {
        // Solo la columna de flags (antes de la descripción).
        let head = line.trim_start();
        if !head.starts_with('-') {
            continue;
        }
        for tok in head
            .split([',', ' '])
            .take_while(|t| t.is_empty() || t.starts_with('-'))
        {
            let tok = tok.trim();
            if tok.len() > 1
                && tok.starts_with('-')
                && tok[1..]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-')
            {
                out.insert(tok.to_string());
            }
        }
    }
    out
}

/// Ejecuta `llama-server <arg>` (sin ventana, máximo 15 s) y devuelve su salida.
async fn run_server_info(bin: &Path, arg: &'static str) -> Result<String, EngineError> {
    if !bin.exists() {
        return Err(EngineError::BinaryNotFound(bin.to_path_buf()));
    }
    let mut c = crate::proc::tcmd(bin);
    c.arg(arg).stdin(Stdio::null()).kill_on_drop(true);
    hide_console(&mut c);
    match tokio::time::timeout(Duration::from_secs(15), c.output()).await {
        Ok(Ok(o)) if o.status.code() == Some(STATUS_DLL_NOT_FOUND) => {
            Err(EngineError::MissingDll(missing_dll_hint(bin)))
        }
        Ok(Ok(o)) => {
            let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
            s.push_str(&String::from_utf8_lossy(&o.stderr));
            Ok(s)
        }
        Ok(Err(e)) => Err(EngineError::Spawn(e)),
        Err(_) => Err(EngineError::Timeout(Duration::from_secs(15))),
    }
}

/// Versión de llama-server (`version: 13019 (7f6ead10d)`).
pub async fn server_version(bin: &Path) -> Result<Option<String>, EngineError> {
    Ok(run_server_info(bin, "--version")
        .await?
        .lines()
        .find_map(|l| l.strip_prefix("version:").map(|v| v.trim().to_string())))
}

/// Salida de `llama-server --help`.
pub async fn server_help(bin: &Path) -> Result<String, EngineError> {
    run_server_info(bin, "--help").await
}

/// Ejecuta `llama-server --version` y `--help` para conocer la versión instalada.
pub async fn probe_server(bin: &Path) -> Result<ServerCapabilities, EngineError> {
    let version = server_version(bin).await?;
    let help = server_help(bin).await?;
    Ok(ServerCapabilities {
        version,
        flags: parse_help_flags(&help),
    })
}

/// Busca llama-server: variable `LLMCC_LLAMA_SERVER` y luego el PATH.
pub fn find_server_binary() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LLMCC_LLAMA_SERVER").map(PathBuf::from)
        && p.is_file()
    {
        return Some(p);
    }
    let exe = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(exe))
            .find(|p| p.is_file())
    })
}

// ---------------------------------------------------------------------------
// Memoria medida a partir del log
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DeviceBuffers {
    pub model: u64,
    pub kv: u64,
    pub compute: u64,
    pub output: u64,
    pub other: u64,
}

impl DeviceBuffers {
    pub fn total(&self) -> u64 {
        self.model + self.kv + self.compute + self.output + self.other
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MeasuredMemory {
    /// Por buffer de llama.cpp: `CUDA0`, `Vulkan0`, `CPU`, `CPU_Mapped`, `CUDA_Host`…
    pub by_buffer: BTreeMap<String, DeviceBuffers>,
    /// (capas descargadas, capas totales) según "offloaded X/Y layers to GPU".
    pub offloaded_layers: Option<(u32, u32)>,
}

/// Buffers que están en RAM: `CPU*`, `*_Host` y los tipos extra de CPU de
/// llama.cpp (`AMX` en Xeon/Core con AMX, `KleidiAI` en ARM, `BLAS`).
pub fn is_host_buffer(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n.starts_with("CPU")
        || n.ends_with("_HOST")
        || n.contains("_HOST ")
        || n == "AMX"
        || n.starts_with("AMX_")
        || n.contains("KLEIDIAI")
        || n == "BLAS"
}

impl MeasuredMemory {
    /// Suma por RAM/VRAM (los buffers `*_Host` y `CPU*` son RAM).
    pub fn split(&self) -> Split {
        let mut s = Split::default();
        for (dev, b) in &self.by_buffer {
            if is_host_buffer(dev) {
                s.ram += b.total();
            } else {
                s.vram += b.total();
            }
        }
        s
    }

    /// Procesa una línea de log; devuelve `true` si aportó datos.
    pub fn ingest(&mut self, line: &str) -> bool {
        if let Some(i) = line.find("offloaded ") {
            let rest = &line[i + 10..];
            if let Some((a, b)) = rest.split_once('/') {
                let b = b.split_whitespace().next().unwrap_or("");
                if let (Ok(a), Ok(b)) = (a.trim().parse(), b.parse()) {
                    self.offloaded_layers = Some((a, b));
                    return true;
                }
            }
        }
        let Some(idx) = line.find(" buffer size =") else {
            return false;
        };
        let left: Vec<&str> = line[..idx].split_whitespace().collect();
        let right = line[idx + 14..].trim();
        let (Some(kind), Some(dev)) = (
            left.last(),
            left.len().checked_sub(2).and_then(|i| left.get(i)),
        ) else {
            return false;
        };
        let mut parts = right.split_whitespace();
        let (Some(num), Some(unit)) = (parts.next(), parts.next()) else {
            return false;
        };
        let Ok(val) = num.parse::<f64>() else {
            return false;
        };
        let bytes = match unit {
            "MiB" => val * MIB as f64,
            "GiB" => val * (1024 * MIB) as f64,
            "KiB" => val * 1024.0,
            "B" => val,
            _ => return false,
        } as u64;
        let dev = dev.trim_end_matches(':').to_string();
        let e = self.by_buffer.entry(dev).or_default();
        match kind.to_ascii_lowercase().as_str() {
            "model" => e.model += bytes,
            // RS = estado recurrente de los híbridos (llama_memory_recurrent).
            "kv" | "rs" => e.kv += bytes,
            "compute" => e.compute += bytes,
            "output" => e.output += bytes,
            _ => e.other += bytes,
        }
        true
    }
}

// ---------------------------------------------------------------------------
// Proceso supervisado
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum EngineState {
    Starting,
    Loading,
    Ready,
    Stopping,
    /// `requested`: la parada la pidió LLMCC. En Windows `TerminateProcess`
    /// deja el código 1, que no debe presentarse como un fallo.
    Exited {
        code: Option<i32>,
        #[serde(default)]
        requested: bool,
    },
}

impl EngineState {
    pub fn is_running(&self) -> bool {
        matches!(
            self,
            EngineState::Starting | EngineState::Loading | EngineState::Ready
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineSnapshot {
    pub state: EngineState,
    pub pid: Option<u32>,
    pub base_url: String,
    pub command_line: String,
    pub measured: MeasuredMemory,
    /// `measured` sumado en RAM y VRAM con `is_host_buffer` (la interfaz no
    /// repite la regla).
    #[serde(default)]
    pub measured_split: crate::estimate::Split,
    pub props: Option<serde_json::Value>,
}

struct Shared {
    logs: Mutex<VecDeque<String>>,
    /// Copia en disco de la salida (`logs/llama-server-….log`).
    file: Mutex<Option<std::fs::File>>,
    measured: Mutex<MeasuredMemory>,
    props: Mutex<Option<serde_json::Value>>,
}

pub struct Engine {
    cfg: LaunchConfig,
    pid: Option<u32>,
    state_rx: watch::Receiver<EngineState>,
    state_tx: Arc<watch::Sender<EngineState>>,
    stop_tx: Mutex<Option<oneshot::Sender<()>>>,
    shared: Arc<Shared>,
    #[cfg(windows)]
    _job: Option<win::Job>,
}

#[cfg(windows)]
fn hide_console(c: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    c.creation_flags(CREATE_NO_WINDOW);
}
#[cfg(not(windows))]
fn hide_console(c: &mut Command) {
    lib_dir_env(c.as_std_mut());
}

/// Linux: las bibliotecas de llama.cpp (`libggml*.so`, `libllama.so`) van junto
/// al ejecutable; se añade su carpeta a `LD_LIBRARY_PATH` por si el binario no
/// lleva `RPATH=$ORIGIN`. En Windows no hace nada (las DLL se buscan ahí solas).
pub fn lib_dir_env(c: &mut std::process::Command) {
    #[cfg(target_os = "linux")]
    if let Some(dir) = Path::new(c.get_program())
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
    {
        let mut v = std::ffi::OsString::from(dir);
        if let Some(old) = crate::proc::host_var("LD_LIBRARY_PATH").filter(|o| !o.is_empty()) {
            v.push(":");
            v.push(old);
        }
        c.env("LD_LIBRARY_PATH", v);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = c;
}

impl Engine {
    /// Valida y lanza llama-server. Vuelve en cuanto el proceso arranca;
    /// usa [`Engine::wait_ready`] para esperar a que el modelo esté cargado.
    pub async fn start(
        mut cfg: LaunchConfig,
        caps: Option<&ServerCapabilities>,
    ) -> Result<Self, EngineError> {
        if cfg.log_verbosity.is_none() && caps.is_some_and(|c| c.flags.contains("--log-verbosity"))
        {
            cfg.log_verbosity = Some(4);
        }
        if caps.is_some_and(|c| c.flags.contains("--metrics")) {
            cfg.metrics = true;
        }
        if let Some(c) = caps {
            cfg.pin_fit(&c.flags);
        }
        if cfg.no_mmap
            && let Some(c) = caps
            && !c.flags.is_empty()
            && !c.flags.contains("--load-mode")
        {
            if c.flags.contains("--no-mmap") {
                cfg.legacy_no_mmap = true;
            } else {
                cfg.no_mmap = false;
            }
        }
        if !cfg.server_bin.is_file() {
            return Err(EngineError::BinaryNotFound(cfg.server_bin.clone()));
        }
        if !cfg.model.is_file() {
            return Err(EngineError::ModelNotFound(cfg.model.clone()));
        }
        if let Some(caps) = caps {
            let bad = caps.unsupported(&cfg);
            if !bad.is_empty() {
                return Err(EngineError::UnsupportedFlags(bad.join(", ")));
            }
        }
        if std::net::TcpListener::bind((cfg.host.as_str(), cfg.port)).is_err() {
            return Err(EngineError::PortInUse(cfg.port));
        }

        let mut cmd = crate::proc::tcmd(&cfg.server_bin);
        lib_dir_env(cmd.as_std_mut());
        cmd.args(cfg.args())
            .envs(cfg.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        hide_console(&mut cmd);
        let mut child = crate::proc::spawn_tied(cmd).map_err(EngineError::Spawn)?;
        let pid = child.id();

        #[cfg(windows)]
        let job = child.raw_handle().and_then(|h| win::Job::assign(h).ok());

        let log_file = crate::applog::engine_log_file(&cfg.model).map(|(p, mut f)| {
            use std::io::Write;
            let _ = writeln!(f, "# {} {}", cfg.server_bin.display(), cfg.args().join(" "));
            crate::applog::write(
                "motor",
                &format!(
                    "llama-server lanzado (PID {}) · salida en {}",
                    pid.unwrap_or(0),
                    p.display()
                ),
            );
            f
        });
        let shared = Arc::new(Shared {
            logs: Mutex::new(VecDeque::with_capacity(LOG_CAPACITY)),
            file: Mutex::new(log_file),
            measured: Mutex::new(MeasuredMemory::default()),
            props: Mutex::new(None),
        });
        let (state_tx, state_rx) = watch::channel(EngineState::Starting);
        let state_tx = Arc::new(state_tx);

        if let Some(out) = child.stdout.take() {
            tokio::spawn(pump_logs(out, shared.clone()));
        }
        if let Some(err) = child.stderr.take() {
            tokio::spawn(pump_logs(err, shared.clone()));
        }

        // Supervisor: espera la salida del proceso o una orden de parada.
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        {
            let state_tx = state_tx.clone();
            tokio::spawn(async move {
                let (status, requested) = tokio::select! {
                    s = child.wait() => (s.ok(), false),
                    _ = stop_rx => {
                        state_tx.send_replace(EngineState::Stopping);
                        (graceful_stop(&mut child).await, true)
                    }
                };
                let code = status.and_then(|s| s.code());
                crate::applog::write(
                    "motor",
                    &match (requested, code) {
                        (true, _) => "llama-server detenido".to_string(),
                        (false, Some(c)) => format!(
                            "llama-server terminó solo (código {c} = 0x{:08X})",
                            c as u32
                        ),
                        (false, None) => "llama-server terminó solo".to_string(),
                    },
                );
                state_tx.send_replace(EngineState::Exited { code, requested });
            });
        }

        // Sondeo de /health hasta que esté listo.
        {
            let state_tx = state_tx.clone();
            let shared = shared.clone();
            let base = cfg.base_url();
            tokio::spawn(async move {
                let client = crate::http_builder()
                    .timeout(Duration::from_secs(2))
                    .no_proxy()
                    .build()
                    .expect("cliente HTTP");
                loop {
                    if !state_tx.borrow().is_running() {
                        return;
                    }
                    match client.get(format!("{base}/health")).send().await {
                        Ok(r) if r.status().is_success() => {
                            if let Ok(r) = client.get(format!("{base}/props")).send().await {
                                *shared.props.lock().unwrap() = r.json().await.ok();
                            }
                            state_tx.send_if_modified(|s| {
                                if s.is_running() {
                                    *s = EngineState::Ready;
                                    true
                                } else {
                                    false
                                }
                            });
                            return;
                        }
                        Ok(r) if r.status().as_u16() == 503 => {
                            state_tx.send_if_modified(|s| {
                                if *s == EngineState::Starting {
                                    *s = EngineState::Loading;
                                    true
                                } else {
                                    false
                                }
                            });
                        }
                        _ => {}
                    }
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
            });
        }

        Ok(Engine {
            cfg,
            pid,
            state_rx,
            state_tx,
            stop_tx: Mutex::new(Some(stop_tx)),
            shared,
            #[cfg(windows)]
            _job: job,
        })
    }

    pub fn state(&self) -> EngineState {
        self.state_rx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<EngineState> {
        self.state_tx.subscribe()
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub fn config(&self) -> &LaunchConfig {
        &self.cfg
    }

    pub fn base_url(&self) -> String {
        self.cfg.base_url()
    }

    pub fn logs(&self, last: usize) -> Vec<String> {
        let l = self.shared.logs.lock().unwrap();
        l.iter()
            .skip(l.len().saturating_sub(last))
            .cloned()
            .collect()
    }

    pub fn measured(&self) -> MeasuredMemory {
        self.shared.measured.lock().unwrap().clone()
    }

    pub fn snapshot(&self) -> EngineSnapshot {
        let measured = self.measured();
        EngineSnapshot {
            state: self.state(),
            pid: self.pid,
            base_url: self.base_url(),
            command_line: self.cfg.command_line(),
            measured_split: measured.split(),
            measured,
            props: self.shared.props.lock().unwrap().clone(),
        }
    }

    /// Espera a `Ready`. Falla si el proceso termina antes o vence el plazo.
    pub async fn wait_ready(&self, timeout: Duration) -> Result<(), EngineError> {
        let mut rx = self.subscribe();
        let fut = async {
            loop {
                match &*rx.borrow_and_update() {
                    EngineState::Ready => return Ok(()),
                    EngineState::Exited { code, .. } if *code == Some(STATUS_DLL_NOT_FOUND) => {
                        return Err(EngineError::MissingDll(missing_dll_hint(
                            &self.cfg.server_bin,
                        )));
                    }
                    EngineState::Exited { code, .. } => {
                        return Err(EngineError::ExitedDuringLoad {
                            code: *code,
                            tail: self.logs(15).join("\n"),
                        });
                    }
                    _ => {}
                }
                if rx.changed().await.is_err() {
                    return Err(EngineError::ExitedDuringLoad {
                        code: None,
                        tail: self.logs(15).join("\n"),
                    });
                }
            }
        };
        tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| EngineError::Timeout(timeout))?
    }

    /// Detiene el servidor (SIGTERM y luego SIGKILL en Unix; TerminateProcess en Windows)
    /// y espera a que termine.
    pub async fn stop(&self) {
        if let Some(tx) = self.stop_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        let mut rx = self.subscribe();
        let _ = tokio::time::timeout(Duration::from_secs(15), async {
            while !matches!(*rx.borrow_and_update(), EngineState::Exited { .. }) {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
    }
}

/// Lee el log línea a línea hasta el final. Los bytes que no son UTF-8 se
/// sustituyen: llama.cpp corta a veces un carácter multibyte por la mitad (la
/// lista de tokens del volcado de metadatos) y `lines()` de tokio se detendría
/// con `InvalidData`. Dejar de leer llenaría la tubería y bloquearía llama-server.
async fn pump_logs<R: AsyncRead + Unpin>(r: R, shared: Arc<Shared>) {
    let mut reader = BufReader::new(r);
    let mut buf = Vec::with_capacity(512);
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        while matches!(buf.last(), Some(b'\n' | b'\r')) {
            buf.pop();
        }
        let line = String::from_utf8_lossy(&buf).into_owned();
        if let Some(f) = shared.file.lock().unwrap().as_mut() {
            use std::io::Write;
            let _ = writeln!(f, "{line}");
        }
        shared.measured.lock().unwrap().ingest(&line);
        let mut logs = shared.logs.lock().unwrap();
        if logs.len() == LOG_CAPACITY {
            logs.pop_front();
        }
        logs.push_back(line);
    }
}

async fn graceful_stop(child: &mut tokio::process::Child) -> Option<std::process::ExitStatus> {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SIGTERM: llama-server termina las peticiones en curso y libera memoria.
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
        if let Ok(s) = tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
            return s.ok();
        }
    }
    let _ = child.start_kill();
    child.wait().await.ok()
}

#[cfg(windows)]
pub(crate) mod win {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    /// Job Object que mata a sus procesos cuando se cierra el handle.
    pub struct Job(HANDLE);
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn assign(process: std::os::windows::io::RawHandle) -> windows::core::Result<Self> {
            unsafe {
                let job = CreateJobObjectW(None, None)?;
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of_val(&info) as u32,
                )?;
                AssignProcessToJobObject(job, HANDLE(process))?;
                Ok(Job(job))
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_llama_cpp_buffer_lines() {
        let log = "\
load_tensors: offloaded 33/33 layers to GPU
load_tensors:        CUDA0 model buffer size =  4403.49 MiB
load_tensors:   CPU_Mapped model buffer size =   281.81 MiB
llama_kv_cache:      CUDA0 KV buffer size =  1024.00 MiB
llama_context:  CUDA_Host  output buffer size =     0.49 MiB
llama_context:      CUDA0 compute buffer size =   258.50 MiB
llama_context:  CUDA_Host compute buffer size =    24.01 MiB
srv  log_server_r: request: GET /health 127.0.0.1 503";
        let mut m = MeasuredMemory::default();
        for l in log.lines() {
            m.ingest(l);
        }
        assert_eq!(m.offloaded_layers, Some((33, 33)));
        let cuda = &m.by_buffer["CUDA0"];
        assert_eq!(cuda.kv, 1024 * MIB);
        assert_eq!(cuda.compute, (258.5 * MIB as f64) as u64);
        let s = m.split();
        assert!(s.vram > 5600 * MIB && s.vram < 5700 * MIB);
        assert!(s.ram > 300 * MIB && s.ram < 310 * MIB);
    }

    /// Líneas reales de llama.cpp b13007 + Vulkan (RX 9070 XT, LFM3-1.7B, -lv 4), más
    /// `CPU_REPACK` de la misma build sin GPU.
    #[test]
    fn parses_vulkan_b13007_lines() {
        let log = "0.00.319.433 I common_memory_breakdown_print: |   - Vulkan0 (RX 9070 XT) | 16304 = 15376 + (1218 =  1040 +     104 +      73) +        -291 |
0.00.642.334 I load_tensors: offloaded 25/25 layers to GPU
0.00.642.336 I load_tensors:   CPU_Mapped model buffer size =   205.08 MiB
0.00.642.337 I load_tensors:      Vulkan0 model buffer size =  1040.82 MiB
0.00.935.757 I llama_context: Vulkan_Host  output buffer size =     0.49 MiB
0.00.951.039 I llama_kv_cache:    Vulkan0 KV buffer size =    96.00 MiB
0.00.952.342 I llama_kv_cache:    Vulkan0 KV buffer size =     7.50 MiB
0.00.952.835 I llama_memory_recurrent:    Vulkan0 RS buffer size =     0.61 MiB
0.00.972.583 I sched_reserve:    Vulkan0 compute buffer size =    73.77 MiB
0.00.972.587 I sched_reserve: Vulkan_Host compute buffer size =    24.78 MiB
0.00.357.268 I load_tensors:   CPU_REPACK model buffer size =    28.05 MiB
";
        let mut m = MeasuredMemory::default();
        for l in log.lines() {
            m.ingest(l);
        }
        assert_eq!(m.offloaded_layers, Some((25, 25)));
        let vk = &m.by_buffer["Vulkan0"];
        // Dos KV (capas de atención) + RS (estado recurrente de las capas conv).
        let mib = |x: f64| (x * MIB as f64) as u64;
        assert_eq!(vk.kv, mib(96.0) + mib(7.5) + mib(0.61));
        assert_eq!(vk.model, mib(1040.82));
        assert!(is_host_buffer("Vulkan_Host") && is_host_buffer("CPU_REPACK"));
        // Memoria de CPU aunque no empiece por CPU (sin GPU salía como VRAM).
        assert!(is_host_buffer("AMX") && is_host_buffer("CPU_KLEIDIAI") && is_host_buffer("BLAS"));
        assert!(!is_host_buffer("Vulkan0"));
        assert_eq!(m.by_buffer.len(), 4); // la tabla de proyección no cuenta
        let s = m.split();
        assert_eq!(
            s.vram,
            mib(1040.82) + mib(96.0) + mib(7.5) + mib(0.61) + mib(73.77)
        );
        assert_eq!(s.ram, mib(205.08) + mib(28.05) + mib(0.49) + mib(24.78));
    }

    #[tokio::test]
    async fn pump_survives_invalid_utf8() {
        // Línea real de llama.cpp b13007 (LFM3) cortada en mitad de un carácter UTF-8,
        // seguida de las líneas de buffers.
        let mut log: Vec<u8> =
            b"I llama_model_loader: - kv  34: tokenizer.ggml.tokens = [\"\xc4\x8a\xc4\n".to_vec();
        log.extend_from_slice(
            b"0.00.732.213 I load_tensors:      Vulkan0 model buffer size =  1040.82 MiB\r\n",
        );
        log.extend_from_slice(
            b"0.01.039.047 I llama_memory_recurrent:    Vulkan0 RS buffer size =     0.61 MiB\n",
        );
        let shared = Arc::new(Shared {
            logs: Mutex::new(VecDeque::new()),
            file: Mutex::new(None),
            measured: Mutex::new(MeasuredMemory::default()),
            props: Mutex::new(None),
        });
        pump_logs(&log[..], shared.clone()).await;
        assert_eq!(shared.logs.lock().unwrap().len(), 3);
        let m = shared.measured.lock().unwrap();
        let vk = &m.by_buffer["Vulkan0"];
        assert_eq!(vk.model, (1040.82 * MIB as f64) as u64);
        assert_eq!(vk.kv, (0.61 * MIB as f64) as u64);
    }

    #[test]
    fn from_params_matches_estimate_inputs() {
        let p = EstimateParams {
            n_ctx: 131072,
            n_parallel: 1,
            n_cpu_moe: 22,
            cache_type_k: CacheType::Q8_0,
            ..Default::default()
        };
        let c = LaunchConfig::from_params("s", "m.gguf", 18500, &p, 42);
        let a = c.args();
        assert!(a.windows(2).any(|w| w == ["--parallel", "1"]));
        assert!(a.windows(2).any(|w| w == ["--n-cpu-moe", "22"]));
        assert!(!a.contains(&"--cache-type-v".to_string()));
        assert!(
            a.windows(2).any(|w| w == ["--load-mode", "none"]),
            "sin mmap por defecto"
        );
        let mapped = EstimateParams {
            mmap: true,
            ..p.clone()
        };
        let a = LaunchConfig::from_params("s", "m.gguf", 18500, &mapped, 42).args();
        assert!(!a.iter().any(|x| x == "--load-mode" || x == "--no-mmap"));
        let off = EstimateParams {
            kv_offload: false,
            swa_full: true,
            ..p.clone()
        };
        let mut c = LaunchConfig::from_params("s", "m.gguf", 18500, &off, 42);
        c.options.insert("--temp".into(), "0.6".into());
        c.options.insert("--jinja".into(), "".into());
        let a = c.args();
        assert!(a.contains(&"--no-kv-offload".to_string()));
        assert!(a.contains(&"--swa-full".to_string()));
        assert!(a.windows(2).any(|w| w == ["--temp", "0.6"]));
        assert!(a.ends_with(&[
            "--jinja".to_string(),
            "--temp".to_string(),
            "0.6".to_string()
        ]));
        let mut legacy =
            LaunchConfig::from_params("s", "m.gguf", 18500, &EstimateParams::default(), 1);
        legacy.legacy_no_mmap = true;
        assert!(legacy.args().contains(&"--no-mmap".to_string()));
    }

    #[test]
    fn args_and_command_line() {
        let mut c = LaunchConfig::new("C:\\llama\\llama-server.exe", "C:\\Mis modelos\\m.gguf");
        c.ctx_size = Some(8192);
        c.gpu_layers = Some(GpuLayers::Count(20));
        c.flash_attn = Some(FlashAttn::On);
        c.cache_type_k = Some(CacheType::Q8_0);
        let a = c.args();
        assert!(a.windows(2).any(|w| w == ["--n-gpu-layers", "20"]));
        assert!(a.windows(2).any(|w| w == ["--flash-attn", "on"]));
        assert!(c.command_line().contains("\"C:\\Mis modelos\\m.gguf\""));
    }

    #[test]
    fn help_flags_and_validation() {
        let help = "\
-c,    --ctx-size N                     size of the prompt context (default: 4096)
-ngl,  --gpu-layers, --n-gpu-layers N   max. number of layers to store in VRAM
-fa,   --flash-attn [on|off|auto]       set Flash Attention use
       --host HOST                      ip address to listen
       --port PORT                      port to listen (default: 8080)
-m,    --model FNAME                    model path";
        let caps = ServerCapabilities {
            version: None,
            flags: parse_help_flags(help),
        };
        assert!(caps.supports("--n-gpu-layers") && caps.supports("-ngl"));
        let mut c = LaunchConfig::new("x", "m.gguf");
        c.ctx_size = Some(4096);
        assert!(caps.unsupported(&c).is_empty());
        c.n_cpu_moe = Some(4);
        assert_eq!(caps.unsupported(&c), vec!["--n-cpu-moe"]);
        c.n_cpu_moe = None;
        c.extra_args = vec!["--temp".into(), "-0.5".into()];
        assert_eq!(caps.unsupported(&c), vec!["--temp"]); // "-0.5" es un valor, no un flag
    }
}
