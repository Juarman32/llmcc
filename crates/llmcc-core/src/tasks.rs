//! Plantillas de tarea: Chat, Programación, Escritura, Razonamiento, Agente y
//! Visión. Cada una fija un contexto objetivo, el muestreo y los slots, y lo
//! adapta a este modelo y a este PC: si el contexto no cabe prueba la KV en
//! q8_0, luego reduce el contexto, y en los MoE deja expertos en la CPU.
//! Cada decisión queda explicada en `notes`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::estimate::{
    Assessment, Assumptions, Budget, Estimate, EstimateParams, GpuLayers, assess, estimate,
};
use crate::ggml::CacheType;
use crate::gguf::ModelInfo;
use crate::params::{Catalog, ProfileOptions, Scope};
use crate::scenarios::{AGENT_CTX, fits, max_context, optimal_n_cpu_moe};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    Chat,
    Code,
    Writing,
    Reasoning,
    Agent,
    Vision,
}

impl Task {
    pub const ALL: [Task; 6] = [
        Task::Chat,
        Task::Code,
        Task::Writing,
        Task::Reasoning,
        Task::Agent,
        Task::Vision,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Task::Chat => "chat",
            Task::Code => "code",
            Task::Writing => "writing",
            Task::Reasoning => "reasoning",
            Task::Agent => "agent",
            Task::Vision => "vision",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|t| t.id() == s || t.label().eq_ignore_ascii_case(s))
    }

    pub fn label(self) -> &'static str {
        match self {
            Task::Chat => "Chat",
            Task::Code => "Programación",
            Task::Writing => "Escritura",
            Task::Reasoning => "Razonamiento",
            Task::Agent => "Agente",
            Task::Vision => "Visión",
        }
    }

    /// Contexto que se busca y el mínimo aceptable.
    fn ctx(self) -> (u64, u64) {
        match self {
            Task::Chat => (16384, 4096),
            Task::Code => (32768, 16384),
            Task::Writing => (16384, 8192),
            Task::Reasoning => (32768, 16384),
            Task::Agent => (AGENT_CTX, 32768),
            Task::Vision => (8192, 4096),
        }
    }

    fn purpose(self) -> &'static str {
        match self {
            Task::Chat => "Conversación general: respuestas variadas pero centradas.",
            Task::Code => {
                "Código: muestreo conservador para que no invente APIs, y contexto amplio para archivos enteros."
            }
            Task::Writing => {
                "Escritura creativa: más variedad y penalización DRY contra las repeticiones."
            }
            Task::Reasoning => {
                "Modelos que piensan antes de responder: muestreo recomendado para razonamiento y sin límite de pensamiento."
            }
            Task::Agent => {
                "Agentes como Hermes: contexto grande para el historial y las herramientas, y respuestas estables."
            }
            Task::Vision => "Imágenes con el proyector de visión (mmproj) del modelo.",
        }
    }

    /// Opciones (flag → valor, ámbito) y por qué.
    fn options(self) -> Vec<(&'static str, &'static str, Scope)> {
        use Scope::*;
        match self {
            Task::Chat => vec![
                ("--temp", "0.7", Generation),
                ("--top-p", "0.9", Generation),
                ("--min-p", "0.05", Generation),
            ],
            Task::Code => vec![
                ("--temp", "0.2", Generation),
                ("--top-k", "20", Generation),
                ("--top-p", "0.9", Generation),
                ("--min-p", "0.05", Generation),
                ("--repeat-penalty", "1.0", Generation),
                ("--cache-reuse", "256", Server),
            ],
            Task::Writing => vec![
                ("--temp", "0.9", Generation),
                ("--top-p", "0.95", Generation),
                ("--min-p", "0.05", Generation),
                ("--dry-multiplier", "0.8", Generation),
            ],
            Task::Reasoning => vec![
                ("--temp", "0.6", Generation),
                ("--top-k", "20", Generation),
                ("--top-p", "0.95", Generation),
                ("--min-p", "0", Generation),
                ("--reasoning-budget", "-1", Agent),
            ],
            Task::Agent => vec![
                ("--temp", "0.3", Generation),
                ("--top-p", "0.9", Generation),
                ("--min-p", "0.05", Generation),
                ("--jinja", "", Agent),
                ("--cache-reuse", "256", Server),
            ],
            Task::Vision => vec![
                ("--temp", "0.5", Generation),
                ("--top-p", "0.9", Generation),
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskPlan {
    pub task: Task,
    pub label: String,
    /// Nombre sugerido para el perfil («Programación 32K»).
    pub name: String,
    pub purpose: String,
    pub available: bool,
    pub params: EstimateParams,
    pub options: ProfileOptions,
    pub estimate: Estimate,
    pub assessment: Assessment,
    /// Cada ajuste y por qué, en lenguaje claro.
    pub notes: Vec<String>,
}

fn ctx_label(c: u64) -> String {
    if c >= 1024 && c.is_multiple_of(1024) {
        format!("{}K", c / 1024)
    } else {
        c.to_string()
    }
}

/// Plantilla de una tarea adaptada al modelo y al PC. `mmproj` es el proyector
/// de visión emparejado en la biblioteca; `cat`, el catálogo del motor (si se da,
/// se descartan las opciones que esa versión no tiene).
pub fn plan(
    task: Task,
    m: &ModelInfo,
    base: &EstimateParams,
    b: &Budget,
    a: &Assumptions,
    mmproj: Option<&Path>,
    cat: Option<&Catalog>,
) -> TaskPlan {
    let train = m.context_length.unwrap_or(131072);
    let (want, min) = task.ctx();
    let want = want.min(train);
    let min = min.min(want);
    let mut notes = Vec::new();
    let mut p = EstimateParams {
        n_ctx: want,
        gpu_layers: GpuLayers::Auto,
        cache_type_k: CacheType::F16,
        cache_type_v: CacheType::F16,
        flash_attn: true,
        n_parallel: 1,
        n_cpu_moe: 0,
        ..base.clone()
    };
    let gpu = b.vram_available.is_some() && !b.unified_memory;
    let eval = |p: &EstimateParams| {
        let e = estimate(m, p, b, a);
        let s = assess(m, p, &e, b, a);
        (e, s)
    };
    let all_in_gpu = |p: &EstimateParams| {
        let pa = EstimateParams {
            gpu_layers: GpuLayers::All,
            ..p.clone()
        };
        let (_, s) = eval(&pa);
        fits(s.verdict).then_some(pa)
    };

    if want < task.ctx().0 {
        notes.push(format!(
            "Contexto {}: es el máximo con el que se entrenó el modelo.",
            ctx_label(want)
        ));
    } else {
        notes.push(format!("Contexto {} para esta tarea.", ctx_label(want)));
    }

    // 1) Todo en GPU con KV f16, 2) con KV q8_0, 3) MoE con expertos en CPU,
    // 4) capas repartidas, 5) menos contexto.
    let q8 = |p: &EstimateParams| EstimateParams {
        cache_type_k: CacheType::Q8_0,
        cache_type_v: CacheType::Q8_0,
        ..p.clone()
    };
    let mut chosen: Option<EstimateParams> = None;
    if gpu {
        if let Some(x) = all_in_gpu(&p) {
            notes.push("Todo el modelo y la KV cache caben en la GPU: máxima velocidad.".into());
            chosen = Some(x);
        } else if let Some(x) = all_in_gpu(&q8(&p)) {
            notes.push(
                "KV cache en q8_0 para que todo quepa en la GPU (pérdida de calidad inapreciable)."
                    .into(),
            );
            chosen = Some(x);
        } else if m.is_moe()
            && let Some(n) = optimal_n_cpu_moe(m, &q8(&p), b, a).filter(|&n| n > 0)
        {
            let x = EstimateParams {
                n_cpu_moe: n,
                gpu_layers: GpuLayers::All,
                ..q8(&p)
            };
            if fits(eval(&x).1.verdict) {
                notes.push(format!(
                    "Es un MoE: los expertos de {n} capas van a la RAM (--n-cpu-moe {n}) y el resto a la GPU."
                ));
                chosen = Some(x);
            }
        }
    }
    if chosen.is_none() {
        for (kv, why) in [
            (false, None),
            (true, Some("KV cache en q8_0 para ahorrar memoria.")),
        ] {
            let x = if kv { q8(&p) } else { p.clone() };
            if fits(eval(&x).1.verdict) {
                if let Some(w) = why {
                    notes.push(w.into());
                }
                let (e, _) = eval(&x);
                if gpu && e.gpu_layers <= m.n_layer {
                    notes.push(format!(
                        "No cabe entero en la GPU: {} de {} capas en la GPU y el resto en la CPU (más lento).",
                        e.gpu_layers,
                        m.n_layer + 1
                    ));
                }
                chosen = Some(x);
                break;
            }
        }
    }
    if chosen.is_none()
        && let Some(c) = max_context(m, &q8(&p), b, a).filter(|&c| c >= min)
    {
        notes.push(format!(
            "Con {} no cabe: contexto reducido a {} (KV en q8_0).",
            ctx_label(want),
            ctx_label(c)
        ));
        chosen = Some(EstimateParams { n_ctx: c, ..q8(&p) });
    }
    let mut available = true;
    let params = match chosen {
        Some(x) => x,
        None => {
            available = false;
            notes.push(format!(
                "No cabe en este PC ni con {} de contexto: prueba una cuantización menor o libera memoria con Focus.",
                ctx_label(min)
            ));
            q8(&EstimateParams {
                n_ctx: min,
                ..p.clone()
            })
        }
    };
    p = params;
    if task == Task::Agent && p.n_ctx < AGENT_CTX {
        notes.push(format!(
            "Hermes pide al menos {} de contexto; con {} algunas tareas largas se cortarán.",
            ctx_label(AGENT_CTX),
            ctx_label(p.n_ctx)
        ));
    }

    let mut options = ProfileOptions::default();
    let mut dropped = Vec::new();
    for (flag, value, scope) in task.options() {
        if let Some(c) = cat
            && c.find(flag).is_none()
        {
            dropped.push(flag);
            continue;
        }
        options.scope_mut(scope).insert(flag.into(), value.into());
    }
    if task == Task::Vision {
        match mmproj {
            Some(mp) => {
                options
                    .load
                    .insert("--mmproj".into(), mp.to_string_lossy().into_owned());
                notes.push("Usa el proyector de visión emparejado en la Biblioteca.".into());
            }
            None => {
                available = false;
                notes.push(
                    "Este modelo no tiene proyector de visión (mmproj) en la Biblioteca.".into(),
                );
            }
        }
    }
    notes.push(sampling_note(task));
    if !dropped.is_empty() {
        notes.push(format!(
            "Esta versión de llama-server no tiene {}: se omite.",
            dropped.join(", ")
        ));
    }

    let (e, s) = eval(&p);
    let params = EstimateParams {
        gpu_layers: if p.gpu_layers == GpuLayers::All {
            GpuLayers::All
        } else {
            GpuLayers::Count(e.gpu_layers)
        },
        ..p
    };
    TaskPlan {
        task,
        label: task.label().into(),
        name: format!("{} {}", task.label(), ctx_label(params.n_ctx)),
        purpose: task.purpose().into(),
        available: available && fits(s.verdict),
        params,
        options,
        estimate: e,
        assessment: s,
        notes,
    }
}

fn sampling_note(t: Task) -> String {
    match t {
        Task::Chat => "Temperatura 0.7 con top-p 0.9 y min-p 0.05: natural sin divagar.",
        Task::Code => "Temperatura 0.2 y top-k 20: respuestas precisas; reutiliza la caché del prompt al editar (--cache-reuse 256).",
        Task::Writing => "Temperatura 0.9 y DRY 0.8: más variedad y menos frases repetidas.",
        Task::Reasoning => "Temperatura 0.6, top-k 20, top-p 0.95 (lo que recomiendan Qwen y DeepSeek) y pensamiento sin límite.",
        Task::Agent => "Temperatura 0.3 para llamadas a herramientas estables; plantilla Jinja para el tool calling.",
        Task::Vision => "Temperatura 0.5 para descripciones fieles a la imagen.",
    }
    .into()
}

/// Todas las plantillas para un modelo.
pub fn plans(
    m: &ModelInfo,
    base: &EstimateParams,
    b: &Budget,
    a: &Assumptions,
    mmproj: Option<&Path>,
    cat: Option<&Catalog>,
) -> Vec<TaskPlan> {
    Task::ALL
        .into_iter()
        .map(|t| plan(t, m, base, b, a, mmproj, cat))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::estimate::GIB;

    fn model() -> ModelInfo {
        ModelInfo {
            context_length: Some(32768),
            ..crate::estimate::tests::llama3_8b()
        }
    }

    fn budget(vram: Option<u64>) -> Budget {
        Budget {
            ram_total: 32 * GIB,
            ram_available: 20 * GIB,
            vram_total: vram,
            vram_available: vram,
            unified_memory: false,
        }
    }

    #[test]
    fn templates_adapt_to_the_gpu() {
        let m = model();
        let a = Assumptions::default();
        let base = EstimateParams::default();
        // GPU grande: todo en GPU con KV f16.
        let big = plans(&m, &base, &budget(Some(24 * GIB)), &a, None, None);
        let code = big.iter().find(|p| p.task == Task::Code).unwrap();
        assert!(code.available);
        assert_eq!(code.params.n_ctx, 32768);
        assert_eq!(code.params.gpu_layers, GpuLayers::All);
        assert_eq!(code.params.cache_type_k, CacheType::F16);
        assert_eq!(
            code.options.generation.get("--temp").map(String::as_str),
            Some("0.2")
        );
        assert_eq!(
            code.options.server.get("--cache-reuse").map(String::as_str),
            Some("256")
        );
        // Visión sin mmproj no está disponible.
        let vision = big.iter().find(|p| p.task == Task::Vision).unwrap();
        assert!(!vision.available);
        let with = plan(
            Task::Vision,
            &m,
            &base,
            &budget(Some(24 * GIB)),
            &a,
            Some(Path::new("m/mmproj.gguf")),
            None,
        );
        assert!(with.available);
        assert!(with.options.load.contains_key("--mmproj"));
        // El agente se queda en el contexto de entrenamiento (32K < 64K) y lo avisa.
        let agent = big.iter().find(|p| p.task == Task::Agent).unwrap();
        assert_eq!(agent.params.n_ctx, 32768);
        assert!(agent.notes.iter().any(|n| n.contains("Hermes")));

        // GPU pequeña: reparte capas o reduce; siempre lo explica.
        let small = plan(
            Task::Code,
            &m,
            &base,
            &budget(Some(4 * GIB)),
            &a,
            None,
            None,
        );
        assert!(small.notes.len() >= 3, "{:?}", small.notes);
        assert_ne!(small.params.gpu_layers, GpuLayers::All);
    }

    #[test]
    fn drops_flags_the_engine_does_not_have() {
        let help = include_str!("../tests/fixtures/help-b13019.txt");
        let cat =
            crate::params::parse_help(&help.replace("--cache-reuse N", "--cache-reuse-x N"), None);
        let m = model();
        let p = plan(
            Task::Code,
            &m,
            &EstimateParams::default(),
            &budget(Some(24 * GIB)),
            &Assumptions::default(),
            None,
            Some(&cat),
        );
        assert!(!p.options.server.contains_key("--cache-reuse"));
        assert!(p.notes.iter().any(|n| n.contains("--cache-reuse")));
    }

    #[test]
    fn parses_ids_and_labels() {
        assert_eq!(Task::parse("code"), Some(Task::Code));
        assert_eq!(Task::parse("programación"), Some(Task::Code));
        assert_eq!(Task::parse("nada"), None);
    }
}
