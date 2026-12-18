//! Lector de metadatos GGUF (v2 y v3).
//!
//! Solo lee la cabecera, los pares clave/valor y la tabla de tensores: nunca
//! carga los pesos. Un GGUF de 40 GB se inspecciona en milisegundos.
//!
//! El archivo se trata como entrada no confiable: se limitan longitudes y
//! cantidades para que un archivo corrupto no provoque reservas gigantes.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::ggml::{GgmlType, file_type_name};

const MAGIC: &[u8; 4] = b"GGUF";
const MAX_STRING: u64 = 64 * 1024 * 1024;
const MAX_COUNT: u64 = 1 << 24;
/// Los arreglos con más elementos (p. ej. el vocabulario) no se guardan; solo su longitud.
const MAX_STORED_ARRAY: u64 = 8192;

#[derive(Debug, thiserror::Error)]
pub enum GgufError {
    #[error("E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("no es un archivo GGUF (firma incorrecta)")]
    BadMagic,
    #[error("versión de GGUF no soportada: {0}")]
    UnsupportedVersion(u32),
    #[error("archivo GGUF corrupto o no soportado: {0}")]
    Corrupt(String),
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(untagged)]
pub enum MetaValue {
    U64(u64),
    I64(i64),
    F64(f64),
    Bool(bool),
    String(String),
    Array(MetaArray),
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MetaArray {
    pub len: u64,
    /// Vacío si el arreglo era demasiado grande para guardarlo.
    pub values: Vec<MetaValue>,
    pub truncated: bool,
}

impl MetaValue {
    pub fn as_u64(&self) -> Option<u64> {
        match *self {
            MetaValue::U64(v) => Some(v),
            MetaValue::I64(v) if v >= 0 => Some(v as u64),
            MetaValue::F64(v) if v >= 0.0 && v.fract() == 0.0 => Some(v as u64),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            MetaValue::U64(v) => Some(v as f64),
            MetaValue::I64(v) => Some(v as f64),
            MetaValue::F64(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            MetaValue::String(s) => Some(s),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TensorInfo {
    pub name: String,
    pub dims: Vec<u64>,
    pub ggml_type: GgmlType,
    pub n_elements: u64,
    /// `None` si el tipo de tensor es desconocido para esta versión de LLMCC.
    pub n_bytes: Option<u64>,
}

/// Contenido crudo de un archivo GGUF.
#[derive(Debug, Clone, Serialize)]
pub struct GgufFile {
    pub version: u32,
    pub metadata: BTreeMap<String, MetaValue>,
    pub tensors: Vec<TensorInfo>,
}

impl GgufFile {
    pub fn read(path: &Path) -> Result<Self, GgufError> {
        let f = File::open(path)?;
        let mut r = Reader {
            inner: BufReader::with_capacity(1 << 16, f),
        };
        r.parse()
    }

    /// Lee la cabecera desde los primeros bytes del archivo (por ejemplo, un
    /// rango HTTP). Si faltan bytes devuelve `Io(UnexpectedEof)`: pide más.
    pub fn from_prefix(bytes: &[u8]) -> Result<Self, GgufError> {
        let mut r = Reader { inner: bytes };
        r.parse()
    }

    pub fn get(&self, key: &str) -> Option<&MetaValue> {
        self.metadata.get(key)
    }
}

/// ¿El error indica que la cabecera está cortada (hacen falta más bytes)?
pub fn is_truncated(e: &GgufError) -> bool {
    matches!(e, GgufError::Io(io) if io.kind() == std::io::ErrorKind::UnexpectedEof)
}

/// Monta [`ModelInfo`] a partir de cabeceras ya leídas (una por parte), sin
/// tocar el disco. `names` y `total_size` describen los archivos remotos.
pub fn model_from_headers(
    mut parts: Vec<GgufFile>,
    names: Vec<PathBuf>,
    total_size: u64,
) -> Option<ModelInfo> {
    if parts.is_empty() {
        return None;
    }
    let first = parts.remove(0);
    let mut tensors = first.tensors.clone();
    for p in parts {
        tensors.extend(p.tensors);
    }
    Some(build_info(first, tensors, names, total_size, vec![]))
}

struct Reader<R: Read> {
    inner: R,
}

impl<R: Read> Reader<R> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], GgufError> {
        let mut b = [0u8; N];
        self.inner.read_exact(&mut b)?;
        Ok(b)
    }
    fn u32(&mut self) -> Result<u32, GgufError> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    fn u64(&mut self) -> Result<u64, GgufError> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }
    fn count(&mut self, what: &str) -> Result<u64, GgufError> {
        let n = self.u64()?;
        if n > MAX_COUNT {
            return Err(GgufError::Corrupt(format!("{what} excesivo: {n}")));
        }
        Ok(n)
    }
    fn string(&mut self) -> Result<String, GgufError> {
        let len = self.u64()?;
        if len > MAX_STRING {
            return Err(GgufError::Corrupt(format!("cadena de {len} bytes")));
        }
        let mut buf = vec![0u8; len as usize];
        self.inner.read_exact(&mut buf)?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }
    fn skip(&mut self, n: u64) -> Result<(), GgufError> {
        let copied = std::io::copy(&mut (&mut self.inner).take(n), &mut std::io::sink())?;
        if copied != n {
            return Err(GgufError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "fin de archivo inesperado",
            )));
        }
        Ok(())
    }

    fn value(&mut self, ty: u32, depth: u32) -> Result<MetaValue, GgufError> {
        Ok(match ty {
            0 => MetaValue::U64(self.bytes::<1>()?[0] as u64),
            1 => MetaValue::I64(self.bytes::<1>()?[0] as i8 as i64),
            2 => MetaValue::U64(u16::from_le_bytes(self.bytes()?) as u64),
            3 => MetaValue::I64(i16::from_le_bytes(self.bytes()?) as i64),
            4 => MetaValue::U64(self.u32()? as u64),
            5 => MetaValue::I64(i32::from_le_bytes(self.bytes()?) as i64),
            6 => MetaValue::F64(f32::from_le_bytes(self.bytes()?) as f64),
            7 => MetaValue::Bool(self.bytes::<1>()?[0] != 0),
            8 => MetaValue::String(self.string()?),
            9 => {
                if depth > 2 {
                    return Err(GgufError::Corrupt(
                        "arreglos anidados demasiado profundos".into(),
                    ));
                }
                let elem_ty = self.u32()?;
                let len = self.count("arreglo")?;
                if len > MAX_STORED_ARRAY {
                    self.skip_values(elem_ty, len)?;
                    MetaValue::Array(MetaArray {
                        len,
                        values: vec![],
                        truncated: true,
                    })
                } else {
                    let mut values = Vec::with_capacity(len as usize);
                    for _ in 0..len {
                        values.push(self.value(elem_ty, depth + 1)?);
                    }
                    MetaValue::Array(MetaArray {
                        len,
                        values,
                        truncated: false,
                    })
                }
            }
            10 => MetaValue::U64(self.u64()?),
            11 => MetaValue::I64(i64::from_le_bytes(self.bytes()?)),
            12 => MetaValue::F64(f64::from_le_bytes(self.bytes()?)),
            other => {
                return Err(GgufError::Corrupt(format!(
                    "tipo de valor desconocido {other}"
                )));
            }
        })
    }

    fn skip_values(&mut self, elem_ty: u32, len: u64) -> Result<(), GgufError> {
        let fixed = match elem_ty {
            0 | 1 | 7 => Some(1),
            2 | 3 => Some(2),
            4..=6 => Some(4),
            10..=12 => Some(8),
            _ => None,
        };
        match fixed {
            Some(sz) => self.skip(sz * len),
            None if elem_ty == 8 => {
                for _ in 0..len {
                    let l = self.u64()?;
                    if l > MAX_STRING {
                        return Err(GgufError::Corrupt("cadena enorme".into()));
                    }
                    self.skip(l)?;
                }
                Ok(())
            }
            None => Err(GgufError::Corrupt(format!(
                "no se puede saltar un arreglo de tipo {elem_ty}"
            ))),
        }
    }

    fn parse(&mut self) -> Result<GgufFile, GgufError> {
        if &self.bytes::<4>()? != MAGIC {
            return Err(GgufError::BadMagic);
        }
        let version = self.u32()?;
        if !(2..=3).contains(&version) {
            return Err(GgufError::UnsupportedVersion(version));
        }
        let n_tensors = self.count("número de tensores")?;
        let n_kv = self.count("número de metadatos")?;

        let mut metadata = BTreeMap::new();
        for _ in 0..n_kv {
            let key = self.string()?;
            let ty = self.u32()?;
            let v = self.value(ty, 0)?;
            metadata.insert(key, v);
        }

        let mut tensors = Vec::with_capacity(n_tensors.min(65536) as usize);
        for _ in 0..n_tensors {
            let name = self.string()?;
            let n_dims = self.u32()?;
            if n_dims > 8 {
                return Err(GgufError::Corrupt(format!(
                    "tensor {name} con {n_dims} dimensiones"
                )));
            }
            let dims: Vec<u64> = (0..n_dims).map(|_| self.u64()).collect::<Result<_, _>>()?;
            let ggml_type = GgmlType::from_id(self.u32()?);
            let _offset = self.u64()?;
            let n_elements = dims
                .iter()
                .try_fold(1u64, |acc, &d| acc.checked_mul(d))
                .ok_or_else(|| GgufError::Corrupt(format!("tensor {name} demasiado grande")))?;
            let n_bytes = ggml_type.bytes_for(n_elements);
            tensors.push(TensorInfo {
                name,
                dims,
                ggml_type,
                n_elements,
                n_bytes,
            });
        }
        Ok(GgufFile {
            version,
            metadata,
            tensors,
        })
    }
}

// ---------------------------------------------------------------------------
// Vista de alto nivel: lo que el estimador necesita saber del modelo.
// ---------------------------------------------------------------------------

/// Arquitecturas sin KV cache de atención (estado recurrente pequeño y fijo).
const RECURRENT_ARCHS: &[&str] = &["mamba", "mamba2", "rwkv6", "rwkv6qwen2", "rwkv7", "arwkv7"];

#[derive(Debug, Clone, Serialize, Default)]
pub struct ModelInfo {
    pub files: Vec<PathBuf>,
    pub file_size_bytes: u64,
    pub gguf_version: u32,
    pub architecture: String,
    pub name: Option<String>,
    pub quantization: Option<String>,
    pub n_params: u64,
    pub context_length: Option<u64>,
    pub n_layer: u32,
    pub n_embd: u64,
    pub n_vocab: Option<u64>,
    pub n_head: Vec<u64>,
    /// KV heads por capa (0 en capas sin atención de los modelos híbridos).
    pub n_head_kv: Vec<u64>,
    pub key_length: Option<u64>,
    pub value_length: Option<u64>,
    pub n_ff: Option<u64>,
    /// `expert_feed_forward_length` de los MoE.
    pub n_ff_expert: Option<u64>,
    pub sliding_window: Option<u64>,
    /// Patrón de ventana deslizante por capa (`true` = capa SWA), si se conoce.
    pub swa_layers: Option<Vec<bool>>,
    /// Dimensiones de cabeza propias de las capas SWA (Gemma 4: 256 frente a 512).
    pub key_length_swa: Option<u64>,
    pub value_length_swa: Option<u64>,
    /// Capas MTP / NextN al final del modelo (`nextn_predict_layers`). llama.cpp no
    /// las carga ni les reserva KV si no se activa la decodificación especulativa.
    pub nextn_layers: u32,
    /// Capas recurrentes (SSM, delta net, conv corta) de los modelos híbridos:
    /// no tienen KV cache sino un estado fijo por secuencia. `None` = ninguna.
    pub recurrent_layers: Option<Vec<bool>>,
    /// Bytes de estado recurrente (f32) por capa recurrente y por secuencia.
    pub recurrent_state_bytes: Option<u64>,
    /// `attention.compress_ratios`: capas que guardan además un KV comprimido 1:N.
    pub kv_compress_ratio: Vec<u64>,
    /// Veces que se ejecuta cada capa (modelos con bucle de capas): cada pasada
    /// tiene su propio KV. Vacío = 1.
    pub kv_repeats: Vec<u64>,
    /// Atención dispersa con indexador (DeepSeek DSA): buffer de puntuaciones extra.
    pub has_indexer: bool,
    pub expert_count: Option<u64>,
    pub expert_used_count: Option<u64>,
    /// Attention con KV comprimido (DeepSeek MLA).
    pub kv_lora_rank: Option<u64>,
    pub rope_dim: Option<u64>,
    pub recurrent: bool,
    pub has_chat_template: bool,
    /// La plantilla de chat admite herramientas (menciona `tools`).
    pub chat_template_tools: bool,
    pub has_output_tensor: bool,
    /// `rope.scaling.type` (`yarn`, `linear`…), si el GGUF lo trae.
    pub rope_scaling: Option<String>,
    pub rope_scaling_factor: Option<f64>,
    /// `rope.scaling.original_context_length`.
    pub rope_orig_ctx: Option<u64>,
    /// Muestreo recomendado por el autor (`general.sampling.*`: temp, top_k…).
    pub sampling: BTreeMap<String, f64>,
    /// Partes de un modelo dividido según `split.count` (1 si no está dividido).
    pub split_count: u32,
    /// Bytes de tensores en BF16 (Vulkan no siempre los sube a la GPU).
    pub bf16_bytes: u64,
    /// Tipo de `output.weight` (`BF16`, `Q6_K`…).
    pub output_type: Option<String>,
    pub weights: WeightBreakdown,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct WeightBreakdown {
    /// Bytes de cada bloque `blk.N.*` (sin expertos MoE).
    pub per_layer_dense: Vec<u64>,
    /// Bytes de los expertos MoE (`*_exps`) de cada capa.
    pub per_layer_experts: Vec<u64>,
    /// El tensor más grande de cada capa (expertos incluidos). Con capas en la
    /// CPU, llama.cpp copia los pesos a la GPU para procesar el prompt (op
    /// offload) y el buffer de cómputo crece en ese tamaño.
    #[serde(default)]
    pub per_layer_max_tensor: Vec<u64>,
    pub token_embd: u64,
    /// `output.weight` + `output_norm` y similares (va a GPU con ngl > n_layer).
    pub output: u64,
    /// Otros tensores fuera de capas (rope freqs, proyectores, etc.).
    pub other: u64,
    pub total: u64,
    pub unknown_tensor_types: usize,
}

impl ModelInfo {
    pub fn per_layer_total(&self, i: usize) -> u64 {
        self.weights.per_layer_dense.get(i).copied().unwrap_or(0)
            + self.weights.per_layer_experts.get(i).copied().unwrap_or(0)
    }
    pub fn is_moe(&self) -> bool {
        self.expert_count.unwrap_or(0) > 1
    }
    /// Capas que llama.cpp carga de verdad (sin las MTP/NextN).
    pub fn n_layer_loaded(&self) -> u32 {
        self.n_layer.saturating_sub(self.nextn_layers)
    }
    pub fn is_recurrent_layer(&self, i: usize) -> bool {
        self.recurrent_layers
            .as_ref()
            .is_some_and(|v| v.get(i).copied().unwrap_or(false))
    }
    /// (capas de atención, capas recurrentes) entre las que se cargan.
    /// Capas que llama.cpp cuenta de más en un modelo con bucle de capas
    /// (Inkling: 24 en el GGUF, 48 para llama.cpp porque 12 se repiten 3 veces).
    pub fn loop_extra_layers(&self) -> u32 {
        self.kv_repeats
            .iter()
            .map(|r| r.saturating_sub(1) as u32)
            .sum()
    }
    /// `-ngl` que hay que pasar a llama.cpp para el reparto que estima LLMCC
    /// (`ngl` en capas del GGUF + 1 de salida). Todo en GPU → 999. Con bucle de
    /// capas, llama.cpp numera las repeticiones como capas sin pesos propios: con
    /// `-ngl 25` en Inkling solo subía la salida y el modelo entero se quedaba en
    /// la RAM (y el cómputo pasaba de 0,8 a 5,7 GB por copiar expertos a la GPU).
    pub fn llama_ngl(&self, ngl: u32) -> u32 {
        if ngl > self.n_layer {
            999
        } else if ngl == 0 {
            0
        } else {
            ngl + self.loop_extra_layers()
        }
    }
    /// Proyector multimodal (`mmproj`): acompaña a un modelo, no se lanza solo.
    pub fn is_projector(&self) -> bool {
        matches!(self.architecture.as_str(), "clip" | "mtmd")
    }
    pub fn layer_kinds(&self) -> (u32, u32) {
        let n = self.n_layer_loaded() as usize;
        let rec = (0..n).filter(|&i| self.is_recurrent_layer(i)).count() as u32;
        (n as u32 - rec, rec)
    }
}

/// Lee un modelo GGUF; si es la primera parte de un modelo dividido
/// (`-00001-of-0000N.gguf`) lee también el resto de partes.
pub fn read_model(path: &Path) -> Result<ModelInfo, GgufError> {
    let first = GgufFile::read(path)?;
    // Si se abre la parte 2, 3…, se lee el modelo desde la primera (como llama.cpp exige).
    let split_no = first
        .get("split.no")
        .and_then(MetaValue::as_u64)
        .unwrap_or(0);
    let split_n = first
        .get("split.count")
        .and_then(MetaValue::as_u64)
        .unwrap_or(1);
    if split_no > 0 && split_n > 1 {
        if let Some(first_path) = split_siblings(path, split_n).and_then(|v| v.into_iter().next())
            && first_path.exists()
        {
            {
                let mut m = read_model(&first_path)?;
                m.warnings.insert(0, format!(
                    "Has abierto la parte {} de {}; se usa la primera ({}), que es la que hay que pasar a llama-server.",
                    split_no + 1, split_n,
                    first_path.file_name().and_then(|n| n.to_str()).unwrap_or("")
                ));
                return Ok(m);
            }
        }
        return Err(GgufError::Corrupt(format!(
            "es la parte {} de {} de un modelo dividido y no se encuentra la primera (-00001-of-{split_n:05}.gguf)",
            split_no + 1,
            split_n
        )));
    }
    let mut files = vec![path.to_path_buf()];
    let mut tensors = first.tensors.clone();
    let mut warnings = Vec::new();

    let split_count = first
        .get("split.count")
        .and_then(MetaValue::as_u64)
        .unwrap_or(1);
    if split_count > 1 {
        match split_siblings(path, split_count) {
            Some(paths) => {
                for p in paths.into_iter().skip(1) {
                    if !p.exists() {
                        warnings.push(format!("falta la parte {}", p.display()));
                        continue;
                    }
                    let part = GgufFile::read(&p)?;
                    tensors.extend(part.tensors);
                    files.push(p);
                }
            }
            None => warnings.push(
                "modelo dividido en varias partes pero el nombre no sigue el patrón -0000X-of-0000N; \
                 solo se ha leído la primera"
                    .into(),
            ),
        }
    }

    let file_size_bytes = files
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum();
    let mut info = build_info(first, tensors, files, file_size_bytes, warnings);
    if info.is_projector() {
        info.warnings.insert(0, "Es un proyector de visión (mmproj), no un modelo: se carga junto al modelo con --mmproj y no se puede simular ni lanzar solo.".into());
    }
    Ok(info)
}

fn split_siblings(path: &Path, count: u64) -> Option<Vec<PathBuf>> {
    let name = path.file_name()?.to_str()?;
    let suffix = format!("-of-{count:05}.gguf");
    let stem = name.strip_suffix(&suffix)?;
    let (prefix, _idx) = stem.rsplit_once('-')?;
    let dir = path.parent().unwrap_or(Path::new("."));
    Some(
        (1..=count)
            .map(|i| dir.join(format!("{prefix}-{i:05}{suffix}")))
            .collect(),
    )
}

/// Un campo que puede ser escalar o arreglo por capa → vector por capa.
fn per_layer(v: Option<&MetaValue>, n_layer: usize) -> Vec<u64> {
    match v {
        Some(MetaValue::Array(a)) if !a.truncated => {
            let mut out: Vec<u64> = a.values.iter().map(|x| x.as_u64().unwrap_or(0)).collect();
            out.resize(n_layer, out.last().copied().unwrap_or(0));
            out
        }
        Some(x) => vec![x.as_u64().unwrap_or(0); n_layer],
        None => vec![],
    }
}

fn layer_index(name: &str) -> Option<usize> {
    let rest = name.strip_prefix("blk.")?;
    rest.split('.').next()?.parse().ok()
}

fn build_info(
    f: GgufFile,
    tensors: Vec<TensorInfo>,
    files: Vec<PathBuf>,
    file_size_bytes: u64,
    mut warnings: Vec<String>,
) -> ModelInfo {
    let arch = f
        .get("general.architecture")
        .and_then(MetaValue::as_str)
        .unwrap_or("desconocida")
        .to_string();
    let k = |s: &str| format!("{arch}.{s}");
    let get_u = |s: &str| f.get(&k(s)).and_then(MetaValue::as_u64);

    let n_layer = get_u("block_count").unwrap_or_else(|| {
        // Deducir de los nombres de tensores si falta la clave.
        tensors
            .iter()
            .filter_map(|t| layer_index(&t.name))
            .max()
            .map_or(0, |m| m as u64 + 1)
    }) as usize;
    let n_embd = get_u("embedding_length").unwrap_or(0);
    let n_head = per_layer(f.get(&k("attention.head_count")), n_layer);
    let mut n_head_kv = per_layer(f.get(&k("attention.head_count_kv")), n_layer);
    if n_head_kv.is_empty() {
        n_head_kv = n_head.clone(); // sin GQA
    }

    let n_vocab = get_u("vocab_size").or_else(|| match f.get("tokenizer.ggml.tokens") {
        Some(MetaValue::Array(a)) => Some(a.len),
        _ => None,
    });

    let n_ff = match f.get(&k("feed_forward_length")) {
        Some(MetaValue::Array(a)) => a.values.iter().filter_map(MetaValue::as_u64).max(),
        Some(v) => v.as_u64(),
        None => None,
    };

    let sliding_window = get_u("attention.sliding_window");
    let swa_layers = sliding_window.and_then(|_| swa_pattern(&f, &arch, n_layer));
    if sliding_window.is_some() && swa_layers.is_none() {
        warnings.push(format!(
            "el modelo usa ventana deslizante pero no se conoce el patrón de capas de '{arch}'; \
             se asume KV completo (estimación conservadora)"
        ));
    }

    let quantization = f
        .get("general.file_type")
        .and_then(MetaValue::as_u64)
        .and_then(|t| file_type_name(t as u32))
        .map(str::to_string);

    // Desglose de pesos.
    let mut w = WeightBreakdown {
        per_layer_dense: vec![0; n_layer],
        per_layer_experts: vec![0; n_layer],
        per_layer_max_tensor: vec![0; n_layer],
        ..Default::default()
    };
    // Los tensores de un tipo que no conocemos se reparten los bytes del archivo
    // que no ocupan los conocidos (la cabecera es despreciable frente a los pesos).
    let known_bytes: u64 = tensors.iter().filter_map(|t| t.n_bytes).sum();
    let unknown_elems: u64 = tensors
        .iter()
        .filter(|t| t.n_bytes.is_none())
        .map(|t| t.n_elements)
        .sum();
    let unknown_bpe = if unknown_elems > 0 {
        file_size_bytes.saturating_sub(known_bytes) as f64 / unknown_elems as f64
    } else {
        0.0
    };
    let mut n_params = 0u64;
    let mut has_output_tensor = false;
    let mut bf16_bytes = 0u64;
    let mut output_type = None;
    for t in &tensors {
        n_params += t.n_elements;
        if t.ggml_type == GgmlType::Bf16 {
            bf16_bytes += t.n_bytes.unwrap_or(0);
        }
        if t.name == "output.weight" {
            output_type = Some(format!("{:?}", t.ggml_type).to_uppercase());
        }
        let bytes = match t.n_bytes {
            Some(b) => b,
            None => {
                w.unknown_tensor_types += 1;
                (t.n_elements as f64 * unknown_bpe) as u64
            }
        };
        w.total += bytes;
        if let Some(i) = layer_index(&t.name) {
            if i < n_layer {
                w.per_layer_max_tensor[i] = w.per_layer_max_tensor[i].max(bytes);
            }
            if i >= n_layer {
                w.other += bytes;
            } else if t.name.contains("_exps") {
                w.per_layer_experts[i] += bytes;
            } else {
                w.per_layer_dense[i] += bytes;
            }
        } else if t.name.starts_with("token_embd") && !t.name.contains("norm") {
            w.token_embd += bytes;
        } else if t.name.starts_with("output") {
            if t.name == "output.weight" {
                has_output_tensor = true;
            }
            w.output += bytes;
        } else {
            w.other += bytes;
        }
    }
    if w.unknown_tensor_types > 0 {
        warnings.push(format!(
            "{} tensores usan un tipo de cuantización que esta versión no reconoce; \
             su tamaño se deduce de lo que queda del archivo",
            w.unknown_tensor_types
        ));
    }

    let nextn_layers = get_u("nextn_predict_layers")
        .unwrap_or(0)
        .min(n_layer as u64) as u32;
    let recurrent_layers = recurrent_pattern(&f, &arch, n_layer, &n_head_kv);
    let recurrent_state_bytes = recurrent_layers
        .as_ref()
        .and_then(|_| recurrent_state(&f, &arch, n_embd));
    let recurrent = recurrent_layers
        .as_ref()
        .is_some_and(|v| !v.is_empty() && v.iter().all(|&r| r));
    if recurrent_layers.is_some() && recurrent_state_bytes.is_none() {
        warnings.push(format!(
            "'{arch}' tiene capas recurrentes pero no se reconocen sus claves de estado; \
             el estado recurrente no se estima"
        ));
    }
    let kv_compress_ratio = match f.get(&k("attention.compress_ratios")) {
        Some(MetaValue::Array(a)) if !a.truncated => {
            a.values.iter().map(|x| x.as_u64().unwrap_or(0)).collect()
        }
        _ => vec![],
    };
    // Bucle de capas: [loop.start, loop.end) se ejecuta loop.count veces.
    let kv_repeats = match (get_u("loop.start"), get_u("loop.end"), get_u("loop.count")) {
        (Some(s), Some(e), Some(c)) if c > 1 && s < e => (0..n_layer as u64)
            .map(|i| if (s..e).contains(&i) { c } else { 1 })
            .collect(),
        _ => vec![],
    };
    if n_layer == 0 || n_embd == 0 {
        warnings.push("faltan metadatos básicos (block_count / embedding_length)".into());
    }

    ModelInfo {
        files,
        file_size_bytes,
        gguf_version: f.version,
        name: f
            .get("general.name")
            .and_then(MetaValue::as_str)
            .map(str::to_string),
        quantization,
        n_params,
        context_length: get_u("context_length"),
        n_layer: n_layer as u32,
        n_embd,
        n_vocab,
        n_head,
        n_head_kv,
        key_length: get_u("attention.key_length"),
        value_length: get_u("attention.value_length"),
        n_ff,
        n_ff_expert: get_u("expert_feed_forward_length"),
        sliding_window,
        swa_layers,
        key_length_swa: get_u("attention.key_length_swa"),
        value_length_swa: get_u("attention.value_length_swa"),
        nextn_layers,
        recurrent_layers,
        recurrent_state_bytes,
        kv_compress_ratio,
        kv_repeats,
        has_indexer: get_u("attention.indexer.head_count").is_some_and(|n| n > 0),
        expert_count: get_u("expert_count"),
        expert_used_count: get_u("expert_used_count"),
        kv_lora_rank: get_u("attention.kv_lora_rank"),
        rope_dim: get_u("rope.dimension_count"),
        recurrent,
        has_chat_template: f.get("tokenizer.chat_template").is_some(),
        chat_template_tools: f
            .get("tokenizer.chat_template")
            .and_then(MetaValue::as_str)
            .is_some_and(|t| t.contains("tools")),
        has_output_tensor,
        rope_scaling: f
            .get(&k("rope.scaling.type"))
            .and_then(MetaValue::as_str)
            .map(str::to_string),
        rope_scaling_factor: f.get(&k("rope.scaling.factor")).and_then(MetaValue::as_f64),
        rope_orig_ctx: get_u("rope.scaling.original_context_length"),
        sampling: f
            .metadata
            .iter()
            .filter_map(|(key, v)| {
                let name = key.strip_prefix("general.sampling.")?;
                Some((name.to_string(), v.as_f64()?))
            })
            .collect(),
        bf16_bytes,
        output_type,
        split_count: f
            .get("split.count")
            .and_then(MetaValue::as_u64)
            .unwrap_or(1)
            .max(1) as u32,
        weights: w,
        warnings,
        architecture: arch,
    }
}

/// Qué capas usan atención de ventana deslizante. Basado en `llama-model.cpp`.
fn swa_pattern(f: &GgufFile, arch: &str, n_layer: usize) -> Option<Vec<bool>> {
    let explicit = f.get(&format!("{arch}.attention.sliding_window_pattern"));
    // Formato explícito por capa (lo escriben conversores recientes).
    if let Some(MetaValue::Array(a)) = explicit
        && !a.truncated
        && !a.values.is_empty()
    {
        let mut v: Vec<bool> = a
            .values
            .iter()
            .map(|x| matches!(x, MetaValue::Bool(true)))
            .collect();
        v.resize(n_layer, false);
        return Some(v);
    }
    // Patrón "n capas SWA, 1 global" (n = periodo - 1), escrito como escalar o
    // implícito en la arquitectura.
    let period = match explicit.and_then(MetaValue::as_u64) {
        Some(p) if p > 0 => p as usize,
        _ => match arch {
            "gemma2" | "cohere2" | "gpt-oss" => 2,
            "gemma3" | "gemma3n" | "gemma4" => 6,
            "cohere2moe" | "exaone4" => 4,
            _ => return None,
        },
    };
    Some((0..n_layer).map(|i| (i + 1) % period != 0).collect())
}

/// Capas recurrentes de un modelo. Por orden: arreglo explícito
/// `attention.recurrent_layers`, `full_attention_interval` (Qwen3-Next/3.5: 3 de
/// cada 4 son delta net), arquitecturas puramente recurrentes y, por último, capas
/// con 0 KV heads en híbridos con claves SSM o de conv corta (Jamba, LFM2).
fn recurrent_pattern(
    f: &GgufFile,
    arch: &str,
    n_layer: usize,
    n_head_kv: &[u64],
) -> Option<Vec<bool>> {
    let key = |s: &str| format!("{arch}.{s}");
    if let Some(MetaValue::Array(a)) = f.get(&key("attention.recurrent_layers"))
        && !a.truncated
        && !a.values.is_empty()
    {
        let mut v: Vec<bool> = a
            .values
            .iter()
            .map(|x| matches!(x, MetaValue::Bool(true)) || x.as_u64().is_some_and(|n| n != 0))
            .collect();
        v.resize(n_layer, false);
        return Some(v);
    }
    if let Some(k) = f
        .get(&key("full_attention_interval"))
        .and_then(MetaValue::as_u64)
        .filter(|&k| k > 1)
    {
        return Some((0..n_layer).map(|i| (i + 1) % k as usize != 0).collect());
    }
    if RECURRENT_ARCHS.contains(&arch) {
        return Some(vec![true; n_layer]);
    }
    let has_state_keys = f.get(&key("ssm.inner_size")).is_some()
        || f.get(&key("shortconv.l_cache")).is_some()
        || f.get(&key("wkv.head_size")).is_some();
    if has_state_keys && n_head_kv.contains(&0) {
        return Some(n_head_kv.iter().map(|&h| h == 0).collect());
    }
    None
}

/// Bytes de estado recurrente por capa y secuencia, como `n_embd_r() + n_embd_s()`
/// de `llama-hparams.cpp` (siempre en f32).
fn recurrent_state(f: &GgufFile, arch: &str, n_embd: u64) -> Option<u64> {
    let get = |s: &str| f.get(&format!("{arch}.{s}")).and_then(MetaValue::as_u64);
    let (r, s) = if let Some(head) = get("wkv.head_size") {
        (
            get("token_shift_count").unwrap_or(2) * n_embd,
            n_embd * head,
        )
    } else if let Some(l) = get("shortconv.l_cache") {
        (n_embd * l.saturating_sub(1), 0)
    } else {
        let d_inner = get("ssm.inner_size")?;
        let d_conv = get("ssm.conv_kernel").unwrap_or(4);
        let d_state = get("ssm.state_size").unwrap_or(0);
        let n_group = get("ssm.group_count").unwrap_or(0);
        (
            d_conv.saturating_sub(1) * (d_inner + 2 * n_group * d_state),
            d_state * d_inner,
        )
    };
    Some((r + s) * 4)
}

#[cfg(test)]
pub(crate) mod test_writer {
    //! Escritor mínimo de GGUF para generar modelos sintéticos en los tests.
    use std::io::Write;

    pub enum V {
        U32(u32),
        F32(f32),
        Str(&'static str),
        ArrU32(Vec<u32>),
        ArrStr(usize),
    }

    pub fn write(path: &std::path::Path, kv: &[(&str, V)], tensors: &[(&str, &[u64], u32)]) {
        let mut b: Vec<u8> = Vec::new();
        let s = |b: &mut Vec<u8>, x: &str| {
            b.extend((x.len() as u64).to_le_bytes());
            b.extend(x.as_bytes());
        };
        b.extend(b"GGUF");
        b.extend(3u32.to_le_bytes());
        b.extend((tensors.len() as u64).to_le_bytes());
        b.extend((kv.len() as u64).to_le_bytes());
        for (key, v) in kv {
            s(&mut b, key);
            match v {
                V::U32(x) => {
                    b.extend(4u32.to_le_bytes());
                    b.extend(x.to_le_bytes());
                }
                V::F32(x) => {
                    b.extend(6u32.to_le_bytes());
                    b.extend(x.to_le_bytes());
                }
                V::Str(x) => {
                    b.extend(8u32.to_le_bytes());
                    s(&mut b, x);
                }
                V::ArrU32(xs) => {
                    b.extend(9u32.to_le_bytes());
                    b.extend(4u32.to_le_bytes());
                    b.extend((xs.len() as u64).to_le_bytes());
                    for x in xs {
                        b.extend(x.to_le_bytes());
                    }
                }
                V::ArrStr(n) => {
                    b.extend(9u32.to_le_bytes());
                    b.extend(8u32.to_le_bytes());
                    b.extend((*n as u64).to_le_bytes());
                    for i in 0..*n {
                        s(&mut b, &format!("tok{i}"));
                    }
                }
            }
        }
        for (name, dims, ty) in tensors {
            s(&mut b, name);
            b.extend((dims.len() as u32).to_le_bytes());
            for d in *dims {
                b.extend(d.to_le_bytes());
            }
            b.extend(ty.to_le_bytes());
            b.extend(0u64.to_le_bytes());
        }
        std::fs::File::create(path).unwrap().write_all(&b).unwrap();
    }

    /// Modelo "llama" sintético: 2 capas, GQA 4→2, vocabulario de 10 000 tokens.
    pub fn tiny_llama(dir: &std::path::Path) -> std::path::PathBuf {
        let p = dir.join("tiny.gguf");
        let mut tensors: Vec<(String, Vec<u64>, u32)> = vec![
            ("token_embd.weight".into(), vec![256, 10_000], 12), // Q4_K
            ("output_norm.weight".into(), vec![256], 0),
            ("output.weight".into(), vec![256, 10_000], 14), // Q6_K
        ];
        for i in 0..2 {
            tensors.push((format!("blk.{i}.attn_q.weight"), vec![256, 256], 12));
            tensors.push((format!("blk.{i}.attn_k.weight"), vec![256, 128], 12));
            tensors.push((format!("blk.{i}.ffn_up.weight"), vec![256, 512], 12));
        }
        let t: Vec<(&str, &[u64], u32)> = tensors
            .iter()
            .map(|(n, d, ty)| (n.as_str(), d.as_slice(), *ty))
            .collect();
        write(
            &p,
            &[
                ("general.architecture", V::Str("llama")),
                ("general.name", V::Str("Tiny")),
                ("general.file_type", V::U32(15)),
                ("llama.block_count", V::U32(2)),
                ("llama.context_length", V::U32(4096)),
                ("llama.embedding_length", V::U32(256)),
                ("llama.feed_forward_length", V::U32(512)),
                ("llama.attention.head_count", V::U32(4)),
                ("llama.attention.head_count_kv", V::U32(2)),
                ("llama.rope.freq_base", V::F32(10000.0)),
                ("tokenizer.ggml.tokens", V::ArrStr(10_000)),
            ],
            &t,
        );
        p
    }
}

#[cfg(test)]
mod tests {
    use super::test_writer::{V, tiny_llama, write};
    use super::*;

    #[test]
    fn reads_synthetic_llama() {
        let dir = tempfile::tempdir().unwrap();
        let m = read_model(&tiny_llama(dir.path())).unwrap();
        assert_eq!(m.architecture, "llama");
        assert_eq!(m.quantization.as_deref(), Some("Q4_K_M"));
        assert_eq!(m.n_layer, 2);
        assert_eq!(m.n_head_kv, vec![2, 2]);
        assert_eq!(m.n_vocab, Some(10_000)); // arreglo grande: solo longitud
        assert!(m.has_output_tensor);
        // token_embd: 2 560 000 elementos Q4_K → 10 000 bloques × 144 B
        assert_eq!(m.weights.token_embd, 1_440_000);
        // capa: (65 536 + 32 768 + 131 072) / 256 × 144
        assert_eq!(m.weights.per_layer_dense[0], 129_024);
        assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    }

    #[test]
    fn per_layer_kv_heads_array() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("hybrid.gguf");
        write(
            &p,
            &[
                ("general.architecture", V::Str("jamba")),
                ("jamba.block_count", V::U32(4)),
                ("jamba.embedding_length", V::U32(64)),
                ("jamba.attention.head_count", V::U32(4)),
                ("jamba.attention.head_count_kv", V::ArrU32(vec![0, 0, 2, 0])),
            ],
            &[],
        );
        let m = read_model(&p).unwrap();
        assert_eq!(m.n_head_kv, vec![0, 0, 2, 0]);
    }

    #[test]
    fn rejects_non_gguf() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.gguf");
        std::fs::write(&p, b"NOPE0000000000000000000000").unwrap();
        assert!(matches!(GgufFile::read(&p), Err(GgufError::BadMagic)));
    }

    #[test]
    fn rejects_huge_counts() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.gguf");
        let mut b = b"GGUF".to_vec();
        b.extend(3u32.to_le_bytes());
        b.extend(u64::MAX.to_le_bytes());
        b.extend(0u64.to_le_bytes());
        std::fs::write(&p, b).unwrap();
        assert!(matches!(GgufFile::read(&p), Err(GgufError::Corrupt(_))));
    }

    #[test]
    fn gemma3_swa_pattern() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("g.gguf");
        write(
            &p,
            &[
                ("general.architecture", V::Str("gemma3")),
                ("gemma3.block_count", V::U32(12)),
                ("gemma3.embedding_length", V::U32(64)),
                ("gemma3.attention.head_count", V::U32(4)),
                ("gemma3.attention.sliding_window", V::U32(1024)),
            ],
            &[],
        );
        let m = read_model(&p).unwrap();
        let swa = m.swa_layers.unwrap();
        assert_eq!(swa.iter().filter(|x| !**x).count(), 2); // capas 5 y 11 globales
        assert!(!swa[5] && !swa[11] && swa[0]);
    }

    #[test]
    fn qwen35_hybrid_with_mtp() {
        // Claves reales de Qwen3.8-27B (qwen35): 65 bloques, el último MTP.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("q35.gguf");
        write(
            &p,
            &[
                ("general.architecture", V::Str("qwen35")),
                ("qwen35.block_count", V::U32(65)),
                ("qwen35.embedding_length", V::U32(5120)),
                ("qwen35.attention.head_count", V::U32(24)),
                ("qwen35.attention.head_count_kv", V::U32(4)),
                ("qwen35.ssm.conv_kernel", V::U32(4)),
                ("qwen35.ssm.state_size", V::U32(128)),
                ("qwen35.ssm.group_count", V::U32(16)),
                ("qwen35.ssm.inner_size", V::U32(6144)),
                ("qwen35.full_attention_interval", V::U32(4)),
                ("qwen35.nextn_predict_layers", V::U32(1)),
            ],
            &[],
        );
        let m = read_model(&p).unwrap();
        assert_eq!(m.nextn_layers, 1);
        assert_eq!(m.layer_kinds(), (16, 48));
        assert!(!m.recurrent && m.is_recurrent_layer(0) && !m.is_recurrent_layer(3));
        // n_embd_r + n_embd_s = 3·(6144 + 4096) + 128·6144, en f32
        assert_eq!(m.recurrent_state_bytes, Some((30_720 + 786_432) * 4));
    }

    #[test]
    fn unknown_tensor_types_take_the_rest_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("u.gguf");
        write(
            &p,
            &[
                ("general.architecture", V::Str("llama")),
                ("llama.block_count", V::U32(1)),
                ("llama.embedding_length", V::U32(64)),
            ],
            &[("blk.0.ffn_up.weight", &[64, 64], 999)],
        );
        // Rellenar el archivo como si tuviera 4096 bytes de pesos.
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        std::io::Write::write_all(&mut f, &[0u8; 4096]).unwrap();
        drop(f);
        let m = read_model(&p).unwrap();
        assert_eq!(m.weights.unknown_tensor_types, 1);
        assert_eq!(m.weights.per_layer_dense[0], m.file_size_bytes);
        assert_eq!(m.warnings.len(), 1);
    }

    #[test]
    fn second_part_reads_from_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let part = |i: u32, arch: bool| {
            let p = dir.path().join(format!("m-{i:05}-of-00002.gguf"));
            let mut kv = vec![("split.no", V::U32(i - 1)), ("split.count", V::U32(2))];
            if arch {
                kv.insert(0, ("general.architecture", V::Str("llama")));
                kv.push(("llama.block_count", V::U32(1)));
            }
            write(&p, &kv, &[]);
            p
        };
        let second = part(2, false);
        let err = read_model(&second).unwrap_err().to_string();
        assert!(err.contains("primera"), "{err}");
        part(1, true);
        let m = read_model(&second).unwrap();
        assert_eq!(m.architecture, "llama");
        assert_eq!(m.files.len(), 2);
        assert!(m.warnings[0].contains("parte 2 de 2"), "{:?}", m.warnings);
    }

    #[test]
    fn looped_layers_translate_ngl_for_llama_cpp() {
        // Inkling-2-Mini: 24 capas, la 6..18 se repite 3 veces → llama.cpp cuenta 48.
        let mut kv = vec![1u64; 24];
        for r in kv.iter_mut().take(18).skip(6) {
            *r = 3;
        }
        let m = ModelInfo {
            n_layer: 24,
            kv_repeats: kv,
            ..Default::default()
        };
        assert_eq!(m.loop_extra_layers(), 24);
        assert_eq!(m.llama_ngl(25), 999); // todo en GPU (antes se pasaba 25: casi nada)
        assert_eq!(m.llama_ngl(6), 30); // 5 capas + salida → -ngl 30 (medido con fit)
        assert_eq!(m.llama_ngl(0), 0);
        let plain = ModelInfo {
            n_layer: 40,
            ..Default::default()
        };
        assert_eq!(plain.llama_ngl(20), 20);
        assert_eq!(plain.llama_ngl(41), 999);
    }

    #[test]
    fn projector_is_flagged() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("mmproj-F16.gguf");
        write(&p, &[("general.architecture", V::Str("clip"))], &[]);
        let m = read_model(&p).unwrap();
        assert!(m.is_projector());
        assert!(m.warnings[0].contains("proyector"));
    }

    #[test]
    fn split_sibling_names() {
        let s = split_siblings(Path::new("/m/qwen-00001-of-00003.gguf"), 3).unwrap();
        assert_eq!(s[2], Path::new("/m/qwen-00003-of-00003.gguf"));
    }
}
