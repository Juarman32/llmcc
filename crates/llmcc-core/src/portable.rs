//! Perfiles portables: exportar e importar en YAML o JSON (`schema_version: 1`),
//! con el formato del documento de visión (12.3).
//!
//! Seguridad al importar (12.4):
//! * esquema estricto: un campo desconocido invalida el archivo, y los que suenan
//!   a orden (`command`, `script`, `exec`…) se rechazan con un mensaje claro;
//! * cada opción se valida contra el catálogo del motor instalado: solo flags
//!   editables y con valores del tipo correcto;
//! * nada que ejecute código (herramientas, MCP, runtimes) ni rutas, secretos o
//!   descargas: las rutas privadas no viajan y los secretos se quitan;
//! * los textos (nombre, descripción) son contenido no confiable: se limpian de
//!   caracteres de control y se acotan, y la app los muestra como texto.
//!
//! Al exportar nunca salen rutas completas ni tokens salvo que se pida
//! (`include_private`).

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::estimate::{
    Assessment, Assumptions, Budget, Estimate, EstimateParams, GIB, GpuLayers, assess, estimate,
    fit_gpu_layers,
};
use crate::ggml::CacheType;
use crate::gguf::ModelInfo;
use crate::hardware::HardwareReport;
use crate::params::{Catalog, Kind, Options, ProfileOptions, Scope, Status, check_value};
use crate::scenarios::{fits, max_context, optimal_n_cpu_moe};
use crate::store::{Benchmark, ModelRecord, Profile};

pub const SCHEMA_VERSION: u32 = 1;
/// Tamaño máximo de un archivo de perfil.
pub const MAX_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ProfileFile {
    pub schema_version: u32,
    pub profile: PortableProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware: Option<PortableHardware>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub benchmark: Option<PortableBenchmark>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PortableProfile {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    pub model: PortableModel,
    pub runtime: Runtime,
    /// Opciones avanzadas por ámbito: `server`, `load`, `generation`, `agent`.
    #[serde(default, skip_serializing_if = "ProfileOptions::is_empty")]
    pub options: ProfileOptions,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct PortableModel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// Solo el nombre del archivo (sin carpeta).
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantization: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
    /// Ruta completa: solo si se exporta con `include_private`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// `gpu_layers`: un número, `auto` o `all`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Ngl {
    Count(u32),
    Word(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Runtime {
    pub context_size: u64,
    pub gpu_layers: Ngl,
    #[serde(default = "d_batch")]
    pub batch_size: u64,
    #[serde(default = "d_ubatch")]
    pub ubatch_size: u64,
    #[serde(default = "d_true")]
    pub flash_attention: bool,
    #[serde(default = "d_f16")]
    pub cache_type_k: String,
    #[serde(default = "d_f16")]
    pub cache_type_v: String,
    #[serde(default = "d_one")]
    pub parallel: u64,
    #[serde(default)]
    pub n_cpu_moe: u32,
    #[serde(default)]
    pub mmap: bool,
    #[serde(default = "d_true")]
    pub kv_offload: bool,
    #[serde(default)]
    pub swa_full: bool,
}

fn d_batch() -> u64 {
    2048
}
fn d_ubatch() -> u64 {
    512
}
fn d_true() -> bool {
    true
}
fn d_one() -> u64 {
    1
}
fn d_f16() -> String {
    "f16".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct PortableHardware {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(default)]
    pub gpu: Option<String>,
    #[serde(default)]
    pub vram_gb: Option<f64>,
    #[serde(default)]
    pub cpu: Option<String>,
    #[serde(default)]
    pub ram_gb: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct PortableBenchmark {
    #[serde(default)]
    pub prompt_tokens_per_second: Option<f64>,
    #[serde(default)]
    pub generation_tokens_per_second: Option<f64>,
    #[serde(default)]
    pub peak_vram_gb: Option<f64>,
    #[serde(default)]
    pub peak_ram_gb: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_version: Option<String>,
    #[serde(default)]
    pub verified_locally: bool,
}

// ---------------------------------------------------------------------------
// Conversión
// ---------------------------------------------------------------------------

fn cache_name(t: CacheType) -> String {
    t.as_arg().to_string()
}

impl Runtime {
    pub fn from_params(p: &EstimateParams) -> Self {
        Runtime {
            context_size: p.n_ctx,
            gpu_layers: match p.gpu_layers {
                GpuLayers::Auto => Ngl::Word("auto".into()),
                GpuLayers::All => Ngl::Word("all".into()),
                GpuLayers::Count(n) => Ngl::Count(n),
            },
            batch_size: p.n_batch,
            ubatch_size: p.n_ubatch,
            flash_attention: p.flash_attn,
            cache_type_k: cache_name(p.cache_type_k),
            cache_type_v: cache_name(p.cache_type_v),
            parallel: p.n_parallel,
            n_cpu_moe: p.n_cpu_moe,
            mmap: p.mmap,
            kv_offload: p.kv_offload,
            swa_full: p.swa_full,
        }
    }

    pub fn to_params(&self) -> Result<EstimateParams, String> {
        let kv = |s: &str| -> Result<CacheType, String> {
            serde_json::from_value(serde_json::Value::String(s.to_string()))
                .map_err(|_| format!("tipo de KV cache desconocido: {s}"))
        };
        Ok(EstimateParams {
            n_ctx: self.context_size,
            gpu_layers: match &self.gpu_layers {
                Ngl::Count(n) => GpuLayers::Count(*n),
                Ngl::Word(w) if w == "auto" => GpuLayers::Auto,
                Ngl::Word(w) if w == "all" => GpuLayers::All,
                Ngl::Word(w) => {
                    return Err(format!(
                        "gpu_layers debe ser un número, auto o all (no «{w}»)"
                    ));
                }
            },
            cache_type_k: kv(&self.cache_type_k)?,
            cache_type_v: kv(&self.cache_type_v)?,
            n_batch: self.batch_size,
            n_ubatch: self.ubatch_size,
            flash_attn: self.flash_attention,
            n_parallel: self.parallel,
            n_cpu_moe: self.n_cpu_moe,
            swa_full: self.swa_full,
            kv_offload: self.kv_offload,
            mmap: self.mmap,
        })
    }
}

fn file_name(p: &str) -> String {
    Path::new(p)
        .file_name()
        .map_or_else(|| p.to_string(), |f| f.to_string_lossy().into_owned())
}

fn gb(b: u64) -> f64 {
    (b as f64 / GIB as f64 * 100.0).round() / 100.0
}

/// Opciones para compartir: sin secretos ni rutas completas (salvo `include_private`).
fn shareable(
    opts: &ProfileOptions,
    cat: Option<&Catalog>,
    include_private: bool,
) -> ProfileOptions {
    let mut out = ProfileOptions::default();
    for s in Scope::ALL {
        for (k, v) in opts.scope(s) {
            let p = cat.and_then(|c| c.find(k));
            let secret = p.is_some_and(|p| p.secret) || is_secret_flag(k);
            let path = p.is_some_and(|p| p.kind == Kind::Path) || looks_like_path(v);
            let v = if include_private {
                v.clone()
            } else if secret {
                continue;
            } else if path {
                file_name(v)
            } else {
                v.clone()
            };
            out.scope_mut(s).insert(k.clone(), v);
        }
    }
    out
}

fn is_secret_flag(k: &str) -> bool {
    let k = k.trim_start_matches('-');
    matches!(k, "api-key" | "hf-token" | "hft" | "connect-code") || k.contains("token")
}

fn looks_like_path(v: &str) -> bool {
    v.contains(":\\") || v.starts_with('/') || v.starts_with("\\\\") || v.contains("\\Users\\")
}

/// Fecha ISO (UTC) de un instante Unix.
pub fn iso_date(t: i64) -> String {
    let days = t.div_euclid(86400);
    let secs = t.rem_euclid(86400);
    // Algoritmo de Howard Hinnant (civil_from_days).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

pub struct ExportInput<'a> {
    pub profile: &'a Profile,
    pub model: &'a ModelRecord,
    pub hardware: Option<&'a HardwareReport>,
    pub engine_version: Option<&'a str>,
    pub benchmark: Option<&'a Benchmark>,
    pub catalog: Option<&'a Catalog>,
    pub sha256: Option<String>,
    pub include_private: bool,
}

/// Perfil listo para compartir.
pub fn export(i: &ExportInput) -> ProfileFile {
    let m = i.model;
    let file = m
        .hf_file
        .as_deref()
        .map(file_name)
        .unwrap_or_else(|| file_name(&m.path.to_string_lossy()));
    let hardware = i.hardware.map(|h| {
        let g = h.primary_gpu().map(|(_, g)| g);
        PortableHardware {
            os: Some(h.os.clone()),
            gpu: g.map(|g| g.name.clone()),
            vram_gb: g.map(|g| gb(g.dedicated_vram)),
            cpu: Some(h.cpu.brand.trim().to_string()),
            ram_gb: Some(gb(h.memory.total)),
            backend: Some(format!("{:?}", h.recommended_backend).to_lowercase()),
        }
    });
    let benchmark = i.benchmark.map(|b| PortableBenchmark {
        prompt_tokens_per_second: b.prompt_tps.map(|x| (x * 10.0).round() / 10.0),
        generation_tokens_per_second: b.gen_tps.map(|x| (x * 10.0).round() / 10.0),
        peak_vram_gb: b.proc_vram.map(gb),
        peak_ram_gb: None,
        method: Some(
            "Prueba fija de LLMCC (prefill de un prompt de ~500 tokens y 128 tokens generados)"
                .into(),
        ),
        date: Some(iso_date(b.created_at)),
        engine_version: b.engine_version.clone(),
        verified_locally: true,
    });
    ProfileFile {
        schema_version: SCHEMA_VERSION,
        profile: PortableProfile {
            name: i.profile.name.clone(),
            task: i.profile.task.clone(),
            description: None,
            engine: "llama.cpp".into(),
            engine_version: i.engine_version.map(str::to_string),
            backend: i
                .hardware
                .map(|h| format!("{:?}", h.recommended_backend).to_lowercase()),
            model: PortableModel {
                name: m.name.clone(),
                repository: m.hf_repo.clone(),
                file,
                quantization: m.quantization.clone(),
                sha256: i.sha256.clone(),
                size_bytes: Some(m.size_bytes),
                architecture: Some(m.architecture.clone()),
                path: i
                    .include_private
                    .then(|| m.path.to_string_lossy().into_owned()),
            },
            runtime: Runtime::from_params(&i.profile.params),
            options: shareable(&i.profile.options, i.catalog, i.include_private),
            port: Some(i.profile.port),
        },
        hardware,
        benchmark,
    }
}

/// SHA-256 de un archivo (lee por bloques: un modelo grande tarda).
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 4 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(crate::download::hex(&h.finalize()))
}

pub fn to_yaml(f: &ProfileFile) -> String {
    let body = serde_yaml::to_string(f).unwrap_or_default();
    format!(
        "# Perfil de LLMCC (Local LLM Control Center). Se puede importar con `llmcc profile import`.\n{body}"
    )
}

pub fn to_json(f: &ProfileFile) -> String {
    serde_json::to_string_pretty(f).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Importación
// ---------------------------------------------------------------------------

/// Claves que suenan a ejecutar algo: se rechazan en cualquier nivel.
const COMMAND_KEYS: [&str; 12] = [
    "command",
    "commands",
    "cmd",
    "script",
    "scripts",
    "exec",
    "shell",
    "run",
    "args",
    "extra_args",
    "hooks",
    "env",
];

/// Flags que hacen que llama-server ejecute código o herramientas.
const EXEC_FLAGS: [&str; 9] = [
    "--tools",
    "--tools-runtime",
    "--agent",
    "--mcp-servers-config",
    "--mcp-servers-json",
    "--allow-unauthenticated-tools",
    "--ui-mcp-proxy",
    "--webui-mcp-proxy",
    "--ui-agent",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Change {
    pub field: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Imported {
    pub file: ProfileFile,
    pub params: EstimateParams,
    pub options: ProfileOptions,
    /// Lo que se ha quitado o cambiado al leerlo (rutas, secretos…).
    pub warnings: Vec<String>,
}

fn clean_text(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

fn find_command_keys(v: &serde_json::Value, path: &str, out: &mut Vec<String>) {
    match v {
        serde_json::Value::Object(m) => {
            for (k, x) in m {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                // Dentro de `options` las claves son flags (`--…`), no campos.
                if !k.starts_with('-') && COMMAND_KEYS.contains(&k.to_ascii_lowercase().as_str()) {
                    out.push(p.clone());
                }
                find_command_keys(x, &p, out);
            }
        }
        serde_json::Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                find_command_keys(x, &format!("{path}[{i}]"), out);
            }
        }
        _ => {}
    }
}

/// Lee y valida un perfil (YAML o JSON). `cat` es el catálogo del motor
/// instalado: sin él solo se hacen las comprobaciones estructurales.
pub fn import(text: &str, cat: Option<&Catalog>) -> Result<Imported, Vec<String>> {
    if text.len() > MAX_BYTES {
        return Err(vec![format!(
            "El archivo ocupa {} KiB: un perfil no pasa de {} KiB.",
            text.len() / 1024,
            MAX_BYTES / 1024
        )]);
    }
    // YAML es un superconjunto de JSON: un único lector para los dos.
    let raw: serde_json::Value =
        serde_yaml::from_str(text).map_err(|e| vec![format!("No es un YAML/JSON válido: {e}")])?;
    let mut cmds = Vec::new();
    find_command_keys(&raw, "", &mut cmds);
    if !cmds.is_empty() {
        return Err(vec![format!(
            "El perfil incluye {}: LLMCC no importa comandos ni scripts.",
            cmds.join(", ")
        )]);
    }
    match raw.get("schema_version").and_then(|v| v.as_u64()) {
        Some(v) if v == SCHEMA_VERSION as u64 => {}
        Some(v) => {
            return Err(vec![format!(
                "Versión de esquema {v} no admitida (esta versión de LLMCC lee la {SCHEMA_VERSION})."
            )]);
        }
        None => {
            return Err(vec![
                "Falta schema_version: no parece un perfil de LLMCC.".into(),
            ]);
        }
    }
    let mut file: ProfileFile =
        serde_json::from_value(raw).map_err(|e| vec![format!("Esquema: {e}")])?;

    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let p = &mut file.profile;
    p.name = clean_text(&p.name, 60);
    if p.name.is_empty() {
        errors.push("El perfil no tiene nombre.".into());
    }
    p.description = p.description.as_deref().map(|d| clean_text(d, 2000));
    p.task = p.task.as_deref().map(|t| clean_text(t, 20));
    if p.engine != "llama.cpp" {
        errors.push(format!(
            "Motor «{}» no admitido: solo llama.cpp.",
            clean_text(&p.engine, 40)
        ));
    }
    p.model.file = clean_text(&file_name(&p.model.file), 255);
    if p.model.path.take().is_some() {
        warnings.push(
            "Se ignora la ruta del modelo del autor: se busca el archivo en tu Biblioteca.".into(),
        );
    }
    if let Some(h) = &p.model.sha256
        && !(h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
    {
        errors.push("model.sha256 no es un SHA-256 (64 caracteres hexadecimales).".into());
    }
    let r = &p.runtime;
    if r.context_size > 4 * 1024 * 1024 {
        errors.push("runtime.context_size es desproporcionado (más de 4M tokens).".into());
    }
    if !(1..=65536).contains(&r.batch_size) || !(1..=65536).contains(&r.ubatch_size) {
        errors.push("runtime.batch_size y ubatch_size deben estar entre 1 y 65536.".into());
    }
    if !(1..=64).contains(&r.parallel) {
        errors.push("runtime.parallel debe estar entre 1 y 64.".into());
    }
    if r.n_cpu_moe > 4096 {
        errors.push("runtime.n_cpu_moe fuera de rango.".into());
    }
    if let Some(port) = p.port
        && port < 1024
    {
        errors.push("El puerto debe ser 1024 o mayor.".into());
    }
    let params = match r.to_params() {
        Ok(x) => Some(x),
        Err(e) => {
            errors.push(format!("runtime: {e}"));
            None
        }
    };

    let mut options = ProfileOptions::default();
    for s in Scope::ALL {
        for (k, v) in p.options.scope(s) {
            let valid_name = k.len() <= 64
                && (k.starts_with("--") || k.starts_with('-'))
                && k.trim_start_matches('-')
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
            if !valid_name {
                errors.push(format!(
                    "«{}» no es un flag de llama-server.",
                    clean_text(k, 40)
                ));
                continue;
            }
            if v.len() > 8192 || v.chars().any(|c| c.is_control()) {
                errors.push(format!(
                    "El valor de {k} es demasiado largo o tiene caracteres de control."
                ));
                continue;
            }
            let param = cat.and_then(|c| c.find(k));
            let key = param.map_or(k.as_str(), |p| p.key.as_str());
            if EXEC_FLAGS.contains(&key) || EXEC_FLAGS.contains(&k.as_str()) {
                errors.push(format!(
                    "{k} da al modelo herramientas que ejecutan código: no se importa. Actívalo a mano si confías en el perfil."
                ));
                continue;
            }
            if is_secret_flag(k) || param.is_some_and(|p| p.secret) {
                warnings.push(format!("Se quita {k}: los secretos no se importan."));
                continue;
            }
            if param.is_some_and(|p| p.kind == Kind::Path) || looks_like_path(v) {
                warnings.push(format!(
                    "Se quita {k} ({}): las rutas de otro equipo no sirven aquí; elígelo en el configurador.",
                    clean_text(&file_name(v), 80)
                ));
                continue;
            }
            if let Some(c) = cat {
                let Some(param) = c.find(k) else {
                    errors.push(format!("Tu llama-server no tiene {k}."));
                    continue;
                };
                match &param.status {
                    Status::Editable => {}
                    Status::Simple => {
                        errors.push(format!("{k} va en runtime, no en options."));
                        continue;
                    }
                    Status::Managed(_) | Status::Excluded(_) | Status::Removed => {
                        errors.push(format!("{k} no se puede fijar desde un perfil."));
                        continue;
                    }
                }
                if let Some(e) = check_value(param, k, v) {
                    errors.push(e);
                    continue;
                }
                if k == "--chat-template" {
                    warnings.push(
                        "Trae una plantilla de chat propia: revísala antes de usarla.".into(),
                    );
                }
            }
            options.scope_mut(s).insert(k.clone(), v.clone());
        }
    }
    p.options = options.clone();
    match (errors.is_empty(), params) {
        (true, Some(params)) => Ok(Imported {
            file,
            params,
            options,
            warnings,
        }),
        _ => Err(errors),
    }
}

/// Cambios respecto a lo que hay ahora (perfil del mismo nombre o controles).
pub fn diff(
    before: Option<(&EstimateParams, &ProfileOptions, u16)>,
    after: (&EstimateParams, &ProfileOptions, Option<u16>),
) -> Vec<Change> {
    let fields = |p: &EstimateParams| -> Vec<(&'static str, String)> {
        let r = Runtime::from_params(p);
        vec![
            ("Contexto", r.context_size.to_string()),
            (
                "Capas en GPU",
                match r.gpu_layers {
                    Ngl::Count(n) => n.to_string(),
                    Ngl::Word(w) => w,
                },
            ),
            ("Caché K", r.cache_type_k),
            ("Caché V", r.cache_type_v),
            (
                "Flash Attention",
                if r.flash_attention { "sí" } else { "no" }.into(),
            ),
            ("Batch", r.batch_size.to_string()),
            ("Ubatch", r.ubatch_size.to_string()),
            ("Slots (--parallel)", r.parallel.to_string()),
            ("Expertos MoE en CPU", r.n_cpu_moe.to_string()),
            ("mmap", if r.mmap { "sí" } else { "no" }.into()),
            ("KV en GPU", if r.kv_offload { "sí" } else { "no" }.into()),
        ]
    };
    let mut out = Vec::new();
    let new = fields(after.0);
    let old = before.map(|b| fields(b.0));
    for (i, (name, v)) in new.into_iter().enumerate() {
        let b = old.as_ref().map(|o| o[i].1.clone());
        if b.as_deref() != Some(v.as_str()) {
            out.push(Change {
                field: name.into(),
                before: b,
                after: Some(v),
            });
        }
    }
    if let Some(port) = after.2
        && before.map(|b| b.2) != Some(port)
    {
        out.push(Change {
            field: "Puerto".into(),
            before: before.map(|b| b.2.to_string()),
            after: Some(port.to_string()),
        });
    }
    let empty = ProfileOptions::default();
    let bo: BTreeMap<String, String> = before.map_or(&empty, |b| b.1).flatten();
    let ao: Options = after.1.flatten();
    for k in bo
        .keys()
        .chain(ao.keys())
        .collect::<std::collections::BTreeSet<_>>()
    {
        let (b, a) = (bo.get(k), ao.get(k));
        if b != a {
            let show = |v: Option<&String>| {
                v.map(|v| {
                    if v.is_empty() {
                        "activado".into()
                    } else {
                        v.clone()
                    }
                })
            };
            out.push(Change {
                field: k.clone(),
                before: show(b),
                after: show(a),
            });
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Adapted {
    pub params: EstimateParams,
    pub estimate: Estimate,
    pub assessment: Assessment,
    pub fits: bool,
    pub notes: Vec<String>,
}

/// Adapta un perfil a este PC: recalcula `-ngl` y `--n-cpu-moe` y avisa si no cabe.
pub fn adapt(
    p: &EstimateParams,
    m: &ModelInfo,
    hw: Option<&PortableHardware>,
    b: &Budget,
    a: &Assumptions,
) -> Adapted {
    let mut notes = Vec::new();
    let mut params = p.clone();
    let gpu = b.vram_available.is_some() && !b.unified_memory;
    // Capas: las que quepan aquí, no las del equipo del autor.
    if gpu {
        let all = m.n_layer + 1;
        let wanted = match params.gpu_layers {
            GpuLayers::Count(n) => Some(n.min(all)),
            GpuLayers::All => Some(all),
            GpuLayers::Auto => None,
        };
        let shown = |w: u32| {
            if w >= all {
                "todas".to_string()
            } else {
                w.to_string()
            }
        };
        if m.is_moe()
            && let Some(n) = optimal_n_cpu_moe(m, &params, b, a)
        {
            if n != params.n_cpu_moe {
                notes.push(format!(
                    "Expertos MoE en CPU recalculados para tu VRAM: {n} (el perfil traía {}).",
                    params.n_cpu_moe
                ));
            }
            if let Some(w) = wanted
                && w < all
            {
                notes.push(format!(
                    "-ngl: todas las capas en la GPU (el perfil traía {w})."
                ));
            }
            params.n_cpu_moe = n;
            params.gpu_layers = GpuLayers::All;
        } else {
            let fit = fit_gpu_layers(m, &params, b, a);
            if let Some(w) = wanted
                && w != fit.min(all)
            {
                notes.push(format!(
                    "-ngl recalculado para tu GPU: {} de {all} capas (el perfil traía {}).",
                    shown(fit),
                    shown(w)
                ));
                params.gpu_layers = if fit >= all {
                    GpuLayers::All
                } else {
                    GpuLayers::Count(fit)
                };
            }
        }
    } else if params.gpu_layers != GpuLayers::Count(0) {
        notes.push("Este PC no tiene GPU dedicada: todo irá en la CPU.".into());
        params.gpu_layers = GpuLayers::Count(0);
    }
    if let Some(train) = m.context_length
        && params.n_ctx > train
    {
        notes.push(format!(
            "El contexto del perfil ({}) supera el de entrenamiento del modelo ({train}).",
            params.n_ctx
        ));
    }
    let e = estimate(m, &params, b, a);
    let s = assess(m, &params, &e, b, a);
    let ok = fits(s.verdict);
    if !ok {
        match max_context(m, &params, b, a) {
            Some(c) => notes.push(format!(
                "Con {} de contexto no cabe en este PC; cabe hasta {c}.",
                params.n_ctx
            )),
            None => notes.push("No cabe en este PC ni con el contexto mínimo.".into()),
        }
    }
    if let Some(h) = hw
        && let (Some(theirs), Some(ours)) = (h.vram_gb, b.vram_total)
    {
        let ours = gb(ours);
        if (theirs - ours).abs() > 1.0 {
            notes.push(format!(
                "Se creó en un equipo con {theirs:.0} GiB de VRAM{}; aquí hay {ours:.0} GiB.",
                h.gpu
                    .as_deref()
                    .map(|g| format!(" ({})", clean_text(g, 60)))
                    .unwrap_or_default()
            ));
        }
    }
    Adapted {
        params,
        estimate: e,
        assessment: s,
        fits: ok,
        notes,
    }
}

/// Busca en la biblioteca el modelo del perfil: por repositorio y archivo, y si
/// no, por nombre de archivo.
pub fn find_model<'a>(f: &ProfileFile, models: &'a [ModelRecord]) -> Option<&'a ModelRecord> {
    let pm = &f.profile.model;
    let same_file = |m: &ModelRecord| {
        m.path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&pm.file))
            || m.hf_file
                .as_deref()
                .map(file_name)
                .is_some_and(|n| n.eq_ignore_ascii_case(&pm.file))
    };
    models
        .iter()
        .filter(|m| !m.missing)
        .find(|m| pm.repository.is_some() && m.hf_repo == pm.repository && same_file(m))
        .or_else(|| models.iter().filter(|m| !m.missing).find(|m| same_file(m)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELP: &str = include_str!("../tests/fixtures/help-b13019.txt");

    fn cat() -> Catalog {
        crate::params::parse_help(HELP, Some("13019".into()))
    }

    fn record() -> ModelRecord {
        let info = crate::estimate::tests::llama3_8b();
        let mut r = ModelRecord::from_info(&info, 0);
        r.path = r"C:\Users\Alguien\modelos\Llama-3.1-8B-Q4_K_M.gguf".into();
        r.hf_repo = Some("org/Llama-3.1-8B-GGUF".into());
        r
    }

    fn profile() -> Profile {
        let mut options = ProfileOptions::default();
        options.generation.insert("--temp".into(), "0.2".into());
        options
            .server
            .insert("--api-key".into(), "sk-secreto".into());
        options.load.insert(
            "--mmproj".into(),
            r"C:\Users\Alguien\modelos\mmproj.gguf".into(),
        );
        options.agent.insert("--jinja".into(), "".into());
        Profile {
            id: 1,
            model_id: 1,
            name: "Programación 32K".into(),
            params: EstimateParams {
                n_ctx: 32768,
                gpu_layers: GpuLayers::Count(20),
                cache_type_k: CacheType::Q8_0,
                cache_type_v: CacheType::Q8_0,
                ..Default::default()
            },
            port: 18500,
            options,
            task: Some("code".into()),
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "usa rutas o programas de Windows")]
    fn export_hides_private_data_and_roundtrips() {
        let c = cat();
        let (pr, rec) = (profile(), record());
        let bench = Benchmark {
            prompt_tps: Some(1234.56),
            gen_tps: Some(87.04),
            proc_vram: Some(6 * GIB),
            created_at: 1_796_500_000,
            ..Default::default()
        };
        let f = export(&ExportInput {
            profile: &pr,
            model: &rec,
            hardware: None,
            engine_version: Some("13019"),
            benchmark: Some(&bench),
            catalog: Some(&c),
            sha256: None,
            include_private: false,
        });
        let y = to_yaml(&f);
        assert!(!y.contains("Alguien"), "{y}");
        assert!(!y.contains("sk-secreto"), "{y}");
        assert!(y.contains("schema_version: 1"));
        assert!(y.contains("mmproj.gguf"));
        assert!(y.contains("generation_tokens_per_second: 87.0"));
        assert_eq!(
            f.benchmark.as_ref().unwrap().date.as_deref(),
            Some("2026-12-05T19:46:40Z")
        );

        // Lo exportado se vuelve a importar igual (salvo la ruta del mmproj, que se quita).
        let i = import(&y, Some(&c)).unwrap();
        assert_eq!(i.params.n_ctx, 32768);
        assert_eq!(i.params.cache_type_v, CacheType::Q8_0);
        assert_eq!(
            i.options.generation.get("--temp").map(String::as_str),
            Some("0.2")
        );
        assert!(i.options.load.is_empty() || !i.options.load.contains_key("--mmproj"));
        assert!(i.warnings.iter().any(|w| w.contains("--mmproj")));
        // JSON también.
        assert!(import(&to_json(&f), Some(&c)).is_ok());

        // Con include_private viajan la ruta y el secreto.
        let p = export(&ExportInput {
            profile: &pr,
            model: &rec,
            hardware: None,
            engine_version: None,
            benchmark: None,
            catalog: Some(&c),
            sha256: None,
            include_private: true,
        });
        let y = to_yaml(&p);
        assert!(y.contains("Alguien") && y.contains("sk-secreto"));
    }

    #[test]
    fn the_vision_document_example_imports() {
        let y = r#"
schema_version: 1
profile:
  name: "Equilibrio para chat local"
  engine: "llama.cpp"
  engine_version: "version-validada"
  model:
    repository: "organizacion/modelo-GGUF"
    file: "modelo-Q4_K_M.gguf"
    quantization: "Q4_K_M"
    sha256: null
  runtime:
    context_size: 16384
    gpu_layers: 20
    batch_size: 512
    ubatch_size: 128
    flash_attention: true
hardware:
  gpu: "rellenar"
  vram_gb: null
  cpu: "rellenar"
  ram_gb: null
benchmark:
  generation_tokens_per_second: null
  peak_vram_gb: null
  peak_ram_gb: null
  verified_locally: false
"#;
        let i = import(y, Some(&cat())).unwrap();
        assert_eq!(i.params.gpu_layers, GpuLayers::Count(20));
        assert_eq!(i.params.n_ubatch, 128);
    }

    #[test]
    fn rejects_commands_scripts_and_bad_values() {
        let c = cat();
        let base = |extra: &str| {
            format!(
                "schema_version: 1\nprofile:\n  name: x\n  engine: llama.cpp\n  model: {{ file: m.gguf }}\n  runtime: {{ context_size: 4096, gpu_layers: auto }}\n{extra}"
            )
        };
        let err = |y: String| import(&y, Some(&c)).unwrap_err().join(" | ");
        assert!(err(base("  command: \"rm -rf /\"\n")).contains("comandos"));
        assert!(err(base("hooks: [a]\n")).contains("comandos"));
        assert!(
            err(base("  options:\n    agent: { \"--tools\": all }\n")).contains("ejecutan código")
        );
        assert!(
            err(base(
                "  options:\n    agent: { \"--mcp-servers-json\": \"{}\" }\n"
            ))
            .contains("ejecutan código")
        );
        assert!(
            err(base(
                "  options:\n    generation: { \"--temp\": caliente }\n"
            ))
            .contains("--temp")
        );
        assert!(err(base("  options:\n    load: { \"--ctx-size\": \"9\" }\n")).contains("runtime"));
        assert!(
            err(base("  options:\n    server: { \"--port\": \"9\" }\n")).contains("no se puede")
        );
        assert!(
            err(base("  options:\n    load: { \"--inventado\": \"\" }\n")).contains("no tiene")
        );
        assert!(err(base("  options:\n    load: { \"; rm\": \"\" }\n")).contains("no es un flag"));
        assert!(err(base("unknown_field: 1\n")).contains("Esquema"));
        assert!(err("schema_version: 2\nprofile: {}".into()).contains("esquema 2"));
        assert!(err("{{{".into()).contains("válido"));
        let big = "#".repeat(MAX_BYTES + 1);
        assert!(err(big).contains("KiB"));
        // Secretos y rutas se quitan con aviso, no rompen la importación.
        let ok = import(
            &base("  options:\n    server: { \"--api-key\": abc }\n    load: { \"--lora\": 'C:\\x\\a.gguf' }\n"),
            Some(&c),
        )
        .unwrap();
        assert!(ok.options.is_empty());
        assert_eq!(ok.warnings.len(), 2);
        // Texto no confiable: sin caracteres de control y acotado.
        let ok = import(
            &base("").replace("name: x", "name: \"a\\u0007b\""),
            Some(&c),
        )
        .unwrap();
        assert_eq!(ok.file.profile.name, "ab");
    }

    #[test]
    fn diff_and_adapt() {
        let pr = profile();
        let mut other = pr.params.clone();
        other.n_ctx = 8192;
        let ch = diff(
            Some((&pr.params, &ProfileOptions::default(), 18500)),
            (&other, &pr.options, Some(18501)),
        );
        assert!(
            ch.iter()
                .any(|c| c.field == "Contexto" && c.after.as_deref() == Some("8192"))
        );
        assert!(ch.iter().any(|c| c.field == "Puerto"));
        assert!(ch.iter().any(|c| c.field == "--temp" && c.before.is_none()));
        assert!(
            ch.iter()
                .any(|c| c.field == "--jinja" && c.after.as_deref() == Some("activado"))
        );

        let m = crate::estimate::tests::llama3_8b();
        let b = Budget {
            ram_total: 32 * GIB,
            ram_available: 20 * GIB,
            vram_total: Some(4 * GIB),
            vram_available: Some(4 * GIB),
            unified_memory: false,
        };
        let a = adapt(
            &EstimateParams {
                gpu_layers: GpuLayers::All,
                ..Default::default()
            },
            &m,
            Some(&PortableHardware {
                vram_gb: Some(24.0),
                ..Default::default()
            }),
            &b,
            &Assumptions::default(),
        );
        assert!(matches!(a.params.gpu_layers, GpuLayers::Count(n) if n < 33));
        assert!(a.notes.iter().any(|n| n.contains("-ngl")));
        assert!(a.notes.iter().any(|n| n.contains("24 GiB")));
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "usa rutas o programas de Windows")]
    fn finds_the_model_by_file() {
        let rec = record();
        let f = ProfileFile {
            schema_version: 1,
            profile: PortableProfile {
                name: "x".into(),
                task: None,
                description: None,
                engine: "llama.cpp".into(),
                engine_version: None,
                backend: None,
                model: PortableModel {
                    file: "llama-3.1-8b-q4_k_m.gguf".into(),
                    ..Default::default()
                },
                runtime: Runtime::from_params(&EstimateParams::default()),
                options: Default::default(),
                port: None,
            },
            hardware: None,
            benchmark: None,
        };
        assert!(find_model(&f, std::slice::from_ref(&rec)).is_some());
    }
}
