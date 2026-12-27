//! Monitorización de un llama-server en marcha: memoria del proceso,
//! velocidad (de `/metrics`) y una prueba de velocidad reproducible.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Contadores de `/metrics` (formato Prometheus, con `--metrics`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Counters {
    pub prompt_tokens: f64,
    pub prompt_seconds: f64,
    pub gen_tokens: f64,
    pub gen_seconds: f64,
    pub requests_processing: f64,
}

pub fn parse_prometheus(text: &str) -> HashMap<String, f64> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let (k, v) = l.rsplit_once(' ')?;
            let k = k.split('{').next()?.trim();
            Some((
                k.trim_start_matches("llamacpp:").to_string(),
                v.trim().parse().ok()?,
            ))
        })
        .collect()
}

impl Counters {
    pub fn from_text(text: &str) -> Option<Self> {
        let m = parse_prometheus(text);
        let g = |k: &str| m.get(k).copied();
        Some(Counters {
            prompt_tokens: g("prompt_tokens_total")?,
            prompt_seconds: g("prompt_seconds_total").unwrap_or(0.0),
            gen_tokens: g("tokens_predicted_total")?,
            gen_seconds: g("tokens_predicted_seconds_total").unwrap_or(0.0),
            requests_processing: g("requests_processing").unwrap_or(0.0),
        })
    }

    /// Velocidades en el intervalo desde `prev` (tok/s), si hubo trabajo.
    pub fn rates_since(&self, prev: &Counters) -> (Option<f64>, Option<f64>) {
        let rate = |dt: f64, ds: f64| (dt > 0.0 && ds > 0.0).then_some(dt / ds);
        (
            rate(
                self.prompt_tokens - prev.prompt_tokens,
                self.prompt_seconds - prev.prompt_seconds,
            ),
            rate(
                self.gen_tokens - prev.gen_tokens,
                self.gen_seconds - prev.gen_seconds,
            ),
        )
    }

    /// Medias desde el arranque.
    pub fn averages(&self) -> (Option<f64>, Option<f64>) {
        self.rates_since(&Counters::default())
    }
}

pub async fn fetch_counters(client: &reqwest::Client, base_url: &str) -> Option<Counters> {
    let r = client
        .get(format!("{base_url}/metrics"))
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    Counters::from_text(&r.text().await.ok()?)
}

/// Estado de un slot según `/slots`: los contadores de `/metrics` solo se
/// actualizan al terminar cada petición; `n_decoded` avanza mientras genera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlotState {
    pub id: u64,
    pub task: i64,
    pub processing: bool,
    pub decoded: u64,
}

pub fn parse_slots(v: &serde_json::Value) -> Option<Vec<SlotState>> {
    v.as_array()?
        .iter()
        .map(|s| {
            Some(SlotState {
                id: s.get("id")?.as_u64()?,
                task: s.get("id_task").and_then(|t| t.as_i64()).unwrap_or(-1),
                processing: s
                    .get("is_processing")
                    .and_then(|p| p.as_bool())
                    .unwrap_or(false),
                decoded: s
                    .pointer("/next_token/0/n_decoded")
                    .and_then(|n| n.as_u64())
                    .unwrap_or(0),
            })
        })
        .collect()
}

pub async fn fetch_slots(client: &reqwest::Client, base_url: &str) -> Option<Vec<SlotState>> {
    let r = client
        .get(format!("{base_url}/slots"))
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    parse_slots(&r.json().await.ok()?)
}

/// Tokens generados entre dos lecturas de `/slots`. Si el slot cambió de
/// tarea, cuenta lo que lleva la nueva.
pub fn decoded_since(now: &[SlotState], prev: &[SlotState]) -> u64 {
    now.iter()
        .filter(|s| s.processing)
        .map(|s| match prev.iter().find(|p| p.id == s.id) {
            Some(p) if p.task == s.task => s.decoded.saturating_sub(p.decoded),
            _ => s.decoded,
        })
        .sum()
}

/// Un punto de la gráfica del motor.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Sample {
    /// Segundos desde el arranque.
    pub t: f64,
    /// Memoria física del proceso (working set).
    pub ram: Option<u64>,
    /// VRAM dedicada del proceso.
    pub vram: Option<u64>,
    pub prompt_tps: Option<f64>,
    pub gen_tps: Option<f64>,
    pub busy: bool,
}

/// RAM física (working set) de un proceso.
pub fn process_ram(pid: u32) -> Option<u64> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let mut sys = System::new().ok()?;
    let pid = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        false,
        ProcessRefreshKind::nothing().with_memory(),
    );
    sys.process(pid).map(|p| p.memory())
}

/// Resultado de la prueba de velocidad.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Bench {
    pub prompt_tokens: u64,
    pub prompt_tps: f64,
    pub gen_tokens: u64,
    pub gen_tps: f64,
}

#[derive(Deserialize)]
struct Timings {
    prompt_n: u64,
    prompt_per_second: f64,
    predicted_n: u64,
    predicted_per_second: f64,
}

/// Texto fijo para que las medidas sean comparables entre versiones.
fn bench_prompt() -> String {
    let p = "En un lugar de la memoria del ordenador, los pesos del modelo esperan a la siguiente \
             multiplicación de matrices mientras la caché de claves y valores crece con cada token. ";
    p.repeat(12)
}

/// Prueba de velocidad: ~450 tokens de prompt (sin caché) y 128 generados (en streaming, para ver el avance).
pub async fn quick_bench(client: &reqwest::Client, base_url: &str) -> Result<Bench, String> {
    quick_bench_live(client, base_url, |_| {}).await
}

/// Avance de la prueba de velocidad mientras genera.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BenchProgress {
    /// `prompt` (procesando el prompt) o `gen` (generando).
    pub phase: String,
    /// Tokens generados hasta ahora.
    pub tokens: u64,
    /// Tokens que pide la prueba.
    pub total: u64,
    /// tok/s de generación desde el primer token (None hasta tener 2).
    pub tps: Option<f64>,
}

/// Tokens que genera la prueba.
pub const BENCH_TOKENS: u64 = 128;

/// Como [`quick_bench`], pero en streaming: llama a `progress` con cada token.
/// El resultado final sale de los `timings` de llama-server (los mismos que sin
/// streaming).
pub async fn quick_bench_live(
    client: &reqwest::Client,
    base_url: &str,
    mut progress: impl FnMut(BenchProgress),
) -> Result<Bench, String> {
    progress(BenchProgress {
        phase: "prompt".into(),
        tokens: 0,
        total: BENCH_TOKENS,
        tps: None,
    });
    // Calentamiento con el mismo prompt: la primera pasada de un lote grande
    // compila shaders y reserva memoria en el driver, y daría un prefill
    // hasta 20 veces más lento.
    let _ = client
        .post(format!("{base_url}/completion"))
        .timeout(Duration::from_secs(120))
        .json(
            &serde_json::json!({ "prompt": bench_prompt(), "n_predict": 1, "cache_prompt": false }),
        )
        .send()
        .await;
    let body = serde_json::json!({
        "prompt": bench_prompt(),
        "n_predict": BENCH_TOKENS,
        "temperature": 0.0,
        "cache_prompt": false,
        "ignore_eos": true,
        "stream": true,
    });
    let mut r = client
        .post(format!("{base_url}/completion"))
        .timeout(Duration::from_secs(300))
        .json(&body)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("llama-server respondió {}", r.status()));
    }
    #[derive(Deserialize)]
    struct Chunk {
        #[serde(default)]
        stop: bool,
        timings: Option<Timings>,
    }
    let mut buf = Vec::<u8>::new();
    let mut tokens = 0u64;
    let mut first: Option<std::time::Instant> = None;
    let mut last_emit = std::time::Instant::now();
    let mut timings = None;
    'read: while let Some(c) = r.chunk().await.map_err(|e| e.to_string())? {
        buf.extend_from_slice(&c);
        while let Some(i) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=i).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim().strip_prefix("data:") else {
                continue;
            };
            let Ok(ch) = serde_json::from_str::<Chunk>(data.trim()) else {
                continue;
            };
            if ch.stop {
                timings = ch.timings;
                break 'read;
            }
            tokens += 1;
            let now = std::time::Instant::now();
            let t0 = *first.get_or_insert(now);
            // Como mucho ~12 avisos por segundo.
            if tokens == 1 || now.duration_since(last_emit) >= Duration::from_millis(80) {
                last_emit = now;
                let secs = now.duration_since(t0).as_secs_f64();
                let tps = (tokens > 1 && secs > 0.0).then(|| (tokens - 1) as f64 / secs);
                progress(BenchProgress {
                    phase: "gen".into(),
                    tokens,
                    total: BENCH_TOKENS,
                    tps,
                });
            }
        }
    }
    let t = timings.ok_or("llama-server no devolvió las medidas (timings)")?;
    progress(BenchProgress {
        phase: "gen".into(),
        tokens: t.predicted_n,
        total: BENCH_TOKENS,
        tps: Some(t.predicted_per_second),
    });
    Ok(Bench {
        prompt_tokens: t.prompt_n,
        prompt_tps: t.prompt_per_second,
        gen_tokens: t.predicted_n,
        gen_tps: t.predicted_per_second,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "# HELP x\n# TYPE llamacpp:prompt_tokens_total counter\nllamacpp:prompt_tokens_total 241\n\
llamacpp:prompt_seconds_total 0.054012\nllamacpp:tokens_predicted_total 64\n\
llamacpp:tokens_predicted_seconds_total 0.364514\nllamacpp:requests_processing 1\n";

    #[test]
    fn parses_counters_and_rates() {
        let c = Counters::from_text(TEXT).unwrap();
        assert_eq!(c.prompt_tokens, 241.0);
        assert_eq!(c.requests_processing, 1.0);
        let (p, g) = c.averages();
        assert!((p.unwrap() - 4462.0).abs() < 1.0);
        assert!((g.unwrap() - 175.6).abs() < 0.5);
        assert_eq!(c.rates_since(&c), (None, None));
        assert!(Counters::from_text("nada").is_none());
    }

    #[test]
    fn slots_decoded() {
        let v = serde_json::json!([
            {"id": 0, "id_task": 7, "is_processing": true, "next_token": [{"n_decoded": 571}]},
            {"id": 1, "id_task": -1, "is_processing": false, "next_token": [{"n_decoded": 0}]}
        ]);
        let a = parse_slots(&v).unwrap();
        let mut b = a.clone();
        b[0].decoded = 894;
        assert_eq!(decoded_since(&b, &a), 323);
        b[0].task = 8;
        b[0].decoded = 40;
        assert_eq!(decoded_since(&b, &a), 40);
        b[0].processing = false;
        assert_eq!(decoded_since(&b, &a), 0);
    }

    #[test]
    fn own_process_ram() {
        assert!(process_ram(std::process::id()).unwrap() > 1 << 20);
    }
}
