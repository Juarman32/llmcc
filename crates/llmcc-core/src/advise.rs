//! «Por qué esta cifra / cómo reducirla»: de dónde sale cada componente de la
//! estimación y con qué incertidumbre, recomendaciones ordenadas por lo que
//! ahorran (recalculadas con el propio estimador) y el error por componente
//! de una ejecución medida.
//!
//! Niveles de precisión:
//! 1. **Exacto (llama.cpp)**: `llama-fit-params` construye el modelo y sus
//!    buffers sin cargar los pesos y dice cuánto reserva en cada dispositivo.
//! 2. **Fórmula**: el estimador de LLMCC (pesos y KV salen del GGUF y
//!    coinciden con llama.cpp; cómputo y sobrecarga son aproximados).
//! 3. **Calibrado / medido**: lo que se ha medido en este PC.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::engine::{MeasuredMemory, is_host_buffer};
use crate::estimate::{self, Assumptions, Budget, Estimate, EstimateParams, GpuLayers, MIB};
use crate::ggml::CacheType;
use crate::gguf::ModelInfo;

// ---------------------------------------------------------------------------
// llama-fit-params

/// Lo que llama.cpp reservaría en un dispositivo (MiB → bytes).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FitDevice {
    pub name: String,
    pub model: u64,
    /// KV + estado recurrente + salida.
    pub context: u64,
    pub compute: u64,
}

impl FitDevice {
    pub fn total(&self) -> u64 {
        self.model + self.context + self.compute
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Fit {
    /// GPUs (`Vulkan0`, `CUDA0`…).
    pub devices: Vec<FitDevice>,
    pub host: FitDevice,
    /// Versión del motor que lo calculó.
    pub engine: Option<String>,
}

impl Fit {
    pub fn gpu(&self) -> FitDevice {
        let mut d = FitDevice::default();
        for x in &self.devices {
            d.model += x.model;
            d.context += x.context;
            d.compute += x.compute;
        }
        d
    }
}

fn nums(s: &str) -> Vec<u64> {
    s.split(|c: char| !c.is_ascii_digit())
        .filter(|x| !x.is_empty())
        .filter_map(|x| x.parse().ok())
        .collect()
}

/// Lee el desglose que imprime `common_memory_breakdown_print`:
/// `| - Vulkan0 (RX 9070 XT) | 16304 = 15376 + ( 6363 = 5698 + 159 + 505) + -5435 |`
/// `| - Host | 16055 = 15581 + 386 + 88 |`
pub fn parse_fit(out: &str) -> Option<Fit> {
    let mut fit = Fit::default();
    let mut any = false;
    for l in out.lines() {
        let Some(i) = l.find("| ") else { continue };
        let rest = &l[i..];
        let Some(dash) = rest.find("- ") else {
            continue;
        };
        let row = &rest[dash + 2..];
        let Some((name_part, values)) = row.split_once('|') else {
            continue;
        };
        let name = name_part
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string();
        if name.is_empty() || name == "memory" {
            continue;
        }
        let n = nums(values);
        if name == "Host" {
            if n.len() >= 4 {
                fit.host = FitDevice {
                    name,
                    model: n[1] * MIB,
                    context: n[2] * MIB,
                    compute: n[3] * MIB,
                };
                any = true;
            }
        } else if let Some(p) = values.find('(') {
            let inner = nums(&values[p..]);
            if inner.len() >= 4 {
                fit.devices.push(FitDevice {
                    name,
                    model: inner[1] * MIB,
                    context: inner[2] * MIB,
                    compute: inner[3] * MIB,
                });
                any = true;
            }
        }
    }
    any.then_some(fit)
}

/// `llama-fit-params` junto a `llama-server` (mismo directorio), si existe.
pub fn fit_tool(server: &Path) -> Option<PathBuf> {
    let dir = server.parent()?;
    let exe = if cfg!(windows) {
        "llama-fit-params.exe"
    } else {
        "llama-fit-params"
    };
    let p = dir.join(exe);
    p.is_file().then_some(p)
}

/// Argumentos de llama-fit-params equivalentes a los del estimador.
pub fn fit_args(model: &Path, p: &EstimateParams, ngl: u32) -> Vec<String> {
    let mut a = vec![
        "-m".into(),
        model.display().to_string(),
        "-c".into(),
        p.n_ctx.to_string(),
        "-ngl".into(),
        ngl.to_string(),
        "-fa".into(),
        if p.flash_attn { "on" } else { "off" }.into(),
        "-ctk".into(),
        p.cache_type_k.as_arg().into(),
        "-ctv".into(),
        p.cache_type_v.as_arg().into(),
        "-b".into(),
        p.n_batch.to_string(),
        "-ub".into(),
        p.n_ubatch.to_string(),
        "-np".into(),
        p.n_parallel.max(1).to_string(),
        "-fit".into(),
        "off".into(),
        "-lv".into(),
        "4".into(),
    ];
    if p.n_cpu_moe > 0 {
        a.push("--n-cpu-moe".into());
        a.push(p.n_cpu_moe.to_string());
    }
    if !p.kv_offload {
        a.push("--no-kv-offload".into());
    }
    a
}

/// Ejecuta llama-fit-params en seco (no carga pesos; tarda menos de un
/// segundo en modelos locales). `None` si no está o no se entiende la salida.
pub fn dry_run(server: &Path, model: &Path, p: &EstimateParams, ngl: u32) -> Option<Fit> {
    let tool = fit_tool(server)?;
    let mut cmd = std::process::Command::new(tool);
    cmd.args(fit_args(model, p, ngl))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().ok()?;
    // Límite de tiempo: un modelo enorme en un disco lento no debe bloquear.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50))
            }
            _ => {
                let _ = child.kill();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    parse_fit(&text)
}

// ---------------------------------------------------------------------------
// Precisión por componente

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Lo calcula llama.cpp con este modelo y estos parámetros.
    Exact,
    /// Sale del GGUF con la misma regla que llama.cpp.
    File,
    /// Fórmula aproximada de LLMCC.
    Formula,
    /// Ajustado con lo medido en este PC.
    Calibrated,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Component {
    /// `weights`, `kv`, `compute`, `overhead`.
    pub id: String,
    pub label: String,
    pub vram: u64,
    pub ram: u64,
    pub source: Source,
    /// Rango probable en VRAM.
    pub low: u64,
    pub high: u64,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Precision {
    pub components: Vec<Component>,
    pub vram_low: u64,
    pub vram_high: u64,
    /// Lo que dice llama.cpp (si se pudo consultar), para comparar.
    pub fit: Option<Fit>,
    /// Se recomienda medir de verdad antes de fiarse de la cifra.
    pub measure: bool,
    pub reasons: Vec<String>,
    /// Reparto de un MoE entre GPU y CPU.
    pub moe: Option<MoeSplit>,
}

/// Dónde quedan los expertos (`*_exps`) y el resto de cada capa (atención,
/// normas y expertos compartidos `*_shexp`, que siempre siguen a la capa).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MoeSplit {
    pub experts_vram: u64,
    pub experts_ram: u64,
    pub dense_vram: u64,
    pub dense_ram: u64,
    /// Capas con sus expertos en la CPU (por -ngl o por --n-cpu-moe).
    pub layers_experts_cpu: u32,
    pub layers: u32,
}

pub fn moe_split(m: &ModelInfo, p: &EstimateParams, ngl: u32) -> Option<MoeSplit> {
    if !m.weights.per_layer_experts.iter().any(|&x| x > 0) {
        return None;
    }
    let n_layer = m.n_layer as usize;
    let first_gpu = (n_layer + 1).saturating_sub(ngl as usize).min(n_layer);
    let n = (m.n_layer_loaded() as usize).min(m.weights.per_layer_experts.len());
    let mut s = MoeSplit {
        experts_vram: 0,
        experts_ram: 0,
        dense_vram: 0,
        dense_ram: 0,
        layers_experts_cpu: 0,
        layers: n as u32,
    };
    for i in 0..n {
        let (d, x) = (m.weights.per_layer_dense[i], m.weights.per_layer_experts[i]);
        if i < first_gpu {
            s.dense_ram += d;
            s.experts_ram += x;
            s.layers_experts_cpu += 1;
        } else {
            s.dense_vram += d;
            if (i as u32) < p.n_cpu_moe {
                s.experts_ram += x;
                s.layers_experts_cpu += 1;
            } else {
                s.experts_vram += x;
            }
        }
    }
    Some(s)
}

/// Copia temporal de pesos en la GPU para procesar el prompt cuando hay capas
/// (o expertos) en la CPU: llama.cpp sube cada tensor a la GPU para
/// multiplicarlo en lotes grandes («op offload», ubatch >= 32).
pub fn op_offload_bytes(m: &ModelInfo, p: &EstimateParams, ngl: u32) -> u64 {
    let n_layer = m.n_layer as usize;
    let first_gpu = (n_layer + 1).saturating_sub(ngl as usize).min(n_layer);
    let n_loaded = m.n_layer_loaded() as usize;
    if p.n_ubatch.min(p.n_batch) < 32 || ngl == 0 {
        return 0;
    }
    let mut biggest = 0u64;
    for i in 0..n_loaded.min(m.weights.per_layer_max_tensor.len()) {
        let cpu_layer = i < first_gpu;
        let cpu_experts =
            !cpu_layer && (i as u32) < p.n_cpu_moe && m.weights.per_layer_experts[i] > 0;
        if cpu_layer || cpu_experts {
            biggest = biggest.max(m.weights.per_layer_max_tensor[i]);
        }
    }
    biggest
}

pub fn is_partial(m: &ModelInfo, p: &EstimateParams, ngl: u32) -> bool {
    ngl > 0 && (ngl < m.n_layer + 1 || p.n_cpu_moe > 0)
}

/// Ajusta la estimación con lo que dice llama.cpp en seco, para que el
/// Simulador no diga «cabe» si llama.cpp va a reservar más. Pesos y KV se toman
/// de fit cuando difieren; del cómputo se descuentan sus logits de peor caso
/// (llama-server no los reserva) y se toma el mayor. Devuelve si cambió algo.
pub fn reconcile(m: &ModelInfo, p: &EstimateParams, e: &mut Estimate, fit: &Fit) -> bool {
    let g = fit.gpu();
    if g.model == 0 && g.context == 0 && g.compute == 0 {
        return false;
    }
    let logits = p.n_ubatch.min(p.n_batch) * m.n_vocab.unwrap_or(0) * 4;
    let compute = e.compute.vram.max(g.compute.saturating_sub(logits));
    let before = e.total.vram;
    let close = |a: u64, b: u64| a.abs_diff(b) <= (b / 50).max(16 * MIB);
    if !close(e.weights.vram, g.model) {
        e.weights.vram = g.model;
    }
    if !close(e.kv_cache.vram, g.context) {
        e.kv_cache.vram = g.context;
    }
    e.compute.vram = compute;
    e.total.vram = e.weights.vram + e.kv_cache.vram + e.compute.vram + e.overhead.vram;
    let changed = e.total.vram > before + 64 * MIB;
    if changed {
        e.notes.push(format!(
            "llama.cpp (en seco) reservaría {} MiB más en la GPU de lo que calcula la fórmula: se usa su cifra.",
            (e.total.vram - before) / MIB
        ));
    }
    changed
}

/// Parte de la RAM que el driver Vulkan deja fijar (pinned) para los pesos
/// servidos a la GPU (Vulkan_Host). Medido en RX 9070 XT + 32 GB: 13,1 GiB de
/// pesos en Vulkan_Host bien; 14,1 GiB → +1,1 GB de VRAM y 1,9 tok/s; 15,6 GiB →
/// +2,2 GB y 0,7 tok/s. Con `--no-host` (buffer normal de CPU): VRAM exacta y
/// 22,6 tok/s. 0,42 × 31,1 GiB ≈ 13,1 GiB.
pub const PINNED_RAM_FRACTION: f64 = 0.42;

/// Si los pesos en la RAM superan lo que Vulkan puede fijar, marca la
/// estimación para lanzar con `--no-host` (y lo anota). Devuelve si lo marcó.
pub fn apply_pinned_limit(e: &mut Estimate, b: &Budget, vulkan: bool) -> bool {
    let limit = (b.ram_total as f64 * PINNED_RAM_FRACTION) as u64;
    e.no_host = vulkan && e.gpu_layers > 0 && b.ram_total > 0 && e.weights.ram > limit;
    if e.no_host {
        e.notes.push(format!(
            "{} GiB de pesos en la RAM superan lo que el driver Vulkan puede fijar (~{} GiB): se lanza con --no-host. Sin él, el driver sube ~2 GB a la VRAM y la generación cae a ~1 tok/s; con él, el prompt se procesa más despacio.",
            e.weights.ram / GIB_U,
            limit / GIB_U
        ));
    }
    e.no_host
}

const GIB_U: u64 = 1 << 30;

/// Desglose con origen y rango de cada componente.
pub fn precision(
    m: &ModelInfo,
    p: &EstimateParams,
    e: &Estimate,
    calibrated: bool,
    fit: Option<Fit>,
) -> Precision {
    let mut reasons = Vec::new();
    let mut measure = false;
    let gpu = fit.as_ref().map(|f| f.gpu());
    let close = |a: u64, b: u64| a.abs_diff(b) <= (a.max(b) / 50).max(8 * MIB);

    // Pesos: del GGUF, tensor a tensor.
    let w_exact = gpu.as_ref().is_some_and(|g| close(g.model, e.weights.vram));
    let weights = Component {
        id: "weights".into(),
        label: "Pesos".into(),
        vram: e.weights.vram,
        ram: e.weights.ram,
        source: if w_exact { Source::Exact } else { Source::File },
        low: e.weights.vram,
        high: e.weights.vram,
        note: if m.weights.unknown_tensor_types > 0 {
            Some("hay tensores de un tipo que esta versión no reconoce".into())
        } else {
            None
        },
    };
    if let Some(g) = &gpu
        && !w_exact
    {
        reasons.push(format!(
            "llama.cpp reparte los pesos distinto ({} MiB en GPU frente a {} MiB estimados)",
            g.model / MIB,
            e.weights.vram / MIB
        ));
        measure = true;
    }

    // KV y estado recurrente.
    let kv_exact = gpu
        .as_ref()
        .is_some_and(|g| close(g.context, e.kv_cache.vram));
    let unsure_kv = m.kv_lora_rank.is_some()
        || (m.recurrent_layers.is_some() && m.recurrent_state_bytes.is_none());
    let (kv_lo, kv_hi) = match (&gpu, kv_exact, unsure_kv) {
        (_, true, _) => (e.kv_cache.vram, e.kv_cache.vram),
        (Some(g), false, _) => (
            e.kv_cache.vram.min(g.context),
            e.kv_cache.vram.max(g.context),
        ),
        (None, _, true) => (e.kv_cache.vram * 8 / 10, e.kv_cache.vram * 13 / 10),
        (None, _, false) => (e.kv_cache.vram, e.kv_cache.vram),
    };
    let kv = Component {
        id: "kv".into(),
        label: if m.recurrent_layers.is_some() {
            "KV y estado recurrente".into()
        } else {
            "KV cache".into()
        },
        vram: e.kv_cache.vram,
        ram: e.kv_cache.ram,
        source: if kv_exact {
            Source::Exact
        } else if unsure_kv {
            Source::Formula
        } else {
            Source::File
        },
        low: kv_lo,
        high: kv_hi,
        note: None,
    };

    // Cómputo: llama-fit-params reserva logits para todo el ubatch (peor caso);
    // llama-server solo para el último token, así que la fórmula es el valor
    // probable y fit el techo. Con capas en CPU se suma el op offload.
    let partial = is_partial(m, p, e.gpu_layers);
    let off = if partial {
        op_offload_bytes(m, p, e.gpu_layers)
    } else {
        0
    };
    let c_mid = e.compute.vram;
    let c_hi = gpu
        .as_ref()
        .map(|g| g.compute.max(c_mid))
        .unwrap_or(c_mid * 2)
        .max(c_mid + off / 2);
    // Si fit reserva mucho más de lo que explican sus logits de peor caso, no es
    // margen: la arquitectura (p. ej. capas en bucle) o la caché en f32 con
    // Flash Attention en Vulkan piden ese cómputo de verdad. Se toma la cifra
    // de llama.cpp (Inkling-2-Mini: fórmula 402 MiB, fit 5719, medido 5719).
    let fit_logits = p.n_ubatch.min(p.n_batch) * m.n_vocab.unwrap_or(0) * 4;
    let fit_c = gpu.as_ref().map(|g| g.compute).unwrap_or(0);
    let fit_rules = fit_c.saturating_sub(fit_logits) > c_mid * 2 + 256 * MIB;
    if fit_rules {
        measure = true;
        reasons.push(format!(
            "llama.cpp reserva {} MiB de cómputo y la fórmula solo {} MiB: se usa la cifra de llama.cpp (la barra de arriba se queda corta)",
            fit_c / MIB,
            c_mid / MIB
        ));
    }
    let compute = if fit_rules {
        Component {
            id: "compute".into(),
            label: "Cómputo".into(),
            vram: fit_c,
            ram: e.compute.ram,
            source: Source::Exact,
            low: fit_c.saturating_sub(fit_logits),
            high: fit_c,
            note: Some("esta configuración pide mucho más cómputo del que predice la fórmula; cifra de llama-fit-params".into()),
        }
    } else {
        Component {
            id: "compute".into(),
            label: "Cómputo".into(),
            vram: c_mid,
            ram: e.compute.ram,
            source: Source::Formula,
            low: c_mid.saturating_sub(c_mid / 5 + off / 2),
            high: c_hi,
            note: (off > 0).then(|| {
                format!(
                    "con capas o expertos en la CPU, llama.cpp sube pesos a la GPU para procesar el prompt (~{} MiB por tensor)",
                    off / MIB
                )
            }),
        }
    };

    // Sobrecarga del driver y del proceso.
    let o = e.overhead.vram;
    let (o_lo, mut o_hi) = if calibrated {
        (o * 8 / 10, o * 13 / 10)
    } else {
        (o / 2, o * 2)
    };
    // Si los pesos fijados en la RAM pasan del límite del driver Vulkan y no se
    // lanza con --no-host, el driver sube ~15 % de ellos a la VRAM (medido).
    let host_extra = if partial && !e.no_host && e.weights.ram > 13 * GIB_U {
        e.weights.ram / 7
    } else {
        0
    };
    o_hi += host_extra;
    let overhead = Component {
        id: "overhead".into(),
        label: "Sobrecarga del driver".into(),
        vram: o,
        ram: e.overhead.ram,
        source: if calibrated { Source::Calibrated } else { Source::Formula },
        low: o_lo,
        high: o_hi,
        note: (host_extra > 0).then(|| {
            "con más de ~13 GiB de pesos fijados en la RAM, el driver Vulkan sube parte a la VRAM (+1-2 GB medidos) y va muy lento; LLMCC lo evita con --no-host".to_string()
        }),
    };

    if partial {
        measure = true;
        reasons.push(
            "parte del modelo queda en la CPU: la memoria real depende del driver y del op offload más que en un modelo entero en GPU".into(),
        );
    }
    if m.recurrent_layers.is_some() || m.expert_count.unwrap_or(0) > 0 {
        if !calibrated {
            measure = true;
        }
        reasons.push(if m.expert_count.unwrap_or(0) > 0 {
            "modelo MoE: el reparto de expertos entre GPU y CPU cambia mucho la cifra".into()
        } else {
            "arquitectura híbrida (capas recurrentes)".into()
        });
    }
    if !calibrated {
        reasons.push("aún no hay ejecuciones medidas en este PC con este backend".into());
    }
    let comps = vec![weights, kv, compute, overhead];
    let vram_low = comps.iter().map(|c| c.low).sum();
    let vram_high = comps.iter().map(|c| c.high).sum();
    let moe = moe_split(m, p, e.gpu_layers);
    Precision {
        components: comps,
        vram_low,
        vram_high,
        fit,
        measure,
        reasons,
        moe,
    }
}

// ---------------------------------------------------------------------------
// Recomendaciones

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Advice {
    pub id: String,
    pub title: String,
    /// Qué se pierde.
    pub cost: String,
    /// Bytes de VRAM que ahorra (negativo si cuesta VRAM).
    pub saves_vram: i64,
    pub saves_ram: i64,
    /// Con esto, ¿cabe en la VRAM disponible?
    pub fits: bool,
    /// Parámetros con el cambio aplicado (`None`: no se aplica desde aquí).
    pub params: Option<EstimateParams>,
}

fn next_kv(t: CacheType) -> Option<CacheType> {
    match t {
        CacheType::F32 => Some(CacheType::F16),
        CacheType::F16 | CacheType::Bf16 => Some(CacheType::Q8_0),
        CacheType::Q8_0 | CacheType::Q5_1 | CacheType::Q5_0 => Some(CacheType::Q4_0),
        _ => None,
    }
}

fn ctx_label(n: u64) -> String {
    if n >= 1024 && n.is_multiple_of(1024) {
        format!("{}K", n / 1024)
    } else {
        n.to_string()
    }
}

/// Recomendaciones para bajar la VRAM (y la RAM), cada una recalculada con
/// el estimador. Ordenadas por VRAM ahorrada.
pub fn advise(m: &ModelInfo, p: &EstimateParams, b: &Budget, a: &Assumptions) -> Vec<Advice> {
    let base = estimate::estimate(m, p, b, a);
    // Para comparar con justicia se fija -ngl: «Auto» movería capas y el ahorro saldría en RAM.
    let fixed = |mut q: EstimateParams| {
        if matches!(q.gpu_layers, GpuLayers::Auto) {
            q.gpu_layers = GpuLayers::Count(base.gpu_layers);
        }
        q
    };
    let cap = b.vram_available.map(|v| v.saturating_sub(a.vram_margin));
    let mut out: Vec<Advice> = Vec::new();
    let mut push = |id: &str, title: String, cost: &str, q: EstimateParams, apply: bool| {
        let e = estimate::estimate(m, &q, b, a);
        let sv = base.total.vram as i64 - e.total.vram as i64;
        let sr = base.total.ram as i64 - e.total.ram as i64;
        // Menos de 64 MiB no compensa el coste de la recomendación.
        if id != "moe-layout" && sv.abs() < 64 * MIB as i64 && sr < 64 * MIB as i64 {
            return;
        }
        let mut q = q;
        if matches!(p.gpu_layers, GpuLayers::Auto) && id != "ngl" && id != "ncmoe" {
            q.gpu_layers = GpuLayers::Auto;
        }
        out.push(Advice {
            id: id.into(),
            title,
            cost: cost.into(),
            saves_vram: sv,
            saves_ram: sr,
            fits: cap.is_none_or(|c| e.total.vram <= c),
            params: apply.then_some(q),
        });
    };

    // Contexto.
    let ctx = base.n_ctx;
    for target in [ctx / 2, 32768, 8192] {
        if target >= 4096 && target < ctx {
            let mut q = fixed(p.clone());
            q.n_ctx = target;
            push(
                "ctx",
                format!("Contexto {} → {}", ctx_label(ctx), ctx_label(target)),
                "recuerda menos conversación o documento",
                q,
                true,
            );
            break;
        }
    }
    // KV cuantizada.
    if let Some(t) = next_kv(p.cache_type_k) {
        let mut q = fixed(p.clone());
        q.cache_type_k = t;
        q.cache_type_v = next_kv(p.cache_type_v).unwrap_or(p.cache_type_v);
        q.flash_attn = true;
        let cost = if t == CacheType::Q4_0 {
            "algo de calidad en contextos largos"
        } else {
            "pérdida de calidad casi nula (necesita Flash Attention)"
        };
        push(
            "kv",
            format!("Caché KV {} → {}", p.cache_type_k.as_arg(), t.as_arg()),
            cost,
            q,
            true,
        );
    }
    // Ubatch.
    if p.n_ubatch > 256 {
        let mut q = fixed(p.clone());
        q.n_ubatch = if p.n_ubatch > 512 { 512 } else { 256 };
        q.n_batch = q.n_batch.max(q.n_ubatch);
        push(
            "ubatch",
            format!("Ubatch {} → {}", p.n_ubatch, q.n_ubatch),
            "el prompt se procesa algo más despacio",
            q,
            true,
        );
    }
    // Paralelo.
    if p.n_parallel > 1 {
        let mut q = fixed(p.clone());
        q.n_parallel = 1;
        push(
            "parallel",
            format!("{} peticiones a la vez → 1", p.n_parallel),
            "atiende una petición cada vez",
            q,
            true,
        );
    }
    // MoE: expertos en la CPU hasta que quepa.
    let is_moe = m.weights.per_layer_experts.iter().any(|&x| x > 0);
    if is_moe && base.gpu_layers > m.n_layer {
        if let Some(c) = cap
            && base.total.vram > c
        {
            for n in (p.n_cpu_moe + 1)..=m.n_layer {
                let mut q = fixed(p.clone());
                q.n_cpu_moe = n;
                if estimate::estimate(m, &q, b, a).total.vram <= c {
                    push(
                        "ncmoe",
                        format!("Expertos de {n} capas en la CPU (--n-cpu-moe {n})"),
                        "la generación baja algo: esos expertos se leen de la RAM",
                        q,
                        true,
                    );
                    break;
                }
            }
        } else if p.n_cpu_moe > 0 {
            let mut q = fixed(p.clone());
            q.n_cpu_moe = p.n_cpu_moe.saturating_sub(4);
            push(
                "ncmoe",
                format!(
                    "Menos expertos en la CPU: --n-cpu-moe {} → {}",
                    p.n_cpu_moe, q.n_cpu_moe
                ),
                "usa más VRAM, pero genera más rápido",
                q,
                true,
            );
        }
    }
    // MoE con capas enteras en la CPU: mejor todas las capas en la GPU y solo
    // los expertos en la RAM (la atención y el KV van en la GPU).
    if is_moe
        && base.gpu_layers <= m.n_layer
        && let Some(c) = cap
    {
        for n in 0..=m.n_layer {
            let mut q = p.clone();
            q.gpu_layers = GpuLayers::All;
            q.n_cpu_moe = n;
            if estimate::estimate(m, &q, b, a).total.vram <= c {
                push(
                    "moe-layout",
                    format!(
                        "Todas las capas en la GPU y los expertos de {n} capas en la CPU (en vez de -ngl {})",
                        base.gpu_layers
                    ),
                    "más rápido: la atención y la caché van en la GPU; solo los expertos se leen de la RAM",
                    q,
                    true,
                );
                break;
            }
        }
    }
    // Capas en la GPU (densos): solo si no cabe.
    if !is_moe
        && let Some(c) = cap
        && base.total.vram > c
        && base.gpu_layers > 0
    {
        let mut n = base.gpu_layers;
        while n > 0 {
            n -= 1;
            let mut q = p.clone();
            q.gpu_layers = GpuLayers::Count(n);
            if estimate::estimate(m, &q, b, a).total.vram <= c {
                push(
                    "ngl",
                    format!("Capas en GPU {} → {n}", base.gpu_layers),
                    "mucho más lento: esas capas se calculan en la CPU",
                    q,
                    true,
                );
                break;
            }
        }
    }
    // Cuantización menor: no se aplica desde aquí (es otro archivo).
    if let Some(c) = cap
        && base.total.vram > c
    {
        let smaller = base.weights.vram / 5;
        out.push(Advice {
            id: "quant".into(),
            title: "Una cuantización un escalón más pequeña (p. ej. Q4 → Q3)".into(),
            cost: "algo de calidad; se descarga desde Descubrir".into(),
            saves_vram: smaller as i64,
            saves_ram: 0,
            fits: base.total.vram - smaller <= c,
            params: None,
        });
    }
    // Primero el reparto MoE (cambia la velocidad), luego por VRAM ahorrada.
    out.sort_by_key(|x| (x.id != "moe-layout", std::cmp::Reverse(x.saves_vram)));
    out
}

// ---------------------------------------------------------------------------
// Error de una ejecución

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentError {
    pub id: String,
    pub label: String,
    pub estimated: u64,
    pub measured: u64,
}

impl ComponentError {
    pub fn diff(&self) -> i64 {
        self.measured as i64 - self.estimated as i64
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunError {
    pub components: Vec<ComponentError>,
    /// Componente con mayor diferencia absoluta.
    pub worst: Option<String>,
    /// La carga no terminó (faltan buffers): no sirve para comparar.
    pub incomplete: bool,
    pub estimated_total: u64,
    pub measured_total: Option<u64>,
}

/// La medida tiene todo lo que una carga completa deja en el registro.
pub fn complete(m: &MeasuredMemory) -> bool {
    let gpu: Vec<_> = m
        .by_buffer
        .iter()
        .filter(|(k, _)| !is_host_buffer(k))
        .collect();
    !gpu.is_empty() && gpu.iter().any(|(_, b)| b.compute > 0)
}

/// Estimado frente a medido por componente (VRAM).
pub fn run_error(e: &Estimate, m: &MeasuredMemory, proc_vram: Option<u64>) -> RunError {
    let mut w = 0;
    let mut kv = 0;
    let mut c = 0;
    for (dev, b) in &m.by_buffer {
        if is_host_buffer(dev) {
            continue;
        }
        w += b.model;
        kv += b.kv + b.other;
        c += b.compute + b.output;
    }
    let buffers = w + kv + c;
    let mut comps = vec![
        ComponentError {
            id: "weights".into(),
            label: "Pesos".into(),
            estimated: e.weights.vram,
            measured: w,
        },
        ComponentError {
            id: "kv".into(),
            label: "KV cache".into(),
            estimated: e.kv_cache.vram,
            measured: kv,
        },
        ComponentError {
            id: "compute".into(),
            label: "Cómputo".into(),
            estimated: e.compute.vram,
            measured: c,
        },
    ];
    if let Some(real) = proc_vram {
        comps.push(ComponentError {
            id: "overhead".into(),
            label: "Fuera de llama.cpp (driver)".into(),
            estimated: e.overhead.vram,
            measured: real.saturating_sub(buffers),
        });
    }
    let incomplete = !complete(m);
    let worst = (!incomplete)
        .then(|| {
            comps
                .iter()
                .max_by_key(|x| x.diff().unsigned_abs())
                .map(|x| x.id.clone())
        })
        .flatten();
    RunError {
        components: comps,
        worst,
        incomplete,
        estimated_total: e.total.vram,
        measured_total: proc_vram,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIT_OUT: &str = "\
0.00.336.231 I common_memory_breakdown_print: | memory breakdown [MiB]   | total    free     self   model   context   compute    unaccounted |
0.00.336.236 I common_memory_breakdown_print: |   - Vulkan0 (RX 9070 XT) | 16304 = 15376 + ( 6363 =  5698 +     159 +     505) +       -5435 |
0.00.336.236 I common_memory_breakdown_print: |   - Host                 |                  16055 = 15581 +     386 +      88                |
-c 65536 -ngl 12";

    #[test]
    fn parses_fit_breakdown() {
        let f = parse_fit(FIT_OUT).unwrap();
        assert_eq!(f.devices.len(), 1);
        assert_eq!(f.devices[0].name, "Vulkan0");
        assert_eq!(f.devices[0].model, 5698 * MIB);
        assert_eq!(f.devices[0].context, 159 * MIB);
        assert_eq!(f.devices[0].compute, 505 * MIB);
        assert_eq!(f.host.model, 15581 * MIB);
        assert_eq!(f.host.compute, 88 * MIB);
        assert!(parse_fit("nada").is_none());
    }

    #[test]
    fn fit_args_match_params() {
        let p = EstimateParams {
            n_ctx: 32768,
            n_cpu_moe: 20,
            ..Default::default()
        };
        let a = fit_args(Path::new("m.gguf"), &p, 99).join(" ");
        assert!(a.contains("-c 32768 -ngl 99"), "{a}");
        assert!(a.contains("--n-cpu-moe 20"));
        assert!(a.contains("-fit off"));
    }

    #[test]
    fn moe_advice_prefers_experts_on_cpu() {
        // MoE sintético: 8 capas de 100 MiB densos + 900 MiB de expertos.
        let n = 8usize;
        let m = ModelInfo {
            architecture: "qwen35moe".into(),
            n_layer: n as u32,
            n_embd: 2048,
            n_head: vec![16; n],
            n_head_kv: vec![2; n],
            expert_count: Some(256),
            expert_used_count: Some(8),
            n_vocab: Some(150_000),
            weights: crate::gguf::WeightBreakdown {
                per_layer_dense: vec![100 * MIB; n],
                per_layer_experts: vec![900 * MIB; n],
                per_layer_max_tensor: vec![350 * MIB; n],
                token_embd: 300 * MIB,
                output: 300 * MIB,
                total: 8 * 1000 * MIB + 600 * MIB,
                ..Default::default()
            },
            has_output_tensor: true,
            ..Default::default()
        };
        let p = EstimateParams {
            n_ctx: 8192,
            gpu_layers: GpuLayers::Count(4),
            ..Default::default()
        };
        let b = Budget {
            ram_total: 64 << 30,
            ram_available: 48 << 30,
            vram_total: Some(8 << 30),
            vram_available: Some(6 << 30),
            unified_memory: false,
        };
        let a = Assumptions::for_backend(crate::hardware::Backend::Vulkan);
        let adv = advise(&m, &p, &b, &a);
        let first = &adv[0];
        assert_eq!(first.id, "moe-layout", "{adv:?}");
        let q = first.params.as_ref().unwrap();
        assert!(matches!(q.gpu_layers, GpuLayers::All));
        assert!(q.n_cpu_moe > 0 && q.n_cpu_moe <= 8);
        assert!(first.fits);
        // El op offload aparece con capas en la CPU.
        assert_eq!(op_offload_bytes(&m, &p, 4), 350 * MIB);
        assert_eq!(
            op_offload_bytes(
                &m,
                &EstimateParams {
                    n_ctx: 8192,
                    ..Default::default()
                },
                9
            ),
            0
        );
    }

    #[test]
    fn huge_fit_compute_is_trusted() {
        // Caso Inkling-2-Mini (capas en bucle): fit 5719 MiB, medido 5719 MiB.
        let m = ModelInfo {
            n_vocab: Some(200_000),
            ..Default::default()
        };
        let p = EstimateParams::default();
        let a = Assumptions::for_backend(crate::hardware::Backend::Vulkan);
        let e = estimate::estimate_with_layers(&m, &p, 0, &a);
        let dev = |compute| FitDevice {
            name: "Vulkan0".into(),
            model: 0,
            context: 0,
            compute,
        };
        let fit = |c| Fit {
            devices: vec![dev(c)],
            host: dev(0),
            engine: None,
        };
        let pr = precision(&m, &p, &e, true, Some(fit(5719 * MIB)));
        let c = pr.components.iter().find(|c| c.id == "compute").unwrap();
        assert_eq!(c.vram, 5719 * MIB);
        assert!(matches!(c.source, Source::Exact));
        assert!(pr.measure);
        // Solo logits de peor caso (512 × 200 000 × 4 B ≈ 390 MiB): sigue la fórmula.
        let pr = precision(&m, &p, &e, true, Some(fit(420 * MIB)));
        let c = pr.components.iter().find(|c| c.id == "compute").unwrap();
        assert!(matches!(c.source, Source::Formula));
        assert_eq!(c.vram, e.compute.vram);
    }

    #[test]
    fn reconcile_raises_the_estimate_to_llama_cpp() {
        let m = ModelInfo {
            n_vocab: Some(200_000),
            ..Default::default()
        };
        let p = EstimateParams::default();
        let a = Assumptions::for_backend(crate::hardware::Backend::Vulkan);
        let mut e = estimate::estimate_with_layers(&m, &p, 0, &a);
        let dev = FitDevice {
            name: "Vulkan0".into(),
            model: 10_000 * MIB,
            context: 1_000 * MIB,
            compute: 5_000 * MIB,
        };
        let fit = Fit {
            devices: vec![dev],
            host: FitDevice::default(),
            engine: None,
        };
        assert!(reconcile(&m, &p, &mut e, &fit));
        assert_eq!(e.weights.vram, 10_000 * MIB);
        assert_eq!(e.kv_cache.vram, 1_000 * MIB);
        // 5000 MiB menos los logits de peor caso (512 × 200 000 × 4 B).
        assert_eq!(e.compute.vram, 5_000 * MIB - 512 * 200_000 * 4);
        // Con la estimación ya igual a fit no cambia nada.
        assert!(!reconcile(&m, &p, &mut e, &fit));
    }

    #[test]
    fn pinned_limit_turns_on_no_host() {
        let b = Budget {
            ram_total: 32_000 * MIB,
            ..Default::default()
        };
        let a = Assumptions::for_backend(crate::hardware::Backend::Vulkan);
        let mut e = estimate::estimate_with_layers(
            &ModelInfo::default(),
            &EstimateParams::default(),
            1,
            &a,
        );
        e.gpu_layers = 12;
        e.weights.ram = 15_581 * MIB; // Qwen3.6-35B Q4_K_XL con -ngl 12
        assert!(apply_pinned_limit(&mut e, &b, true));
        assert!(!apply_pinned_limit(&mut e, &b, false)); // CUDA u otro backend
        e.weights.ram = 13_069 * MIB; // -ngl 17: medido sin problema
        assert!(!apply_pinned_limit(&mut e, &b, true));
    }

    #[test]
    fn incomplete_run_is_flagged() {
        let mut m = MeasuredMemory::default();
        m.by_buffer.insert(
            "Vulkan0".into(),
            crate::engine::DeviceBuffers {
                model: 10_000 * MIB,
                ..Default::default()
            },
        );
        let e = estimate::estimate_with_layers(
            &ModelInfo::default(),
            &EstimateParams::default(),
            0,
            &Assumptions::for_backend(crate::hardware::Backend::Vulkan),
        );
        let r = run_error(&e, &m, Some(10_500 * MIB));
        assert!(r.incomplete);
        assert!(r.worst.is_none());
        m.by_buffer.get_mut("Vulkan0").unwrap().compute = 300 * MIB;
        assert!(!run_error(&e, &m, None).incomplete);
    }
}
