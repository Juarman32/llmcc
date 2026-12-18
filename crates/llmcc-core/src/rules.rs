//! Malla de reglas: comprueba que la configuración de un modelo es la que
//! llama.cpp va a usar de verdad, **antes** de simular y de lanzar.
//!
//! Nació del caso de Inkling: el GGUF dice 24 capas, pero llama.cpp numera 48
//! porque 12 se ejecutan tres veces. Con `-ngl 25` solo subía la capa de salida
//! y el modelo entero se quedaba en la RAM, sin ningún error. Cada regla de
//! aquí describe una de esas trampas: tiene un identificador estable, una
//! severidad, una explicación y, si se puede, una corrección automática
//! ([`Fix`], que se aplica con [`apply`]).
//!
//! Las reglas son puras (no tocan disco ni procesos): reciben el modelo, los
//! parámetros, lo que se sabe del motor ([`EngineFacts`], ver [`engine_facts`])
//! y, si las hay, la línea de comandos final, la estimación y el resultado de
//! llama-fit-params. [`verify_load`] repite la comprobación con lo que
//! llama-server escribió en su registro al cargar.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::advise::Fit;
use crate::engine::LaunchConfig;
use crate::estimate::{Estimate, EstimateParams, GpuLayers, MIB};
use crate::ggml::CacheType;
use crate::gguf::ModelInfo;
use crate::params::Options;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// Corrección automática de una regla.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum Fix {
    Ctx(u64),
    Batch(u64),
    Ubatch(u64),
    FlashAttn(bool),
    CacheK(CacheType),
    CacheV(CacheType),
    NCpuMoe(u32),
    GpuLayersAll,
    Parallel(u64),
    /// Añade o cambia una opción avanzada (`--mmproj`, `--temp`…).
    SetOption {
        flag: String,
        value: String,
    },
    RemoveOption(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// Identificador estable (`layers.loop`, `kv.v_quant_fa`…).
    pub id: String,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    /// Correcciones que propone (vacío = no hay arreglo automático).
    pub fixes: Vec<Fix>,
}

fn f(
    id: &str,
    severity: Severity,
    title: impl Into<String>,
    detail: impl Into<String>,
    fixes: Vec<Fix>,
) -> Finding {
    Finding {
        id: id.into(),
        severity,
        title: title.into(),
        detail: detail.into(),
        fixes,
    }
}

/// Lo que se sabe del motor instalado.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EngineFacts {
    pub version: Option<String>,
    /// Número de build (`13019`).
    pub build: Option<u32>,
    /// `vulkan`, `cuda`, `hip`, `cpu`… (de las DLL de la carpeta).
    pub backends: Vec<String>,
    /// Flags de `--help` (vacío = no se sabe).
    pub flags: BTreeSet<String>,
    /// La arquitectura del modelo aparece en la tabla de llama.cpp (`None` = no se pudo leer).
    pub knows_arch: Option<bool>,
}

impl EngineFacts {
    pub fn supports(&self, flag: &str) -> bool {
        self.flags.is_empty() || self.flags.contains(flag)
    }
    pub fn vulkan(&self) -> bool {
        self.backends.iter().any(|b| b == "vulkan") && !self.backends.iter().any(|b| b == "cuda")
    }
    pub fn gpu(&self) -> bool {
        self.backends.iter().any(|b| b != "cpu")
    }
}

/// Todo lo que miran las reglas.
#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    pub model: &'a ModelInfo,
    pub params: &'a EstimateParams,
    pub options: &'a Options,
    pub engine: Option<&'a EngineFacts>,
    /// La configuración que se va a lanzar (para comprobar la traducción).
    pub launch: Option<&'a LaunchConfig>,
    pub estimate: Option<&'a Estimate>,
    pub fit: Option<&'a Fit>,
    /// Proyector de visión emparejado en la biblioteca.
    pub mmproj: Option<&'a Path>,
}

impl<'a> Input<'a> {
    pub fn new(model: &'a ModelInfo, params: &'a EstimateParams, options: &'a Options) -> Self {
        Self {
            model,
            params,
            options,
            engine: None,
            launch: None,
            estimate: None,
            fit: None,
            mmproj: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub errors: usize,
    pub warnings: usize,
}

impl Report {
    fn from(mut findings: Vec<Finding>) -> Self {
        findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
        let errors = findings
            .iter()
            .filter(|x| x.severity == Severity::Error)
            .count();
        let warnings = findings
            .iter()
            .filter(|x| x.severity == Severity::Warning)
            .count();
        Report {
            findings,
            errors,
            warnings,
        }
    }
    /// Sin errores ni avisos.
    pub fn verified(&self) -> bool {
        self.errors == 0 && self.warnings == 0
    }
    /// Todas las correcciones propuestas (sin repetir).
    pub fn fixes(&self) -> Vec<Fix> {
        let mut out: Vec<Fix> = Vec::new();
        for x in self
            .findings
            .iter()
            .filter(|x| x.severity != Severity::Info)
        {
            for fx in &x.fixes {
                if !out.contains(fx) {
                    out.push(fx.clone());
                }
            }
        }
        out
    }
}

/// Catálogo de reglas: id → qué comprueba (para la documentación y la interfaz).
pub const RULES: &[(&str, &str)] = &[
    (
        "file.projector",
        "El archivo es un proyector de visión (mmproj): no se lanza solo.",
    ),
    (
        "file.draft",
        "Modelo borrador (EAGLE, DFlash, MTP): solo sirve para la decodificación especulativa de otro.",
    ),
    (
        "file.split",
        "Modelo dividido: tienen que estar todas las partes.",
    ),
    (
        "file.truncated",
        "El archivo es más pequeño que sus tensores: descarga incompleta.",
    ),
    (
        "file.mmproj",
        "Modelo con visión: proyector emparejado y cargado con --mmproj.",
    ),
    (
        "arch.unknown",
        "La versión instalada de llama.cpp no conoce la arquitectura.",
    ),
    (
        "layers.loop",
        "Capas repetidas (bucle): llama.cpp numera más capas que el GGUF; -ngl se traduce.",
    ),
    (
        "layers.nextn",
        "Capas MTP/NextN: llama.cpp no las carga sin decodificación especulativa.",
    ),
    (
        "layers.all_999",
        "«Todo en GPU» se pasa siempre como -ngl 999.",
    ),
    (
        "layers.translate",
        "Un reparto parcial se pasa en la numeración de llama.cpp.",
    ),
    (
        "layers.empty",
        "block_count no cuadra con las capas que tienen pesos.",
    ),
    (
        "tensor.bf16_vulkan",
        "Pesos en BF16 con Vulkan: se quedan en la RAM (la salida, sobre todo).",
    ),
    (
        "kv.v_quant_fa",
        "La caché V cuantizada necesita Flash Attention.",
    ),
    (
        "kv.backend_type",
        "Tipo de caché KV que el backend no admite (f8_e4m3 en Vulkan).",
    ),
    (
        "kv.recurrent",
        "Modelo sin caché KV (recurrente): el tipo de caché no cambia nada.",
    ),
    (
        "fa.dims",
        "Flash Attention con cabezas K y V de distinto tamaño (MLA).",
    ),
    (
        "ctx.train",
        "Contexto mayor que el de entrenamiento sin escalado RoPE.",
    ),
    (
        "ctx.zero",
        "Contexto 0 = el de entrenamiento, que puede ser enorme.",
    ),
    (
        "ctx.swa",
        "Ventana deslizante (SWA): qué guarda la caché y --swa-full.",
    ),
    (
        "ctx.hybrid_slots",
        "Híbridos: el estado recurrente se multiplica por las secuencias en paralelo.",
    ),
    ("ctx.mla", "Atención MLA: la caché KV va comprimida."),
    ("moe.ncmoe_range", "--n-cpu-moe dentro del número de capas."),
    (
        "moe.ncmoe_dense",
        "--n-cpu-moe en un modelo sin expertos no hace nada.",
    ),
    (
        "moe.partial_ngl",
        "MoE: mejor todas las capas en GPU y los expertos con --n-cpu-moe.",
    ),
    (
        "moe.no_host",
        "Pesos en RAM por encima de lo que Vulkan puede fijar: --no-host.",
    ),
    ("tmpl.missing", "Sin plantilla de chat."),
    ("tmpl.jinja", "Plantilla con herramientas y --no-jinja."),
    (
        "sampling.gguf",
        "Muestreo recomendado por el autor del GGUF.",
    ),
    ("batch.order", "ubatch ≤ batch ≤ contexto."),
    (
        "launch.parallel",
        "--parallel explícito (llama-server elegiría 4 secuencias).",
    ),
    ("launch.ctx", "--ctx-size explícito."),
    (
        "launch.fit",
        "--fit off: llama-server no reajusta por su cuenta lo simulado.",
    ),
    ("launch.match", "Lo que se lanza es lo que se simuló."),
    (
        "fit.mismatch",
        "llama-fit-params en seco no cuadra con la estimación.",
    ),
    (
        "load.offload",
        "Tras la carga: capas en GPU distintas de las pedidas.",
    ),
    (
        "load.slots",
        "Tras la carga: secuencias distintas de las pedidas.",
    ),
    ("load.ctx", "Tras la carga: contexto distinto del pedido."),
    (
        "load.kv_type",
        "Tras la carga: tipo de caché KV distinto del pedido.",
    ),
    (
        "load.buffers",
        "Tras la carga: memoria en GPU muy por debajo de la estimada.",
    ),
];

/// Margen a partir del cual llama-fit-params y la estimación «no cuadran».
pub const FIT_TOLERANCE: f64 = 0.10;
/// …y además difieren en más de esto (en modelos pequeños un 10 % es ruido).
pub const FIT_MIN_DIFF: u64 = 384 * MIB;

fn has_opt(o: &Options, flags: &[&str]) -> bool {
    flags.iter().any(|f| o.contains_key(*f))
}

fn opt<'o>(o: &'o Options, flags: &[&str]) -> Option<&'o str> {
    flags.iter().find_map(|f| o.get(*f)).map(String::as_str)
}

fn gib(b: u64) -> String {
    format!("{:.1} GiB", b as f64 / (1u64 << 30) as f64)
}

/// Valor de un flag en una lista de argumentos.
pub fn arg_value<'a>(args: &'a [String], names: &[&str]) -> Option<&'a str> {
    args.iter()
        .position(|a| names.contains(&a.as_str()))
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

/// `-ngl` en la numeración de llama.cpp para estos parámetros.
pub fn expected_ngl(m: &ModelInfo, p: &EstimateParams, est_layers: Option<u32>) -> Option<u32> {
    match p.gpu_layers {
        GpuLayers::All => Some(999),
        GpuLayers::Count(n) => Some(m.llama_ngl(n)),
        GpuLayers::Auto => est_layers.map(|n| m.llama_ngl(n)),
    }
}

/// Pasa todas las reglas.
pub fn check(i: &Input) -> Report {
    let m = i.model;
    let p = i.params;
    let o = i.options;
    let mut out: Vec<Finding> = Vec::new();
    let e = i.engine;
    let vulkan = e.is_some_and(|e| e.vulkan());

    // --- Archivo -------------------------------------------------------------
    if m.is_projector() {
        out.push(f("file.projector", Severity::Error, "Es un proyector de visión, no un modelo",
            "Los mmproj acompañan a un modelo (se pasan con --mmproj). Abre el modelo al que pertenece.", vec![]));
    }
    if crate::store::is_draft_arch(&m.architecture) {
        out.push(f("file.draft", Severity::Error, format!("Modelo borrador ({})", m.architecture),
            "Solo sirve para acelerar otro modelo con decodificación especulativa (--model-draft o el tipo de spec que use su arquitectura). Lanzado solo no genera texto útil.",
            vec![]));
    }
    if m.split_count > 1 && m.files.len() < m.split_count as usize {
        out.push(f(
            "file.split",
            Severity::Error,
            "Faltan partes del modelo",
            format!(
                "El modelo tiene {} partes y solo están {}. llama-server no cargará.",
                m.split_count,
                m.files.len()
            ),
            vec![],
        ));
    }
    if m.file_size_bytes > 0
        && m.weights.total > 0
        && m.weights.unknown_tensor_types == 0
        && (m.file_size_bytes as f64) < m.weights.total as f64 * 0.98
    {
        out.push(f("file.truncated", Severity::Error, "Archivo incompleto",
            format!("Los tensores ocupan {} y el archivo {}: la descarga se cortó. Vuelve a descargarlo.",
                gib(m.weights.total), gib(m.file_size_bytes)), vec![]));
    }
    let mmproj_opt = opt(o, &["--mmproj", "-mm"]);
    match (i.mmproj, mmproj_opt) {
        (_, Some(path)) if !path.is_empty() && !Path::new(path).is_file() => {
            out.push(f("file.mmproj", Severity::Error, "No se encuentra el proyector de visión",
                format!("--mmproj apunta a {path}, que no existe."), vec![Fix::RemoveOption("--mmproj".into())]));
        }
        (Some(pj), None) => out.push(f("file.mmproj", Severity::Info, "Visión disponible",
            format!("Hay un proyector emparejado ({}). Sin --mmproj el modelo solo entiende texto (y no reserva su memoria).",
                pj.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
            vec![Fix::SetOption { flag: "--mmproj".into(), value: pj.display().to_string() }])),
        _ => {}
    }

    // --- Arquitectura y motor ------------------------------------------------
    if let Some(e) = e
        && e.knows_arch == Some(false)
    {
        out.push(f("arch.unknown", Severity::Error,
            format!("llama.cpp {} no conoce «{}»", e.version.as_deref().unwrap_or(""), m.architecture),
            "La arquitectura no está en la tabla de esta versión del motor: fallará al cargar. Instala una versión más reciente en la pestaña Motor.",
            vec![]));
    }

    // --- Capas ---------------------------------------------------------------
    let extra = m.loop_extra_layers();
    if extra > 0 {
        out.push(f("layers.loop", Severity::Info, "Capas repetidas",
            format!("El GGUF tiene {} capas, pero {} se ejecutan varias veces: llama.cpp cuenta {} (+1 de salida). LLMCC traduce -ngl a esa numeración.",
                m.n_layer, extra / (m.kv_repeats.iter().copied().max().unwrap_or(2).saturating_sub(1)).max(1) as u32,
                m.n_layer + extra), vec![]));
    }
    if m.nextn_layers > 0 && !crate::store::is_draft_arch(&m.architecture) {
        out.push(f("layers.nextn", Severity::Info, "Capas MTP",
            format!("{} de sus {} capas son de predicción múltiple (MTP): llama.cpp no las carga ni les reserva caché si no se usa decodificación especulativa.",
                m.nextn_layers, m.n_layer), vec![]));
    }
    let empty = (0..m.n_layer_loaded() as usize)
        .filter(|&x| m.per_layer_total(x) == 0)
        .count();
    if m.n_layer > 0 && empty > 0 && m.weights.total > 0 {
        out.push(f("layers.empty", Severity::Warning, "Capas sin pesos",
            format!("block_count dice {} capas, pero {empty} no tienen tensores propios (capas compartidas o un GGUF mal convertido). El reparto por capas puede no corresponder con lo que hace llama.cpp: mejor todo en GPU o --n-cpu-moe.",
                m.n_layer_loaded()), vec![]));
    }
    if let Some(l) = i.launch {
        let args = l.args();
        let ngl_arg = arg_value(&args, &["--n-gpu-layers", "-ngl", "--gpu-layers"])
            .and_then(|v| v.parse::<u32>().ok());
        let want = expected_ngl(m, p, i.estimate.map(|x| x.gpu_layers));
        let all =
            p.gpu_layers == GpuLayers::All || i.estimate.is_some_and(|x| x.gpu_layers > m.n_layer);
        if all && ngl_arg.is_some_and(|n| n != 999) {
            out.push(f("layers.all_999", Severity::Error, "«Todo en GPU» no se pasa como 999",
                format!("Se lanzaría con -ngl {}. Con capas repetidas o MTP, un número exacto puede dejar capas en la CPU sin avisar.", ngl_arg.unwrap_or(0)),
                vec![Fix::GpuLayersAll]));
        } else if let (Some(a), Some(w)) = (ngl_arg, want)
            && !all
            && a != w
        {
            out.push(f("layers.translate", Severity::Error, "-ngl mal traducido",
                format!("Se lanzaría con -ngl {a}, pero en la numeración de llama.cpp el reparto simulado es -ngl {w}."),
                vec![]));
        } else if extra > 0
            && !all
            && let Some(w) = want
            && w > 0
        {
            out.push(f(
                "layers.translate",
                Severity::Info,
                "Reparto traducido",
                format!(
                    "El reparto simulado se lanza como -ngl {w} en la numeración de llama.cpp."
                ),
                vec![],
            ));
        }
    }

    if vulkan && m.bf16_bytes > 256 * MIB {
        let what = if m.output_type.as_deref() == Some("BF16") {
            "la capa de salida (output.weight)"
        } else {
            "parte de los pesos"
        };
        out.push(f("tensor.bf16_vulkan", Severity::Warning, format!("{} en BF16", gib(m.bf16_bytes)),
            format!("Este GGUF tiene {what} en BF16. Con Vulkan llama.cpp los deja en la RAM aunque pidas todo en GPU: ocupan menos VRAM de lo estimado, pero cada token lee {} desde la RAM y la generación se frena. Mejor una cuantización con la salida en Q8_0/Q6_K, o CUDA.", gib(m.bf16_bytes)),
            vec![]));
    }

    // --- Caché KV ------------------------------------------------------------
    let quant_v = !matches!(
        p.cache_type_v,
        CacheType::F16 | CacheType::F32 | CacheType::Bf16
    );
    let has_kv = !m.recurrent;
    if has_kv && quant_v && !p.flash_attn {
        out.push(f(
            "kv.v_quant_fa",
            Severity::Error,
            "Caché V cuantizada sin Flash Attention",
            format!(
                "llama.cpp no admite -ctv {} con Flash Attention desactivada: no arrancará.",
                p.cache_type_v.as_arg()
            ),
            vec![Fix::FlashAttn(true)],
        ));
    }
    if vulkan {
        for (which, t, fix) in [
            ("K", p.cache_type_k, Fix::CacheK(CacheType::Q8_0)),
            ("V", p.cache_type_v, Fix::CacheV(CacheType::Q8_0)),
        ] {
            if t == CacheType::F8E4m3 {
                out.push(f("kv.backend_type", Severity::Error, format!("Caché {which} f8_e4m3 en Vulkan"),
                    "El backend Vulkan no tiene f8_e4m3 para la caché: falla al crear el contexto. q8_0 ocupa lo mismo.",
                    vec![fix]));
            }
        }
    }
    if has_kv && (p.cache_type_k == CacheType::F32 || p.cache_type_v == CacheType::F32) {
        // f32 duplica la caché frente a f16 sin mejorar la calidad; con contexto
        // largo es lo que empuja a la memoria compartida (Gemma 4 a 128K en Hermes).
        out.push(f(
            "kv.f32",
            if p.n_ctx >= 32_768 { Severity::Warning } else { Severity::Info },
            "Caché KV en f32",
            format!(
                "f32 ocupa el doble que f16 y no mejora las respuestas. Con {} de contexto es memoria que se puede ahorrar: usa f16, o q8_0 si hace falta más.",
                if p.n_ctx >= 1024 { format!("{}K", p.n_ctx / 1024) } else { p.n_ctx.to_string() }
            ),
            vec![Fix::CacheK(CacheType::F16), Fix::CacheV(CacheType::F16)],
        ));
    }
    if m.recurrent && (p.cache_type_k != CacheType::F16 || p.cache_type_v != CacheType::F16) {
        out.push(f("kv.recurrent", Severity::Info, "Sin caché KV",
            "Es un modelo recurrente: su estado es fijo y siempre en f32. El tipo de caché no cambia nada.", vec![]));
    }
    if p.flash_attn
        && m.kv_lora_rank.is_some()
        && m.key_length.is_some()
        && m.key_length != m.value_length
        && vulkan
    {
        out.push(f("fa.dims", Severity::Warning, "Flash Attention con MLA en Vulkan",
            "Las cabezas K y V tienen distinto tamaño (MLA). Según la versión, Vulkan desactiva Flash Attention en esas capas y la memoria de cómputo crece.",
            vec![]));
    }

    // --- Contexto ------------------------------------------------------------
    let train = m.context_length.unwrap_or(0);
    let ctx = if p.n_ctx == 0 { train } else { p.n_ctx };
    if p.n_ctx == 0 && train > 131_072 {
        out.push(f("ctx.zero", Severity::Warning, "Contexto 0 = el de entrenamiento",
            format!("Con -c 0 llama-server reserva {train} tokens de contexto (el de entrenamiento). Pon un contexto concreto."),
            vec![Fix::Ctx(32_768.min(train))]));
    }
    if train > 0 && ctx > train {
        let scaled = m.rope_scaling.as_deref().is_some_and(|t| t != "none")
            && m.rope_scaling_factor.unwrap_or(1.0) > 1.0;
        let user_scaled = has_opt(o, &["--rope-scaling", "--rope-scale", "--rope-freq-scale"]);
        if !scaled && !user_scaled {
            out.push(f("ctx.train", Severity::Warning, "Contexto mayor que el de entrenamiento",
                format!("Pides {ctx} tokens y el modelo se entrenó con {train}. Sin escalado RoPE (--rope-scaling yarn) la calidad cae a partir de ahí."),
                vec![Fix::Ctx(train)]));
        }
    }
    if m.sliding_window.is_some() && m.swa_layers.is_some() {
        let detail = if p.swa_full {
            "--swa-full guarda la caché completa también en las capas de ventana: más memoria, pero se puede reutilizar el prompt entre peticiones.".to_string()
        } else {
            format!(
                "Las capas de ventana solo guardan {} tokens por secuencia; sin --swa-full llama.cpp vuelve a procesar el prompt si cambia el principio.",
                m.sliding_window.unwrap_or(0)
            )
        };
        out.push(f(
            "ctx.swa",
            Severity::Info,
            "Ventana deslizante",
            detail,
            vec![],
        ));
    }
    if m.recurrent_layers.is_some() && p.n_parallel > 1 {
        let per = m.recurrent_state_bytes.unwrap_or(0) * m.layer_kinds().1 as u64;
        out.push(f(
            "ctx.hybrid_slots",
            Severity::Info,
            "Estado recurrente por secuencia",
            format!(
                "Con --parallel {} el estado recurrente se reserva {} veces ({} MiB cada una).",
                p.n_parallel,
                p.n_parallel,
                per / MIB
            ),
            vec![],
        ));
    }
    if m.kv_lora_rank.is_some() {
        out.push(f("ctx.mla", Severity::Info, "Atención MLA",
            "La caché KV se guarda comprimida (rango latente): ocupa mucho menos que en un modelo normal.", vec![]));
    }

    // --- MoE -----------------------------------------------------------------
    let loaded = m.n_layer_loaded();
    if p.n_cpu_moe > 0 && !m.is_moe() {
        out.push(f(
            "moe.ncmoe_dense",
            Severity::Warning,
            "--n-cpu-moe en un modelo sin expertos",
            "No hay expertos que dejar en la CPU: no tiene efecto. Usa -ngl para repartir capas.",
            vec![Fix::NCpuMoe(0)],
        ));
    } else if p.n_cpu_moe > loaded {
        out.push(f(
            "moe.ncmoe_range",
            Severity::Warning,
            "--n-cpu-moe mayor que el número de capas",
            format!(
                "El modelo tiene {loaded} capas: --n-cpu-moe {} equivale a {loaded}.",
                p.n_cpu_moe
            ),
            vec![Fix::NCpuMoe(loaded)],
        ));
    }
    if m.is_moe() && matches!(p.gpu_layers, GpuLayers::Count(n) if n > 0 && n <= m.n_layer) {
        out.push(f("moe.partial_ngl", Severity::Warning, "MoE con capas enteras en la CPU",
            "En un MoE rinde más tener todas las capas en GPU (atención y expertos compartidos) y dejar solo los expertos en la CPU con --n-cpu-moe.",
            vec![]));
    }
    if let Some(est) = i.estimate
        && est.no_host
    {
        let passed = i
            .launch
            .is_some_and(|l| l.args().iter().any(|a| a == "--no-host"));
        if e.is_some_and(|e| !e.supports("--no-host")) {
            out.push(f("moe.no_host", Severity::Warning, "El motor no tiene --no-host",
                format!("Los pesos en RAM ({}) pasan de lo que Vulkan puede fijar y esta versión no admite --no-host: la generación será muy lenta. Actualiza el motor o deja más expertos en GPU.", gib(est.weights.ram)),
                vec![]));
        } else if i.launch.is_some() && !passed {
            out.push(f("moe.no_host", Severity::Error, "Falta --no-host",
                "Los pesos en RAM pasan de lo que Vulkan puede fijar: sin --no-host el driver añade VRAM y la generación cae por debajo de 2 tok/s.",
                vec![]));
        } else {
            out.push(f("moe.no_host", Severity::Info, "--no-host",
                format!("Los pesos en RAM ({}) pasan del límite de memoria fijada de Vulkan: se lanza con --no-host (generación normal, prompt algo más lento).", gib(est.weights.ram)),
                vec![]));
        }
    }

    // --- Plantilla y muestreo ------------------------------------------------
    if !m.has_chat_template
        && !m.is_projector()
        && !has_opt(o, &["--chat-template", "--chat-template-file"])
    {
        out.push(f("tmpl.missing", Severity::Warning, "Sin plantilla de chat",
            "El GGUF no trae plantilla: llama-server usará una genérica y el chat puede salir mal. Pásala con --chat-template.", vec![]));
    }
    if m.chat_template_tools && has_opt(o, &["--no-jinja"]) {
        out.push(f("tmpl.jinja", Severity::Warning, "Herramientas sin Jinja",
            "La plantilla admite llamadas a herramientas, pero --no-jinja usa el motor de plantillas simple, que no las entiende.",
            vec![Fix::RemoveOption("--no-jinja".into())]));
    }
    let samp: Vec<(&str, &str, String)> = m
        .sampling
        .iter()
        .filter_map(|(k, v)| {
            let flag = match k.as_str() {
                "temp" => "--temp",
                "top_k" => "--top-k",
                "top_p" => "--top-p",
                "min_p" => "--min-p",
                "penalty_repeat" | "repeat_penalty" => "--repeat-penalty",
                "penalty_present" | "presence_penalty" => "--presence-penalty",
                _ => return None,
            };
            // Los GGUF guardan f32: 0.95 llega como 0.949999988…
            let val = if v.fract() == 0.0 {
                format!("{}", *v as i64)
            } else {
                format!("{:.4}", v)
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_string()
            };
            Some((k.as_str(), flag, val))
        })
        .filter(|(_, flag, _)| !o.contains_key(*flag))
        .collect();
    if !samp.is_empty() {
        out.push(f(
            "sampling.gguf",
            Severity::Info,
            "Muestreo recomendado por el autor",
            format!(
                "El GGUF recomienda {}.",
                samp.iter()
                    .map(|(_, fl, v)| format!("{fl} {v}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            samp.iter()
                .map(|(_, fl, v)| Fix::SetOption {
                    flag: fl.to_string(),
                    value: v.clone(),
                })
                .collect(),
        ));
    }

    // --- Lotes ---------------------------------------------------------------
    if p.n_ubatch > p.n_batch {
        out.push(f(
            "batch.order",
            Severity::Warning,
            "ubatch mayor que batch",
            format!(
                "-ub {} > -b {}: llama.cpp lo recorta a {}.",
                p.n_ubatch, p.n_batch, p.n_batch
            ),
            vec![Fix::Ubatch(p.n_batch)],
        ));
    }
    if ctx > 0 && p.n_batch > ctx.max(512) {
        out.push(f(
            "batch.order",
            Severity::Info,
            "batch mayor que el contexto",
            format!("-b {} > -c {ctx}: el sobrante no se usa.", p.n_batch),
            vec![Fix::Batch(ctx)],
        ));
    }

    // --- Coherencia simulado / lanzado ---------------------------------------
    if let Some(l) = i.launch {
        let args = l.args();
        if arg_value(&args, &["--parallel", "-np"]).is_none() {
            out.push(f("launch.parallel", Severity::Error, "Falta --parallel",
                "Sin él llama-server elige 4 secuencias y reserva 4 veces el estado recurrente y la caché de ventana.",
                vec![Fix::Parallel(p.n_parallel.max(1))]));
        }
        match arg_value(&args, &["--ctx-size", "-c"]).and_then(|v| v.parse::<u64>().ok()) {
            None | Some(0) => out.push(f(
                "launch.ctx",
                Severity::Warning,
                "Contexto implícito",
                "Sin --ctx-size (o con 0) llama-server usa el de entrenamiento.",
                vec![Fix::Ctx(ctx.clamp(512, 32_768))],
            )),
            Some(c) if p.n_ctx > 0 && c != p.n_ctx => out.push(f(
                "launch.match",
                Severity::Error,
                "Contexto distinto del simulado",
                format!("Se simuló -c {} y se lanzaría -c {c}.", p.n_ctx),
                vec![],
            )),
            _ => {}
        }
        if let Some(e) = e
            && e.supports("--fit")
            && !e.flags.is_empty()
            && arg_value(&args, &["--fit", "-fit"]).is_none()
        {
            out.push(f("launch.fit", Severity::Warning, "llama-server puede reajustar la configuración",
                "Esta versión trae --fit activado: si no cabe, cambia por su cuenta lo que no se pasa. LLMCC lanza con --fit off para que se cargue exactamente lo simulado.",
                vec![]));
        }
        let fa = arg_value(&args, &["--flash-attn", "-fa"]);
        if fa.is_some_and(|v| (v == "on") != p.flash_attn) {
            out.push(f(
                "launch.match",
                Severity::Error,
                "Flash Attention distinta de la simulada",
                "",
                vec![],
            ));
        }
        if let Some(k) = arg_value(&args, &["--cache-type-k", "-ctk"])
            && k != p.cache_type_k.as_arg()
        {
            out.push(f(
                "launch.match",
                Severity::Error,
                "Caché K distinta de la simulada",
                format!("Se simuló {} y se lanzaría {k}.", p.cache_type_k.as_arg()),
                vec![],
            ));
        }
    }
    if let (Some(fit), Some(est)) = (i.fit, i.estimate) {
        let g = fit.gpu().total();
        // llama-fit-params no cuenta el contexto del backend (overhead).
        let ours = est.total.vram.saturating_sub(est.overhead.vram);
        if g > 0 && ours > 0 && !crate::store::is_draft_arch(&m.architecture) {
            let d = (ours as f64 - g as f64) / g as f64;
            if d.abs() > FIT_TOLERANCE && ours.abs_diff(g) > FIT_MIN_DIFF {
                out.push(f("fit.mismatch", Severity::Warning, "llama.cpp calcula otra cifra",
                    format!("llama-fit-params en seco reservaría {} de VRAM y la estimación dice {} ({:+.0} %). LLMCC usa la mayor para el veredicto.",
                        gib(g), gib(ours), d * 100.0), vec![]));
            }
        }
    }

    Report::from(out)
}

/// Aplica correcciones a unos parámetros y opciones.
pub fn apply(p: &EstimateParams, o: &Options, fixes: &[Fix]) -> (EstimateParams, Options) {
    let mut p = p.clone();
    let mut o = o.clone();
    for fx in fixes {
        match fx {
            Fix::Ctx(n) => p.n_ctx = *n,
            Fix::Batch(n) => p.n_batch = *n,
            Fix::Ubatch(n) => p.n_ubatch = *n,
            Fix::FlashAttn(b) => p.flash_attn = *b,
            Fix::CacheK(t) => p.cache_type_k = *t,
            Fix::CacheV(t) => p.cache_type_v = *t,
            Fix::NCpuMoe(n) => p.n_cpu_moe = *n,
            Fix::GpuLayersAll => p.gpu_layers = GpuLayers::All,
            Fix::Parallel(n) => p.n_parallel = *n,
            Fix::SetOption { flag, value } => {
                o.insert(flag.clone(), value.clone());
            }
            Fix::RemoveOption(flag) => {
                o.remove(flag);
            }
        }
    }
    (p, o)
}

// ---------------------------------------------------------------------------
// Motor

type ArchCache = std::sync::Mutex<HashMap<(PathBuf, String), Option<bool>>>;

fn arch_cache() -> &'static ArchCache {
    static C: std::sync::OnceLock<ArchCache> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

/// ¿Conoce este llama.cpp la arquitectura? Busca el nombre en la tabla de
/// arquitecturas compilada en `llama.dll` (o en el ejecutable si es estático):
/// cada nombre aparece como cadena C (`\0qwen3moe\0`). `None` si no se puede leer.
pub fn engine_knows_arch(server: &Path, arch: &str) -> Option<bool> {
    if arch.is_empty() || arch == "desconocida" {
        return None;
    }
    let dir = server.parent()?;
    let lib = ["llama.dll", "libllama.so", "libllama.dylib"]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file())
        .unwrap_or_else(|| server.to_path_buf());
    let key = (lib.clone(), arch.to_string());
    if let Some(v) = arch_cache().lock().ok().and_then(|c| c.get(&key).copied()) {
        return v;
    }
    // El compilador fusiona colas de cadenas («qwen2» puede ser el final de
    // «rwkv6qwen2\0»): se busca `arch\0` en cualquier posición.
    let v = std::fs::read(&lib).ok().map(|b| {
        let mut needle = Vec::with_capacity(arch.len() + 1);
        needle.extend_from_slice(arch.as_bytes());
        needle.push(0u8);
        b.windows(needle.len()).any(|w| w == needle.as_slice())
    });
    if let Ok(mut c) = arch_cache().lock() {
        c.insert(key, v);
    }
    v
}

/// Datos del motor para las reglas (sin ejecutar nada salvo leer la DLL).
pub fn engine_facts(
    server: &Path,
    caps: Option<&crate::engine::ServerCapabilities>,
    arch: &str,
) -> EngineFacts {
    let version = caps.and_then(|c| c.version.clone());
    EngineFacts {
        build: version.as_deref().and_then(crate::installs::parse_build),
        version,
        backends: server
            .parent()
            .map(crate::installs::backends_in_dir)
            .unwrap_or_default(),
        flags: caps.map(|c| c.flags.clone()).unwrap_or_default(),
        knows_arch: engine_knows_arch(server, arch),
    }
}

// ---------------------------------------------------------------------------
// Verificación tras la carga

/// Lo que se pidió al lanzar.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoadExpect {
    /// `-ngl` pasado (999 = todo).
    pub ngl: Option<u32>,
    pub parallel: Option<u64>,
    pub ctx: Option<u64>,
    pub cache_k: Option<CacheType>,
    /// VRAM estimada para los buffers de llama.cpp.
    pub vram_estimate: Option<u64>,
}

/// Lo que llama-server dice que hizo.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LoadFacts {
    pub offloaded: Option<(u32, u32)>,
    pub slots: Option<u64>,
    pub ctx: Option<u64>,
    pub cache_k: Option<String>,
    /// Buffers en GPU (modelo + KV + cómputo).
    pub gpu_buffers: u64,
}

fn num_after(line: &str, key: &str) -> Option<u64> {
    let i = line.find(key)? + key.len();
    let rest = line[i..].trim_start_matches([' ', '=', ':']);
    let d: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    d.parse().ok()
}

pub fn load_facts(lines: &[String]) -> LoadFacts {
    let mut mm = crate::engine::MeasuredMemory::default();
    let mut lf = LoadFacts::default();
    for l in lines {
        mm.ingest(l);
        if l.contains("llama_context:") && l.contains(" n_ctx ") && !l.contains("n_ctx_") {
            lf.ctx = num_after(l, " n_ctx ");
        }
        if l.contains("n_slots") {
            lf.slots = num_after(l, "n_slots").or(lf.slots);
        }
        if lf.cache_k.is_none()
            && l.contains("llama_kv_cache")
            && let Some(i) = l.find("K (")
        {
            lf.cache_k = l[i + 3..].split(')').next().map(str::to_string);
        }
    }
    lf.offloaded = mm.offloaded_layers;
    lf.gpu_buffers = mm.split().vram;
    lf
}

/// Compara lo pedido con lo que llama-server hizo.
pub fn verify_load(lines: &[String], x: &LoadExpect) -> (LoadFacts, Vec<Finding>) {
    let lf = load_facts(lines);
    let mut out = Vec::new();
    if let (Some(ngl), Some((a, b))) = (x.ngl, lf.offloaded) {
        let want = ngl.min(b);
        if a != want {
            out.push(f("load.offload", Severity::Error, "Capas en GPU distintas de las pedidas",
                format!("Se pidió -ngl {ngl} y llama.cpp subió {a} de {b} capas. Si el modelo repite capas, -ngl tiene que ir en su numeración (o 999 para todo)."),
                if ngl < 999 && a < b { vec![Fix::GpuLayersAll] } else { vec![] }));
        }
    }
    if let (Some(p), Some(s)) = (x.parallel, lf.slots)
        && p.max(1) != s
    {
        out.push(f(
            "load.slots",
            Severity::Warning,
            "Secuencias distintas de las pedidas",
            format!("Se pidió --parallel {p} y llama-server abrió {s}."),
            vec![Fix::Parallel(p.max(1))],
        ));
    }
    if let (Some(c), Some(real)) = (x.ctx, lf.ctx)
        && c > 0
        && real != c
    {
        out.push(f(
            "load.ctx",
            Severity::Warning,
            "Contexto distinto del pedido",
            format!(
                "Se pidió -c {c} y el contexto es {real} (llama.cpp lo redondea o --fit lo cambió)."
            ),
            vec![],
        ));
    }
    if let (Some(k), Some(real)) = (x.cache_k, lf.cache_k.as_deref())
        && real != k.as_arg()
    {
        out.push(f(
            "load.kv_type",
            Severity::Warning,
            "Tipo de caché distinto del pedido",
            format!("Se pidió -ctk {} y la caché K es {real}.", k.as_arg()),
            vec![],
        ));
    }
    if let Some(v) = x.vram_estimate
        && v > 512 * MIB
        && lf.gpu_buffers > 0
        && (lf.gpu_buffers as f64) < v as f64 * 0.5
    {
        out.push(f("load.buffers", Severity::Error, "Mucha menos memoria en GPU de la estimada",
            format!("Los buffers en GPU suman {} y se estimaron {}: parte del modelo se quedó en la RAM.", gib(lf.gpu_buffers), gib(v)),
            vec![]));
    }
    (lf, out)
}

/// Resumen corto para una insignia.
pub fn badge(r: &Report) -> String {
    match (r.errors, r.warnings) {
        (0, 0) => "Configuración verificada".into(),
        (0, w) => format!("{w} aviso(s)"),
        (e, 0) => format!("{e} error(es)"),
        (e, w) => format!("{e} error(es), {w} aviso(s)"),
    }
}

/// Reglas que saltan, por id (para la malla).
pub fn ids(r: &Report) -> BTreeMap<String, Severity> {
    r.findings
        .iter()
        .map(|x| (x.id.clone(), x.severity))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> ModelInfo {
        ModelInfo {
            architecture: "llama".into(),
            n_layer: 24,
            n_embd: 2048,
            context_length: Some(32768),
            has_chat_template: true,
            has_output_tensor: true,
            split_count: 1,
            files: vec![PathBuf::from("m.gguf")],
            weights: crate::gguf::WeightBreakdown {
                per_layer_dense: vec![100 * MIB; 24],
                per_layer_experts: vec![0; 24],
                total: 2400 * MIB,
                ..Default::default()
            },
            file_size_bytes: 2400 * MIB,
            ..Default::default()
        }
    }

    fn launch(m: &ModelInfo, p: &EstimateParams, ngl: u32) -> LaunchConfig {
        LaunchConfig::from_params("llama-server", "m.gguf", 18500, p, m.llama_ngl(ngl))
    }

    fn has(r: &Report, id: &str, s: Severity) -> bool {
        r.findings.iter().any(|x| x.id == id && x.severity == s)
    }

    #[test]
    fn plain_model_is_verified() {
        let m = model();
        let p = EstimateParams {
            gpu_layers: GpuLayers::All,
            ..Default::default()
        };
        let o = Options::new();
        let mut cfg = launch(&m, &p, 25);
        cfg.extra_args = vec!["--fit".into(), "off".into()];
        let r = check(&Input {
            launch: Some(&cfg),
            ..Input::new(&m, &p, &o)
        });
        assert!(r.verified(), "{:#?}", r.findings);
    }

    #[test]
    fn inkling_loop_ngl() {
        // 24 capas en el GGUF; 6..18 se ejecutan 3 veces → llama.cpp cuenta 48.
        let mut m = model();
        m.kv_repeats = (0..24)
            .map(|i| if (6..18).contains(&i) { 3 } else { 1 })
            .collect();
        assert_eq!(m.loop_extra_layers(), 24);
        let p = EstimateParams {
            gpu_layers: GpuLayers::Count(20),
            ..Default::default()
        };
        let o = Options::new();
        // Bien traducido: 20 + 24 = 44.
        let ok = launch(&m, &p, 20);
        assert_eq!(arg_value(&ok.args(), &["--n-gpu-layers"]), Some("44"));
        let r = check(&Input {
            launch: Some(&ok),
            ..Input::new(&m, &p, &o)
        });
        assert!(has(&r, "layers.loop", Severity::Info));
        assert!(!has(&r, "layers.translate", Severity::Error));
        // El error de Inkling: -ngl en la numeración del GGUF.
        let mut bad = ok.clone();
        bad.gpu_layers = Some(GpuLayers::Count(20));
        let r = check(&Input {
            launch: Some(&bad),
            ..Input::new(&m, &p, &o)
        });
        assert!(has(&r, "layers.translate", Severity::Error));
        // «Todo» con un número exacto (25 = n_layer + 1) en vez de 999.
        let pa = EstimateParams {
            gpu_layers: GpuLayers::All,
            ..Default::default()
        };
        let mut all = launch(&m, &pa, 25);
        all.gpu_layers = Some(GpuLayers::Count(25));
        let r = check(&Input {
            launch: Some(&all),
            ..Input::new(&m, &pa, &o)
        });
        assert!(has(&r, "layers.all_999", Severity::Error));
        assert_eq!(r.fixes(), vec![Fix::GpuLayersAll]);
    }

    #[test]
    fn kv_rules() {
        let m = model();
        let o = Options::new();
        let p = EstimateParams {
            cache_type_v: CacheType::Q8_0,
            flash_attn: false,
            ..Default::default()
        };
        let r = check(&Input::new(&m, &p, &o));
        assert!(has(&r, "kv.v_quant_fa", Severity::Error));
        let (p2, _) = apply(&p, &o, &r.fixes());
        assert!(p2.flash_attn);
        let e = EngineFacts {
            backends: vec!["vulkan".into(), "cpu".into()],
            ..Default::default()
        };
        let p = EstimateParams {
            cache_type_k: CacheType::F8E4m3,
            ..Default::default()
        };
        let r = check(&Input {
            engine: Some(&e),
            ..Input::new(&m, &p, &o)
        });
        assert!(has(&r, "kv.backend_type", Severity::Error));
        let (p2, _) = apply(&p, &o, &r.fixes());
        assert_eq!(p2.cache_type_k, CacheType::Q8_0);
    }

    /// Gemma 4 a 128K con KV f32 (lo que llegó al router de Hermes): aviso y arreglo a f16.
    #[test]
    fn kv_f32_long_context() {
        let m = model();
        let o = Options::new();
        let p = EstimateParams {
            n_ctx: 131_072,
            cache_type_k: CacheType::F32,
            cache_type_v: CacheType::F32,
            ..Default::default()
        };
        let r = check(&Input::new(&m, &p, &o));
        assert!(has(&r, "kv.f32", Severity::Warning));
        let (p2, _) = apply(&p, &o, &r.fixes());
        assert_eq!(
            (p2.cache_type_k, p2.cache_type_v),
            (CacheType::F16, CacheType::F16)
        );
        let short = EstimateParams { n_ctx: 8192, ..p };
        assert!(has(
            &check(&Input::new(&m, &short, &o)),
            "kv.f32",
            Severity::Info
        ));
    }

    #[test]
    fn context_rules() {
        let mut m = model();
        m.context_length = Some(1_048_576);
        let o = Options::new();
        let p = EstimateParams {
            n_ctx: 0,
            ..Default::default()
        };
        let r = check(&Input::new(&m, &p, &o));
        assert!(has(&r, "ctx.zero", Severity::Warning));
        m.context_length = Some(32768);
        let p = EstimateParams {
            n_ctx: 65536,
            ..Default::default()
        };
        let r = check(&Input::new(&m, &p, &o));
        assert!(has(&r, "ctx.train", Severity::Warning));
        m.rope_scaling = Some("yarn".into());
        m.rope_scaling_factor = Some(4.0);
        let r = check(&Input::new(&m, &p, &o));
        assert!(!has(&r, "ctx.train", Severity::Warning));
    }

    #[test]
    fn moe_rules() {
        let mut m = model();
        let o = Options::new();
        let p = EstimateParams {
            n_cpu_moe: 5,
            ..Default::default()
        };
        assert!(has(
            &check(&Input::new(&m, &p, &o)),
            "moe.ncmoe_dense",
            Severity::Warning
        ));
        m.expert_count = Some(64);
        let p = EstimateParams {
            n_cpu_moe: 40,
            ..Default::default()
        };
        let r = check(&Input::new(&m, &p, &o));
        assert!(has(&r, "moe.ncmoe_range", Severity::Warning));
        assert_eq!(apply(&p, &o, &r.fixes()).0.n_cpu_moe, 24);
        let p = EstimateParams {
            gpu_layers: GpuLayers::Count(12),
            ..Default::default()
        };
        assert!(has(
            &check(&Input::new(&m, &p, &o)),
            "moe.partial_ngl",
            Severity::Warning
        ));
    }

    #[test]
    fn file_rules() {
        let o = Options::new();
        let p = EstimateParams::default();
        let mut m = model();
        m.architecture = "eagle3".into();
        assert!(has(
            &check(&Input::new(&m, &p, &o)),
            "file.draft",
            Severity::Error
        ));
        let mut m = model();
        m.file_size_bytes = 1000 * MIB;
        assert!(has(
            &check(&Input::new(&m, &p, &o)),
            "file.truncated",
            Severity::Error
        ));
        let mut m = model();
        m.split_count = 2;
        assert!(has(
            &check(&Input::new(&m, &p, &o)),
            "file.split",
            Severity::Error
        ));
        let m = model();
        let pj = PathBuf::from("mmproj.gguf");
        let r = check(&Input {
            mmproj: Some(&pj),
            ..Input::new(&m, &p, &o)
        });
        assert!(has(&r, "file.mmproj", Severity::Info));
        let mut m2 = model();
        m2.bf16_bytes = 2400 * MIB;
        m2.output_type = Some("BF16".into());
        let vk = EngineFacts {
            backends: vec!["vulkan".into()],
            ..Default::default()
        };
        assert!(has(
            &check(&Input {
                engine: Some(&vk),
                ..Input::new(&m2, &p, &o)
            }),
            "tensor.bf16_vulkan",
            Severity::Warning
        ));
        let e = EngineFacts {
            knows_arch: Some(false),
            ..Default::default()
        };
        assert!(has(
            &check(&Input {
                engine: Some(&e),
                ..Input::new(&m, &p, &o)
            }),
            "arch.unknown",
            Severity::Error
        ));
    }

    #[test]
    fn template_and_sampling() {
        let mut m = model();
        m.has_chat_template = false;
        let p = EstimateParams::default();
        let o = Options::new();
        assert!(has(
            &check(&Input::new(&m, &p, &o)),
            "tmpl.missing",
            Severity::Warning
        ));
        let mut m = model();
        m.chat_template_tools = true;
        m.sampling.insert("temp".into(), 0.6);
        m.sampling.insert("top_k".into(), 20.0);
        let mut o = Options::new();
        o.insert("--no-jinja".into(), String::new());
        let r = check(&Input::new(&m, &p, &o));
        assert!(has(&r, "tmpl.jinja", Severity::Warning));
        let s = r.findings.iter().find(|x| x.id == "sampling.gguf").unwrap();
        let (_, o2) = apply(&p, &o, &s.fixes);
        assert_eq!(o2.get("--temp").map(String::as_str), Some("0.6"));
        let mut m3 = model();
        m3.sampling.insert("top_p".into(), 0.949999988079071);
        let r = check(&Input::new(&m3, &p, &Options::new()));
        let s = r.findings.iter().find(|x| x.id == "sampling.gguf").unwrap();
        assert!(s.detail.contains("--top-p 0.95"), "{}", s.detail);
        assert_eq!(o2.get("--top-k").map(String::as_str), Some("20"));
    }

    #[test]
    fn launch_coherence() {
        let m = model();
        let p = EstimateParams::default();
        let o = Options::new();
        let mut cfg = launch(&m, &p, 10);
        cfg.parallel = None;
        cfg.ctx_size = None;
        let e = EngineFacts {
            flags: ["--fit".to_string()].into_iter().collect(),
            ..Default::default()
        };
        let r = check(&Input {
            launch: Some(&cfg),
            engine: Some(&e),
            ..Input::new(&m, &p, &o)
        });
        assert!(has(&r, "launch.parallel", Severity::Error));
        assert!(has(&r, "launch.ctx", Severity::Warning));
        assert!(has(&r, "launch.fit", Severity::Warning));
        let p = EstimateParams {
            n_ubatch: 4096,
            n_batch: 2048,
            ..Default::default()
        };
        let r = check(&Input::new(&m, &p, &o));
        assert_eq!(apply(&p, &o, &r.fixes()).0.n_ubatch, 2048);
    }

    #[test]
    fn verify_inkling_log() {
        let lines: Vec<String> = [
            "load_tensors: offloaded 1/49 layers to GPU",
            "llama_context: n_ctx                 = 32768",
            "srv    load_model: initializing, n_slots = 1, n_ctx_slot = 32768, kv_unified = 'false'",
            "llama_kv_cache: size = 1024.00 MiB ( 32768 cells,   8 layers,  1/1 seqs), K (f16):  512.00 MiB, V (f16):  512.00 MiB",
            "load_tensors:      Vulkan0 model buffer size =   400.00 MiB",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let x = LoadExpect {
            ngl: Some(25),
            parallel: Some(1),
            ctx: Some(32768),
            cache_k: Some(CacheType::F16),
            vram_estimate: Some(11_000 * MIB),
        };
        let (lf, fs) = verify_load(&lines, &x);
        assert_eq!(lf.offloaded, Some((1, 49)));
        assert_eq!(lf.slots, Some(1));
        assert_eq!(lf.ctx, Some(32768));
        assert_eq!(lf.cache_k.as_deref(), Some("f16"));
        assert!(fs.iter().any(|f| f.id == "load.offload"));
        assert!(fs.iter().any(|f| f.id == "load.buffers"));
        let ok = LoadExpect {
            ngl: Some(999),
            ..x.clone()
        };
        let lines2: Vec<String> = lines
            .iter()
            .map(|l| l.replace("1/49", "49/49").replace("400.00", "11000.00"))
            .collect();
        assert!(verify_load(&lines2, &ok).1.is_empty());
    }

    #[test]
    fn every_rule_documented() {
        let src = include_str!("rules.rs");
        for (id, _) in RULES {
            assert!(
                src.matches(&format!("\"{id}\"")).count() >= 2,
                "regla sin usar: {id}"
            );
        }
    }
}
