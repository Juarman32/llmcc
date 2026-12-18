//! Recomendación de cuantización: la de más calidad que cabe con holgura con
//! el contexto elegido, sin pasar de 8 bits (por encima la mejora es mínima y
//! el tamaño se dobla).

use serde::{Deserialize, Serialize};

use crate::estimate::Verdict;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub quant: String,
    pub size: u64,
    pub verdict: Verdict,
    /// Cabe entera en la GPU (sin capas en la CPU). Por defecto, sí.
    #[serde(default = "yes")]
    pub full_gpu: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Recommendation {
    pub quant: String,
    pub reason: String,
}

/// Bits por peso aproximados según el nombre de la cuantización.
pub fn bits_per_weight(quant: &str) -> Option<f32> {
    let q = quant.to_ascii_uppercase();
    let q = q.trim_start_matches("UD-");
    let b = match q {
        _ if q.starts_with("F32") => 32.0,
        _ if q.starts_with("F16") || q.starts_with("BF16") || q.starts_with("FP16") => 16.0,
        _ if q.starts_with("Q8") || q.starts_with("FP8") => 8.5,
        _ if q.starts_with("Q6") => 6.6,
        _ if q.starts_with("Q5") => 5.5,
        _ if q.starts_with("IQ4") => 4.3,
        _ if q.starts_with("Q4") => 4.6,
        _ if q.starts_with("MXFP4") || q.starts_with("NVFP4") => 4.25,
        _ if q.starts_with("IQ3") => 3.3,
        _ if q.starts_with("Q3") => 3.9,
        _ if q.starts_with("IQ2") => 2.4,
        _ if q.starts_with("Q2") => 2.9,
        _ if q.starts_with("IQ1") || q.starts_with("TQ1") => 1.8,
        _ => return None,
    };
    Some(b)
}

fn rank(c: &Candidate) -> (u32, u64) {
    // Calidad por bits (topada en 8,5) y, a igualdad, el archivo más grande.
    let b = bits_per_weight(&c.quant).unwrap_or(0.0).min(8.5);
    ((b * 100.0) as u32, c.size)
}

pub fn recommend(cands: &[Candidate], ctx_label: &str) -> Option<Recommendation> {
    let by = |ok: &dyn Fn(&Candidate) -> bool| {
        cands
            .iter()
            .filter(|c| ok(c) && bits_per_weight(&c.quant).is_some_and(|b| b <= 8.5))
            .max_by_key(|c| rank(c))
    };
    // Mejor entera en la GPU que una de más calidad con capas en la CPU:
    // la diferencia de velocidad pesa más que un escalón de cuantización.
    if let Some(best) = by(&|c| c.verdict == Verdict::Comfortable && c.full_gpu)
        && let Some(partial) = by(&|c| c.verdict == Verdict::Comfortable && !c.full_gpu)
            .filter(|p| rank(p) > rank(best))
    {
        return Some(Recommendation {
            quant: best.quant.clone(),
            reason: format!(
                "Es la de más calidad que cabe entera en la GPU con {ctx_label} de contexto; {} también cabe, pero con capas en la CPU y bastante más lenta.",
                partial.quant
            ),
        });
    }
    let next_up = |best: &Candidate| {
        cands
            .iter()
            .filter(|c| rank(c) > rank(best) && bits_per_weight(&c.quant).is_some_and(|b| b <= 8.5))
            .min_by_key(|c| rank(c))
    };
    if let Some(best) = by(&|c| c.verdict == Verdict::Comfortable) {
        let why = match next_up(best) {
            Some(n) => format!(
                "Es la de más calidad que cabe con holgura con {ctx_label} de contexto; {} ya {}.",
                n.quant,
                match n.verdict {
                    Verdict::Tight => "quedaría justa",
                    Verdict::NeedsFocus => "obligaría a cerrar aplicaciones",
                    Verdict::VramOverflow => "no cabría en la VRAM",
                    _ => "no cabría",
                }
            ),
            None => format!(
                "Cabe con holgura con {ctx_label} de contexto y no hay ninguna de más calidad hasta 8 bits (por encima la mejora es mínima y el tamaño se dobla)."
            ),
        };
        return Some(Recommendation {
            quant: best.quant.clone(),
            reason: why,
        });
    }
    if let Some(best) = by(&|c| c.verdict == Verdict::Tight) {
        return Some(Recommendation {
            quant: best.quant.clone(),
            reason: format!(
                "Ninguna cabe con holgura con {ctx_label}; esta es la mejor que cabe, aunque justa. Con menos contexto habría más margen."
            ),
        });
    }
    None
}

/// Calidad cualitativa frente al modelo original según los bits por peso.
pub fn quality_label(bits: f32) -> &'static str {
    match bits {
        b if b >= 7.5 => "casi idéntica al original",
        b if b >= 5.5 => "muy buena",
        b if b >= 4.4 => "buena",
        b if b >= 3.5 => "aceptable",
        b if b >= 2.6 => "baja",
        _ => "muy baja",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Verdict::*;

    fn c(q: &str, gib: u64, v: Verdict) -> Candidate {
        Candidate {
            quant: q.into(),
            size: gib << 30,
            verdict: v,
            full_gpu: true,
        }
    }

    #[test]
    fn prefers_full_gpu_over_a_better_quant_split_with_cpu() {
        let mut q6 = c("Q6_K", 11, Comfortable);
        q6.full_gpu = false;
        let r = recommend(&[c("Q4_K_M", 8, Comfortable), q6.clone()], "8K").unwrap();
        assert_eq!(r.quant, "Q4_K_M");
        assert!(r.reason.contains("Q6_K también cabe"), "{}", r.reason);
        // Si ninguna cabe entera, la de más calidad.
        let mut q4 = c("Q4_K_M", 8, Comfortable);
        q4.full_gpu = false;
        assert_eq!(recommend(&[q4, q6], "8K").unwrap().quant, "Q6_K");
    }

    #[test]
    fn picks_best_comfortable_and_explains_the_next() {
        let r = recommend(
            &[
                c("Q2_K", 3, Comfortable),
                c("Q4_K_M", 5, Comfortable),
                c("Q5_K_M", 6, Tight),
                c("Q8_0", 9, VramOverflow),
            ],
            "8K",
        )
        .unwrap();
        assert_eq!(r.quant, "Q4_K_M");
        assert!(
            r.reason.contains("Q5_K_M ya quedaría justa"),
            "{}",
            r.reason
        );
    }

    #[test]
    fn caps_at_eight_bits() {
        let r = recommend(
            &[c("Q8_0", 1, Comfortable), c("BF16", 2, Comfortable)],
            "4K",
        )
        .unwrap();
        assert_eq!(r.quant, "Q8_0");
        assert!(r.reason.contains("8 bits"));
    }

    #[test]
    fn tight_fallback_and_none() {
        assert_eq!(
            recommend(&[c("Q4_K_M", 5, Tight), c("Q2_K", 3, Tight)], "8K")
                .unwrap()
                .quant,
            "Q4_K_M"
        );
        assert!(recommend(&[c("Q4_K_M", 5, NotRecommended)], "8K").is_none());
    }

    #[test]
    fn unsloth_names() {
        assert_eq!(bits_per_weight("UD-Q4_K_XL"), Some(4.6));
        assert_eq!(bits_per_weight("IQ2_XXS"), Some(2.4));
        assert_eq!(bits_per_weight("raro.gguf"), None);
    }
}
