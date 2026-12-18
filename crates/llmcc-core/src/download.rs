//! Descargas grandes: reanudables, con progreso, cancelables y verificadas
//! (tamaño y SHA-256). Las usan los motores (llama.cpp) y los modelos (HF).
//!
//! Se descarga a `<destino>.part`; si existe se pide el resto con `Range`. Al
//! terminar se comprueba tamaño y huella y solo entonces se renombra. Si la
//! huella no coincide se borra el `.part` (empezar de cero es lo seguro).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("red: {0}")]
    Http(#[from] reqwest::Error),
    #[error("el servidor respondió {0}")]
    Status(u16),
    #[error("disco: {0}")]
    Io(#[from] std::io::Error),
    #[error("tamaño incorrecto: se esperaban {expected} bytes y llegaron {got}")]
    Size { expected: u64, got: u64 },
    #[error(
        "la huella SHA-256 no coincide (esperada {expected}, calculada {got}); el archivo se ha descartado"
    )]
    Digest { expected: String, got: String },
    #[error("no hay espacio: hacen falta {needed} bytes y quedan {available}")]
    NoSpace { needed: u64, available: u64 },
    #[error("descarga cancelada")]
    Cancelled,
}

/// Estado compartido de una descarga en curso (lo lee la interfaz).
#[derive(Debug, Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
}

impl Progress {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    pub fn snapshot(&self) -> (u64, u64) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Downloaded {
    pub path: PathBuf,
    pub size: u64,
    pub sha256: String,
    /// Bytes que ya estaban de un intento anterior.
    pub resumed_from: u64,
}

/// Cliente HTTP con un User-Agent propio (GitHub y HF lo piden).
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("llmcc/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(20))
        .build()
        .expect("cliente HTTP")
}

/// `sha256:abc…` o `abc…` → `abc…` en minúsculas.
pub fn normalize_digest(d: &str) -> String {
    d.trim().trim_start_matches("sha256:").to_ascii_lowercase()
}

/// Espacio libre en el disco que contiene `path` (o su carpeta más cercana que exista).
pub fn free_space(path: &Path) -> Option<u64> {
    let mut p = path.to_path_buf();
    while !p.exists() {
        p = p.parent()?.to_path_buf();
    }
    let p = std::fs::canonicalize(&p).unwrap_or(p);
    let disks = sysinfo::Disks::new_with_refreshed_list().ok()?;
    disks
        .iter()
        .filter(|d| {
            let mp = std::fs::canonicalize(d.mount_point())
                .unwrap_or_else(|_| d.mount_point().to_path_buf());
            p.starts_with(&mp)
        })
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space())
}

/// Descarga `url` a `dest`. `size` y `sha256` (si se conocen) se verifican.
pub async fn download(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    size: Option<u64>,
    sha256: Option<&str>,
    headers: &[(&str, String)],
    progress: &Progress,
) -> Result<Downloaded, DownloadError> {
    if let Some(dir) = dest.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let part = part_path(dest);
    let mut have = tokio::fs::metadata(&part)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    if size.is_some_and(|s| have > s) {
        tokio::fs::remove_file(&part).await?;
        have = 0;
    }
    if let Some(total) = size {
        if let Some(free) = free_space(dest) {
            let needed = total - have;
            // Margen de 256 MiB para no dejar el disco a cero.
            if free < needed + (256 << 20) {
                return Err(DownloadError::NoSpace {
                    needed,
                    available: free,
                });
            }
        }
        progress.total.store(total, Ordering::Relaxed);
    }

    // Lo ya descargado entra en la huella.
    let mut hasher = Sha256::new();
    if have > 0 {
        let mut f = tokio::fs::File::open(&part).await?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
    }
    progress.done.store(have, Ordering::Relaxed);

    let resumed_from = have;
    if size.is_none_or(|s| have < s) {
        let mut req = client.get(url);
        for (k, v) in headers {
            req = req.header(*k, v);
        }
        if have > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let mut resp = req.send().await?;
        let status = resp.status();
        if status.as_u16() == 416 && size == Some(have) {
            // Ya estaba completo.
        } else if !status.is_success() {
            return Err(DownloadError::Status(status.as_u16()));
        } else {
            let mut file = if have > 0 && status.as_u16() == 206 {
                tokio::fs::OpenOptions::new()
                    .append(true)
                    .open(&part)
                    .await?
            } else {
                // El servidor no admite Range: empezar de cero.
                hasher = Sha256::new();
                have = 0;
                progress.done.store(0, Ordering::Relaxed);
                tokio::fs::File::create(&part).await?
            };
            if size.is_none()
                && let Some(len) = resp.content_length()
            {
                progress.total.store(have + len, Ordering::Relaxed);
            }
            loop {
                let chunk = match resp.chunk().await {
                    Ok(Some(c)) => c,
                    Ok(None) => break,
                    Err(e) => {
                        // Conservar lo recibido para reanudar.
                        file.flush().await?;
                        return Err(e.into());
                    }
                };
                if progress.cancel.load(Ordering::Relaxed) {
                    file.flush().await?;
                    return Err(DownloadError::Cancelled);
                }
                file.write_all(&chunk).await?;
                hasher.update(&chunk);
                have += chunk.len() as u64;
                progress.done.store(have, Ordering::Relaxed);
            }
            file.flush().await?;
            file.sync_all().await?;
        }
    }

    if let Some(expected) = size
        && expected != have
    {
        return Err(DownloadError::Size {
            expected,
            got: have,
        });
    }
    let got = hex(&hasher.finalize());
    if let Some(expected) = sha256.map(normalize_digest)
        && expected != got
    {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(DownloadError::Digest { expected, got });
    }
    if tokio::fs::metadata(dest).await.is_ok() {
        tokio::fs::remove_file(dest).await?;
    }
    tokio::fs::rename(&part, dest).await?;
    Ok(Downloaded {
        path: dest.to_path_buf(),
        size: have,
        sha256: got,
        resumed_from,
    })
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

#[cfg(test)]
pub(crate) mod test_server {
    //! Servidor HTTP mínimo para los tests: sirve unos bytes con soporte de Range.
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    pub struct Served {
        pub url: String,
        pub requests: Arc<AtomicUsize>,
    }

    /// `cut`: si se da, la primera respuesta se corta tras esos bytes.
    pub async fn serve(body: Vec<u8>, cut: Option<usize>) -> Served {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let reqs = requests.clone();
        let body = Arc::new(body);
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                let body = body.clone();
                let n = reqs.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let len = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..len]).to_ascii_lowercase();
                    let range = req
                        .lines()
                        .find_map(|l| l.strip_prefix("range: bytes="))
                        .map(|r| {
                            let (a, b) = r.trim().split_once('-').unwrap_or((r.trim(), ""));
                            (a.parse::<usize>().unwrap_or(0), b.parse::<usize>().ok())
                        });
                    let (start, end) = range.unwrap_or((0, None));
                    let end = end.map(|e| (e + 1).min(body.len())).unwrap_or(body.len());
                    let slice = &body[start.min(end)..end];
                    let status = if range.is_some() {
                        "206 Partial Content"
                    } else {
                        "200 OK"
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        slice.len()
                    );
                    let _ = s.write_all(head.as_bytes()).await;
                    let send = match cut {
                        Some(c) if n == 0 => &slice[..c.min(slice.len())],
                        _ => slice,
                    };
                    let _ = s.write_all(send).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        Served {
            url: format!("http://{addr}/file.bin"),
            requests,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> Vec<u8> {
        (0..300_000u32).map(|i| (i % 251) as u8).collect()
    }
    fn sha(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    #[tokio::test]
    async fn downloads_and_verifies() {
        let b = body();
        let srv = test_server::serve(b.clone(), None).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("x.bin");
        let p = Progress::new();
        let d = download(
            &client(),
            &srv.url,
            &dest,
            Some(b.len() as u64),
            Some(&format!("sha256:{}", sha(&b))),
            &[],
            &p,
        )
        .await
        .unwrap();
        assert_eq!(d.size, b.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), b);
        assert!(!part_path(&dest).exists());
        assert_eq!(p.snapshot(), (b.len() as u64, b.len() as u64));
    }

    #[tokio::test]
    async fn resumes_after_a_cut() {
        let b = body();
        let srv = test_server::serve(b.clone(), Some(100_000)).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("x.bin");
        let p = Progress::new();
        let first = download(
            &client(),
            &srv.url,
            &dest,
            Some(b.len() as u64),
            Some(&sha(&b)),
            &[],
            &p,
        )
        .await;
        assert!(first.is_err(), "{first:?}");
        assert_eq!(std::fs::metadata(part_path(&dest)).unwrap().len(), 100_000);
        let d = download(
            &client(),
            &srv.url,
            &dest,
            Some(b.len() as u64),
            Some(&sha(&b)),
            &[],
            &p,
        )
        .await
        .unwrap();
        assert_eq!(d.resumed_from, 100_000);
        assert_eq!(srv.requests.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(srv.requests.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(std::fs::read(&dest).unwrap(), b);
    }

    #[tokio::test]
    async fn bad_digest_discards_the_file() {
        let b = body();
        let srv = test_server::serve(b.clone(), None).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("x.bin");
        let r = download(
            &client(),
            &srv.url,
            &dest,
            Some(b.len() as u64),
            Some(&"0".repeat(64)),
            &[],
            &Progress::new(),
        )
        .await;
        assert!(matches!(r, Err(DownloadError::Digest { .. })));
        assert!(!dest.exists() && !part_path(&dest).exists());
    }

    #[tokio::test]
    async fn cancel_keeps_the_partial_file() {
        let b = body();
        let srv = test_server::serve(b.clone(), None).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("x.bin");
        let p = Progress::new();
        p.cancel();
        let r = download(
            &client(),
            &srv.url,
            &dest,
            Some(b.len() as u64),
            None,
            &[],
            &p,
        )
        .await;
        assert!(matches!(r, Err(DownloadError::Cancelled)));
        assert!(!dest.exists());
    }

    #[test]
    fn free_space_of_temp_dir() {
        assert!(free_space(&std::env::temp_dir().join("no/existe")).unwrap() > 0);
    }
}
