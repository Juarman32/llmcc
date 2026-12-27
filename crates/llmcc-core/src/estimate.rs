//! Estimador de memoria para llama.cpp.
//!
//! Reparte pesos, KV cache, buffers de cómputo y sobrecarga entre RAM y VRAM
//! siguiendo las reglas de colocación de llama.cpp:
//!
//! * `-ngl N` cuenta la capa de salida como una más: van a GPU `output` y las
//!   **últimas** `N-1` capas (`blk.N`), con su KV cache (`i_gpu_start = n_layer + 1 - N`
//!   en `llama-model.cpp`). Con embeddings atados (sin `output.weight`) llama.cpp
//!   duplica `token_embd` en GPU.
//! * `token_embd` y los demás tensores de entrada se quedan siempre en CPU.
//! * `--n-cpu-moe N` deja en CPU los expertos de las N primeras capas.
//! * Las capas MTP/NextN no se cargan ni tienen KV (sin decodificación especulativa).
//! * Las capas recurrentes de los híbridos no tienen KV: guardan un estado fijo
//!   por secuencia (`--parallel`).
//! * Las capas de ventana deslizante (SWA) solo guardan `n_swa·n_seq + n_ubatch`
//!   posiciones salvo con `--swa-full`.
//!
//! Comprobado contra la proyección de `llama-fit-params` (b13007) con 9 modelos:
//! ver docs/INFORME-PRUEBAS-WINDOWS.md.
//!
//! Pesos y KV cache son cálculos exactos a partir del GGUF. Los buffers de
//! cómputo y la sobrecarga del backend son **heurísticos** y se presentan así.

use serde::{Deserialize, Serialize};

use crate::ggml::{CacheType, GgmlType};
use crate::gguf::ModelInfo;

pub const MIB: u64 = 1024 * 1024;
pub const GIB: u64 = 1024 * MIB;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase", tag = "mode", content = "value")]
pub enum GpuLayers {
    /// El estimador elige el máximo que cabe en la VRAM disponible.
    #[default]
    Auto,
    /// Todo en GPU (equivale a `-ngl 999`).
    All,
    Count(u32),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EstimateParams {
    /// Tamaño total de contexto (`--ctx-size`). 0 = el de entrenamiento del modelo.
    pub n_ctx: u64,
    pub gpu_layers: GpuLayers,
    pub cache_type_k: CacheType,
    pub cache_type_v: CacheType,
    pub n_batch: u64,
    pub n_ubatch: u64,
    pub flash_attn: bool,
    /// Secuencias en paralelo (`--parallel`). Afecta a las capas SWA.
    pub n_parallel: u64,
    pub n_cpu_moe: u32,
    pub swa_full: bool,
    /// `false` equivale a `--no-kv-offload` (KV en RAM aunque las capas estén en GPU).
    pub kv_offload: bool,
    /// Cargar el modelo con mmap (lo que hace llama-server por defecto). En
    /// Windows el archivo entero se queda en el working set aunque los pesos
    /// estén en la GPU; por eso LLMCC lanza con `--load-mode none` salvo que
    /// se pida lo contrario (ver docs/MMAP.md).
    pub mmap: bool,
}

impl Default for EstimateParams {
    fn default() -> Self {
        Self {
            n_ctx: 8192,
            gpu_layers: GpuLayers::Auto,
            cache_type_k: CacheType::F16,
            cache_type_v: CacheType::F16,
            n_batch: 2048,
            n_ubatch: 512,
            flash_attn: true,
            n_parallel: 1,
            n_cpu_moe: 0,
            swa_full: false,
            kv_offload: true,
            mmap: false,
        }
    }
}

/// Supuestos configurables del estimador (se muestran al usuario).
///
/// Origen de cada valor (ver docs/INFORME-PRUEBAS-WINDOWS.md):
/// * `gpu_backend_overhead`: VRAM dedicada del proceso (PDH `GPU Process Memory`)
///   menos la suma de buffers de llama.cpp. Vulkan, RX 9070 XT, driver
///   32.0.32029, llama.cpp b13007: 110-135 MiB en 7 modelos de 0,5 a 35 B → 160 MiB.
///   CUDA no se ha medido: 400 MiB es el valor habitual del contexto CUDA + cuBLAS.
/// * `vram_margin`: lo que dejamos libre para el escritorio y otras apps.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assumptions {
    /// Contexto del backend GPU (CUDA/Vulkan), cuBLAS, etc.
    pub gpu_backend_overhead: u64,
    /// Proceso llama-server, tokenizer, buffers de salida.
    pub cpu_process_overhead: u64,
    /// Margen de VRAM que dejamos libre (llama.cpp `--fit-target` usa 1 GiB).
    pub vram_margin: u64,
    /// Margen de RAM para Windows y las demás aplicaciones.
    pub ram_margin: u64,
    /// RAM que Windows necesita aunque se cierre todo lo cerrable (Focus Mode).
    pub os_floor: u64,
}

impl Default for Assumptions {
    fn default() -> Self {
        Self {
            gpu_backend_overhead: 400 * MIB,
            cpu_process_overhead: 200 * MIB,
            vram_margin: 768 * MIB,
            ram_margin: 2 * GIB,
            os_floor: 3 * GIB,
        }
    }
}

impl Assumptions {
    /// Supuestos para el backend que se va a usar.
    pub fn for_backend(b: crate::hardware::Backend) -> Self {
        use crate::hardware::Backend;
        let mut a = Self::default();
        match b {
            // Medido: 110-135 MiB (RX 9070 XT, b13007).
            Backend::Vulkan => a.gpu_backend_overhead = 160 * MIB,
            Backend::Cpu => a.gpu_backend_overhead = 0,
            Backend::Cuda | Backend::Hip | Backend::Metal => {}
        }
        a
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Split {
    pub ram: u64,
    pub vram: u64,
}

impl Split {
    pub fn total(&self) -> u64 {
        self.ram + self.vram
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Estimate {
    pub n_ctx: u64,
    /// Valor efectivo de `-ngl` (0..=n_layer+1).
    pub gpu_layers: u32,
    pub n_layer: u32,
    pub weights: Split,
    pub kv_cache: Split,
    pub compute: Split,
    pub overhead: Split,
    pub total: Split,
    pub confidence: Confidence,
    pub notes: Vec<String>,
    /// Lanzar con `--no-host`: los pesos en la RAM no caben en la memoria
    /// fijada del driver Vulkan (ver [`crate::advise::apply_pinned_limit`]).
    #[serde(default)]
    pub no_host: bool,
}

/// Recursos contra los que se evalúa una estimación.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Budget {
    pub ram_total: u64,
    pub ram_available: u64,
    /// VRAM dedicada total de la GPU elegida (`None` = sin GPU utilizable).
    pub vram_total: Option<u64>,
    /// VRAM dedicada libre ahora mismo.
    pub vram_available: Option<u64>,
    /// GPU integrada / memoria unificada: la "VRAM" sale de la RAM.
    pub unified_memory: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Cabe con los márgenes configurados.
    Comfortable,
    /// Cabe, pero sin margen: cualquier otra aplicación puede provocar problemas.
    Tight,
    /// Cabe en la RAM total pero no en la disponible: cerrar aplicaciones (Focus Mode).
    NeedsFocus,
    /// La parte de GPU no cabe en VRAM dedicada: Windows la desbordaría a memoria
    /// compartida (muy lento). Hay que bajar `-ngl`.
    VramOverflow,
    /// No cabe en este equipo.
    NotRecommended,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assessment {
    pub verdict: Verdict,
    pub summary: String,
    /// RAM que quedaría libre (negativo = falta).
    pub ram_left: i64,
    pub vram_left: Option<i64>,
    pub suggested_gpu_layers: Option<u32>,
}

fn pad(n: u64, to: u64) -> u64 {
    n.div_ceil(to) * to
}

fn cache_bytes(t: CacheType, n_elements: u64) -> u64 {
    t.ggml_type()
        .bytes_for(n_elements)
        .unwrap_or(n_elements * 2)
}

/// Estima la memoria para un número concreto de capas en GPU.
pub fn estimate_with_layers(
    m: &ModelInfo,
    p: &EstimateParams,
    ngl: u32,
    a: &Assumptions,
) -> Estimate {
    let n_layer = m.n_layer as usize;
    let mut notes = Vec::new();
    let mut confidence = if m.warnings.is_empty() {
        Confidence::High
    } else {
        Confidence::Medium
    };
    if m.n_layer == 0 || m.n_embd == 0 {
        confidence = Confidence::Low;
    }

    let n_ctx_raw = if p.n_ctx == 0 {
        m.context_length.unwrap_or(4096)
    } else {
        p.n_ctx
    };
    let n_ctx = pad(n_ctx_raw, 256);
    if let Some(train) = m.context_length
        && n_ctx_raw > train
    {
        notes.push(format!(
            "el contexto pedido ({n_ctx_raw}) supera el de entrenamiento ({train}); \
                 la calidad puede degradarse sin RoPE scaling"
        ));
    }
    let ngl = ngl.min(m.n_layer + 1);
    // llama.cpp: i_gpu_start = n_layer + 1 - ngl; la salida va a GPU con ngl >= 1.
    let first_gpu_layer = (n_layer + 1).saturating_sub(ngl as usize).min(n_layer);
    let output_on_gpu = ngl >= 1;
    let n_loaded = m.n_layer_loaded() as usize;
    if n_loaded < n_layer {
        notes.push(format!(
            "{} capa(s) MTP/NextN no se cargan (sin decodificación especulativa)",
            n_layer - n_loaded
        ));
    }
    let n_seq = p.n_parallel.max(1);
    let ub = p.n_ubatch.min(p.n_batch).max(1);

    // --- Pesos -----------------------------------------------------------
    let mut weights = Split::default();
    for i in 0..n_loaded {
        let on_gpu = i >= first_gpu_layer;
        let dense = m.weights.per_layer_dense[i];
        let experts = m.weights.per_layer_experts[i];
        if on_gpu {
            weights.vram += dense;
            if (i as u32) < p.n_cpu_moe {
                weights.ram += experts;
            } else {
                weights.vram += experts;
            }
        } else {
            weights.ram += dense + experts;
        }
    }
    weights.ram += m.weights.token_embd + m.weights.other;
    if output_on_gpu {
        weights.vram += m.weights.output;
        if !m.has_output_tensor {
            weights.vram += m.weights.token_embd; // embeddings atados → duplicado en GPU
        }
    } else {
        weights.ram += m.weights.output;
    }

    // --- KV cache y estado recurrente ----------------------------------------
    let mut kv = Split::default();
    if m.recurrent_layers.is_some() && m.recurrent_state_bytes.is_none() {
        notes.push("capas recurrentes con estado desconocido: no se estima".into());
        confidence = confidence.min_with(Confidence::Medium);
    }
    if m.kv_lora_rank.is_some() {
        notes.push("atención MLA (DeepSeek): KV comprimido, estimación aproximada".into());
        confidence = confidence.min_with(Confidence::Medium);
    }
    if !m.kv_repeats.is_empty() && ngl <= m.n_layer {
        notes.push(
            "modelo con bucle de capas: llama.cpp cuenta cada pasada como una capa más; \
             el reparto parcial de -ngl es aproximado"
                .into(),
        );
        confidence = confidence.min_with(Confidence::Medium);
    }
    if p.cache_type_v.is_quantized() && !p.flash_attn {
        notes.push("llama.cpp exige Flash Attention para cuantizar la caché V".into());
    }
    for i in 0..n_loaded {
        let on_gpu = i >= first_gpu_layer && p.kv_offload;
        let repeats = m.kv_repeats.get(i).copied().unwrap_or(1).max(1);
        let bytes = if m.is_recurrent_layer(i) {
            // Estado fijo por secuencia (conv + SSM), en f32.
            m.recurrent_state_bytes.unwrap_or(0) * n_seq
        } else {
            let n_head = m.n_head.get(i).copied().unwrap_or(0).max(1);
            let n_head_kv = m.n_head_kv.get(i).copied().unwrap_or(n_head);
            if n_head_kv == 0 {
                continue; // capa sin atención ni estado conocido
            }
            let is_swa = m
                .swa_layers
                .as_ref()
                .is_some_and(|v| v.get(i).copied().unwrap_or(false));
            let (k_per_tok, v_per_tok) = match m.kv_lora_rank {
                Some(rank) => {
                    let rope = m.rope_dim.unwrap_or(64);
                    (rank + rope, if p.flash_attn { 0 } else { rank })
                }
                None => {
                    let (lk, lv) = if is_swa {
                        (
                            m.key_length_swa.or(m.key_length),
                            m.value_length_swa.or(m.value_length),
                        )
                    } else {
                        (m.key_length, m.value_length)
                    };
                    let hk = lk.unwrap_or(m.n_embd / n_head);
                    let hv = lv.unwrap_or(hk);
                    (n_head_kv * hk, n_head_kv * hv)
                }
            };
            let mut cells = match (is_swa, p.swa_full, m.sliding_window) {
                (true, false, Some(w)) => n_ctx.min(pad(w * n_seq + ub, 256)),
                _ => n_ctx,
            };
            // KV comprimido 1:N además del completo (medido en Qwen4: x1,25 con N=4).
            if let Some(&r) = m.kv_compress_ratio.get(i)
                && r > 0
            {
                cells += cells / r;
            }
            cache_bytes(p.cache_type_k, k_per_tok * cells)
                + cache_bytes(p.cache_type_v, v_per_tok * cells)
        };
        if on_gpu {
            kv.vram += bytes * repeats;
        } else {
            kv.ram += bytes * repeats;
        }
    }

    // --- Buffers de cómputo (heurística) ----------------------------------
    let n_vocab = m.n_vocab.unwrap_or(32_000);
    let n_head_max = m.n_head.iter().copied().max().unwrap_or(1);
    // FFN que se ejecuta por token: densa, o expertos activos (+ el compartido).
    let n_ff_moe = m.n_ff_expert.unwrap_or(0) * m.expert_used_count.unwrap_or(0);
    let n_ff = m.n_ff.unwrap_or(0).max(n_ff_moe);
    let n_ff = if n_ff == 0 { m.n_embd * 4 } else { n_ff };
    let f32b = GgmlType::F32.bytes_per_element().unwrap() as u64;
    let kq_scores = if p.flash_attn {
        0
    } else {
        ub * n_ctx * n_head_max * f32b
    };
    // llama-server solo calcula logits del último token de cada secuencia
    // (n_outputs_max = n_seq); llama-fit-params proyecta ub filas y sobrestima.
    let logits = n_seq * n_vocab * f32b;
    // Indexador DSA: puntuaciones ub × contexto en f32 (medido en Qwen4: +256 MiB
    // por cada 65 536 posiciones con ub 1024).
    let indexer = if m.has_indexer { ub * n_ctx * f32b } else { 0 };
    // Ajustado con los buffers reales de 7 modelos (b13007, Vulkan, ub 512):
    // error entre -20 % y +17 % sobre un término que pesa el 1-5 % del total.
    let activations = ub * (12 * m.n_embd + 2 * n_ff) * f32b;
    // Buffer de cómputo del host con todo en GPU: entradas, embeddings y copias.
    // llama-fit-params da 5-9 veces ub·n_embd·4 en los 9 modelos probados.
    let host_side = ub * m.n_embd * f32b * 6;
    // Op offload: con capas o expertos en la CPU y lotes de 32 o más tokens,
    // llama.cpp sube los pesos a la GPU para multiplicarlos. Medido en
    // Qwen3.6-35B-A3B (-ngl 12): cómputo 337 MiB frente a 64 de la fórmula, con
    // un tensor máximo de 176 MiB → ~1,5 veces el mayor tensor en la CPU.
    let op_offload = {
        let mut biggest = 0u64;
        if ub >= 32 && ngl > 0 {
            for i in 0..n_loaded.min(m.weights.per_layer_max_tensor.len()) {
                let cpu_layer = i < first_gpu_layer;
                let cpu_experts =
                    !cpu_layer && (i as u32) < p.n_cpu_moe && m.weights.per_layer_experts[i] > 0;
                if cpu_layer || cpu_experts {
                    biggest = biggest.max(m.weights.per_layer_max_tensor[i]);
                }
            }
        }
        biggest * 3 / 2
    };
    let mut compute = Split::default();
    if ngl > 0 {
        let gpu_logits = if output_on_gpu { logits } else { 0 };
        compute.vram = kq_scores.max(gpu_logits) + activations + indexer + op_offload;
        compute.ram = host_side + if output_on_gpu { 0 } else { logits };
    } else {
        compute.ram = kq_scores.max(logits) + activations + indexer;
    }

    // --- Sobrecarga --------------------------------------------------------
    let mut overhead = Split {
        ram: a.cpu_process_overhead + n_vocab * f32b * n_seq,
        vram: if ngl > 0 { a.gpu_backend_overhead } else { 0 },
    };
    // Con mmap, la parte del archivo que ya está en la GPU sigue mapeada y
    // Windows la mantiene en el working set del proceso.
    if p.mmap && weights.vram > 0 {
        overhead.ram += weights.vram;
        let g = weights.vram as f64 / (1u64 << 30) as f64;
        notes.push(if cfg!(windows) {
            format!(
                "Con mmap, Windows mantiene en RAM una copia de los pesos que ya están en la GPU (~{g:.1} GiB).              Sin mmap (--load-mode none) se libera y la carga es igual o más rápida."
            )
        } else {
            format!(
                "Con mmap, el sistema mantiene en la caché de RAM una copia de los pesos que ya están en la GPU (~{g:.1} GiB). Sin mmap (--load-mode none) se libera y la carga es igual o más rápida."
            )
        });
    }

    let total = Split {
        ram: weights.ram + kv.ram + compute.ram + overhead.ram,
        vram: weights.vram + kv.vram + compute.vram + overhead.vram,
    };
    Estimate {
        n_ctx,
        gpu_layers: ngl,
        n_layer: m.n_layer,
        weights,
        kv_cache: kv,
        compute,
        overhead,
        total,
        confidence,
        notes,
        no_host: false,
    }
}

impl Confidence {
    fn min_with(self, other: Confidence) -> Confidence {
        use Confidence::*;
        match (self, other) {
            (Low, _) | (_, Low) => Low,
            (Medium, _) | (_, Medium) => Medium,
            _ => High,
        }
    }
}

/// Máximo `-ngl` cuya parte de GPU cabe en la VRAM disponible con margen.
pub fn fit_gpu_layers(m: &ModelInfo, p: &EstimateParams, b: &Budget, a: &Assumptions) -> u32 {
    let Some(vram) = b.vram_available else {
        return 0;
    };
    if b.unified_memory {
        return m.n_layer + 1; // en memoria unificada lo que importa es la RAM total
    }
    let limit = vram.saturating_sub(a.vram_margin);
    (0..=m.n_layer + 1)
        .rev()
        .find(|&ngl| ngl == 0 || estimate_with_layers(m, p, ngl, a).total.vram <= limit)
        .unwrap_or(0)
}

/// Estima resolviendo `GpuLayers::Auto` / `All` contra el presupuesto.
pub fn estimate(m: &ModelInfo, p: &EstimateParams, b: &Budget, a: &Assumptions) -> Estimate {
    let ngl = match p.gpu_layers {
        GpuLayers::All => m.n_layer + 1,
        GpuLayers::Count(n) => n,
        GpuLayers::Auto => fit_gpu_layers(m, p, b, a),
    };
    estimate_with_layers(m, p, ngl, a)
}

pub fn assess(
    m: &ModelInfo,
    p: &EstimateParams,
    e: &Estimate,
    b: &Budget,
    a: &Assumptions,
) -> Assessment {
    // En memoria unificada todo sale de la RAM.
    let (ram_need, vram_need) = if b.unified_memory {
        (e.total.total(), 0)
    } else {
        (e.total.ram, e.total.vram)
    };
    let ram_left = b.ram_available as i64 - ram_need as i64;
    let vram_left = if b.unified_memory {
        None
    } else {
        b.vram_available.map(|v| v as i64 - vram_need as i64)
    };
    let gib = |x: i64| x as f64 / GIB as f64;

    let suggested = if b.vram_available.is_some() && !b.unified_memory {
        Some(fit_gpu_layers(m, p, b, a))
    } else {
        None
    };

    let (verdict, summary) = if vram_need > 0 && vram_left.is_some_and(|v| v < 0) {
        let s = suggested.unwrap_or(0);
        (
            Verdict::VramOverflow,
            if cfg!(windows) {
                format!(
                    "La parte de GPU ({:.1} GiB) no cabe en la VRAM libre; Windows la desbordaría a \
                     memoria compartida y sería muy lento. Con -ngl {s} cabría.",
                    gib(vram_need as i64)
                )
            } else {
                format!(
                    "La parte de GPU ({:.1} GiB) no cabe en la VRAM libre: la carga fallaría o el driver \
                     la desbordaría a la RAM y sería muy lento. Con -ngl {s} cabría.",
                    gib(vram_need as i64)
                )
            },
        )
    } else if ram_need + a.os_floor > b.ram_total {
        (
            Verdict::NotRecommended,
            if cfg!(windows) {
                format!(
                    "Necesita {:.1} GiB de RAM; con {:.1} GiB en total no queda sitio para Windows. \
                     Prueba una cuantización menor, menos contexto o más capas en GPU.",
                    gib(ram_need as i64),
                    gib(b.ram_total as i64)
                )
            } else {
                format!(
                    "Necesita {:.1} GiB de RAM; con {:.1} GiB en total no queda sitio para el sistema. \
                     Prueba una cuantización menor, menos contexto o más capas en GPU.",
                    gib(ram_need as i64),
                    gib(b.ram_total as i64)
                )
            },
        )
    } else if ram_left < 0 {
        (
            Verdict::NeedsFocus,
            if cfg!(windows) {
                format!(
                    "Faltan {:.1} GiB de RAM libre. Cabe si cierras aplicaciones (Focus Mode).",
                    gib(-ram_left)
                )
            } else {
                format!(
                    "Faltan {:.1} GiB de RAM libre. Cabe si cierras aplicaciones.",
                    gib(-ram_left)
                )
            },
        )
    } else if ram_left < a.ram_margin as i64
        || vram_left.is_some_and(|v| vram_need > 0 && v < a.vram_margin as i64)
    {
        (
            Verdict::Tight,
            "Cabe, pero casi sin margen: otras aplicaciones pueden provocar lentitud o fallos."
                .into(),
        )
    } else {
        (
            Verdict::Comfortable,
            format!(
                "Quedarían libres {:.1} GiB de RAM{}.",
                gib(ram_left),
                vram_left.map_or(String::new(), |v| format!(" y {:.1} GiB de VRAM", gib(v)))
            ),
        )
    };
    Assessment {
        verdict,
        summary,
        ram_left,
        vram_left,
        suggested_gpu_layers: suggested,
    }
}

/// Estimación para varios contextos (los que no superan el de entrenamiento).
pub fn context_sweep(
    m: &ModelInfo,
    p: &EstimateParams,
    b: &Budget,
    a: &Assumptions,
) -> Vec<(Estimate, Assessment)> {
    let max_ctx = m.context_length.unwrap_or(u64::MAX);
    [4096u64, 8192, 16384, 32768, 65536, 131072]
        .into_iter()
        .filter(|&c| c <= max_ctx)
        .map(|c| {
            let pc = EstimateParams {
                n_ctx: c,
                ..p.clone()
            };
            let e = estimate(m, &pc, b, a);
            let s = assess(m, &pc, &e, b, a);
            (e, s)
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::gguf::{WeightBreakdown, read_model, test_writer::tiny_llama};

    /// Llama-3.1-8B Q4_K_M con las dimensiones reales (pesos aproximados por capa).
    pub(crate) fn llama3_8b() -> ModelInfo {
        let n_layer = 32;
        ModelInfo {
            files: vec![],
            file_size_bytes: 4_920_000_000,
            gguf_version: 3,
            architecture: "llama".into(),
            name: Some("Llama 3.1 8B".into()),
            quantization: Some("Q4_K_M".into()),
            n_params: 8_030_000_000,
            context_length: Some(131072),
            n_layer,
            n_embd: 4096,
            n_vocab: Some(128_256),
            n_head: vec![32; 32],
            n_head_kv: vec![8; 32],
            key_length: None,
            value_length: None,
            n_ff: Some(14336),
            sliding_window: None,
            swa_layers: None,
            expert_count: None,
            expert_used_count: None,
            kv_lora_rank: None,
            rope_dim: Some(128),
            recurrent: false,
            has_chat_template: true,
            has_output_tensor: true,
            weights: WeightBreakdown {
                per_layer_dense: vec![131_000_000; 32],
                per_layer_experts: vec![0; 32],
                per_layer_max_tensor: vec![58_720_256; 32],
                token_embd: 282_000_000,
                output: 431_000_000,
                other: 0,
                total: 4_905_000_000,
                unknown_tensor_types: 0,
            },
            warnings: vec![],
            ..Default::default()
        }
    }

    #[test]
    fn kv_cache_llama3_8b_matches_llama_cpp() {
        // llama.cpp informa "KV buffer size = 1024.00 MiB" para ctx 8192 f16.
        let m = llama3_8b();
        let p = EstimateParams {
            n_ctx: 8192,
            ..Default::default()
        };
        let e = estimate_with_layers(&m, &p, 33, &Assumptions::default());
        assert_eq!(e.kv_cache.vram, 1024 * MIB);
        assert_eq!(e.kv_cache.ram, 0);
    }

    #[test]
    fn q8_kv_cache_is_about_half() {
        let m = llama3_8b();
        let p = EstimateParams {
            n_ctx: 8192,
            cache_type_k: CacheType::Q8_0,
            cache_type_v: CacheType::Q8_0,
            ..Default::default()
        };
        let e = estimate_with_layers(&m, &p, 33, &Assumptions::default());
        assert_eq!(e.kv_cache.vram, 544 * MIB); // 1024 × 34/64
    }

    #[test]
    fn partial_offload_splits_layers_and_kv() {
        let m = llama3_8b();
        let p = EstimateParams {
            n_ctx: 8192,
            ..Default::default()
        };
        // -ngl 17 = salida + las 16 últimas capas (i_gpu_start = 32 + 1 - 17 = 16).
        let e = estimate_with_layers(&m, &p, 17, &Assumptions::default());
        assert_eq!(e.kv_cache.vram, 512 * MIB);
        assert_eq!(e.kv_cache.ram, 512 * MIB);
        assert_eq!(e.weights.vram, 16 * 131_000_000 + 431_000_000);
    }

    #[test]
    fn ngl_counts_output_layer_like_llama_cpp() {
        // Medido con llama-fit-params (b13007) en Qwen4 (41 bloques): -ngl 30 deja en
        // CPU los bloques 0..11 y la salida sigue en GPU.
        let m = llama3_8b();
        let p = EstimateParams::default();
        let a = Assumptions::default();
        let one = estimate_with_layers(&m, &p, 1, &a);
        assert_eq!(one.weights.vram, 431_000_000); // solo la salida
        let zero = estimate_with_layers(&m, &p, 0, &a);
        assert_eq!(zero.total.vram, 0);
    }

    #[test]
    fn auto_fit_respects_vram_budget() {
        let m = llama3_8b();
        let a = Assumptions::default();
        let p = EstimateParams {
            n_ctx: 8192,
            ..Default::default()
        };
        let b = Budget {
            ram_total: 32 * GIB,
            ram_available: 20 * GIB,
            vram_total: Some(4 * GIB),
            vram_available: Some(4 * GIB),
            unified_memory: false,
        };
        let ngl = fit_gpu_layers(&m, &p, &b, &a);
        assert!(ngl > 0 && ngl < 33, "ngl={ngl}");
        let e = estimate_with_layers(&m, &p, ngl, &a);
        assert!(e.total.vram <= 4 * GIB - a.vram_margin);
        let e_more = estimate_with_layers(&m, &p, ngl + 1, &a);
        assert!(e_more.total.vram > 4 * GIB - a.vram_margin);
    }

    #[test]
    fn verdicts() {
        let m = llama3_8b();
        let a = Assumptions::default();
        let p = EstimateParams {
            n_ctx: 8192,
            gpu_layers: GpuLayers::All,
            ..Default::default()
        };
        let mut b = Budget {
            ram_total: 32 * GIB,
            ram_available: 16 * GIB,
            vram_total: Some(12 * GIB),
            vram_available: Some(11 * GIB),
            unified_memory: false,
        };
        let e = estimate(&m, &p, &b, &a);
        assert_eq!(assess(&m, &p, &e, &b, &a).verdict, Verdict::Comfortable);

        b.vram_available = Some(4 * GIB);
        let e = estimate(&m, &p, &b, &a);
        let s = assess(&m, &p, &e, &b, &a);
        assert_eq!(s.verdict, Verdict::VramOverflow);
        assert!(s.suggested_gpu_layers.unwrap() < 33);

        // Sin GPU, 8 GB de RAM: no cabe con el suelo del sistema.
        let b = Budget {
            ram_total: 8 * GIB,
            ram_available: 3 * GIB,
            ..Default::default()
        };
        let p = EstimateParams {
            n_ctx: 32768,
            gpu_layers: GpuLayers::Count(0),
            ..Default::default()
        };
        let e = estimate(&m, &p, &b, &a);
        assert_eq!(assess(&m, &p, &e, &b, &a).verdict, Verdict::NotRecommended);
    }

    #[test]
    fn no_gpu_puts_everything_in_ram() {
        let m = llama3_8b();
        let a = Assumptions::default();
        let b = Budget {
            ram_total: 32 * GIB,
            ram_available: 24 * GIB,
            ..Default::default()
        };
        let e = estimate(&m, &EstimateParams::default(), &b, &a);
        assert_eq!(e.gpu_layers, 0);
        assert_eq!(e.weights.vram, 0);
        assert_eq!(e.kv_cache.vram, 0);
        assert!(e.total.ram > e.weights.ram);
    }

    #[test]
    fn swa_reduces_kv() {
        let mut m = llama3_8b();
        m.sliding_window = Some(1024);
        m.swa_layers = Some((0..32).map(|i| (i + 1) % 6 != 0).collect());
        let p = EstimateParams {
            n_ctx: 32768,
            ..Default::default()
        };
        let a = Assumptions::default();
        let swa = estimate_with_layers(&m, &p, 33, &a).kv_cache.vram;
        let full = estimate_with_layers(
            &m,
            &EstimateParams {
                swa_full: true,
                ..p
            },
            33,
            &a,
        )
        .kv_cache
        .vram;
        assert!(swa * 3 < full, "swa={swa} full={full}");
    }

    #[test]
    fn tied_embeddings_duplicate_on_gpu() {
        let mut m = llama3_8b();
        m.has_output_tensor = false;
        m.weights.output = 16_384; // solo output_norm
        let p = EstimateParams::default();
        let a = Assumptions::default();
        let out = estimate_with_layers(&m, &p, 1, &a);
        assert_eq!(out.weights.vram, 16_384 + 282_000_000);
    }

    /// Qwen4-35B-A3B UD-IQ4_XS con los metadatos reales: 41 bloques (el 40 es MTP),
    /// 3 de cada 4 recurrentes, KV comprimido 1:4 e indexador DSA.
    pub(crate) fn qwen4_35b() -> ModelInfo {
        let n = 41;
        let rec: Vec<bool> = (0..n).map(|i| i != 40 && (i + 1) % 4 != 0).collect();
        let dense: Vec<u64> = (0..n)
            .map(|i| match i {
                1 => 82_072_320,
                40 => 40_238_080,
                i if (i + 1) % 4 == 0 => 45_071_360,
                _ => 39_965_440,
            })
            .collect();
        let mut experts = vec![436_207_616; n];
        experts[40] = 553_648_128;
        ModelInfo {
            architecture: "qwen4exp".into(),
            n_layer: n as u32,
            n_embd: 2048,
            n_vocab: Some(248_320),
            n_head: vec![16; n],
            n_head_kv: vec![2; n],
            key_length: Some(256),
            value_length: Some(256),
            expert_count: Some(256),
            expert_used_count: Some(8),
            nextn_layers: 1,
            recurrent_layers: Some(rec),
            // (3·(4096 + 2·16·128) + 128·4096) · 4 B
            recurrent_state_bytes: Some(2_195_456),
            kv_compress_ratio: (0..n)
                .map(|i| if (i + 1) % 4 == 0 { 4 } else { 0 })
                .collect(),
            has_indexer: true,
            has_output_tensor: true,
            weights: WeightBreakdown {
                per_layer_dense: dense,
                per_layer_experts: experts,
                token_embd: 349_634_560,
                output: 421_666_816,
                other: 11_520_258_048,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn qwen4_matches_llama_fit_params() {
        // llama-fit-params b13007, -c 131072 -np 2 -ctk/-ctv q8_0 -ub 1024 --n-cpu-moe 22:
        // Vulkan0 model 9503 MiB, context 1831 MiB; Host model 20472 MiB.
        let m = qwen4_35b();
        let p = EstimateParams {
            n_ctx: 131072,
            cache_type_k: CacheType::Q8_0,
            cache_type_v: CacheType::Q8_0,
            n_ubatch: 1024,
            n_parallel: 2,
            n_cpu_moe: 22,
            ..Default::default()
        };
        let a = Assumptions::default();
        let e = estimate_with_layers(&m, &p, 42, &a);
        let near = |x: u64, mib: u64| (x / MIB).abs_diff(mib) <= mib / 100;
        assert!(near(e.weights.vram, 9503), "{}", e.weights.vram / MIB);
        assert!(near(e.weights.ram, 20472), "{}", e.weights.ram / MIB);
        assert!(near(e.kv_cache.vram, 1831), "{}", e.kv_cache.vram / MIB);
        // Cada capa de expertos que pasa a CPU: 416 MiB (436 MB) menos de VRAM.
        let e21 = estimate_with_layers(
            &m,
            &EstimateParams {
                n_cpu_moe: 21,
                ..p.clone()
            },
            42,
            &a,
        );
        assert_eq!(e21.weights.vram - e.weights.vram, 436_207_616);
        // -ngl 30: llama-fit-params da 8991 MiB de pesos y 1281 + 549 MiB de contexto.
        let e30 = estimate_with_layers(&m, &p, 30, &a);
        assert!(near(e30.weights.vram, 8991), "{}", e30.weights.vram / MIB);
        assert!(near(e30.kv_cache.vram, 1281), "{}", e30.kv_cache.vram / MIB);
        assert!(near(e30.kv_cache.ram, 549), "{}", e30.kv_cache.ram / MIB);
    }

    #[test]
    fn swa_layers_use_their_own_head_size() {
        // Gemma 4 12B: 40 capas SWA con cabezas de 256 y 8 globales de 512 con 1 KV head.
        // llama-fit-params: 608 MiB a 8192 de contexto en f16.
        let n = 48;
        let m = ModelInfo {
            n_layer: n,
            n_embd: 3840,
            n_head: vec![16; n as usize],
            n_head_kv: (0..n)
                .map(|i| if (i + 1) % 6 == 0 { 1 } else { 8 })
                .collect(),
            key_length: Some(512),
            value_length: Some(512),
            key_length_swa: Some(256),
            value_length_swa: Some(256),
            sliding_window: Some(1024),
            swa_layers: Some((0..n).map(|i| (i + 1) % 6 != 0).collect()),
            weights: WeightBreakdown {
                per_layer_dense: vec![0; n as usize],
                per_layer_experts: vec![0; n as usize],
                ..Default::default()
            },
            ..Default::default()
        };
        let e = estimate_with_layers(
            &m,
            &EstimateParams::default(),
            n + 1,
            &Assumptions::default(),
        );
        assert_eq!(e.kv_cache.vram, 608 * MIB);
    }

    #[test]
    fn synthetic_file_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let m = read_model(&tiny_llama(dir.path())).unwrap();
        let p = EstimateParams {
            n_ctx: 4096,
            ..Default::default()
        };
        let e = estimate_with_layers(&m, &p, 3, &Assumptions::default());
        // KV: 2 capas × 4096 × (2 heads × 64) × 2 (K+V) × 2 bytes
        assert_eq!(e.kv_cache.vram, 2 * 4096 * 128 * 2 * 2);
        assert_eq!(e.confidence, Confidence::High);
    }
}
