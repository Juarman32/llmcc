//! Catálogo de parámetros de `llama-server` generado a partir de su `--help`.
//!
//! Cada versión de llama.cpp añade, renombra y retira opciones, así que LLMCC no
//! mantiene una lista fija: lee la ayuda del motor activo y deduce de ella el flag
//! y sus alias, el tipo de valor, los valores admitidos, el valor por defecto y la
//! descripción. El resultado se guarda en caché por versión (tabla `catalogs`).
//!
//! Encima del catálogo:
//! * cada parámetro se clasifica por **grupo** (lo que se ve en el configurador) y
//!   por **ámbito** de perfil: servidor, carga, generación o agente;
//! * [`validate`] comprueba tipos, rangos y conflictos conocidos;
//! * los valores elegidos se guardan como `flag → valor` ([`Options`]) y se pasan
//!   tal cual a llama-server ([`option_args`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::estimate::{EstimateParams, GpuLayers};
use crate::ggml::CacheType;
use crate::gguf::ModelInfo;

/// Ámbito de un parámetro dentro de un perfil (documento de visión, 7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Red, API, slots y registro: cómo atiende el servidor.
    Server,
    /// Cómo se carga el modelo: GPU, contexto, KV, CPU, multimodal, especulativo.
    Load,
    /// Valores por defecto de muestreo (cada petición puede cambiarlos).
    Generation,
    /// Plantilla de chat, razonamiento y herramientas.
    Agent,
}

impl Scope {
    pub const ALL: [Scope; 4] = [Scope::Server, Scope::Load, Scope::Generation, Scope::Agent];

    pub fn label(self) -> &'static str {
        match self {
            Scope::Server => "Servidor",
            Scope::Load => "Carga",
            Scope::Generation => "Generación",
            Scope::Agent => "Agente",
        }
    }
}

/// Grupo del configurador avanzado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Network,
    Model,
    Gpu,
    Context,
    Cpu,
    Sampling,
    Slots,
    Chat,
    Multimodal,
    Speculative,
    Agent,
    Logging,
    Other,
}

impl Group {
    pub const ALL: [Group; 13] = [
        Group::Network,
        Group::Model,
        Group::Gpu,
        Group::Context,
        Group::Cpu,
        Group::Sampling,
        Group::Slots,
        Group::Chat,
        Group::Multimodal,
        Group::Speculative,
        Group::Agent,
        Group::Logging,
        Group::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::Network => "Servidor y red",
            Group::Model => "Carga del modelo",
            Group::Gpu => "GPU y reparto",
            Group::Context => "Contexto y KV cache",
            Group::Cpu => "CPU e hilos",
            Group::Sampling => "Muestreo y generación",
            Group::Slots => "Slots y caché de prompts",
            Group::Chat => "Plantilla de chat y razonamiento",
            Group::Multimodal => "Multimodal",
            Group::Speculative => "Decodificación especulativa",
            Group::Agent => "Herramientas y agente",
            Group::Logging => "Registro",
            Group::Other => "Otros",
        }
    }

    pub fn scope(self) -> Scope {
        match self {
            Group::Network | Group::Slots | Group::Logging => Scope::Server,
            Group::Sampling => Scope::Generation,
            Group::Chat | Group::Agent => Scope::Agent,
            Group::Model
            | Group::Gpu
            | Group::Context
            | Group::Cpu
            | Group::Multimodal
            | Group::Speculative
            | Group::Other => Scope::Load,
        }
    }
}

/// Tipo de valor deducido del marcador de la ayuda (`N`, `FNAME`, `{a,b}`…).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Sin valor: el flag está o no está.
    Flag,
    /// Pareja `--x` / `--no-x`.
    Toggle,
    Int,
    Float,
    /// Uno de [`Param::choices`].
    Choice,
    Path,
    /// Lista o texto libre.
    Text,
}

/// Quién decide el valor de un parámetro.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "reason")]
pub enum Status {
    /// Se puede fijar en el configurador.
    Editable,
    /// Lo fijan los controles del modo sencillo porque cambia la estimación.
    Simple,
    /// Lo pone LLMCC (modelo, puerto, métricas…).
    Managed(String),
    /// No se ofrece (descarga modelos, sale sin lanzar el servidor, rompe la lectura del registro…).
    Excluded(String),
    /// La versión instalada lo marca como retirado.
    Removed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Param {
    /// Flag largo canónico (`--ctx-size`).
    pub key: String,
    /// Todas las formas positivas: cortas y largas.
    pub flags: Vec<String>,
    /// Formas negativas de un [`Kind::Toggle`] (`--no-kv-offload`).
    pub negatives: Vec<String>,
    pub kind: Kind,
    /// Marcador de la ayuda (`N`, `TYPE`, `{none,linear,yarn}`).
    pub placeholder: Option<String>,
    /// Valores admitidos. En [`Kind::Int`] son palabras aceptadas además de números (`auto`).
    pub choices: Vec<String>,
    /// El valor es opcional (`--flash-attn [on|off|auto]`).
    pub optional_value: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub default: Option<String>,
    pub help: String,
    pub env: Option<String>,
    /// Sección de la ayuda (`common`, `sampling`, `speculative`…).
    pub section: String,
    pub group: Group,
    pub scope: Scope,
    pub status: Status,
    /// Valor de muestreo que cada petición puede cambiar: como opción del servidor
    /// solo fija el valor por defecto.
    pub per_request: bool,
    /// Contiene secretos (no se exporta).
    pub secret: bool,
}

impl Param {
    pub fn matches(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f == flag) || self.negatives.iter().any(|f| f == flag)
    }

    pub fn is_negative(&self, flag: &str) -> bool {
        self.negatives.iter().any(|f| f == flag)
    }

    /// Forma negativa preferida (larga).
    pub fn negative(&self) -> Option<&str> {
        self.negatives
            .iter()
            .find(|f| f.starts_with("--"))
            .or(self.negatives.first())
            .map(|s| s.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Catalog {
    pub version: Option<String>,
    pub params: Vec<Param>,
}

impl Catalog {
    pub fn find(&self, flag: &str) -> Option<&Param> {
        self.params.iter().find(|p| p.matches(flag))
    }

    pub fn by_key(&self, key: &str) -> Option<&Param> {
        self.params.iter().find(|p| p.key == key)
    }

    /// Versión y flags que admite el motor (sin los retirados), para las reglas.
    pub fn caps(&self) -> crate::engine::ServerCapabilities {
        crate::engine::ServerCapabilities {
            version: self.version.clone(),
            flags: self
                .params
                .iter()
                .filter(|p| !matches!(p.status, Status::Removed))
                .flat_map(|p| p.flags.iter().chain(p.negatives.iter()).cloned())
                .collect(),
        }
    }

    /// Ámbito de un flag; los desconocidos se tratan como de carga.
    pub fn scope_of(&self, flag: &str) -> Scope {
        self.find(flag).map_or(Scope::Load, |p| p.scope)
    }
}

// ---------------------------------------------------------------------------
// Lectura del --help
// ---------------------------------------------------------------------------

/// Sube al cambiar el lector: invalida los catálogos guardados en caché.
const PARSER_VERSION: u32 = 1;

/// Catálogo del motor: de la caché si esa versión ya se leyó; si no, de `--help`
/// (y se guarda). Sin versión conocida no se guarda en caché.
pub async fn load_catalog(
    bin: &std::path::Path,
    cache: Option<&std::sync::Mutex<crate::Store>>,
) -> Result<Catalog, crate::engine::EngineError> {
    let version = crate::engine::server_version(bin).await?;
    let key = version.as_ref().map(|v| format!("{v}#p{PARSER_VERSION}"));
    if let (Some(k), Some(db)) = (&key, cache)
        && let Ok(s) = db.lock()
        && let Ok(Some(c)) = s.catalog(k)
    {
        return Ok(c);
    }
    let help = crate::engine::server_help(bin).await?;
    let c = parse_help(&help, version);
    if let (Some(k), Some(db)) = (&key, cache)
        && !c.params.is_empty()
        && let Ok(s) = db.lock()
    {
        let _ = s.save_catalog(k, &c);
    }
    Ok(c)
}

struct RawEntry {
    head: String,
    desc: Vec<String>,
    section: String,
}

/// Genera el catálogo a partir de la salida de `llama-server --help`.
pub fn parse_help(help: &str, version: Option<String>) -> Catalog {
    let mut entries: Vec<RawEntry> = Vec::new();
    let mut section = "common".to_string();
    for line in help.lines() {
        let line = line.trim_end();
        if let Some(rest) = line.strip_prefix("-----") {
            section = rest
                .trim_matches(|c: char| c == '-' || c.is_whitespace())
                .trim_end_matches(" params")
                .to_string();
            continue;
        }
        if line.is_empty() {
            continue;
        }
        if line.starts_with('-') {
            let (head, desc) = split_head(line);
            entries.push(RawEntry {
                head: head.to_string(),
                desc: if desc.is_empty() {
                    vec![]
                } else {
                    vec![desc.to_string()]
                },
                section: section.clone(),
            });
        } else if let Some(e) = entries.last_mut() {
            e.desc.push(line.trim().to_string());
        }
    }
    let mut params: Vec<Param> = entries.into_iter().filter_map(build_param).collect();
    // Un flag repetido en dos secciones: se queda la primera aparición.
    let mut seen = std::collections::HashSet::new();
    params.retain(|p| seen.insert(p.key.clone()));
    Catalog { version, params }
}

/// Separa la columna de flags de la descripción: la ayuda las separa con dos o
/// más espacios (a partir de la columna 7, antes solo hay alias cortos con relleno).
fn split_head(line: &str) -> (&str, &str) {
    let b = line.as_bytes();
    let mut i = 7.min(b.len());
    while i + 1 < b.len() {
        if b[i] == b' ' && b[i + 1] == b' ' {
            let rest = line[i..].trim_start();
            if !rest.is_empty() {
                return (line[..i].trim(), rest);
            }
        }
        i += 1;
    }
    (line.trim(), "")
}

fn is_negative_name(f: &str) -> bool {
    f.starts_with("--no-") || f.starts_with("-no-")
}

fn build_param(e: RawEntry) -> Option<Param> {
    // "-ngl,  --gpu-layers, --n-gpu-layers N" → elementos separados por ", ".
    let items: Vec<&str> = e
        .head
        .split(", ")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let mut names: Vec<String> = Vec::new();
    let mut value = String::new();
    for it in &items {
        let (name, val) = match it.split_once(' ') {
            Some((n, v)) => (n, v.trim()),
            None => (*it, ""),
        };
        if !name.starts_with('-') {
            continue;
        }
        names.push(name.to_string());
        if !val.is_empty() {
            value = val.to_string();
        }
    }
    if names.is_empty() {
        return None;
    }
    // Negativas: desde el primer `--no-x`, incluido el alias corto que lo precede
    // (`-nkvo, --no-kv-offload`), siempre que antes haya una forma positiva larga.
    let mut negatives = Vec::new();
    if let Some(i) = names.iter().position(|n| is_negative_name(n))
        && i > 0
    {
        let mut start = i;
        if !names[i - 1].starts_with("--") && names[..i - 1].iter().any(|n| n.starts_with("--")) {
            start = i - 1;
        }
        negatives = names.split_off(start);
    }
    let positives = names;
    let key = positives
        .iter()
        .find(|n| n.starts_with("--"))
        .or(positives.first())?
        .clone();
    let desc = e.desc.join(" ");
    let help = clean_help(&desc);
    let env = desc
        .split("(env: ")
        .nth(1)
        .and_then(|s| s.split(')').next())
        .map(|s| s.trim().to_string());
    let default = parse_default(&help);
    let bare = key.trim_start_matches('-').to_string();

    let mut kind;
    let mut choices: Vec<String> = Vec::new();
    let mut optional_value = false;
    let (mut min, mut max) = (None, None);
    let v = value.as_str();
    if v.is_empty() {
        kind = if negatives.is_empty() {
            Kind::Flag
        } else {
            Kind::Toggle
        };
    } else if v.starts_with('[') && v.contains('|') {
        kind = Kind::Choice;
        optional_value = true;
        choices = split_choices(v.trim_matches(|c| c == '[' || c == ']'), '|');
    } else if v.starts_with('{') {
        kind = Kind::Choice;
        choices = split_choices(v.trim_matches(|c| c == '{' || c == '}'), ',');
    } else if v.starts_with('<') && v.contains('|') {
        kind = Kind::Choice;
        choices = split_choices(v.trim_matches(|c| c == '<' || c == '>'), '|');
    } else if let Some(r) = v.strip_prefix('<').and_then(|s| s.strip_suffix('>'))
        && let Some((a, b)) = r.split_once("...")
    {
        kind = Kind::Int;
        min = a.trim().parse().ok();
        max = b.trim().parse().ok();
    } else if desc.contains("allowed values:") {
        kind = Kind::Choice;
        let list = desc.split("allowed values:").nth(1).unwrap_or("");
        let list = list.split('(').next().unwrap_or("");
        choices = split_choices(list, ',');
    } else if matches!(v, "FNAME" | "FILE" | "PATH" | "DIR" | "JINJA_TEMPLATE_FILE")
        || v.ends_with("_FILE")
    {
        kind = Kind::Path;
    } else if matches!(v, "N" | "INDEX" | "PORT" | "SECONDS" | "SEED" | "L") {
        kind = if is_float(&bare, default.as_deref()) {
            Kind::Float
        } else {
            Kind::Int
        };
    } else if matches!(v, "F" | "P" | "SIMILARITY") {
        kind = Kind::Float;
    } else if v.contains("on|off") || v == "<0|1>" {
        kind = Kind::Choice;
        choices = split_choices(v, '|');
    } else {
        kind = Kind::Text;
    }
    // Palabras que admite un parámetro numérico ("auto" y "all" en -ngl).
    if kind == Kind::Int && bare.contains("gpu-layers") {
        choices = vec!["auto".into(), "all".into()];
    }
    if v == "PORT" {
        min = Some(1.0);
        max = Some(65535.0);
    }
    if let Some((a, b)) = known_range(&bare) {
        min = min.or(a);
        max = max.or(b);
    }
    if let Some((a, b)) = range_in_text(&desc) {
        min = min.or(Some(a));
        max = max.or(Some(b));
    }
    // "MODE"/"TYPE"/"FORMAT" con una lista "- valor: explicación" en la descripción.
    if kind == Kind::Text && v.chars().all(|c| c.is_ascii_uppercase()) {
        let bullets: Vec<String> = help
            .split(" - ")
            .skip(1)
            .filter_map(|b| b.split_once(':').map(|(w, _)| w.trim().to_string()))
            .filter(|w| !w.is_empty() && !w.contains(' ') && !w.contains('\''))
            .collect();
        if bullets.len() >= 2 {
            kind = Kind::Choice;
            choices = bullets;
            if let Some(d) = &default
                && !choices.contains(d)
            {
                choices.push(d.clone());
            }
        }
    }
    if kind == Kind::Choice && choices.is_empty() {
        kind = Kind::Text;
    }

    let section = e.section;
    let group = classify(&bare, &section);
    let status = status_for(&bare, &desc);
    let per_request = group == Group::Sampling
        && !matches!(
            bare.as_str(),
            "samplers" | "sampler-seq" | "backend-sampling"
        );
    let secret = matches!(bare.as_str(), "api-key" | "hf-token" | "connect-code");

    Some(Param {
        scope: group.scope(),
        key,
        flags: positives,
        negatives,
        kind,
        placeholder: (!value.is_empty()).then_some(value),
        choices,
        optional_value,
        min,
        max,
        default,
        help,
        env,
        section,
        group,
        status,
        per_request,
        secret,
    })
}

fn split_choices(s: &str, sep: char) -> Vec<String> {
    s.split(sep)
        .map(|c| c.trim().trim_matches(|c| c == '\'' || c == '"').to_string())
        .filter(|c| !c.is_empty() && !c.contains(' '))
        .collect()
}

fn is_float(name: &str, default: Option<&str>) -> bool {
    if default.is_some_and(|d| d.contains('.') && d.parse::<f64>().is_ok()) {
        return true;
    }
    const FLOATS: [&str; 16] = [
        "temp",
        "top-p",
        "min-p",
        "penalty",
        "prob",
        "threshold",
        "factor",
        "scale",
        "freq-base",
        "multiplier",
        "typical",
        "mirostat-lr",
        "mirostat-ent",
        "dynatemp",
        "nsigma",
        "adaptive",
    ];
    FLOATS.iter().any(|f| name.contains(f)) && !name.contains("last-n")
}

/// Rangos que la ayuda no da pero que llama.cpp rechaza fuera de ellos.
fn known_range(name: &str) -> Option<(Option<f64>, Option<f64>)> {
    Some(match name {
        "temp" | "repeat-penalty" | "dynatemp-range" | "mirostat-lr" | "mirostat-ent"
        | "dry-multiplier" => (Some(0.0), None),
        "top-p"
        | "min-p"
        | "typical"
        | "xtc-probability"
        | "xtc-threshold"
        | "moe-cache-cpu-share" => (Some(0.0), Some(1.0)),
        "top-k" | "keep" | "repeat-last-n" | "cache-reuse" | "n-cpu-moe" | "n-cpu-ffn"
        | "moe-cache-mib" | "ctx-size" | "ctx-checkpoints" | "cache-ram" => (Some(0.0), None),
        "presence-penalty" | "frequency-penalty" => (Some(-2.0), Some(2.0)),
        "batch-size" | "ubatch-size" => (Some(1.0), None),
        "parallel" | "threads" | "threads-batch" | "threads-http" | "predict" => (Some(-1.0), None),
        "mirostat" => (Some(0.0), Some(2.0)),
        "prio" => (Some(-1.0), Some(3.0)),
        "prio-batch" => (Some(0.0), Some(3.0)),
        _ => return None,
    })
}

/// "valid range 0.0 to 1.0" / "from 0 to 1".
fn range_in_text(desc: &str) -> Option<(f64, f64)> {
    for marker in ["valid range ", " from "] {
        if let Some(rest) = desc.split(marker).nth(1) {
            let mut w = rest.split_whitespace();
            let a = w.next()?.trim_end_matches(',').parse().ok();
            if w.next() == Some("to")
                && let Some(b) = w
                    .next()
                    .and_then(|b| b.trim_end_matches([',', ')', '.']).parse().ok())
                && let Some(a) = a
            {
                return Some((a, b));
            }
        }
    }
    None
}

fn parse_default(desc: &str) -> Option<String> {
    let rest = desc.split("default: ").nth(1)?;
    let mut out = String::new();
    let mut quote: Option<char> = None;
    for c in rest.chars() {
        match quote {
            Some(q) if c == q => {
                quote = None;
                continue;
            }
            Some(_) => out.push(c),
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c == ')' || c == ',' || c == '(' => break,
            None => out.push(c),
        }
    }
    let out = out.split(" = ").next().unwrap_or("");
    let out = out
        .split("; ")
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches('.')
        .to_string();
    (!out.is_empty() && out.len() <= 120).then_some(out)
}

/// Descripción sin la variable de entorno ni el enlace en Markdown.
fn clean_help(desc: &str) -> String {
    let mut s = desc.to_string();
    if let Some(i) = s.find("(env: ") {
        let end = s[i..].find(')').map_or(s.len(), |j| i + j + 1);
        s.replace_range(i..end, "");
    }
    if let Some(i) = s.find("[(more") {
        let end = s[i..]
            .find(')')
            .and_then(|j| s[i + j + 1..].find(')').map(|k| i + j + k + 2));
        s.replace_range(i..end.unwrap_or(s.len()), "");
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn has(name: &str, parts: &[&str]) -> bool {
    parts.iter().any(|p| name.contains(p))
}

/// Grupo del configurador según el nombre y la sección de la ayuda.
fn classify(name: &str, section: &str) -> Group {
    if section == "sampling" {
        return Group::Sampling;
    }
    if section == "speculative" || name.starts_with("spec-") || name.contains("draft") {
        return Group::Speculative;
    }
    if matches!(
        name,
        "predict" | "ignore-eos" | "reverse-prompt" | "special" | "escape"
    ) {
        return Group::Sampling;
    }
    if has(
        name,
        &[
            "mmproj",
            "image-",
            "video-",
            "mtmd",
            "tts-",
            "pooling",
            "embd-normalize",
        ],
    ) {
        return Group::Multimodal;
    }
    if has(name, &["tools", "mcp", "agent"]) {
        return Group::Agent;
    }
    if has(
        name,
        &[
            "jinja",
            "chat-template",
            "reasoning",
            "prefill-assistant",
            "skip-chat-parsing",
        ],
    ) {
        return Group::Chat;
    }
    if matches!(name, "no-host" | "op-offload") {
        return Group::Gpu;
    }
    if name.starts_with("log") || matches!(name, "verbose" | "verbosity") {
        return Group::Logging;
    }
    if has(
        name,
        &[
            "parallel",
            "cont-batching",
            "slot",
            "cache-idle",
            "cache-prompt",
            "cache-reuse",
            "kv-unified",
            "cache-ram",
            "checkpoint",
            "ctx-checkpoints",
        ],
    ) {
        return Group::Slots;
    }
    if has(
        name,
        &[
            "host",
            "port",
            "path",
            "cors",
            "api-",
            "ssl-",
            "timeout",
            "threads-http",
            "metrics",
            "props",
            "ui",
            "sse-",
            "alias",
            "tags",
            "connect",
            "embedding",
            "rerank",
            "models-",
            "media-",
            "sleep-idle",
            "slots",
            "lora-init",
            "offline",
        ],
    ) && !name.starts_with("cpu")
    {
        return Group::Network;
    }
    if has(
        name,
        &[
            "thread",
            "cpu-mask",
            "cpu-range",
            "cpu-strict",
            "prio",
            "poll",
            "numa",
        ],
    ) {
        return Group::Cpu;
    }
    if has(
        name,
        &[
            "gpu",
            "split-mode",
            "tensor-split",
            "device",
            "override-tensor",
            "cpu-moe",
            "n-cpu-ffn",
            "moe-cache",
            "fit",
            "rpc",
            "op-offload",
            "no-host",
        ],
    ) {
        return Group::Gpu;
    }
    if has(
        name,
        &[
            "ctx-size",
            "batch",
            "cache-type",
            "flash-attn",
            "kv-offload",
            "swa",
            "rope",
            "yarn",
            "keep",
            "context-shift",
        ],
    ) {
        return Group::Context;
    }
    if has(
        name,
        &[
            "model",
            "load-mode",
            "lazy-mode",
            "lora",
            "control-vector",
            "check-tensors",
            "override-kv",
            "repack",
            "shard",
            "ple",
            "warmup",
            "perf",
            "hf-",
            "docker",
        ],
    ) {
        return Group::Model;
    }
    Group::Other
}

/// Flags que mueve el modo sencillo (afectan a la estimación).
pub const SIMPLE: [&str; 12] = [
    "ctx-size",
    "gpu-layers",
    "n-gpu-layers",
    "flash-attn",
    "cache-type-k",
    "cache-type-v",
    "batch-size",
    "ubatch-size",
    "parallel",
    "n-cpu-moe",
    "load-mode",
    "kv-offload",
];

fn status_for(name: &str, desc: &str) -> Status {
    if desc.contains("argument has been removed") {
        return Status::Removed;
    }
    if SIMPLE.contains(&name) || name == "swa-full" {
        return Status::Simple;
    }
    let managed = |r: &str| Status::Managed(r.to_string());
    let excluded = |r: &str| Status::Excluded(r.to_string());
    match name {
        "model" => return managed("El modelo se elige en la Biblioteca o en el Simulador."),
        "host" | "port" => {
            return managed("LLMCC escucha en 127.0.0.1 y el puerto se elige al lanzar.");
        }
        "metrics" => return managed("LLMCC lo activa para medir la velocidad."),
        "verbosity" | "log-verbosity" => {
            return managed("LLMCC sube la verbosidad para leer los tamaños de buffer.");
        }
        "help" | "usage" | "version" | "cache-list" | "completion-bash" | "list-devices" => {
            return excluded("Muestra información y sale sin lanzar el servidor.");
        }
        "log-disable" | "log-jsonl" => {
            return excluded("LLMCC necesita leer el registro para medir y diagnosticar.");
        }
        "models-dir"
        | "models-preset"
        | "models-max"
        | "models-memory-margin"
        | "models-autoload" => return excluded("Modo router: LLMCC gestiona un modelo cada vez."),
        "connect" | "connect-code" => {
            return excluded("Abre un túnel a Internet; no se ofrece desde LLMCC.");
        }
        _ => {}
    }
    if name.starts_with("hf-")
        || name.ends_with("-url")
        || name.starts_with("docker")
        || name.ends_with("-default")
        || name.ends_with("-spec")
        || name == "spec-draft-hf"
    {
        return excluded(
            "Descarga modelos por su cuenta; usa Descubrir para descargarlos con verificación.",
        );
    }
    Status::Editable
}

// ---------------------------------------------------------------------------
// Opciones elegidas
// ---------------------------------------------------------------------------

/// Opciones avanzadas: flag tal cual se pasa (`--top-k`, `--no-warmup`) → valor
/// (`""` si no lleva). Los flags del modo sencillo viven en [`EstimateParams`].
pub type Options = BTreeMap<String, String>;

/// Opciones de un perfil separadas por ámbito.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileOptions {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub server: Options,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub load: Options,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub generation: Options,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub agent: Options,
}

impl ProfileOptions {
    /// Reparte unas opciones planas por ámbito según el catálogo.
    pub fn split(cat: Option<&Catalog>, flat: &Options) -> Self {
        let mut out = Self::default();
        for (k, v) in flat {
            let scope = cat.map_or_else(|| guess_scope(k), |c| c.scope_of(k));
            out.scope_mut(scope).insert(k.clone(), v.clone());
        }
        out
    }

    pub fn flatten(&self) -> Options {
        let mut o = Options::new();
        for s in Scope::ALL {
            o.extend(self.scope(s).iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        o
    }

    pub fn scope(&self, s: Scope) -> &Options {
        match s {
            Scope::Server => &self.server,
            Scope::Load => &self.load,
            Scope::Generation => &self.generation,
            Scope::Agent => &self.agent,
        }
    }

    pub fn scope_mut(&mut self, s: Scope) -> &mut Options {
        match s {
            Scope::Server => &mut self.server,
            Scope::Load => &mut self.load,
            Scope::Generation => &mut self.generation,
            Scope::Agent => &mut self.agent,
        }
    }

    pub fn is_empty(&self) -> bool {
        Scope::ALL.iter().all(|&s| self.scope(s).is_empty())
    }
}

/// Ámbito sin catálogo (al leer un perfil sin motor instalado).
fn guess_scope(flag: &str) -> Scope {
    let name = flag.trim_start_matches('-');
    let name = name.strip_prefix("no-").unwrap_or(name);
    let section = if matches!(
        name,
        "temp"
            | "top-k"
            | "top-p"
            | "min-p"
            | "repeat-penalty"
            | "seed"
            | "typical"
            | "presence-penalty"
            | "frequency-penalty"
            | "mirostat"
            | "dry-multiplier"
            | "xtc-probability"
            | "xtc-threshold"
            | "repeat-last-n"
            | "samplers"
    ) {
        "sampling"
    } else {
        "common"
    };
    classify(name, section).scope()
}

/// Argumentos de línea de comandos de unas opciones.
pub fn option_args(opts: &Options) -> Vec<String> {
    let mut a = Vec::new();
    for (k, v) in opts {
        a.push(k.clone());
        if !v.is_empty() {
            a.push(v.clone());
        }
    }
    a
}

// ---------------------------------------------------------------------------
// Validación
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Issue {
    pub level: Level,
    /// Flag al que se refiere (o vacío si es de la configuración en conjunto).
    pub flag: String,
    pub message: String,
}

fn issue(level: Level, flag: &str, message: impl Into<String>) -> Issue {
    Issue {
        level,
        flag: flag.into(),
        message: message.into(),
    }
}

/// Comprueba un valor contra el tipo y el rango del parámetro.
pub fn check_value(p: &Param, flag: &str, value: &str) -> Option<String> {
    let v = value.trim();
    if p.is_negative(flag) || matches!(p.kind, Kind::Flag | Kind::Toggle) {
        return (!v.is_empty()).then(|| format!("{flag} no lleva valor"));
    }
    if v.is_empty() {
        return (!p.optional_value).then(|| format!("{flag} necesita un valor"));
    }
    if v.contains(['\n', '\r', '\0']) {
        return Some("el valor no puede tener saltos de línea".into());
    }
    let range = |x: f64| -> Option<String> {
        if let Some(min) = p.min
            && x < min
        {
            return Some(format!("{flag} debe ser ≥ {min}"));
        }
        if let Some(max) = p.max
            && x > max
        {
            return Some(format!("{flag} debe ser ≤ {max}"));
        }
        None
    };
    match p.kind {
        Kind::Int => {
            if p.choices.iter().any(|c| c == v) {
                return None;
            }
            match v.parse::<i64>() {
                Ok(x) => range(x as f64),
                Err(_) if p.choices.is_empty() => Some(format!("{flag} espera un número entero")),
                Err(_) => Some(format!(
                    "{flag} espera un número entero o {}",
                    p.choices.join(" / ")
                )),
            }
        }
        Kind::Float => match v.parse::<f64>() {
            Ok(x) if x.is_finite() => range(x),
            _ => Some(format!("{flag} espera un número")),
        },
        Kind::Choice => (!p.choices.iter().any(|c| c == v))
            .then(|| format!("{flag} admite: {}", p.choices.join(", "))),
        Kind::Path | Kind::Text => None,
        Kind::Flag | Kind::Toggle => None,
    }
}

/// Lo que se sabe del lanzamiento para detectar conflictos.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    pub params: &'a EstimateParams,
    pub model: Option<&'a ModelInfo>,
    /// Hay GPU donde descargar capas.
    pub gpu: bool,
}

/// Valida unas opciones avanzadas junto con los parámetros del modo sencillo:
/// tipos y rangos, flags que la versión no conoce y conflictos conocidos.
pub fn validate(cat: Option<&Catalog>, opts: &Options, ctx: &Context) -> Vec<Issue> {
    let mut out = Vec::new();
    let p = ctx.params;

    for (flag, value) in opts {
        let Some(cat) = cat else { break };
        let Some(param) = cat.find(flag) else {
            out.push(issue(
                Level::Error,
                flag,
                format!("Esta versión de llama-server no tiene {flag}"),
            ));
            continue;
        };
        match &param.status {
            Status::Simple => out.push(issue(
                Level::Error,
                flag,
                format!("{flag} se ajusta con los controles del Simulador (cambia la estimación)"),
            )),
            Status::Managed(r) | Status::Excluded(r) => {
                out.push(issue(Level::Error, flag, r.clone()))
            }
            Status::Removed => out.push(issue(
                Level::Error,
                flag,
                format!("{flag} se ha retirado en esta versión"),
            )),
            Status::Editable => {}
        }
        if let Some(m) = check_value(param, flag, value) {
            out.push(issue(Level::Error, flag, m));
        }
        let other = if param.is_negative(flag) {
            param.flags.iter().find(|f| opts.contains_key(*f))
        } else {
            param.negatives.iter().find(|f| opts.contains_key(*f))
        };
        if let Some(o) = other
            && !param.is_negative(flag)
        {
            out.push(issue(
                Level::Error,
                flag,
                format!("{flag} y {o} se contradicen"),
            ));
        }
        if param.secret {
            out.push(issue(
                Level::Info,
                flag,
                "Es un secreto: no se exporta con el perfil.",
            ));
        }
    }

    let num = |k: &str| opts.get(k).and_then(|v| v.parse::<f64>().ok());
    let set = |k: &str| opts.contains_key(k);

    // Caché V cuantizada sin Flash Attention: llama.cpp la rechaza.
    let quant = |t: CacheType| !matches!(t, CacheType::F16 | CacheType::F32 | CacheType::Bf16);
    if quant(p.cache_type_v) && !p.flash_attn {
        out.push(issue(
            Level::Error,
            "--cache-type-v",
            "La caché V cuantizada necesita Flash Attention: actívala o usa f16 en V.",
        ));
    }
    if p.n_ubatch > p.n_batch {
        out.push(issue(
            Level::Warning,
            "--ubatch-size",
            "El ubatch es mayor que el batch: llama.cpp lo recorta al tamaño del batch.",
        ));
    }
    if set("--cpu-moe") && p.n_cpu_moe > 0 {
        out.push(issue(
            Level::Warning,
            "--cpu-moe",
            "--cpu-moe ya deja todos los expertos en CPU; --n-cpu-moe sobra.",
        ));
    }
    if let Some(m) = ctx.model
        && let Some(train) = m.context_length
        && p.n_ctx > train
        && !set("--rope-scaling")
        && !set("--rope-scale")
    {
        out.push(issue(
            Level::Warning,
            "--ctx-size",
            format!(
                "El contexto ({}) supera el de entrenamiento ({train}): sin escalado RoPE la calidad cae a partir de ahí.",
                p.n_ctx
            ),
        ));
    }
    if p.n_parallel > 1 && p.n_ctx > 0 {
        out.push(issue(
            Level::Info,
            "--parallel",
            format!(
                "Con {} slots cada conversación tiene {} tokens de contexto.",
                p.n_parallel,
                p.n_ctx / p.n_parallel
            ),
        ));
    }
    if !p.kv_offload && ctx.gpu && p.gpu_layers != GpuLayers::Count(0) {
        out.push(issue(
            Level::Info,
            "--kv-offload",
            "La KV cache queda en RAM: ahorra VRAM pero la generación es bastante más lenta.",
        ));
    }
    if num("--mirostat").is_some_and(|x| x > 0.0)
        && (set("--top-k") || set("--top-p") || set("--min-p"))
    {
        out.push(issue(
            Level::Info,
            "--mirostat",
            "Con Mirostat activo llama.cpp ignora top-k, top-p y min-p.",
        ));
    }
    if num("--temp") == Some(0.0) {
        out.push(issue(
            Level::Info,
            "--temp",
            "Temperatura 0: siempre elige el token más probable (respuestas deterministas).",
        ));
    }
    if set("--agent") || set("--tools") || set("--ui-mcp-proxy") || set("--webui-mcp-proxy") {
        let f = ["--agent", "--tools", "--ui-mcp-proxy", "--webui-mcp-proxy"]
            .into_iter()
            .find(|f| set(f))
            .unwrap_or("--tools");
        out.push(issue(
            Level::Warning,
            f,
            "Da al modelo herramientas integradas (leer archivos, ejecutar código…): actívalo solo si confías en quien usa el servidor.",
        ));
    }
    if set("--allow-unauthenticated-tools") || set("--media-allow-private-urls") {
        out.push(issue(
            Level::Warning,
            if set("--allow-unauthenticated-tools") {
                "--allow-unauthenticated-tools"
            } else {
                "--media-allow-private-urls"
            },
            "Quita una protección de llama-server.",
        ));
    }
    if set("--spec-draft-model") && !ctx.gpu {
        out.push(issue(
            Level::Info,
            "--spec-draft-model",
            "La decodificación especulativa suele compensar solo con GPU.",
        ));
    }
    out.sort_by_key(|i| std::cmp::Reverse(i.level));
    out
}

/// Hay algún error que impide lanzar.
pub fn has_errors(issues: &[Issue]) -> bool {
    issues.iter().any(|i| i.level == Level::Error)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELP: &str = include_str!("../tests/fixtures/help-b13019.txt");

    fn cat() -> Catalog {
        parse_help(HELP, Some("13019".into()))
    }

    #[test]
    fn parses_the_real_help() {
        let c = cat();
        assert!(c.params.len() > 200, "{} parámetros", c.params.len());

        let ctx = c.find("-c").unwrap();
        assert_eq!(ctx.key, "--ctx-size");
        assert_eq!(ctx.kind, Kind::Int);
        assert_eq!(ctx.default.as_deref(), Some("0"));
        assert_eq!(ctx.env.as_deref(), Some("LLAMA_ARG_CTX_SIZE"));
        assert_eq!(ctx.group, Group::Context);
        assert_eq!(ctx.status, Status::Simple);
        assert!(!ctx.help.contains("env:"));

        let ngl = c.find("-ngl").unwrap();
        assert!(ngl.flags.contains(&"--n-gpu-layers".to_string()));
        assert_eq!(ngl.choices, ["auto", "all"]);

        let fa = c.find("--flash-attn").unwrap();
        assert_eq!(fa.kind, Kind::Choice);
        assert!(fa.optional_value);
        assert_eq!(fa.choices, ["on", "off", "auto"]);
        assert_eq!(fa.default.as_deref(), Some("auto"));

        let ctk = c.find("-ctk").unwrap();
        assert_eq!(ctk.kind, Kind::Choice);
        assert!(ctk.choices.contains(&"q8_0".to_string()));
        assert!(ctk.choices.contains(&"iq4_nl".to_string()));

        let kvo = c.find("--no-kv-offload").unwrap();
        assert_eq!(kvo.key, "--kv-offload");
        assert_eq!(kvo.kind, Kind::Toggle);
        assert_eq!(kvo.negatives, ["-nkvo", "--no-kv-offload"]);
        assert_eq!(kvo.flags, ["-kvo", "--kv-offload"]);

        let temp = c.find("--temp").unwrap();
        assert_eq!(temp.kind, Kind::Float);
        assert_eq!(temp.default.as_deref(), Some("0.80"));
        assert_eq!(temp.scope, Scope::Generation);
        assert!(temp.per_request);
        assert_eq!(temp.min, Some(0.0));

        let topk = c.find("--top-k").unwrap();
        assert_eq!(topk.kind, Kind::Int);

        let lm = c.find("--load-mode").unwrap();
        assert_eq!(lm.kind, Kind::Choice);
        assert_eq!(
            lm.choices,
            ["auto", "none", "mmap", "mlock", "mmap+mlock", "dio"]
        );
        let rf = c.find("--reasoning-format").unwrap();
        assert_eq!(rf.choices, ["none", "deepseek", "deepseek-legacy", "auto"]);
        assert_eq!(
            c.find("--fit-target").unwrap().default.as_deref(),
            Some("1024")
        );
        assert_eq!(c.find("--no-host").unwrap().group, Group::Gpu);
        assert!(
            c.find("--samplers")
                .unwrap()
                .default
                .as_deref()
                .unwrap()
                .contains("top_k")
        );

        let rope = c.find("--rope-scaling").unwrap();
        assert_eq!(rope.choices, ["none", "linear", "yarn"]);

        let poll = c.find("--poll").unwrap();
        assert_eq!((poll.min, poll.max), (Some(0.0), Some(100.0)));
        assert_eq!(poll.group, Group::Cpu);

        let port = c.find("--port").unwrap();
        assert!(matches!(port.status, Status::Managed(_)));
        assert_eq!(port.scope, Scope::Server);

        assert!(matches!(c.find("-hf").unwrap().status, Status::Excluded(_)));
        assert!(matches!(
            c.find("--gpt-oss-20b-default").unwrap().status,
            Status::Excluded(_)
        ));
        assert_eq!(c.find("--draft-max").unwrap().status, Status::Removed);

        let jinja = c.find("--jinja").unwrap();
        assert_eq!(jinja.kind, Kind::Toggle);
        assert_eq!(jinja.scope, Scope::Agent);

        let mm = c.find("--mmproj").unwrap();
        assert_eq!(mm.kind, Kind::Path);
        assert_eq!(mm.group, Group::Multimodal);

        assert_eq!(c.find("--parallel").unwrap().group, Group::Slots);
        assert_eq!(c.find("--api-key").unwrap().group, Group::Network);
        assert!(c.find("--api-key").unwrap().secret);
        assert_eq!(c.find("--threads").unwrap().group, Group::Cpu);
        assert_eq!(c.find("--threads-http").unwrap().group, Group::Network);
        assert_eq!(
            c.find("--spec-draft-model").unwrap().group,
            Group::Speculative
        );
        assert_eq!(c.find("--tools").unwrap().scope, Scope::Agent);
        assert_eq!(c.find("--reasoning-budget").unwrap().group, Group::Chat);
        assert_eq!(c.find("--n-cpu-moe").unwrap().group, Group::Gpu);
        assert_eq!(c.find("--load-mode").unwrap().group, Group::Model);
        assert_eq!(c.find("--log-colors").unwrap().group, Group::Logging);
        assert_eq!(c.find("--spec-type").unwrap().kind, Kind::Text);

        let top_p = c.find("--top-p").unwrap();
        assert_eq!((top_p.min, top_p.max), (Some(0.0), Some(1.0)));
        let adaptive = c.find("--adaptive-target").unwrap();
        assert_eq!(adaptive.kind, Kind::Float);
    }

    #[test]
    fn every_param_has_a_key_and_help() {
        for p in cat().params {
            assert!(p.key.starts_with('-'), "{p:?}");
            assert!(
                !p.help.is_empty() || p.status != Status::Editable,
                "{}",
                p.key
            );
            if p.kind == Kind::Choice {
                assert!(!p.choices.is_empty(), "{}", p.key);
            }
        }
    }

    #[test]
    fn values_are_checked() {
        let c = cat();
        let temp = c.find("--temp").unwrap();
        assert!(check_value(temp, "--temp", "0.7").is_none());
        assert!(check_value(temp, "--temp", "-1").is_some());
        assert!(check_value(temp, "--temp", "caliente").is_some());
        let topk = c.find("--top-k").unwrap();
        assert!(check_value(topk, "--top-k", "40").is_none());
        assert!(check_value(topk, "--top-k", "0.5").is_some());
        let ngl = c.find("--n-gpu-layers").unwrap();
        assert!(check_value(ngl, "-ngl", "all").is_none());
        assert!(check_value(ngl, "-ngl", "todo").is_some());
        let fa = c.find("--flash-attn").unwrap();
        assert!(check_value(fa, "--flash-attn", "").is_none());
        assert!(check_value(fa, "--flash-attn", "maybe").is_some());
        let warm = c.find("--warmup").unwrap();
        assert!(check_value(warm, "--no-warmup", "").is_none());
        assert!(check_value(warm, "--no-warmup", "1").is_some());
        let alias = c.find("--alias").unwrap();
        assert!(check_value(alias, "--alias", "a\nb").is_some());
    }

    #[test]
    fn known_conflicts() {
        let c = cat();
        let mut p = EstimateParams {
            cache_type_v: CacheType::Q8_0,
            flash_attn: false,
            ..Default::default()
        };
        let ctx = Context {
            params: &p,
            model: None,
            gpu: true,
        };
        let issues = validate(Some(&c), &Options::new(), &ctx);
        assert!(
            issues
                .iter()
                .any(|i| i.level == Level::Error && i.flag == "--cache-type-v")
        );

        p.flash_attn = true;
        let mut o = Options::new();
        o.insert("--temp".into(), "0".into());
        o.insert("--warmup".into(), "".into());
        o.insert("--no-warmup".into(), "".into());
        o.insert("--ctx-size".into(), "4096".into());
        o.insert("--port".into(), "9000".into());
        o.insert("--no-existe".into(), "".into());
        o.insert("--tools".into(), "all".into());
        o.insert("--top-p".into(), "2".into());
        let ctx = Context {
            params: &p,
            model: None,
            gpu: true,
        };
        let issues = validate(Some(&c), &o, &ctx);
        let has =
            |flag: &str, level: Level| issues.iter().any(|i| i.flag == flag && i.level == level);
        assert!(!has("--cache-type-v", Level::Error));
        assert!(has("--warmup", Level::Error), "{issues:#?}");
        assert!(has("--ctx-size", Level::Error));
        assert!(has("--port", Level::Error));
        assert!(has("--no-existe", Level::Error));
        assert!(has("--tools", Level::Warning));
        assert!(has("--top-p", Level::Error));
        assert!(has("--temp", Level::Info));
        // Los errores van primero.
        assert_eq!(issues[0].level, Level::Error);
    }

    #[test]
    fn options_split_by_scope_and_back() {
        let c = cat();
        let mut flat = Options::new();
        flat.insert("--temp".into(), "0.7".into());
        flat.insert("--api-key".into(), "secreto".into());
        flat.insert("--jinja".into(), "".into());
        flat.insert("--mlock".into(), "".into());
        flat.insert("--threads".into(), "8".into());
        let po = ProfileOptions::split(Some(&c), &flat);
        assert_eq!(po.generation.len(), 1);
        assert_eq!(po.server.len(), 1);
        assert_eq!(po.agent.len(), 1);
        assert_eq!(po.load.len(), 2);
        assert_eq!(po.flatten(), flat);
        // Sin catálogo se reparte igual para los habituales.
        let guess = ProfileOptions::split(None, &flat);
        assert_eq!(guess.generation.keys().collect::<Vec<_>>(), ["--temp"]);
        assert_eq!(
            option_args(&po.generation),
            vec!["--temp".to_string(), "0.7".to_string()]
        );
        assert_eq!(option_args(&po.agent), vec!["--jinja".to_string()]);
    }
}
#[cfg(test)]
#[test]
#[ignore]
fn dump_catalog() {
    let c = parse_help(include_str!("../tests/fixtures/help-b13019.txt"), None);
    for p in &c.params {
        println!(
            "{:38} {:7?} {:12?} {:?} d={:?} ch={:?} min={:?} max={:?}",
            p.key, p.kind, p.group, p.status, p.default, p.choices, p.min, p.max
        );
    }
}
