//! Calibración del estimador con lo medido en este PC: error histórico por
//! backend y ajuste de la sobrecarga del backend GPU con la mediana real.

use serde::{Deserialize, Serialize};

use crate::engine::{MeasuredMemory, is_host_buffer};
use crate::estimate::{Assumptions, Estimate, MIB};
use crate::store::Run;

/// Ejecuciones necesarias para ajustar la sobrecarga.
pub const MIN_SAMPLES: usize = 3;
/// Desviación a partir de la cual se avisa en el Motor.
pub const WARN_DEVIATION: f64 = 0.10;

/// Lo que se aprende de una ejecución con VRAM real medida.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub run_id: i64,
    pub backend: String,
    /// VRAM total estimada (con la sobrecarga supuesta).
    pub estimated: u64,
    /// VRAM dedicada real del proceso (PDH).
    pub real: u64,
    /// Buffers de GPU que anota llama.cpp.
    pub buffers: u64,
}

impl Sample {
    pub fn error(&self) -> f64 {
        (self.real as f64 - self.estimated as f64) / self.estimated.max(1) as f64
    }
    /// Sobrecarga real: lo que el proceso usa fuera de los buffers de llama.cpp.
    pub fn overhead(&self) -> u64 {
        self.real.saturating_sub(self.buffers)
    }
}

/// Backend de una ejecución, por el nombre de sus buffers (`Vulkan0`, `CUDA0`…).
pub fn backend_of(m: &MeasuredMemory) -> Option<String> {
    m.by_buffer.keys().find(|k| !is_host_buffer(k)).map(|k| {
        k.trim_end_matches(|c: char| c.is_ascii_digit())
            .to_ascii_lowercase()
            .replace("rocm", "hip")
    })
}

/// (real − estimada) / estimada para una ejecución.
pub fn deviation(estimate: &Estimate, real_vram: u64) -> Option<f64> {
    (estimate.total.vram > 0 && real_vram > 0)
        .then_some((real_vram as f64 - estimate.total.vram as f64) / estimate.total.vram as f64)
}

pub fn sample(r: &Run) -> Option<Sample> {
    let real = r.proc_vram?;
    let est: Estimate = serde_json::from_value(r.estimate.clone()?).ok()?;
    let m: MeasuredMemory = serde_json::from_value(r.measured.clone()?).ok()?;
    let buffers = m.split().vram;
    // Una carga cortada (otro programa cerró llama-server, falló a mitad) no
    // tiene KV ni cómputo: su VRAM no dice nada de la sobrecarga.
    if !crate::advise::complete(&m) {
        return None;
    }
    // Con capas o expertos en la CPU, la VRAM fuera de los buffers incluye
    // las copias del op offload: no es la sobrecarga del backend.
    let ncmoe = r
        .params
        .get("n_cpu_moe")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if est.gpu_layers <= est.n_layer || ncmoe > 0 {
        return None;
    }
    // Sin buffers de GPU (modelo en CPU) no hay nada que calibrar.
    (buffers > 0 && est.total.vram > 0).then(|| Sample {
        run_id: r.id,
        backend: backend_of(&m).unwrap_or_else(|| "gpu".into()),
        estimated: est.total.vram,
        real,
        buffers,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BackendStats {
    pub backend: String,
    pub runs: usize,
    /// Error mediano de la VRAM total estimada (positivo = se quedó corto).
    pub median_error: f64,
    pub worst_error: f64,
    /// Mediana de la sobrecarga real del backend.
    pub median_overhead: u64,
}

fn median<T: Copy + PartialOrd>(mut v: Vec<T>) -> Option<T> {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v.get(v.len() / 2).copied()
}

pub fn stats(samples: &[Sample]) -> Vec<BackendStats> {
    let mut backends: Vec<&str> = samples.iter().map(|s| s.backend.as_str()).collect();
    backends.sort();
    backends.dedup();
    backends
        .into_iter()
        .filter_map(|b| {
            let s: Vec<&Sample> = samples.iter().filter(|x| x.backend == b).collect();
            Some(BackendStats {
                backend: b.to_string(),
                runs: s.len(),
                median_error: median(s.iter().map(|x| x.error()).collect())?,
                worst_error: s
                    .iter()
                    .map(|x| x.error())
                    .max_by(|a, b| a.abs().total_cmp(&b.abs()))?,
                median_overhead: median(s.iter().map(|x| x.overhead()).collect())?,
            })
        })
        .collect()
}

/// Ajuste aplicado a los supuestos.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Calibration {
    pub backend: String,
    pub runs: usize,
    pub default_overhead: u64,
    pub overhead: u64,
    /// El valor medido quedaba fuera del límite y se recortó.
    pub clamped: bool,
}

/// Aplica la mediana medida como sobrecarga del backend, dentro de un límite
/// (entre la mitad y el doble del valor por defecto, y nunca menos de 64 MiB),
/// si hay al menos [`MIN_SAMPLES`] ejecuciones de ese backend.
pub fn calibrate(
    a: &mut Assumptions,
    backend: &str,
    stats: &[BackendStats],
) -> Option<Calibration> {
    let s = stats
        .iter()
        .find(|s| s.backend == backend && s.runs >= MIN_SAMPLES)?;
    let default = a.gpu_backend_overhead;
    if default == 0 {
        return None;
    }
    let lo = (default / 2).max(64 * MIB);
    let hi = default * 2;
    let overhead = s.median_overhead.clamp(lo, hi);
    a.gpu_backend_overhead = overhead;
    Some(Calibration {
        backend: backend.into(),
        runs: s.runs,
        default_overhead: default,
        overhead,
        clamped: overhead != s.median_overhead,
    })
}

/// Nombre del backend como aparece en los buffers de llama.cpp.
pub fn backend_name(b: crate::hardware::Backend) -> &'static str {
    use crate::hardware::Backend;
    match b {
        Backend::Cuda => "cuda",
        Backend::Vulkan => "vulkan",
        Backend::Hip => "hip",
        Backend::Metal => "metal",
        Backend::Cpu => "cpu",
    }
}

/// Estado de la calibración en este PC.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Status {
    pub enabled: bool,
    pub stats: Vec<BackendStats>,
    pub applied: Option<Calibration>,
    /// Ejecuciones recientes con su desviación (las 20 últimas medidas).
    pub recent: Vec<Sample>,
}

/// Supuestos para el backend con la calibración aplicada (si está activada y
/// hay datos), leyendo las últimas 500 ejecuciones.
pub fn assumptions_for(
    store: Option<&crate::Store>,
    backend: crate::hardware::Backend,
) -> (Assumptions, Status) {
    let mut a = Assumptions::for_backend(backend);
    let enabled = store
        .and_then(|s| {
            s.setting::<String>(crate::store::keys::CALIBRATION)
                .ok()
                .flatten()
        })
        .is_none_or(|v| v != "off");
    let samples: Vec<Sample> = store
        .and_then(|s| s.runs(None, 500).ok())
        .unwrap_or_default()
        .iter()
        .filter_map(sample)
        .collect();
    let st = stats(&samples);
    let applied = if enabled {
        calibrate(&mut a, backend_name(backend), &st)
    } else {
        None
    };
    (
        a,
        Status {
            enabled,
            stats: st,
            applied,
            recent: samples.into_iter().take(20).collect(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: i64, real: u64) -> Run {
        Run {
            id,
            model_id: None,
            profile_id: None,
            model_path: "m.gguf".into(),
            command_line: String::new(),
            params: serde_json::json!({}),
            estimate: Some(serde_json::json!({
                "n_ctx": 8192, "gpu_layers": 25, "n_layer": 24,
                "weights": {"ram": 0, "vram": 391859712}, "kv_cache": {"ram": 0, "vram": 100663296},
                "compute": {"ram": 0, "vram": 42550784}, "overhead": {"ram": 0, "vram": 167772160},
                "total": {"ram": 0, "vram": 702845952}, "confidence": "high", "notes": []
            })),
            engine_version: None,
            started_at: 0,
            ended_at: None,
            exit_code: None,
            requested_stop: None,
            measured: Some(serde_json::json!({
                "by_buffer": {
                    "Vulkan0": {"compute": 45623541, "kv": 100663296, "model": 391863336, "other": 0, "output": 0},
                    "Vulkan_Host": {"compute": 15749611, "kv": 0, "model": 93595893, "other": 0, "output": 608174}
                },
                "offloaded_layers": [25, 25]
            })),
            proc_vram: Some(real),
            deviation: None,
        }
    }

    #[test]
    fn sample_from_a_real_run() {
        // Ejecución real de LFM3 con b13019: 680 300 544 bytes de VRAM del proceso.
        let s = sample(&run(7, 680_300_544)).unwrap();
        assert_eq!(s.backend, "vulkan");
        assert_eq!(s.buffers, 45623541 + 100663296 + 391863336);
        assert_eq!(s.overhead() / MIB, 135);
        assert!((s.error() + 0.032).abs() < 0.001, "{}", s.error());
        let mut cpu = run(8, 1);
        cpu.measured = Some(serde_json::json!({"by_buffer": {"CPU": {"model": 5}}}));
        assert!(sample(&cpu).is_none());
    }

    #[test]
    fn calibrates_with_the_median_within_limits() {
        let samples: Vec<Sample> = [680_300_544u64, 690_000_000, 700_000_000]
            .iter()
            .enumerate()
            .map(|(i, r)| sample(&run(i as i64, *r)).unwrap())
            .collect();
        let st = stats(&samples);
        assert_eq!(st.len(), 1);
        assert_eq!(st[0].runs, 3);
        let mut a = Assumptions {
            gpu_backend_overhead: 160 * MIB,
            ..Default::default()
        };
        let c = calibrate(&mut a, "vulkan", &st).unwrap();
        assert_eq!(a.gpu_backend_overhead, st[0].median_overhead);
        assert!(!c.clamped);
        // Fuera del límite: se recorta al doble del valor por defecto.
        let huge: Vec<Sample> = (0..3)
            .map(|i| sample(&run(i, 2_000_000_000)).unwrap())
            .collect();
        let mut a = Assumptions {
            gpu_backend_overhead: 160 * MIB,
            ..Default::default()
        };
        let c = calibrate(&mut a, "vulkan", &stats(&huge)).unwrap();
        assert!(c.clamped);
        assert_eq!(a.gpu_backend_overhead, 320 * MIB);
        // Pocas ejecuciones u otro backend: no se toca.
        let mut a = Assumptions::default();
        assert!(calibrate(&mut a, "vulkan", &stats(&samples[..2])).is_none());
        assert!(calibrate(&mut a, "cuda", &st).is_none());
    }

    #[test]
    fn assumptions_from_the_store_and_the_switch() {
        use crate::hardware::Backend;
        use crate::store::{NewRun, RunUpdate, keys};
        let s = crate::Store::open_in_memory().unwrap();
        for real in [680_300_544u64, 690_000_000, 700_000_000] {
            let r = run(0, real);
            let id = s
                .start_run(&NewRun {
                    model_id: None,
                    profile_id: None,
                    model_path: "m.gguf".into(),
                    command_line: String::new(),
                    params: serde_json::json!({}),
                    estimate: r.estimate.clone(),
                    engine_version: None,
                })
                .unwrap();
            s.update_run(
                id,
                &RunUpdate {
                    measured: r.measured.clone(),
                    proc_vram: Some(real),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let (a, st) = assumptions_for(Some(&s), Backend::Vulkan);
        assert!(st.enabled && st.applied.is_some());
        assert_eq!(st.recent.len(), 3);
        assert_eq!(a.gpu_backend_overhead, st.stats[0].median_overhead);
        s.set_setting(keys::CALIBRATION, "off").unwrap();
        let (a, st) = assumptions_for(Some(&s), Backend::Vulkan);
        assert!(!st.enabled && st.applied.is_none());
        assert_eq!(a.gpu_backend_overhead, 160 * MIB);
        let (_, st) = assumptions_for(None, Backend::Vulkan);
        assert!(st.stats.is_empty());
    }
}
