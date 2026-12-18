//! Tipos de tensor de ggml y su tamaño en bytes.
//!
//! Los valores (`type_size`, `block_size`) replican `ggml_type_traits` de
//! ggml/src/ggml.c. Si llama.cpp añade un tipo nuevo, el lector lo marca como
//! `Unknown` y el estimador baja la confianza en vez de fallar.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GgmlType {
    F32,
    F16,
    Q4_0,
    Q4_1,
    Q5_0,
    Q5_1,
    Q8_0,
    Q8_1,
    Q2K,
    Q3K,
    Q4K,
    Q5K,
    Q6K,
    Q8K,
    Iq2Xxs,
    Iq2Xs,
    Iq3Xxs,
    Iq1S,
    Iq4Nl,
    Iq3S,
    Iq2S,
    Iq4Xs,
    I8,
    I16,
    I32,
    I64,
    F64,
    Iq1M,
    Bf16,
    Tq1_0,
    Tq2_0,
    Mxfp4,
    /// NVFP4: bloques de 64 con 4 escalas E4M3 (4,5 bits por peso).
    Nvfp4,
    /// FP8 E4M3 (1 byte por elemento): solo como tipo de caché KV.
    F8E4m3,
    Unknown(u32),
}

impl GgmlType {
    pub fn from_id(id: u32) -> Self {
        use GgmlType::*;
        match id {
            0 => F32,
            1 => F16,
            2 => Q4_0,
            3 => Q4_1,
            6 => Q5_0,
            7 => Q5_1,
            8 => Q8_0,
            9 => Q8_1,
            10 => Q2K,
            11 => Q3K,
            12 => Q4K,
            13 => Q5K,
            14 => Q6K,
            15 => Q8K,
            16 => Iq2Xxs,
            17 => Iq2Xs,
            18 => Iq3Xxs,
            19 => Iq1S,
            20 => Iq4Nl,
            21 => Iq3S,
            22 => Iq2S,
            23 => Iq4Xs,
            24 => I8,
            25 => I16,
            26 => I32,
            27 => I64,
            28 => F64,
            29 => Iq1M,
            30 => Bf16,
            34 => Tq1_0,
            35 => Tq2_0,
            39 => Mxfp4,
            40 => Nvfp4,
            other => Unknown(other),
        }
    }

    /// (bytes por bloque, elementos por bloque). `None` si el tipo es desconocido.
    pub fn block_layout(self) -> Option<(u64, u64)> {
        use GgmlType::*;
        Some(match self {
            F32 => (4, 1),
            F16 | Bf16 => (2, 1),
            Q4_0 => (18, 32),
            Q4_1 => (20, 32),
            Q5_0 => (22, 32),
            Q5_1 => (24, 32),
            Q8_0 => (34, 32),
            Q8_1 => (36, 32),
            Q2K => (84, 256),
            Q3K => (110, 256),
            Q4K => (144, 256),
            Q5K => (176, 256),
            Q6K => (210, 256),
            Q8K => (292, 256),
            Iq2Xxs => (66, 256),
            Iq2Xs => (74, 256),
            Iq3Xxs => (98, 256),
            Iq1S => (50, 256),
            Iq4Nl => (18, 32),
            Iq3S => (110, 256),
            Iq2S => (82, 256),
            Iq4Xs => (136, 256),
            I8 => (1, 1),
            I16 => (2, 1),
            I32 => (4, 1),
            I64 | F64 => (8, 1),
            Iq1M => (56, 256),
            Tq1_0 => (54, 256),
            Tq2_0 => (66, 256),
            Mxfp4 => (17, 32),
            Nvfp4 => (36, 64),
            F8E4m3 => (1, 1),
            Unknown(_) => return None,
        })
    }

    /// Bytes medios por elemento (puede ser fraccionario en tipos cuantizados).
    pub fn bytes_per_element(self) -> Option<f64> {
        self.block_layout().map(|(b, n)| b as f64 / n as f64)
    }

    /// Bytes que ocupan `n_elements` elementos de este tipo.
    pub fn bytes_for(self, n_elements: u64) -> Option<u64> {
        self.block_layout().map(|(b, n)| n_elements.div_ceil(n) * b)
    }
}

/// Tipos admitidos por `--cache-type-k` / `--cache-type-v` en llama-server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CacheType {
    F32,
    #[default]
    F16,
    Bf16,
    Q8_0,
    Q4_0,
    Q4_1,
    // `lowercase` daría «iq4nl»; llama.cpp y la interfaz usan «iq4_nl».
    #[serde(rename = "iq4_nl", alias = "iq4nl")]
    Iq4Nl,
    Q5_0,
    Q5_1,
    /// FP8; llama.cpp b13019 lo acepta en CUDA, no en Vulkan.
    #[serde(rename = "f8_e4m3")]
    F8E4m3,
}

impl CacheType {
    pub fn as_arg(self) -> &'static str {
        match self {
            CacheType::F32 => "f32",
            CacheType::F16 => "f16",
            CacheType::Bf16 => "bf16",
            CacheType::Q8_0 => "q8_0",
            CacheType::Q4_0 => "q4_0",
            CacheType::Q4_1 => "q4_1",
            CacheType::Iq4Nl => "iq4_nl",
            CacheType::Q5_0 => "q5_0",
            CacheType::Q5_1 => "q5_1",
            CacheType::F8E4m3 => "f8_e4m3",
        }
    }

    pub fn ggml_type(self) -> GgmlType {
        match self {
            CacheType::F32 => GgmlType::F32,
            CacheType::F16 => GgmlType::F16,
            CacheType::Bf16 => GgmlType::Bf16,
            CacheType::Q8_0 => GgmlType::Q8_0,
            CacheType::Q4_0 => GgmlType::Q4_0,
            CacheType::Q4_1 => GgmlType::Q4_1,
            CacheType::Iq4Nl => GgmlType::Iq4Nl,
            CacheType::Q5_0 => GgmlType::Q5_0,
            CacheType::Q5_1 => GgmlType::Q5_1,
            CacheType::F8E4m3 => GgmlType::F8E4m3,
        }
    }

    pub fn is_quantized(self) -> bool {
        !matches!(self, CacheType::F32 | CacheType::F16 | CacheType::Bf16)
    }
}

impl std::str::FromStr for CacheType {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "f32" => CacheType::F32,
            "f16" => CacheType::F16,
            "bf16" => CacheType::Bf16,
            "q8_0" => CacheType::Q8_0,
            "q4_0" => CacheType::Q4_0,
            "q4_1" => CacheType::Q4_1,
            "iq4_nl" => CacheType::Iq4Nl,
            "q5_0" => CacheType::Q5_0,
            "q5_1" => CacheType::Q5_1,
            "f8_e4m3" => CacheType::F8E4m3,
            other => return Err(format!("tipo de caché no admitido: {other}")),
        })
    }
}

/// Nombre legible de `general.file_type` (enum `llama_ftype`).
pub fn file_type_name(ftype: u32) -> Option<&'static str> {
    Some(match ftype {
        0 => "F32",
        1 => "F16",
        2 => "Q4_0",
        3 => "Q4_1",
        7 => "Q8_0",
        8 => "Q5_0",
        9 => "Q5_1",
        10 => "Q2_K",
        11 => "Q3_K_S",
        12 => "Q3_K_M",
        13 => "Q3_K_L",
        14 => "Q4_K_S",
        15 => "Q4_K_M",
        16 => "Q5_K_S",
        17 => "Q5_K_M",
        18 => "Q6_K",
        19 => "IQ2_XXS",
        20 => "IQ2_XS",
        21 => "Q2_K_S",
        22 => "IQ3_XS",
        23 => "IQ3_XXS",
        24 => "IQ1_S",
        25 => "IQ4_NL",
        26 => "IQ3_S",
        27 => "IQ3_M",
        28 => "IQ2_S",
        29 => "IQ2_M",
        30 => "IQ4_XS",
        31 => "IQ1_M",
        32 => "BF16",
        36 => "TQ1_0",
        37 => "TQ2_0",
        38 => "MXFP4_MOE",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_types_use_llama_cpp_names() {
        for t in [
            "f32", "f16", "bf16", "q8_0", "q4_0", "q4_1", "iq4_nl", "q5_0", "q5_1", "f8_e4m3",
        ] {
            let c: CacheType = serde_json::from_str(&format!("\"{t}\"")).unwrap();
            assert_eq!(c.as_arg(), t);
            assert_eq!(serde_json::to_string(&c).unwrap(), format!("\"{t}\""));
            assert_eq!(t.parse::<CacheType>().unwrap(), c);
        }
        assert_eq!(CacheType::F8E4m3.ggml_type().bytes_per_element(), Some(1.0));
    }

    #[test]
    fn q4k_block_is_4_5_bits() {
        let bpe = GgmlType::Q4K.bytes_per_element().unwrap();
        assert!((bpe * 8.0 - 4.5).abs() < 1e-9);
    }

    #[test]
    fn q8_0_kv_cache_size() {
        // 128 elementos q8_0 = 4 bloques de 34 bytes
        assert_eq!(GgmlType::Q8_0.bytes_for(128), Some(136));
    }

    #[test]
    fn nvfp4_is_4_5_bits() {
        // Medido con Inkling-2-Mini: 20 tensores tipo 40 ocupan 0,5625 B/peso
        // en el reparto que hace llama.cpp (b13007).
        assert_eq!(GgmlType::from_id(40), GgmlType::Nvfp4);
        assert_eq!(GgmlType::Nvfp4.bytes_for(64), Some(36));
    }

    #[test]
    fn unknown_type_is_none() {
        assert_eq!(GgmlType::from_id(999).block_layout(), None);
    }
}
