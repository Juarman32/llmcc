//! Instalaciones de llama.cpp: las que ya hay en el equipo y las versiones
//! oficiales de github.com/ggml-org/llama.cpp que LLMCC descarga en
//! `%LOCALAPPDATA%\LLMCC\engines\<build>-<backend>`.
//!
//! Las compilaciones se publican como *prereleases* con etiqueta `bNNNNN`
//! (la "latest" de GitHub es otra cosa y no trae binarios).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::download::{self, DownloadError, Progress};
use crate::hardware::Backend;

pub const REPO: &str = "ggml-org/llama.cpp";

fn server_exe() -> &'static str {
    if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    }
}

/// Una instalación de llama-server encontrada en el equipo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EngineInstall {
    pub path: PathBuf,
    /// Texto de `--version` (`1.1.1-dev (build 13007, commit …)`).
    pub version: Option<String>,
    pub build: Option<u32>,
    /// Backends por las DLL de la carpeta (`vulkan`, `cuda`, `hip`, `cpu`…).
    pub backends: Vec<String>,
    /// Instalada por LLMCC (se puede borrar desde la app).
    pub managed: bool,
    /// De dónde salió: `llmcc`, `path`, `guardada`, `carpeta`.
    pub source: String,
    /// Por qué no arranca (p. ej. le faltan las DLL de CUDA).
    #[serde(default)]
    pub problem: Option<String>,
}

/// Número de build en `--version` o en una etiqueta (`b13007`).
pub fn parse_build(s: &str) -> Option<u32> {
    if let Some(i) = s.find("build ") {
        let d: String = s[i + 6..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(n) = d.parse() {
            return Some(n);
        }
    }
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .find_map(|t| t.strip_prefix('b').and_then(|n| n.parse().ok()))
}

/// Backends compilados, deducidos de las bibliotecas junto al ejecutable.
pub fn backends_in_dir(dir: &Path) -> Vec<String> {
    let mut out = BTreeSet::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_ascii_lowercase();
        let n = n.trim_start_matches("lib");
        let Some(rest) = n.strip_prefix("ggml-") else {
            continue;
        };
        let kind = rest.split(['.', '-']).next().unwrap_or("");
        let name = match kind {
            "vulkan" => "vulkan",
            "cuda" => "cuda",
            "hip" => "hip",
            "sycl" => "sycl",
            "metal" => "metal",
            "opencl" => "opencl",
            "openvino" => "openvino",
            "cpu" => "cpu",
            _ => continue,
        };
        out.insert(name.to_string());
    }
    out.into_iter().collect()
}

/// `llama-server --version` con tiempo límite.
pub async fn read_version(bin: &Path) -> Option<String> {
    check_version(bin).await.0
}

/// Versión y, si Windows no puede arrancarlo, por qué.
pub async fn check_version(bin: &Path) -> (Option<String>, Option<String>) {
    let mut c = Command::new(bin);
    crate::engine::lib_dir_env(c.as_std_mut());
    c.arg("--version").stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    let o = match tokio::time::timeout(Duration::from_secs(10), c.output()).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return (None, Some(format!("no se pudo ejecutar: {e}"))),
        Err(_) => return (None, None),
    };
    if o.status.code() == Some(crate::engine::STATUS_DLL_NOT_FOUND) {
        return (None, Some(crate::engine::missing_dll_hint(bin)));
    }
    let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&o.stderr));
    let v = s
        .lines()
        .find(|l| l.starts_with("version:"))
        .map(|l| l.trim_start_matches("version:").trim().to_string());
    (v, None)
}

/// Dónde buscar llama-server: los motores de LLMCC, la ruta guardada, el
/// PATH y carpetas habituales (`~/llama*`, `C:\llama.cpp`…).
pub fn candidates(saved: &[PathBuf]) -> Vec<(PathBuf, &'static str)> {
    let exe = server_exe();
    let mut v: Vec<(PathBuf, &'static str)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(crate::paths::engines_dir()) {
        for e in rd.flatten() {
            v.push((e.path().join(exe), "llmcc"));
        }
    }
    for s in saved {
        v.push((s.clone(), "guardada"));
    }
    if let Some(p) = std::env::var_os("LLMCC_LLAMA_SERVER") {
        v.push((PathBuf::from(p), "guardada"));
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&paths) {
            v.push((d.join(exe), "path"));
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(b) = directories::BaseDirs::new() {
        roots.push(b.home_dir().to_path_buf());
        roots.push(b.home_dir().join("Downloads"));
        roots.push(b.home_dir().join("Desktop"));
    }
    // Raíz de cada disco y sus carpetas habituales (`D:\AI`, `C:\Tools`…).
    for r in crate::paths::search_roots() {
        for n in ["AI", "IA", "Tools", "Programs"] {
            roots.push(r.join(n));
        }
        if !roots.contains(&r) {
            roots.push(r);
        }
    }
    for r in roots {
        let Ok(rd) = std::fs::read_dir(&r) else {
            continue;
        };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            if n.starts_with("llama") && e.path().is_dir() {
                v.push((e.path().join(exe), "carpeta"));
                v.push((e.path().join("build").join("bin").join(exe), "carpeta"));
                v.push((
                    e.path().join("build").join("bin").join("Release").join(exe),
                    "carpeta",
                ));
            }
        }
    }
    v
}

/// Instalaciones que existen, sin repetir, con su versión.
pub async fn detect(saved: &[PathBuf]) -> Vec<EngineInstall> {
    let managed_root = crate::paths::engines_dir();
    let vendors = crate::hardware::gpu_vendors();
    let no_nvidia = !vendors.is_empty() && !vendors.contains(&crate::hardware::GpuVendor::Nvidia);
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (path, source) in candidates(saved) {
        if !path.is_file() {
            continue;
        }
        let key = std::fs::canonicalize(&path).unwrap_or(path.clone());
        if !seen.insert(key.to_string_lossy().to_ascii_lowercase()) {
            continue;
        }
        let (version, mut problem) = check_version(&path).await;
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let backends = backends_in_dir(&dir);
        // Uno CUDA que sí arranca pero en un equipo sin NVIDIA (p. ej. tras
        // cambiar a AMD) solo usaría la CPU.
        if problem.is_none() && no_nvidia && backends.iter().any(|b| b == "cuda") {
            problem = Some(
                "es la versión CUDA y en este equipo no hay tarjeta NVIDIA: iría solo con la CPU. \
                 Descarga la versión Vulkan desde «Motor»."
                    .into(),
            );
        }
        out.push(EngineInstall {
            problem,
            build: version.as_deref().and_then(parse_build),
            version,
            backends,
            managed: path.starts_with(&managed_root),
            source: source.into(),
            path,
        });
    }
    // Primero los que arrancan; luego, el más nuevo.
    out.sort_by(|a, b| {
        a.problem
            .is_some()
            .cmp(&b.problem.is_some())
            .then(b.build.cmp(&a.build))
            .then(b.managed.cmp(&a.managed))
    });
    out
}

// ---------------------------------------------------------------------------
// Versiones publicadas
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    #[serde(rename = "browser_download_url")]
    pub url: String,
    /// `sha256:…` (GitHub lo da desde 2025).
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    #[serde(rename = "tag_name")]
    pub tag: String,
    pub published_at: Option<String>,
    #[serde(default)]
    pub prerelease: bool,
    pub assets: Vec<Asset>,
}

/// Últimas versiones con binarios (etiquetas `bNNNNN`).
pub async fn releases(client: &reqwest::Client, n: u32) -> Result<Vec<Release>, DownloadError> {
    let url = format!(
        "https://api.github.com/repos/{REPO}/releases?per_page={}",
        n.clamp(1, 30)
    );
    let resp = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(DownloadError::Status(resp.status().as_u16()));
    }
    let all: Vec<Release> = resp.json().await?;
    Ok(all
        .into_iter()
        .filter(|r| parse_build(&r.tag).is_some() && !r.assets.is_empty())
        .collect())
}

/// Qué descargar para un backend en este sistema: el paquete principal y,
/// para CUDA, las bibliotecas de ejecución (`cudart-…`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Package {
    pub tag: String,
    pub build: u32,
    pub backend: String,
    pub main: Asset,
    pub extra: Vec<Asset>,
    pub total_size: u64,
}

fn os_arch() -> (&'static str, &'static str) {
    let os = if cfg!(windows) {
        "win"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "ubuntu"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    (os, arch)
}

/// Nombre del backend en los paquetes oficiales.
pub fn backend_tag(b: Backend) -> &'static str {
    match b {
        Backend::Cuda => "cuda",
        Backend::Vulkan => "vulkan",
        Backend::Hip => "rocm",
        Backend::Metal => "metal",
        Backend::Cpu => "cpu",
    }
}

/// Versión "12.4" de `…-cuda-12.4-x64.zip` para ordenar.
fn variant_version(name: &str, tag: &str) -> Vec<u32> {
    name.split(&format!("-{tag}-")[..])
        .nth(1)
        .and_then(|r| r.split('-').next())
        .map(|v| v.split('.').filter_map(|x| x.parse().ok()).collect())
        .unwrap_or_default()
}

pub fn pick_package(r: &Release, backend: &str) -> Option<Package> {
    pick_package_for(r, backend, os_arch())
}

fn pick_package_for(r: &Release, backend: &str, (os, arch): (&str, &str)) -> Option<Package> {
    let build = parse_build(&r.tag)?;
    let prefix = format!("llama-{}-bin-{os}-", r.tag);
    // Windows: .zip; Linux: .tar.gz.
    let arch_ext = |n: &str| {
        [".zip", ".tar.gz"]
            .iter()
            .any(|e| n.ends_with(&format!("-{arch}{e}")))
    };
    let mut mains: Vec<&Asset> = r
        .assets
        .iter()
        .filter(|a| {
            a.name.starts_with(&prefix)
                && arch_ext(&a.name)
                && a.name[prefix.len()..].split('-').next() == Some(backend)
        })
        .collect();
    // En Linux el de CPU no lleva backend en el nombre (`…-bin-ubuntu-x64.tar.gz`).
    if mains.is_empty() && backend == "cpu" {
        let n = format!("{prefix}{arch}");
        mains = r
            .assets
            .iter()
            .filter(|a| {
                a.name.starts_with(&n) && arch_ext(&a.name) && a.name[n.len()..].starts_with('.')
            })
            .collect();
    }
    // macOS no lleva backend en el nombre (`…-bin-macos-arm64.zip`).
    if mains.is_empty() && os == "macos" && backend == "metal" {
        let n = format!("llama-{}-bin-macos-{arch}.zip", r.tag);
        mains = r.assets.iter().filter(|a| a.name == n).collect();
    }
    // La versión más nueva del toolkit (CUDA 13 antes que 12).
    mains.sort_by_key(|a| std::cmp::Reverse(variant_version(&a.name, backend)));
    let main = (*mains.first()?).clone();
    let mut extra = Vec::new();
    if backend == "cuda" {
        let v = variant_version(&main.name, "cuda");
        let ver = v.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
        // Windows: `cudart-llama-bin-win-…zip`; Linux lleva la versión: `cudart-llama-bNNN-bin-ubuntu-…tar.gz`.
        let want = [
            format!("cudart-llama-bin-{os}-cuda-{ver}-{arch}.zip"),
            format!("cudart-llama-{}-bin-{os}-cuda-{ver}-{arch}.tar.gz", r.tag),
        ];
        if let Some(a) = r.assets.iter().find(|a| want.contains(&a.name)) {
            extra.push(a.clone());
        }
    }
    let total_size = main.size + extra.iter().map(|a| a.size).sum::<u64>();
    Some(Package {
        tag: r.tag.clone(),
        build,
        backend: backend.into(),
        main,
        extra,
        total_size,
    })
}

/// Carpeta de instalación de un paquete.
pub fn install_dir(p: &Package) -> PathBuf {
    crate::paths::engines_dir().join(format!("{}-{}", p.tag, p.backend))
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error("no se pudo descomprimir {0}: {1}")]
    Unzip(String, String),
    #[error("el paquete no contiene {0}")]
    NoServer(String),
    #[error("disco: {0}")]
    Io(#[from] std::io::Error),
}

/// Descarga, verifica (tamaño y SHA-256) y descomprime un paquete.
pub async fn install(
    client: &reqwest::Client,
    p: &Package,
    progress: &Progress,
) -> Result<EngineInstall, InstallError> {
    install_into(client, p, &install_dir(p), progress).await
}

pub async fn install_into(
    client: &reqwest::Client,
    p: &Package,
    dir: &Path,
    progress: &Progress,
) -> Result<EngineInstall, InstallError> {
    if !safe_install_dir(dir) {
        return Err(InstallError::Io(std::io::Error::other(format!(
            "carpeta de instalación no válida: {}",
            dir.display()
        ))));
    }
    let staging = dir.with_extension("download");
    tokio::fs::create_dir_all(&staging).await?;
    progress
        .total
        .store(p.total_size, std::sync::atomic::Ordering::Relaxed);
    let mut base = 0u64;
    let mut zips = Vec::new();
    for a in std::iter::once(&p.main).chain(&p.extra) {
        // Progreso acumulado entre los archivos del paquete.
        let sub = Progress::default();
        let dest = staging.join(&a.name);
        let fut = download::download(
            client,
            &a.url,
            &dest,
            Some(a.size),
            a.digest.as_deref(),
            &[],
            &sub,
        );
        tokio::pin!(fut);
        let res = loop {
            tokio::select! {
                r = &mut fut => break r,
                _ = tokio::time::sleep(Duration::from_millis(200)) => {
                    if progress.cancel.load(std::sync::atomic::Ordering::Relaxed) { sub.cancel(); }
                    progress.done.store(base + sub.snapshot().0, std::sync::atomic::Ordering::Relaxed);
                }
            }
        };
        res?;
        base += a.size;
        progress
            .done
            .store(base, std::sync::atomic::Ordering::Relaxed);
        zips.push(dest.clone());
    }

    let tmp = dir.with_extension("unpack");
    let _ = std::fs::remove_dir_all(&tmp);
    let tmp2 = tmp.clone();
    tokio::task::spawn_blocking(move || -> Result<(), InstallError> {
        for z in zips {
            unzip(&z, &tmp2).map_err(|e| InstallError::Unzip(z.display().to_string(), e))?;
        }
        Ok(())
    })
    .await
    .map_err(|e| InstallError::Unzip("tarea".into(), e.to_string()))??;

    // Algunos paquetes traen una carpeta raíz: subir su contenido.
    let exe = server_exe();
    let root = find_file(&tmp, exe, 3)
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .ok_or_else(|| InstallError::NoServer(exe.into()))?;
    if root != tmp {
        for e in std::fs::read_dir(&root)? {
            let e = e?;
            let to = tmp.join(e.file_name());
            if !to.exists() {
                std::fs::rename(e.path(), to)?;
            }
        }
    }
    let _ = std::fs::remove_dir_all(dir);
    std::fs::rename(&tmp, dir)?;
    let _ = std::fs::remove_dir_all(&staging);

    let path = dir.join(exe);
    let version = read_version(&path).await;
    Ok(EngineInstall {
        build: version.as_deref().and_then(parse_build).or(Some(p.build)),
        version,
        backends: backends_in_dir(dir),
        managed: true,
        source: "llmcc".into(),
        path,
        problem: None,
    })
}

fn find_file(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    if depth == 0 {
        return None;
    }
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        if e.path().is_dir()
            && let Some(p) = find_file(&e.path(), name, depth - 1)
        {
            return Some(p);
        }
    }
    None
}

/// Descomprime sin salirse de `to` (rutas con `..` o absolutas se ignoran).
/// `.zip` (Windows) o `.tar.gz` (Linux, conserva permisos y enlaces).
fn unzip(zip_path: &Path, to: &Path) -> Result<(), String> {
    if zip_path.to_string_lossy().ends_with(".tar.gz") {
        std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
        let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
        let mut t = tar::Archive::new(flate2::read::GzDecoder::new(f));
        t.set_preserve_permissions(true);
        for e in t.entries().map_err(|e| e.to_string())? {
            let mut e = e.map_err(|e| e.to_string())?;
            // `unpack_in` no escribe fuera de `to`.
            e.unpack_in(to).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    for i in 0..z.len() {
        let mut entry = z.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let out = to.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut w).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Una carpeta de instalación se puede vaciar y reemplazar solo si es una
/// subcarpeta con nombre (nunca la raíz de datos, la de motores ni la de
/// modelos, ni una raíz de disco).
fn safe_install_dir(dir: &Path) -> bool {
    use crate::paths::{data_dir, engines_dir, local_dir, models_dir};
    let named = dir.file_name().is_some() && dir.parent().is_some_and(|p| p.parent().is_some());
    named
        && ![local_dir(), data_dir(), engines_dir(), models_dir()]
            .iter()
            .any(|r| r == dir)
}

/// Borra una instalación de LLMCC (nunca una ajena).
pub fn remove(install: &Path) -> std::io::Result<()> {
    let root = crate::paths::engines_dir();
    let dir = install.parent().unwrap_or(install);
    if !dir.starts_with(&root) || dir == root {
        return Err(std::io::Error::other(
            "solo se pueden borrar las versiones instaladas por LLMCC",
        ));
    }
    std::fs::remove_dir_all(dir)
}

/// Busca llama-server en todo el equipo (hasta 7 niveles, 45 s como mucho).
pub fn scan_all() -> Vec<PathBuf> {
    crate::paths::find_files(
        &[server_exe()],
        &crate::paths::search_roots(),
        7,
        std::time::Duration::from_secs(45),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn asset(name: &str, size: u64) -> Asset {
        Asset {
            name: name.into(),
            size,
            url: format!("http://x/{name}"),
            digest: None,
        }
    }

    fn release() -> Release {
        Release {
            tag: "b13019".into(),
            published_at: None,
            prerelease: true,
            assets: vec![
                asset("cudart-llama-bin-win-cuda-12.4-x64.zip", 391),
                asset("cudart-llama-bin-win-cuda-13.5-x64.zip", 426),
                asset("llama-b13019-bin-win-cpu-x64.zip", 25),
                asset("llama-b13019-bin-win-cpu-arm64.zip", 13),
                asset("llama-b13019-bin-win-cuda-12.4-x64.zip", 375),
                asset("llama-b13019-bin-win-cuda-13.5-x64.zip", 234),
                asset("llama-b13019-bin-win-rocm-10.0-x64.zip", 314),
                asset("llama-b13019-bin-win-vulkan-x64.zip", 38),
                asset("llama-b13019-bin-ubuntu-vulkan-x64.tar.gz", 40),
                asset("llama-b13019-bin-ubuntu-x64.tar.gz", 20),
                asset("llama-b13019-bin-ubuntu-cuda-12.8-x64.tar.gz", 300),
                asset("cudart-llama-b13019-bin-ubuntu-cuda-12.8-x64.tar.gz", 200),
            ],
        }
    }

    #[test]
    fn builds_from_version_and_tags() {
        assert_eq!(
            parse_build("1.1.1-dev (build 13007, commit 8f50b1db9)"),
            Some(13007)
        );
        assert_eq!(parse_build("b13019"), Some(13019));
        assert_eq!(parse_build("v1.1.1"), None);
        assert_eq!(parse_build("6000 (abcdef)"), None);
    }

    #[test]
    fn picks_the_right_package() {
        let r = release();
        let v = pick_package_for(&r, "vulkan", ("win", "x64")).unwrap();
        assert_eq!(v.main.name, "llama-b13019-bin-win-vulkan-x64.zip");
        assert!(v.extra.is_empty());
        let c = pick_package_for(&r, "cuda", ("win", "x64")).unwrap();
        assert_eq!(c.main.name, "llama-b13019-bin-win-cuda-13.5-x64.zip");
        assert_eq!(c.extra[0].name, "cudart-llama-bin-win-cuda-13.5-x64.zip");
        assert_eq!(c.total_size, 234 + 426);
        assert_eq!(
            pick_package_for(&r, "rocm", ("win", "x64")).unwrap().build,
            13019
        );
        assert_eq!(
            pick_package_for(&r, "cpu", ("win", "arm64"))
                .unwrap()
                .main
                .size,
            13
        );
        assert!(pick_package_for(&r, "sycl", ("win", "x64")).is_none());
        // Linux (.tar.gz; el de CPU sin backend en el nombre; cudart con versión).
        let l = pick_package_for(&r, "vulkan", ("ubuntu", "x64")).unwrap();
        assert_eq!(l.main.name, "llama-b13019-bin-ubuntu-vulkan-x64.tar.gz");
        assert_eq!(
            pick_package_for(&r, "cpu", ("ubuntu", "x64"))
                .unwrap()
                .main
                .name,
            "llama-b13019-bin-ubuntu-x64.tar.gz"
        );
        let lc = pick_package_for(&r, "cuda", ("ubuntu", "x64")).unwrap();
        assert_eq!(
            lc.extra[0].name,
            "cudart-llama-b13019-bin-ubuntu-cuda-12.8-x64.tar.gz"
        );
    }

    #[test]
    fn backends_from_dlls() {
        let d = tempfile::tempdir().unwrap();
        for f in [
            "ggml-vulkan.dll",
            "ggml-cpu-zen4.dll",
            "ggml-base.dll",
            "ggml.dll",
            "libggml-cuda.so",
        ] {
            std::fs::write(d.path().join(f), b"").unwrap();
        }
        assert_eq!(backends_in_dir(d.path()), ["cpu", "cuda", "vulkan"]);
    }

    #[tokio::test]
    async fn installs_a_package_from_a_zip() {
        // Paquete falso con carpeta raíz, servido por HTTP local.
        let mut buf = Vec::new();
        {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let o = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            z.start_file(format!("build/{}", server_exe()), o).unwrap();
            z.write_all(b"no es un exe").unwrap();
            z.start_file("build/ggml-vulkan.dll", o).unwrap();
            z.start_file("../escape.txt", o).unwrap();
            z.finish().unwrap();
        }
        let sha = download::hex(&<sha2::Sha256 as sha2::Digest>::digest(&buf));
        let srv = download::test_server::serve(buf.clone(), None).await;
        let pkg = Package {
            tag: "b1".into(),
            build: 1,
            backend: "vulkan".into(),
            main: Asset {
                name: "pkg.zip".into(),
                size: buf.len() as u64,
                url: srv.url.clone(),
                digest: Some(format!("sha256:{sha}")),
            },
            extra: vec![],
            total_size: buf.len() as u64,
        };
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("b1-vulkan");
        let p = Progress::default();
        let inst = install_into(&download::client(), &pkg, &dir, &p)
            .await
            .unwrap();
        assert!(inst.path.is_file());
        assert_eq!(inst.backends, ["vulkan"]);
        assert_eq!(
            inst.build,
            Some(1),
            "sin versión legible se usa la de la etiqueta"
        );
        assert!(!root.path().join("escape.txt").exists());
        assert!(
            !dir.with_extension("download").exists(),
            "el zip se borra al terminar"
        );
        assert_eq!(p.snapshot().0, buf.len() as u64);
    }

    #[test]
    fn never_replaces_data_roots() {
        use crate::paths::{data_dir, engines_dir, local_dir, models_dir};
        for d in [
            local_dir(),
            data_dir(),
            engines_dir(),
            models_dir(),
            PathBuf::from(r"C:\\"),
        ] {
            assert!(!safe_install_dir(&d), "{}", d.display());
        }
        assert!(safe_install_dir(&engines_dir().join("b1-vulkan")));
        // remove() tampoco borra la carpeta de motores ni la raíz local.
        assert!(remove(&engines_dir().join("llama-server.exe")).is_err());
        assert!(remove(&local_dir().join("llama-server.exe")).is_err());
    }

    #[test]
    fn remove_refuses_foreign_installs() {
        assert!(remove(Path::new(r"C:\Users\x\llama-otro\llama-server.exe")).is_err());
    }
}

#[cfg(all(test, windows))]
mod dll_tests {
    /// llama-server.exe suelto (sin sus DLL), con un `ggml-cuda.dll` falso:
    /// sin ventana de Windows, y el aviso habla de las DLL de CUDA.
    #[tokio::test]
    #[ignore]
    async fn missing_cuda_dlls() {
        let src = std::env::var("LLMCC_TEST_SERVER").expect("LLMCC_TEST_SERVER");
        let dir = std::env::temp_dir().join(format!("llmcc-dll-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("llama-server.exe");
        std::fs::copy(src, &exe).unwrap();
        std::fs::write(dir.join("ggml-cuda.dll"), b"x").unwrap();
        crate::engine::quiet_system_errors();
        let t = std::time::Instant::now();
        let (v, p) = super::check_version(&exe).await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(v.is_none());
        let p = p.expect("debe explicar el fallo");
        assert!(p.contains("CUDA"), "{p}");
        // En este equipo (AMD) debe decir que CUDA no sirve aquí.
        if !crate::hardware::gpu_vendors().contains(&crate::hardware::GpuVendor::Nvidia) {
            assert!(p.contains("NVIDIA") && p.contains("Vulkan"), "{p}");
        }
        eprintln!("{p}");
        assert!(t.elapsed().as_secs() < 5, "¿salió una ventana de Windows?");
    }
}
