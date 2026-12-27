//! Hugging Face: buscar repositorios GGUF, listar sus cuantizaciones, leer la
//! cabecera de un GGUF remoto (rango HTTP) para estimar antes de descargar y
//! descargarlo a la carpeta de modelos de LLMCC.
//!
//! El token (para repos con acceso restringido) se guarda en el Administrador
//! de credenciales de Windows, nunca en la base de datos.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::download::{self, DownloadError, Progress};
use crate::gguf::{self, GgufFile, ModelInfo};
use crate::library::split_part;

pub const HUB: &str = "https://huggingface.co";
#[cfg(windows)]
const KEYRING_SERVICE: &str = "LLMCC";
#[cfg(windows)]
const KEYRING_USER: &str = "huggingface";

#[derive(Debug, thiserror::Error)]
pub enum HfError {
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error("red: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Hugging Face respondió {0}{1}")]
    Status(u16, String),
    #[error("cabecera GGUF: {0}")]
    Gguf(#[from] gguf::GgufError),
    #[error("la cabecera del GGUF ocupa más de {0} MiB; no se lee a distancia")]
    HeaderTooBig(u64),
    #[error("credenciales: {0}")]
    Keyring(String),
    #[error("{0}")]
    Other(String),
}

// ---------------------------------------------------------------------------
// Token
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn entry() -> Result<keyring::Entry, HfError> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).map_err(|e| HfError::Keyring(e.to_string()))
}

/// Token guardado (o `HF_TOKEN` del entorno).
pub fn token() -> Option<String> {
    if let Ok(t) = std::env::var("HF_TOKEN")
        && !t.trim().is_empty()
    {
        return Some(t.trim().to_string());
    }
    #[cfg(not(windows))]
    {
        // Linux (servidor sin llavero): archivo `hf-token` con permisos 600.
        std::fs::read_to_string(token_file())
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
    }
    #[cfg(windows)]
    entry().ok()?.get_password().ok()
}

#[cfg(not(windows))]
fn token_file() -> std::path::PathBuf {
    crate::paths::local_dir().join("hf-token")
}

#[cfg(windows)]
pub fn set_token(t: Option<&str>) -> Result<(), HfError> {
    let e = entry()?;
    match t.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => e
            .set_password(t)
            .map_err(|e| HfError::Keyring(e.to_string())),
        None => match e.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(HfError::Keyring(e.to_string())),
        },
    }
}

#[cfg(not(windows))]
pub fn set_token(t: Option<&str>) -> Result<(), HfError> {
    let f = token_file();
    match t.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => {
            if let Some(d) = f.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            // Se crea ya con permisos 600 (solo el usuario) en un temporal y
            // se renombra: nunca existe legible por otros, ni a medias.
            let tmp = f.with_extension("tmp");
            let _ = std::fs::remove_file(&tmp);
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            let mut file = o.open(&tmp).map_err(|e| HfError::Keyring(e.to_string()))?;
            std::io::Write::write_all(&mut file, t.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|e| HfError::Keyring(e.to_string()))?;
            drop(file);
            std::fs::rename(&tmp, &f).map_err(|e| HfError::Keyring(e.to_string()))?;
            Ok(())
        }
        None => match std::fs::remove_file(&f) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(HfError::Keyring(e.to_string()))
            }
            _ => Ok(()),
        },
    }
}

fn auth(req: reqwest::RequestBuilder, token: Option<&str>) -> reqwest::RequestBuilder {
    match token {
        Some(t) => req.bearer_auth(t),
        None => req,
    }
}

async fn check(resp: reqwest::Response) -> Result<reqwest::Response, HfError> {
    let st = resp.status();
    if st.is_success() {
        return Ok(resp);
    }
    let hint = match st.as_u16() {
        401 | 403 => ": el repositorio pide aceptar su licencia o un token de acceso",
        404 => ": no existe",
        429 => ": demasiadas peticiones, espera un poco",
        _ => "",
    };
    Err(HfError::Status(st.as_u16(), hint.into()))
}

// ---------------------------------------------------------------------------
// Búsqueda
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoSummary {
    pub id: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub likes: u64,
    #[serde(default, rename = "lastModified")]
    pub last_modified: Option<String>,
    /// `false`, `"auto"` o `"manual"` en la API.
    #[serde(default)]
    pub gated: serde_json::Value,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl RepoSummary {
    pub fn license(&self) -> Option<&str> {
        self.tags.iter().find_map(|t| t.strip_prefix("license:"))
    }
    pub fn is_gated(&self) -> bool {
        !matches!(
            self.gated,
            serde_json::Value::Bool(false) | serde_json::Value::Null
        )
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Repo {
    pub id: String,
    pub author: Option<String>,
    pub downloads: u64,
    pub likes: u64,
    pub last_modified: Option<String>,
    pub license: Option<String>,
    pub gated: bool,
}

impl From<RepoSummary> for Repo {
    fn from(r: RepoSummary) -> Self {
        Repo {
            license: r.license().map(String::from),
            gated: r.is_gated(),
            id: r.id,
            author: r.author,
            downloads: r.downloads,
            likes: r.likes,
            last_modified: r.last_modified,
        }
    }
}

/// Busca repos con archivos GGUF, de más a menos descargados.
pub async fn search(
    client: &reqwest::Client,
    query: &str,
    limit: u32,
    token: Option<&str>,
) -> Result<Vec<Repo>, HfError> {
    let mut url = reqwest::Url::parse(&format!("{HUB}/api/models")).expect("url");
    url.query_pairs_mut()
        .append_pair("search", query.trim())
        .append_pair("filter", "gguf")
        .append_pair("sort", "downloads")
        .append_pair("direction", "-1")
        .append_pair("limit", &limit.clamp(1, 100).to_string());
    for e in [
        "author",
        "downloads",
        "likes",
        "lastModified",
        "gated",
        "tags",
    ] {
        url.query_pairs_mut().append_pair("expand[]", e);
    }
    let resp = check(auth(client.get(url), token).send().await?).await?;
    let list: Vec<RepoSummary> = resp.json().await?;
    Ok(list.into_iter().map(Repo::from).collect())
}

// ---------------------------------------------------------------------------
// Archivos y cuantizaciones
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HfFile {
    pub path: String,
    pub size: u64,
    /// SHA-256 del contenido (el `oid` de LFS).
    pub sha256: Option<String>,
}

/// Un modelo descargable: una cuantización, en una o varias partes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Quant {
    /// `Q4_K_M`, `UD-Q4_K_XL`, `BF16`… (o el nombre del archivo si no se reconoce).
    pub quant: String,
    pub files: Vec<HfFile>,
    pub total_size: u64,
    /// Proyector multimodal (no es un modelo por sí mismo).
    pub mmproj: bool,
}

impl Quant {
    pub fn first(&self) -> &HfFile {
        &self.files[0]
    }
}

#[derive(Deserialize)]
struct TreeEntry {
    #[serde(rename = "type")]
    kind: String,
    path: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    lfs: Option<Lfs>,
}

#[derive(Deserialize)]
struct Lfs {
    oid: String,
}

/// Cuantización a partir del nombre (`modelo-UD-Q4_K_XL-00001-of-00002.gguf` → `UD-Q4_K_XL`).
pub fn quant_from_name(name: &str) -> Option<String> {
    let file = name.rsplit('/').next().unwrap_or(name);
    let stem = file.strip_suffix(".gguf").unwrap_or(file);
    // Quitar el sufijo de parte.
    let stem = match split_part(Path::new(file)) {
        Some(_) => stem.rsplitn(4, '-').nth(3).unwrap_or(stem),
        None => stem,
    };
    let upper = stem.to_ascii_uppercase();
    let tokens: Vec<&str> = upper.split(['-', '.', '_']).collect();
    // Buscar desde el final el primer token que parezca una cuantización.
    let is_q = |t: &str| {
        let t = t.trim_start_matches('I');
        (t.starts_with('Q') && t[1..].starts_with(|c: char| c.is_ascii_digit()))
            || matches!(
                t,
                "F16" | "FP16" | "BF16" | "F32" | "MXFP4" | "FP8" | "NVFP4" | "TQ1" | "TQ2"
            )
    };
    let idx = tokens.iter().rposition(|t| is_q(t))?;
    // Reconstruir con los sufijos (_K_M, _XL…) y el prefijo UD- de Unsloth.
    let start_byte = {
        let mut pos = 0;
        for t in &tokens[..idx] {
            pos += t.len() + 1;
        }
        pos
    };
    let rest = &upper[start_byte..];
    let q: String = rest.split(['-', '.']).next().unwrap_or(rest).to_string();
    let ud = idx > 0 && tokens[idx - 1] == "UD";
    Some(if ud { format!("UD-{q}") } else { q })
}

/// Agrupa los `.gguf` de un repo en cuantizaciones (las partes juntas).
pub fn group_files(files: Vec<HfFile>) -> Vec<Quant> {
    let mut groups: BTreeMap<String, Vec<HfFile>> = BTreeMap::new();
    for f in files
        .into_iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".gguf"))
    {
        let key = match split_part(Path::new(&f.path)) {
            Some(_) => {
                let stem = f.path.strip_suffix(".gguf").unwrap_or(&f.path);
                stem.rsplitn(4, '-').nth(3).unwrap_or(stem).to_string()
            }
            None => f.path.clone(),
        };
        groups.entry(key).or_default().push(f);
    }
    let mut out: Vec<Quant> = groups
        .into_values()
        .map(|mut files| {
            files.sort_by(|a, b| a.path.cmp(&b.path));
            let name = files[0].path.clone();
            let mmproj = name.to_ascii_lowercase().contains("mmproj");
            Quant {
                quant: quant_from_name(&name)
                    .unwrap_or_else(|| name.rsplit('/').next().unwrap_or(&name).to_string()),
                total_size: files.iter().map(|f| f.size).sum(),
                files,
                mmproj,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        a.mmproj
            .cmp(&b.mmproj)
            .then(a.total_size.cmp(&b.total_size))
    });
    out
}

pub async fn list_quants(
    client: &reqwest::Client,
    repo: &str,
    token: Option<&str>,
) -> Result<Vec<Quant>, HfError> {
    let url = format!("{HUB}/api/models/{repo}/tree/main?recursive=true");
    let resp = check(auth(client.get(url), token).send().await?).await?;
    let entries: Vec<TreeEntry> = resp.json().await?;
    let files = entries
        .into_iter()
        .filter(|e| e.kind == "file")
        .map(|e| HfFile {
            path: e.path,
            size: e.size,
            sha256: e.lfs.map(|l| l.oid),
        })
        .collect();
    Ok(group_files(files))
}

pub fn file_url(repo: &str, path: &str) -> String {
    let enc: Vec<String> = path.split('/').map(urlencode).collect();
    format!("{HUB}/{repo}/resolve/main/{}", enc.join("/"))
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Cabecera remota
// ---------------------------------------------------------------------------

/// Máximo que se lee de la cabecera de cada parte (los tokenizadores grandes
/// rondan los 10-20 MiB).
pub const MAX_HEADER: u64 = 64 << 20;

/// Lee la cabecera de un GGUF remoto pidiendo rangos crecientes.
pub async fn read_remote_header(
    client: &reqwest::Client,
    url: &str,
    size: u64,
    token: Option<&str>,
) -> Result<GgufFile, HfError> {
    let mut want: u64 = 2 << 20;
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let end = want.min(size).saturating_sub(1);
        let from = buf.len() as u64;
        if from <= end {
            let req = auth(client.get(url), token)
                .header(reqwest::header::RANGE, format!("bytes={from}-{end}"));
            let resp = check(req.send().await?).await?;
            let partial = resp.status().as_u16() == 206;
            let bytes = resp.bytes().await?;
            if partial {
                buf.extend_from_slice(&bytes);
            } else {
                // Sin soporte de rangos: nos quedamos con lo pedido.
                buf = bytes[..bytes.len().min(want as usize)].to_vec();
            }
        }
        match GgufFile::from_prefix(&buf) {
            Ok(f) => return Ok(f),
            Err(e) if gguf::is_truncated(&e) && want < MAX_HEADER && want < size => want *= 2,
            Err(e) if gguf::is_truncated(&e) => {
                return Err(HfError::HeaderTooBig(MAX_HEADER >> 20));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Metadatos de una cuantización remota (todas sus partes) sin descargarla.
pub async fn inspect_remote(
    client: &reqwest::Client,
    repo: &str,
    q: &Quant,
    token: Option<&str>,
) -> Result<ModelInfo, HfError> {
    let mut headers = Vec::new();
    for f in &q.files {
        headers.push(read_remote_header(client, &file_url(repo, &f.path), f.size, token).await?);
    }
    let names = q.files.iter().map(|f| PathBuf::from(&f.path)).collect();
    gguf::model_from_headers(headers, names, q.total_size)
        .ok_or_else(|| HfError::Other("sin cabeceras".into()))
}

// ---------------------------------------------------------------------------
// Descarga
// ---------------------------------------------------------------------------

/// Carpeta local de un repo: `models/<autor>/<repo>`.
pub fn repo_dir(repo: &str) -> PathBuf {
    let mut d = crate::paths::models_dir();
    for part in repo.split('/') {
        d.push(sanitize(part));
    }
    d
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Descarga todas las partes (reanudable, verificando SHA-256) y devuelve la
/// ruta de la primera.
pub async fn download_quant(
    client: &reqwest::Client,
    repo: &str,
    q: &Quant,
    dest_dir: &Path,
    token: Option<&str>,
    progress: &Progress,
) -> Result<PathBuf, HfError> {
    use std::sync::atomic::Ordering;
    let headers: Vec<(&str, String)> = token
        .map(|t| ("Authorization", format!("Bearer {t}")))
        .into_iter()
        .collect();
    // Espacio para lo que falta de todas las partes.
    let pending: u64 = q
        .files
        .iter()
        .map(|f| {
            let dest = dest_dir.join(file_name(&f.path));
            if dest.is_file() {
                0
            } else {
                f.size
                    - std::fs::metadata(download::part_path(&dest))
                        .map(|m| m.len())
                        .unwrap_or(0)
                        .min(f.size)
            }
        })
        .sum();
    if let Some(free) = download::free_space(dest_dir)
        && free < pending + (512 << 20)
    {
        return Err(DownloadError::NoSpace {
            needed: pending,
            available: free,
        }
        .into());
    }
    progress.total.store(q.total_size, Ordering::Relaxed);
    let mut base = 0;
    let mut first = None;
    for f in &q.files {
        let dest = dest_dir.join(file_name(&f.path));
        first.get_or_insert(dest.clone());
        if dest.is_file() && std::fs::metadata(&dest).map(|m| m.len()).ok() == Some(f.size) {
            base += f.size;
            progress.done.store(base, Ordering::Relaxed);
            continue;
        }
        let sub = Progress::default();
        let url = file_url(repo, &f.path);
        let fut = download::download(
            client,
            &url,
            &dest,
            Some(f.size),
            f.sha256.as_deref(),
            &headers,
            &sub,
        );
        tokio::pin!(fut);
        let r = loop {
            tokio::select! {
                r = &mut fut => break r,
                _ = tokio::time::sleep(std::time::Duration::from_millis(200)) => {
                    if progress.cancel.load(Ordering::Relaxed) { sub.cancel(); }
                    progress.done.store(base + sub.snapshot().0, Ordering::Relaxed);
                }
            }
        };
        r?;
        base += f.size;
        progress.done.store(base, Ordering::Relaxed);
    }
    first.ok_or_else(|| HfError::Other("la cuantización no tiene archivos".into()))
}

fn file_name(path: &str) -> String {
    sanitize(path.rsplit('/').next().unwrap_or(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(path: &str, size: u64) -> HfFile {
        HfFile {
            path: path.into(),
            size,
            sha256: None,
        }
    }

    #[test]
    fn quant_names() {
        for (name, q) in [
            ("qwen2.5-0.5b-instruct-q4_k_m.gguf", "Q4_K_M"),
            ("Qwen3.6-35B-A3B-UD-Q4_K_XL.gguf", "UD-Q4_K_XL"),
            (
                "UD-Q4_K_XL/Qwen3.6-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf",
                "UD-Q4_K_XL",
            ),
            ("gemma-3-4b-it-IQ2_XXS.gguf", "IQ2_XXS"),
            ("Model-BF16.gguf", "BF16"),
            ("qwen2.5-0.5b-instruct-fp16.gguf", "FP16"),
            ("gpt-oss-20b-MXFP4.gguf", "MXFP4"),
            ("Llama-3.2-1B-Instruct.Q8_0.gguf", "Q8_0"),
        ] {
            assert_eq!(quant_from_name(name).as_deref(), Some(q), "{name}");
        }
        assert_eq!(quant_from_name("tokenizer.gguf"), None);
    }

    #[test]
    fn groups_parts_and_mmproj() {
        let g = group_files(vec![
            f("README.md", 1),
            f("BF16/m-BF16-00002-of-00002.gguf", 50),
            f("BF16/m-BF16-00001-of-00002.gguf", 50),
            f("m-Q4_K_M.gguf", 30),
            f("mmproj-F16.gguf", 5),
        ]);
        assert_eq!(g.len(), 3);
        assert_eq!(g[0].quant, "Q4_K_M");
        assert_eq!(g[1].quant, "BF16");
        assert_eq!(g[1].total_size, 100);
        assert!(g[1].first().path.ends_with("00001-of-00002.gguf"));
        assert!(g[2].mmproj);
    }

    #[test]
    fn urls_and_dirs() {
        assert_eq!(
            file_url("org/r", "a b/c.gguf"),
            "https://huggingface.co/org/r/resolve/main/a%20b/c.gguf"
        );
        assert!(repo_dir("unsloth/Qwen3-GGUF").ends_with(Path::new("unsloth").join("Qwen3-GGUF")));
    }

    #[test]
    fn repo_summary_license_and_gated() {
        let r: RepoSummary = serde_json::from_str(
            r#"{"id":"a/b","downloads":5,"tags":["gguf","license:apache-2.0"],"gated":"auto","lastModified":"2024-01-01"}"#,
        )
        .unwrap();
        assert_eq!(r.license(), Some("apache-2.0"));
        assert!(r.is_gated());
        let r: Repo = r.into();
        assert_eq!(r.downloads, 5);
    }

    #[tokio::test]
    async fn reads_a_remote_header_with_ranges() {
        let dir = tempfile::tempdir().unwrap();
        let p = crate::gguf::test_writer::tiny_llama(dir.path());
        let mut bytes = std::fs::read(&p).unwrap();
        // Cola de "pesos" para que el archivo sea mayor que la cabecera.
        bytes.extend(std::iter::repeat_n(0u8, 5 << 20));
        let srv = crate::download::test_server::serve(bytes.clone(), None).await;
        let h = read_remote_header(&download::client(), &srv.url, bytes.len() as u64, None)
            .await
            .unwrap();
        assert_eq!(h.get("general.name").and_then(|v| v.as_str()), Some("Tiny"));
        let info = gguf::model_from_headers(vec![h], vec!["tiny.gguf".into()], bytes.len() as u64)
            .unwrap();
        assert_eq!(info.n_layer, 2);
        assert_eq!(info.file_size_bytes, bytes.len() as u64);
    }
}
