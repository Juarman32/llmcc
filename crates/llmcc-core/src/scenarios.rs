//! Escenarios de lanzamiento: para un modelo y este PC, varias configuraciones
//! con nombre (priorizar GPU, equilibrio, RAM/CPU, contexto reducido, agente)
//! con sus compromisos, más el contexto máximo que cabe y el comparador de
//! cuantizaciones.

use serde::{Deserialize, Serialize};

use crate::estimate::{
    Assessment, Assumptions, Budget, Estimate, EstimateParams, GpuLayers, Verdict, assess, estimate,
};
use crate::ggml::CacheType;
use crate::gguf::ModelInfo;
use crate::recommend::{bits_per_weight, quality_label};

/// Contexto mínimo que exige Hermes Agent.
pub const AGENT_CTX: u64 = 65536;

pub fn fits(v: Verdict) -> bool {
    matches!(v, Verdict::Comfortable | Verdict::Tight)
}

fn eval(m: &ModelInfo, p: &EstimateParams, b: &Budget, a: &Assumptions) -> (Estimate, Assessment) {
    let e = estimate(m, p, b, a);
    let s = assess(m, p, &e, b, a);
    (e, s)
}

/// Mayor contexto (múltiplo de 1024, hasta el de entrenamiento) con el que la
/// configuración `p` cabe en este PC. `None` si ni 1024 cabe.
pub fn max_context(m: &ModelInfo, p: &EstimateParams, b: &Budget, a: &Assumptions) -> Option<u64> {
    let limit = m.context_length.unwrap_or(131072).max(1024) / 1024;
    let ok = |k: u64| {
        let pc = EstimateParams {
            n_ctx: k * 1024,
            ..p.clone()
        };
        fits(eval(m, &pc, b, a).1.verdict)
    };
    if !ok(1) {
        return None;
    }
    // El consumo crece con el contexto: búsqueda binaria.
    let (mut lo, mut hi) = (1, limit);
    if ok(hi) {
        return Some(hi * 1024);
    }
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if ok(mid) { lo = mid } else { hi = mid }
    }
    Some(lo * 1024)
}

/// Menor `--n-cpu-moe` con el que el resto del modelo (todas las capas en GPU)
/// cabe en la VRAM libre con margen. Solo para MoE. Es el cálculo del proxy de
/// Qwen4 del usuario, pero con el estimador en lugar de constantes medidas.
pub fn optimal_n_cpu_moe(
    m: &ModelInfo,
    p: &EstimateParams,
    b: &Budget,
    a: &Assumptions,
) -> Option<u32> {
    if !m.is_moe() || b.unified_memory {
        return None;
    }
    let limit = b.vram_available?.saturating_sub(a.vram_margin);
    (0..=m.n_layer_loaded()).find(|&n| {
        let pc = EstimateParams {
            n_cpu_moe: n,
            gpu_layers: GpuLayers::All,
            ..p.clone()
        };
        estimate(m, &pc, b, a).total.vram <= limit
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speed {
    Fast,
    Medium,
    Slow,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scenario {
    pub id: String,
    pub name: String,
    /// Qué consigue y a costa de qué.
    pub summary: String,
    pub tradeoffs: Vec<String>,
    /// Parámetros listos para aplicar (capas en GPU explícitas).
    pub params: EstimateParams,
    pub estimate: Estimate,
    pub assessment: Assessment,
    /// Parte de los pesos en VRAM (0-1).
    pub gpu_share: f64,
    pub speed: Speed,
    pub feasible: bool,
}

fn ctx_label(c: u64) -> String {
    if c >= 1024 && c.is_multiple_of(1024) {
        format!("{}K", c / 1024)
    } else {
        c.to_string()
    }
}

fn speed_of(m: &ModelInfo, e: &Estimate, p: &EstimateParams) -> (f64, Speed) {
    let w = e.weights.ram + e.weights.vram;
    let share = if w == 0 {
        0.0
    } else {
        e.weights.vram as f64 / w as f64
    };
    // En un MoE con los expertos en CPU solo se leen los activos: sigue siendo ágil.
    let all_layers = e.gpu_layers > m.n_layer_loaded();
    let moe_offload = m.is_moe() && p.n_cpu_moe > 0 && all_layers;
    // Los embeddings se quedan en la RAM aunque todo vaya a la GPU (son una tabla).
    let speed = if (all_layers && p.n_cpu_moe == 0) || share >= 0.95 {
        Speed::Fast
    } else if share >= 0.5 || moe_offload {
        Speed::Medium
    } else {
        Speed::Slow
    };
    (share, speed)
}

#[allow(clippy::too_many_arguments)]
fn build(
    m: &ModelInfo,
    id: &str,
    name: &str,
    summary: String,
    tradeoffs: Vec<String>,
    p: EstimateParams,
    b: &Budget,
    a: &Assumptions,
) -> Scenario {
    let (e, s) = eval(m, &p, b, a);
    let params = EstimateParams {
        gpu_layers: GpuLayers::Count(e.gpu_layers),
        ..p
    };
    let (gpu_share, speed) = speed_of(m, &e, &params);
    Scenario {
        id: id.into(),
        name: name.into(),
        summary,
        tradeoffs,
        feasible: fits(s.verdict),
        params,
        estimate: e,
        assessment: s,
        gpu_share,
        speed,
    }
}

fn train_ctx(m: &ModelInfo) -> u64 {
    m.context_length.unwrap_or(131072)
}

/// Los cinco escenarios para el modelo. `base` aporta lo que no decide el
/// escenario (batch, flash attention, paralelo, mmap…).
pub fn scenarios(
    m: &ModelInfo,
    base: &EstimateParams,
    b: &Budget,
    a: &Assumptions,
) -> Vec<Scenario> {
    let base = EstimateParams {
        cache_type_k: CacheType::F16,
        cache_type_v: CacheType::F16,
        n_cpu_moe: 0,
        ..base.clone()
    };
    let train = train_ctx(m);
    let gpu_only = |kv: CacheType| EstimateParams {
        gpu_layers: GpuLayers::All,
        cache_type_k: kv,
        cache_type_v: kv,
        ..base.clone()
    };
    let mut out = Vec::new();

    // 1. Priorizar GPU.
    let gp = gpu_only(CacheType::F16);
    out.push(match max_context(m, &gp, b, a) {
        Some(c) => build(
            m,
            "gpu",
            "Priorizar GPU",
            format!(
                "Todo el modelo en la VRAM con el mayor contexto que cabe: {}.",
                ctx_label(c)
            ),
            vec![
                "La máxima velocidad de generación y de prefill.".into(),
                "Deja poca VRAM para juegos u otras aplicaciones con GPU.".into(),
            ],
            EstimateParams { n_ctx: c, ..gp },
            b,
            a,
        ),
        None => build(
            m,
            "gpu",
            "Priorizar GPU",
            "No cabe entero en la VRAM ni con 1K de contexto.".into(),
            vec![if m.is_moe() {
                "Es un MoE: mira «Equilibrio», que deja los expertos en la RAM.".into()
            } else {
                "Hace falta repartir capas con la CPU o una cuantización menor.".into()
            }],
            EstimateParams {
                n_ctx: 4096.min(train),
                ..gp
            },
            b,
            a,
        ),
    });

    // 2. Equilibrio GPU/CPU.
    let ctx = 32768.min(train);
    let bal = EstimateParams {
        n_ctx: ctx,
        ..base.clone()
    };
    let moe = optimal_n_cpu_moe(m, &bal, b, a);
    out.push(match moe {
        Some(n) if n > 0 => build(
            m,
            "balanced",
            "Equilibrio GPU/CPU",
            format!(
                "Todas las capas en GPU salvo los expertos de {n} capas, que van a la RAM \
                 (--n-cpu-moe {n}), con {} de contexto.",
                ctx_label(ctx)
            ),
            vec![
                "En un MoE solo se leen los expertos activos: pierde poca velocidad.".into(),
                "Usa bastante RAM; conviene tener libre la que indica la estimación.".into(),
            ],
            EstimateParams {
                n_cpu_moe: n,
                gpu_layers: GpuLayers::All,
                ..bal
            },
            b,
            a,
        ),
        _ => {
            // Todo en GPU si cabe; si no, las capas que quepan.
            let all_gpu = EstimateParams {
                gpu_layers: GpuLayers::All,
                ..bal.clone()
            };
            let bal = if fits(eval(m, &all_gpu, b, a).1.verdict) {
                all_gpu
            } else {
                bal
            };
            let (e, st) = eval(m, &bal, b, a);
            let all = m.n_layer + 1;
            let whole = e.gpu_layers >= all;
            let free = st.vram_left.unwrap_or(0).max(0) as f64 / crate::estimate::GIB as f64;
            build(
                m,
                "balanced",
                "Equilibrio GPU/CPU",
                if whole {
                    format!(
                        "Con {} de contexto cabe entero en la GPU y deja {free:.1} GiB de VRAM libres.",
                        ctx_label(ctx)
                    )
                } else {
                    format!(
                        "{} de {all} capas en GPU y el resto en la CPU, con {} de contexto.",
                        e.gpu_layers,
                        ctx_label(ctx)
                    )
                },
                if whole {
                    vec![
                        "Igual de rápido que priorizar GPU, con menos contexto y más VRAM libre.".into(),
                        "Buen punto de partida para el uso diario.".into(),
                    ]
                } else {
                    vec![
                        "Más contexto del que cabe solo en la GPU.".into(),
                        "Cada capa en la CPU resta velocidad de generación.".into(),
                    ]
                },
                bal,
                b,
                a,
            )
        }
    });

    // 3. Priorizar RAM/CPU.
    let cpu = EstimateParams {
        n_ctx: 8192.min(train),
        gpu_layers: GpuLayers::Count(0),
        ..base.clone()
    };
    out.push(build(
        m,
        "cpu",
        "Priorizar RAM/CPU",
        format!(
            "Todo en la RAM con {} de contexto; la VRAM queda libre.",
            ctx_label(cpu.n_ctx)
        ),
        vec![
            "Útil para jugar o usar la GPU mientras el modelo está cargado.".into(),
            "Bastante más lento, sobre todo el prefill de prompts largos.".into(),
        ],
        cpu,
        b,
        a,
    ));

    // 4. Contexto reducido.
    let small = EstimateParams {
        n_ctx: 4096.min(train),
        ..base.clone()
    };
    out.push(build(
        m,
        "small",
        "Contexto reducido",
        "4K de contexto: lo mínimo en memoria y lo más rápido.".into(),
        vec![
            "Bien para preguntas cortas o probar el modelo.".into(),
            "Olvida pronto las conversaciones largas y no sirve para agentes.".into(),
        ],
        small,
        b,
        a,
    ));

    // 5. Agente (Hermes: 64K como mínimo).
    out.push(agent(m, &base, b, a));
    out
}

fn agent(m: &ModelInfo, base: &EstimateParams, b: &Budget, a: &Assumptions) -> Scenario {
    let train = train_ctx(m);
    if train < AGENT_CTX {
        let p = EstimateParams {
            n_ctx: train,
            ..base.clone()
        };
        let mut s = build(
            m,
            "agent",
            "Agente (64K)",
            format!(
                "El modelo solo admite {} de contexto y Hermes Agent exige 64K. No sirve para agentes.",
                ctx_label(train)
            ),
            vec!["Busca un modelo con contexto de entrenamiento de 64K o más.".into()],
            p,
            b,
            a,
        );
        s.feasible = false;
        return s;
    }
    let mk = |kv: CacheType, gpu: GpuLayers, n_cpu_moe: u32| EstimateParams {
        n_ctx: AGENT_CTX,
        cache_type_k: kv,
        cache_type_v: kv,
        gpu_layers: gpu,
        n_cpu_moe,
        ..base.clone()
    };
    // Intentos de menos a más concesiones.
    let mut tries: Vec<(EstimateParams, String)> = vec![
        (
            mk(CacheType::F16, GpuLayers::All, 0),
            "Cabe tal cual: todo en GPU con KV f16.".into(),
        ),
        (
            mk(CacheType::Q8_0, GpuLayers::All, 0),
            "Con KV en q8_0 (la mitad de memoria, pérdida casi nula) cabe todo en GPU.".into(),
        ),
    ];
    for kv in [CacheType::Q8_0, CacheType::Q4_0] {
        if let Some(n) = optimal_n_cpu_moe(m, &mk(kv, GpuLayers::All, 0), b, a).filter(|&n| n > 0) {
            tries.push((
                mk(kv, GpuLayers::All, n),
                format!(
                    "Con KV {} y los expertos de {n} capas en la RAM (--n-cpu-moe {n}).",
                    kv.as_arg()
                ),
            ));
        }
    }
    tries.push((
        mk(CacheType::Q4_0, GpuLayers::All, 0),
        "Con KV en q4_0 cabe todo en GPU, aunque la caché pierde algo de precisión.".into(),
    ));
    tries.push((
        mk(CacheType::Q8_0, GpuLayers::Auto, 0),
        "Con KV q8_0 y parte de las capas en la CPU (más lento).".into(),
    ));
    // Primero lo que cabe con holgura; si nada, lo que cabe justo.
    let ok = |p: &EstimateParams, strict: bool| {
        let v = eval(m, p, b, a).1.verdict;
        if strict {
            v == Verdict::Comfortable
        } else {
            fits(v)
        }
    };
    let pick = tries
        .iter()
        .find(|(p, _)| ok(p, true))
        .or_else(|| tries.iter().find(|(p, _)| ok(p, false)));
    if let Some((p, why)) = pick {
        {
            return build(
                m,
                "agent",
                "Agente (64K)",
                why.clone(),
                vec![
                    "64K de contexto, el mínimo de Hermes Agent.".into(),
                    "La caché de 64K ocupa mucho: cierra aplicaciones pesadas.".into(),
                ],
                p.clone(),
                b,
                a,
            );
        }
    }
    let mut s = build(
        m,
        "agent",
        "Agente (64K)",
        "No cabe con 64K de contexto ni con KV q4_0, expertos en la RAM o capas en la CPU.".into(),
        vec![
            "Prueba una cuantización menor de este modelo o un modelo más pequeño.".into(),
            "Cerrar aplicaciones (Focus) puede bastar si el veredicto es «Necesita liberar RAM»."
                .into(),
        ],
        mk(CacheType::Q8_0, GpuLayers::Auto, 0),
        b,
        a,
    );
    s.feasible = false;
    s
}

/// Contexto máximo con todo el modelo en GPU para un tipo de KV.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KvMax {
    pub kv: CacheType,
    pub ctx: Option<u64>,
}

/// Una fila del comparador de cuantizaciones.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuantRow {
    pub quant: String,
    pub size: u64,
    pub bits: Option<f32>,
    pub quality: Option<String>,
    /// Con el contexto pedido y las capas que quepan.
    pub estimate: Estimate,
    pub assessment: Assessment,
    /// Todo en GPU, por tipo de KV (f16, q8_0, q4_0).
    pub max_ctx_gpu: Vec<KvMax>,
    /// Con KV f16 repartiendo capas con la CPU.
    pub max_ctx_any: Option<u64>,
    /// Contexto de entrenamiento: el tope de los anteriores.
    pub train_ctx: Option<u64>,
}

pub fn compare_quant(
    quant: &str,
    size: u64,
    m: &ModelInfo,
    base: &EstimateParams,
    b: &Budget,
    a: &Assumptions,
) -> QuantRow {
    let (e, s) = eval(m, base, b, a);
    let bits = bits_per_weight(quant);
    QuantRow {
        quant: quant.into(),
        size,
        bits,
        quality: bits.map(|x| quality_label(x).to_string()),
        estimate: e,
        assessment: s,
        max_ctx_gpu: [CacheType::F16, CacheType::Q8_0, CacheType::Q4_0]
            .into_iter()
            .map(|kv| KvMax {
                kv,
                ctx: max_context(
                    m,
                    &EstimateParams {
                        gpu_layers: GpuLayers::All,
                        cache_type_k: kv,
                        cache_type_v: kv,
                        n_cpu_moe: 0,
                        ..base.clone()
                    },
                    b,
                    a,
                ),
            })
            .collect(),
        max_ctx_any: max_context(
            m,
            &EstimateParams {
                gpu_layers: GpuLayers::Auto,
                cache_type_k: CacheType::F16,
                cache_type_v: CacheType::F16,
                ..base.clone()
            },
            b,
            a,
        ),
        train_ctx: m.context_length,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::estimate::GIB;
    use crate::estimate::tests::{llama3_8b, qwen4_35b};

    fn pc(vram: u64, ram: u64) -> Budget {
        Budget {
            ram_total: 32 * GIB,
            ram_available: ram,
            vram_total: Some(16 * GIB),
            vram_available: Some(vram),
            unified_memory: false,
        }
    }

    #[test]
    fn max_context_grows_with_vram_and_quantized_kv() {
        let m = llama3_8b();
        let a = Assumptions::default();
        let p = EstimateParams {
            gpu_layers: GpuLayers::All,
            ..Default::default()
        };
        let small = max_context(&m, &p, &pc(8 * GIB, 20 * GIB), &a).unwrap();
        let big = max_context(&m, &p, &pc(14 * GIB, 20 * GIB), &a).unwrap();
        assert!(big > small, "{small} {big}");
        let q8 = EstimateParams {
            cache_type_k: CacheType::Q8_0,
            cache_type_v: CacheType::Q8_0,
            ..p.clone()
        };
        let q = max_context(&m, &q8, &pc(8 * GIB, 20 * GIB), &a).unwrap();
        assert!(q > small);
        // El máximo cabe y 1K más ya no (o es el de entrenamiento).
        let b = pc(8 * GIB, 20 * GIB);
        let at = |c| {
            fits(
                eval(
                    &m,
                    &EstimateParams {
                        n_ctx: c,
                        ..p.clone()
                    },
                    &b,
                    &a,
                )
                .1
                .verdict,
            )
        };
        assert!(at(small));
        assert!(small == 131072 || !at(small + 1024));
        // 4,6 GiB de pesos no caben en 3 GiB de VRAM.
        assert_eq!(max_context(&m, &p, &pc(3 * GIB, 20 * GIB), &a), None);
    }

    #[test]
    fn n_cpu_moe_is_the_minimum_that_fits() {
        let m = qwen4_35b();
        let a = Assumptions::default();
        let p = EstimateParams {
            n_ctx: 65536,
            cache_type_k: CacheType::Q8_0,
            cache_type_v: CacheType::Q8_0,
            ..Default::default()
        };
        let b = pc(15 * GIB, 24 * GIB);
        let n = optimal_n_cpu_moe(&m, &p, &b, &a).unwrap();
        assert!(n > 0 && n < 40, "{n}");
        let vram = |n| {
            estimate(
                &m,
                &EstimateParams {
                    n_cpu_moe: n,
                    gpu_layers: GpuLayers::All,
                    ..p.clone()
                },
                &b,
                &a,
            )
            .total
            .vram
        };
        let limit = 15 * GIB - a.vram_margin;
        assert!(vram(n) <= limit && vram(n - 1) > limit);
        // Con menos VRAM libre hacen falta más capas fuera.
        assert!(optimal_n_cpu_moe(&m, &p, &pc(12 * GIB, 24 * GIB), &a).unwrap() > n);
        assert_eq!(optimal_n_cpu_moe(&llama3_8b(), &p, &b, &a), None);
    }

    #[test]
    fn five_scenarios_with_sensible_choices() {
        let a = Assumptions::default();
        let b = pc(12 * GIB, 20 * GIB);
        let s = scenarios(&llama3_8b(), &EstimateParams::default(), &b, &a);
        let ids: Vec<_> = s.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, ["gpu", "balanced", "cpu", "small", "agent"]);
        assert!(
            s.iter()
                .all(|x| matches!(x.params.gpu_layers, GpuLayers::Count(_)))
        );
        assert_eq!(s[0].speed, Speed::Fast);
        assert!(s[0].feasible && s[0].params.n_ctx >= 16384);
        assert_eq!(s[2].params.gpu_layers, GpuLayers::Count(0));
        assert_eq!(s[2].speed, Speed::Slow);
        assert_eq!(s[3].params.n_ctx, 4096);
        // 8B Q4 a 64K con 12 GiB de VRAM: hace falta KV q8_0.
        assert!(s[4].feasible);
        assert_eq!(s[4].params.n_ctx, AGENT_CTX);
    }

    #[test]
    fn agent_on_moe_uses_experts_in_ram_and_fails_clearly() {
        let a = Assumptions::default();
        let m = qwen4_35b();
        let s = agent(&m, &EstimateParams::default(), &pc(15 * GIB, 26 * GIB), &a);
        assert!(s.feasible, "{}", s.summary);
        assert!(s.params.n_cpu_moe > 0, "{}", s.summary);
        let none = agent(&m, &EstimateParams::default(), &pc(4 * GIB, 6 * GIB), &a);
        assert!(!none.feasible);
        assert!(none.summary.contains("No cabe"));
        let mut short = llama3_8b();
        short.context_length = Some(32768);
        let s = agent(
            &short,
            &EstimateParams::default(),
            &pc(15 * GIB, 26 * GIB),
            &a,
        );
        assert!(!s.feasible && s.summary.contains("64K"));
    }

    #[test]
    fn comparator_row() {
        let a = Assumptions::default();
        let r = compare_quant(
            "Q4_K_M",
            4_920_000_000,
            &llama3_8b(),
            &EstimateParams::default(),
            &pc(12 * GIB, 20 * GIB),
            &a,
        );
        assert_eq!(r.quality.as_deref(), Some("buena"));
        let [f16, q8, q4] = [&r.max_ctx_gpu[0], &r.max_ctx_gpu[1], &r.max_ctx_gpu[2]];
        assert!(f16.ctx.unwrap() <= q8.ctx.unwrap() && q8.ctx.unwrap() <= q4.ctx.unwrap());
        assert!(r.max_ctx_any.unwrap() >= f16.ctx.unwrap());
    }
}
