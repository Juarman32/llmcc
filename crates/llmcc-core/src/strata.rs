//! Strata (github.com/Niko1221/Strata): servidor de inferencia con motor
//! propio (no es llama.cpp) y un catálogo cerrado de modelos (familia Qwen
//! sobre todo). LLMCC no lo reimplementa: maneja su herramienta oficial
//! (`strata`, el «Terminal») y lee su telemetría de solo lectura.
//!
//! - Instalación: `%LOCALAPPDATA%\Strata\terminal\current` (o `STRATA_DATA_DIR`).
//! - Plan / arranque / parada: `strata launch … --output json`.
//! - Actualizar: `strata update`; si no está instalado, el instalador oficial
//!   (`install.ps1`, que comprueba el SHA-256 y la firma del feed).
//! - Monitor: `GET /v1/telemetry` (esquema 1), el mismo que usa `strata monitor`.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub const REPO: &str = "Niko1221/Strata";
pub const INSTALL_PS1: &str =
    "https://github.com/Niko1221/Strata/releases/latest/download/install.ps1";
/// Puerto por defecto en LLMCC: Strata usa 8080, el mismo que el router de Hermes.
pub const DEFAULT_PORT: u16 = 8090;

/// Carpeta de datos de Strata.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("STRATA_DATA_DIR") {
        return Some(PathBuf::from(d));
    }
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Strata"))
    } else {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share/strata"))
    }
}

/// Raíz del Terminal instalado (la que tiene `strata.py`).
pub fn terminal_root() -> Option<PathBuf> {
    let r = data_dir()?.join("terminal").join("current");
    r.join("strata.py").is_file().then_some(r)
}

fn no_window(c: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = c;
}

/// `strata …` sin pasar por `strata.cmd`: el Python privado del Terminal con
/// el mismo entorno que pone su lanzador.
pub fn command(root: &Path) -> Command {
    let py = if cfg!(windows) {
        root.join("python").join("python.exe")
    } else {
        root.join("python").join("bin").join("python3")
    };
    let mut c = if py.is_file() {
        crate::proc::cmd(py)
    } else {
        crate::proc::cmd(if cfg!(windows) { "python" } else { "python3" })
    };
    c.arg(root.join("strata.py"))
        .current_dir(root)
        .env("PYTHONUTF8", "1")
        .env("PYTHONNOUSERSITE", "1")
        .env("NO_COLOR", "1")
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH")
        .stdin(Stdio::null());
    no_window(&mut c);
    c
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installed {
    pub root: PathBuf,
    /// Versión del producto (`0.2.29`).
    pub version: String,
    /// Versión del Terminal (`0.1.78`).
    pub build: Option<String>,
}

/// `strata 0.2.29 (build 0.1.78; python …)` → (`0.2.29`, `0.1.78`).
pub fn parse_version(s: &str) -> Option<(String, Option<String>)> {
    let rest = s.trim().strip_prefix("strata ")?;
    let version = rest.split_whitespace().next()?.to_string();
    let build = rest
        .split("build ")
        .nth(1)
        .and_then(|b| b.split([';', ')']).next())
        .map(|b| b.trim().to_string());
    Some((version, build))
}

/// Strata instalado y su versión (`None` si no está o no arranca).
pub fn installed() -> Option<Installed> {
    let root = terminal_root()?;
    let out = run(&root, &["--version"], Duration::from_secs(30)).ok()?;
    let (version, build) = parse_version(&out.stdout)?;
    Some(Installed {
        root,
        version,
        build,
    })
}

/// Última versión publicada (etiqueta de la release, sin la `v`).
pub async fn latest_release(client: &reqwest::Client) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Rel {
        tag_name: String,
    }
    let r: Rel = client
        .get(format!(
            "https://api.github.com/repos/{REPO}/releases/latest"
        ))
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("no se pudo consultar GitHub: {e}"))?
        .error_for_status()
        .map_err(|e| format!("GitHub respondió con error: {e}"))?
        .json()
        .await
        .map_err(|e| format!("respuesta de GitHub ilegible: {e}"))?;
    Ok(r.tag_name.trim_start_matches('v').to_string())
}

/// `a` es más nueva que `b` (comparación numérica por partes).
pub fn newer(a: &str, b: &str) -> bool {
    let p = |s: &str| -> Vec<u64> { s.split('.').map(|x| x.parse().unwrap_or(0)).collect() };
    p(a) > p(b)
}

#[derive(Debug, Clone, Serialize)]
pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Ejecuta `strata args…` y espera (con límite de tiempo).
pub fn run(root: &Path, args: &[&str], timeout: Duration) -> Result<Output, String> {
    let mut c = command(root);
    c.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c
        .spawn()
        .map_err(|e| format!("no se pudo ejecutar strata: {e}"))?;
    let out = child.stdout.take();
    let err = child.stderr.take();
    let t_out = std::thread::spawn(move || read_all(out));
    let t_err = std::thread::spawn(move || read_all(err));
    let t0 = std::time::Instant::now();
    let code = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s.code();
        }
        if t0.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "strata {} no terminó en {} s",
                args.join(" "),
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    Ok(Output {
        code,
        stdout: t_out.join().unwrap_or_default(),
        stderr: t_err.join().unwrap_or_default(),
    })
}

fn read_all<R: std::io::Read>(r: Option<R>) -> String {
    let mut s = String::new();
    if let Some(mut r) = r {
        let _ = r.read_to_string(&mut s);
    }
    s
}

/// Ejecuta `strata args…` pasando cada línea (de stdout y stderr) a `line`.
/// Para lo largo: arrancar un modelo o actualizar.
pub fn run_streaming(
    root: &Path,
    args: &[String],
    mut line: impl FnMut(&str) + Send,
) -> Result<Output, String> {
    let mut c = command(root);
    c.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    run_child(c, &mut line, None)
}

/// PID de la descarga en curso (para poder cancelarla).
static DOWNLOAD_PID: std::sync::Mutex<Option<u32>> = std::sync::Mutex::new(None);
static DOWNLOAD_CANCELLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() < 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Descarga (y prepara) una compilación del catálogo sin arrancarla:
/// `strata install --family F --model M --yes --no-start --output jsonl`.
/// En la versión Terminal, el instalador solo descarga y prepara el modelo
/// (nada de pip, motores ni compiladores). Se puede reanudar si se corta.
pub fn download(
    root: &Path,
    family: &str,
    model: &str,
    mut line: impl FnMut(&str) + Send,
) -> Result<Output, String> {
    if !safe_name(family) || !safe_name(model) {
        return Err("familia o compilación no válidas".into());
    }
    {
        let mut g = DOWNLOAD_PID.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_some() {
            return Err("ya hay una descarga en marcha".into());
        }
        *g = Some(0);
        DOWNLOAD_CANCELLED.store(false, std::sync::atomic::Ordering::SeqCst);
    }
    let mut c = command(root);
    c.args([
        "install",
        "--",
        "--family",
        family,
        "--model",
        model,
        "--yes",
        "--no-start",
        "--no-browser",
        "--output",
        "jsonl",
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut fmt = |l: &str| {
        let l = l.rsplit('\r').next().unwrap_or(l).trim();
        if l.is_empty() {
            return;
        }
        match serde_json::from_str::<serde_json::Value>(l) {
            Ok(v) if v.get("event").is_some() => {
                let txt = |k: &str| v[k].as_str().unwrap_or("").to_string();
                let out = match v["event"].as_str().unwrap_or("") {
                    "step" => format!("▸ {}", txt("title")),
                    "ok" => format!("✓ {}", txt("message")),
                    "warning" => format!("⚠ {}", txt("message")),
                    "error" => format!("✗ {}", txt("message")),
                    "done" => "✓ Descarga terminada".to_string(),
                    "progress" => {
                        let (d, t) = (
                            v["done_bytes"].as_f64().unwrap_or(0.0),
                            v["total_bytes"].as_f64().unwrap_or(0.0).max(1.0),
                        );
                        format!(
                            "{}: {:.2} / {:.2} GB ({}%)",
                            txt("label"),
                            d / 1e9,
                            t / 1e9,
                            ((d / t) * 100.0).floor() as u32
                        )
                    }
                    _ => return,
                };
                line(&out);
            }
            _ => line(l),
        }
    };
    let r = run_child(c, &mut fmt, Some(&DOWNLOAD_PID));
    *DOWNLOAD_PID.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if DOWNLOAD_CANCELLED.swap(false, std::sync::atomic::Ordering::SeqCst) {
        return Err(
            "descarga cancelada (lo bajado se conserva: al volver a descargarla sigue donde iba)"
                .into(),
        );
    }
    r
}

/// Cancela la descarga en curso (lo bajado se conserva y se reanuda luego).
pub fn cancel_download() -> Result<bool, String> {
    let pid = *DOWNLOAD_PID.lock().unwrap_or_else(|e| e.into_inner());
    match pid {
        Some(pid) if pid != 0 => {
            DOWNLOAD_CANCELLED.store(true, std::sync::atomic::Ordering::SeqCst);
            let mut c = crate::proc::cmd("taskkill");
            c.args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            no_window(&mut c);
            c.status().map_err(|e| e.to_string())?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn run_child(
    mut c: Command,
    line: &mut (dyn FnMut(&str) + Send),
    pid_sink: Option<&std::sync::Mutex<Option<u32>>>,
) -> Result<Output, String> {
    let mut child = c.spawn().map_err(|e| format!("no se pudo ejecutar: {e}"))?;
    if let Some(s) = pid_sink {
        *s.lock().unwrap_or_else(|e| e.into_inner()) = Some(child.id());
    }
    let (tx, rx) = std::sync::mpsc::channel::<(bool, String)>();
    let mut readers = Vec::new();
    for (is_err, pipe) in [
        (
            false,
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        ),
        (
            true,
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        ),
    ] {
        let tx = tx.clone();
        if let Some(p) = pipe {
            readers.push(std::thread::spawn(move || {
                for l in BufReader::new(p).lines().map_while(Result::ok) {
                    let _ = tx.send((is_err, l));
                }
            }));
        }
    }
    drop(tx);
    let (mut stdout, mut stderr) = (String::new(), String::new());
    for (is_err, l) in rx {
        let clean = l.trim_end();
        if !clean.trim().is_empty() {
            line(clean.trim());
        }
        let buf = if is_err { &mut stderr } else { &mut stdout };
        buf.push_str(clean);
        buf.push('\n');
    }
    for r in readers {
        let _ = r.join();
    }
    let code = child.wait().map_err(|e| e.to_string())?.code();
    Ok(Output {
        code,
        stdout,
        stderr,
    })
}

/// Opciones del configurador → flags de `strata launch`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LaunchOptions {
    /// Archivos de modelo propios (un .gguf o una carpeta de partes).
    pub model_path: Option<String>,
    /// Tamaño/cuantización del catálogo (`q2_0`, `ud-q4_k_xl`…) cuando no hay archivos propios.
    pub model: Option<String>,
    pub family: Option<String>,
    /// `32k`, `64k`, `128k`, `256k` o un número.
    pub context: Option<String>,
    /// `int8`, `q4_0`, `k8v4`, `fp16`.
    pub kv: Option<String>,
    /// `off`, `on`, `gpu`, `cpu`.
    pub vision: Option<String>,
    /// `on`, `off`, `auto`.
    pub mtp: Option<String>,
    /// `on`, `off`.
    pub thinking: Option<String>,
    pub parallel: Option<u32>,
    pub port: Option<u16>,
}

impl LaunchOptions {
    /// Flags comunes al plan y al arranque. Siempre local (127.0.0.1).
    pub fn args(&self) -> Vec<String> {
        let mut a = vec!["launch".to_string()];
        let mut opt = |k: &str, v: &Option<String>| {
            if let Some(v) = v.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                a.push(k.into());
                a.push(v.into());
            }
        };
        opt("--model-path", &self.model_path);
        opt("--model", &self.model);
        opt("--family", &self.family);
        opt("--context", &self.context);
        opt("--kv", &self.kv);
        opt("--vision", &self.vision);
        opt("--mtp", &self.mtp);
        opt("--thinking", &self.thinking);
        if let Some(p) = self.parallel {
            a.push("--parallel".into());
            a.push(p.to_string());
        }
        a.push("--access".into());
        a.push("local".into());
        a.push("--port".into());
        a.push(self.port.unwrap_or(DEFAULT_PORT).to_string());
        a
    }
}

/// Qué haría `strata launch` con estas opciones, sin cambiar nada.
pub fn plan(root: &Path, o: &LaunchOptions) -> Result<serde_json::Value, String> {
    let mut args = o.args();
    args.extend(["--plan", "--output", "json"].map(String::from));
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run(root, &a, Duration::from_secs(120))?;
    parse_json_out(&out)
}

/// Último objeto JSON de la salida (o el error legible de Strata).
fn parse_json_out(out: &Output) -> Result<serde_json::Value, String> {
    let text = out.stdout.trim();
    let v = serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .or_else(|| {
            text.lines()
                .rev()
                .find_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok())
        });
    match v {
        Some(v) => Ok(v),
        None => {
            let msg = [out.stderr.trim(), text]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or("strata no devolvió nada")
                .lines()
                .rev()
                .take(6)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");
            Err(msg)
        }
    }
}

/// Catálogo de Strata para este PC (familias, compilaciones, tamaño y si cabe).
/// Strata no lo da por la línea de órdenes: se lee con su propio código
/// (`strata_cli.launch.catalog`), en solo lectura.
pub fn catalog(root: &Path) -> Result<serde_json::Value, String> {
    const PY: &str = r#"
import json, sys
sys.path.insert(0, '.')
from strata_cli.launch import catalog as C
cat = C.Catalog(); hw = cat.hardware(); out = []
for r in cat.rows(hw):
    d = r.__dict__ if hasattr(r, '__dict__') else r._asdict()
    out.append({k: d.get(k) for k in ('family', 'family_title', 'model', 'display_name', 'about', 'download_gb', 'need_vram_gb', 'need_ram_gb', 'words', 'experimental', 'recommended', 'custom', 'installed', 'disk_need_gb', 'disk_free_gb')})
try:
    data_dir = str(cat.strata.data_dir())
except Exception:
    data_dir = None
print(json.dumps({'ok': True, 'rows': out, 'ram_gb': hw.get('ram_gb'), 'disk_free_gb': hw.get('disk_free_gb'), 'data_dir': data_dir, 'gpus': [{'name': g.get('name'), 'vram_gb': g.get('vram_gb'), 'usable': g.get('usable')} for g in hw.get('gpus') or []]}))
"#;
    let py = if cfg!(windows) {
        root.join("python").join("python.exe")
    } else {
        root.join("python").join("bin").join("python3")
    };
    let mut c = crate::proc::cmd(if py.is_file() {
        py
    } else {
        PathBuf::from("python")
    });
    c.args(["-c", PY])
        .current_dir(root)
        .env("PYTHONUTF8", "1")
        .env("PYTHONNOUSERSITE", "1")
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    no_window(&mut c);
    let o = c
        .output()
        .map_err(|e| format!("no se pudo leer el catálogo de Strata: {e}"))?;
    let out = Output {
        code: o.status.code(),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    };
    parse_json_out(&out)
}

/// `strata scan PATH`: qué son esos archivos para Strata (por contenido, sin
/// escribir nada) y si se pueden arrancar.
pub fn scan(root: &Path, path: &str) -> Result<serde_json::Value, String> {
    let out = run(
        root,
        &["scan", path, "--output", "json"],
        Duration::from_secs(180),
    )?;
    parse_json_out(&out)
}

/// Arranca el servidor (descarga lo que falte) y vuelve cuando está sirviendo.
/// El servidor sigue en marcha por su cuenta.
pub fn start(
    root: &Path,
    o: &LaunchOptions,
    line: impl FnMut(&str) + Send,
) -> Result<Output, String> {
    let mut args = o.args();
    args.extend(["--yes", "--no-tui"].map(String::from));
    let out = run_streaming(root, &args, line)?;
    if out.code == Some(0) {
        Ok(out)
    } else {
        Err(tail(&out, 8))
    }
}

/// Para lo que arrancó `strata launch`.
pub fn stop(root: &Path) -> Result<String, String> {
    let out = run(root, &["launch", "--stop"], Duration::from_secs(90))?;
    if out.code == Some(0) {
        Ok(tail(&out, 4))
    } else {
        Err(tail(&out, 8))
    }
}

/// `strata launch --status` (texto: Strata no da JSON aquí).
pub fn status_text(root: &Path) -> Result<String, String> {
    let out = run(root, &["launch", "--status"], Duration::from_secs(30))?;
    Ok(tail(&out, 12))
}

/// Últimas líneas útiles de una salida.
pub fn tail(out: &Output, n: usize) -> String {
    let all: Vec<&str> = out
        .stdout
        .lines()
        .chain(out.stderr.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    all[all.len().saturating_sub(n)..].join("\n")
}

/// Actualiza Strata (Terminal y motor). Si un modelo está sirviendo, lo para
/// y lo vuelve a arrancar al acabar.
pub fn update(root: &Path, line: impl FnMut(&str) + Send) -> Result<Output, String> {
    let args: Vec<String> = ["update", "--yes", "--stop-model", "--start-again"]
        .map(String::from)
        .to_vec();
    let out = run_streaming(root, &args, line)?;
    if out.code == Some(0) {
        Ok(out)
    } else {
        Err(tail(&out, 8))
    }
}

/// Instala el Terminal con el instalador oficial (Windows): lo descarga a una
/// carpeta temporal propia y lo ejecuta. El instalador comprueba el SHA-256
/// del archivo y la firma del feed antes de dejar nada instalado.
#[cfg(windows)]
pub async fn install(
    client: &reqwest::Client,
    mut line: impl FnMut(&str) + Send + 'static,
) -> Result<Output, String> {
    let script = client
        .get(INSTALL_PS1)
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("no se pudo descargar el instalador de Strata: {e}"))?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    if !script.contains("Strata Terminal") || !script.contains("Get-FileHash") {
        return Err(
            "el instalador descargado no tiene el aspecto esperado; no se ha ejecutado".into(),
        );
    }
    let dir = std::env::temp_dir().join(format!("llmcc-strata-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("install.ps1");
    std::fs::write(&file, script).map_err(|e| e.to_string())?;
    let res = tokio::task::spawn_blocking(move || {
        let mut c = crate::proc::cmd("powershell.exe");
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        no_window(&mut c);
        let r = run_child(c, &mut line, None);
        let _ = std::fs::remove_dir_all(&dir);
        r
    })
    .await
    .map_err(|e| e.to_string())??;
    if res.code == Some(0) && terminal_root().is_some() {
        Ok(res)
    } else {
        Err(tail(&res, 8))
    }
}

/// Instantánea de telemetría (esquema 1). Si el servidor es antiguo y no
/// tiene `/v1/telemetry`, `Err`.
pub async fn telemetry(
    client: &reqwest::Client,
    base_url: &str,
    key: Option<&str>,
) -> Result<serde_json::Value, String> {
    let mut req = client
        .get(format!("{}/v1/telemetry", base_url.trim_end_matches('/')))
        .timeout(Duration::from_secs(4));
    if let Some(k) = key.filter(|k| !k.is_empty()) {
        req = req.bearer_auth(k);
    }
    let r = req.send().await.map_err(|e| {
        if e.is_connect() {
            "sin conexión".to_string()
        } else {
            e.to_string()
        }
    })?;
    match r.status().as_u16() {
        200 => r
            .json()
            .await
            .map_err(|e| format!("telemetría ilegible: {e}")),
        401 | 403 => Err("el servidor pide una clave para la telemetría".into()),
        404 => Err("este servidor no publica /v1/telemetry (versión antigua)".into()),
        s => Err(format!("el servidor respondió {s}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_line() {
        let (v, b) =
            parse_version("strata 0.2.29 (build 0.1.78; python 3.12.15 at C:\\x\\python.exe)\n")
                .unwrap();
        assert_eq!(v, "0.2.29");
        assert_eq!(b.as_deref(), Some("0.1.78"));
        assert!(parse_version("otra cosa").is_none());
        assert!(newer("0.2.29", "0.2.13"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(!newer("0.2.29", "0.2.29"));
    }

    #[test]
    fn launch_flags_are_local() {
        let o = LaunchOptions {
            model_path: Some("C:\\m\\a.gguf".into()),
            context: Some("32k".into()),
            vision: Some("off".into()),
            parallel: Some(2),
            ..Default::default()
        };
        let a = o.args();
        assert_eq!(a[0], "launch");
        assert!(a.windows(2).any(|w| w == ["--access", "local"]));
        assert!(a.windows(2).any(|w| w == ["--port", "8090"]));
        assert!(a.windows(2).any(|w| w == ["--parallel", "2"]));
        assert!(!a.iter().any(|x| x == "--kv"));
    }
}

#[cfg(test)]
mod real {
    /// Contra el Strata instalado en este PC (no corre por defecto).
    #[test]
    #[ignore]
    fn status_real() {
        let root = super::terminal_root().expect("Strata instalado");
        let o = super::run(
            &root,
            &["launch", "--status", "--output", "json"],
            std::time::Duration::from_secs(60),
        )
        .unwrap();
        println!("code {:?}\nOUT {}\nERR {}", o.code, o.stdout, o.stderr);
    }
}

#[cfg(test)]
mod real_catalog {
    #[test]
    #[ignore]
    fn catalog_real() {
        let root = super::terminal_root().expect("Strata instalado");
        let v = super::catalog(&root).unwrap();
        let rows = v["rows"].as_array().unwrap();
        assert!(
            rows.iter()
                .any(|r| r["family"] == "qwen4-35b-a3b" && r["model"] == "UD-IQ4_XS")
        );
        println!("{} filas", rows.len());
    }
}

// ---------------------------------------------------------------------------
// Modelos instalados en Strata (los que bajó o preparó) y cómo quitarlos.

/// Algo que se borraría al quitar un modelo de Strata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RemovalItem {
    pub path: PathBuf,
    pub bytes: u64,
    pub dir: bool,
}

/// Un modelo instalado en Strata (`strata models list --installed`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InstalledModel {
    pub id: String,
    pub name: String,
    pub context_tokens: Option<u64>,
    pub config: PathBuf,
    /// Carpeta de tus propios GGUF (no se borra nunca).
    pub own_dir: Option<PathBuf>,
    /// Lo que bajó o preparó Strata para este modelo (y sus ajustes).
    pub items: Vec<RemovalItem>,
    pub total_bytes: u64,
}

fn size_of(p: &Path) -> u64 {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::read_dir(p)
            .map(|rd| rd.flatten().map(|e| size_of(&e.path())).sum())
            .unwrap_or(0),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

fn under(p: &Path, dir: &Path) -> bool {
    let low = |x: &Path| x.to_string_lossy().replace('/', "\\").to_lowercase();
    let (p, d) = (low(p), low(dir));
    p == d || p.starts_with(&(d.trim_end_matches('\\').to_string() + "\\"))
}

/// ¿Es una carpeta que llenó Strata? (`prepared/…`, o todo lo que tiene lleva su
/// marca de descarga `.done` / `.prepared.json`).
fn strata_owned_dir(d: &Path) -> bool {
    if d.parent()
        .and_then(|p| p.file_name())
        .is_some_and(|n| n.eq_ignore_ascii_case("prepared"))
    {
        return true;
    }
    let Ok(rd) = std::fs::read_dir(d) else {
        return false;
    };
    let names: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    !names.is_empty()
        && names.iter().all(|n| {
            n.ends_with(".done")
                || n.ends_with(".prepared.json")
                || names.contains(&format!("{n}.done"))
                || names.contains(&format!("{n}.prepared.json"))
        })
}

/// Nombres de carpeta que nunca se borran enteros.
fn protected_dir(d: &Path) -> bool {
    let n = d
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    d.components().count() < 3
        || [
            "models", "packs", "prepared", "ai", "strata", "install", "terminal",
        ]
        .contains(&n.as_str())
}

/// Lo que se quitaría de un modelo instalado, a partir de su configuración.
pub fn removal_items(config: &Path) -> Result<(serde_json::Value, Vec<RemovalItem>), String> {
    let text = std::fs::read_to_string(config).map_err(|e| format!("{}: {e}", config.display()))?;
    let cfg: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let own = cfg["own_gguf_dir"].as_str().map(PathBuf::from);
    let mut cands: Vec<PathBuf> = cfg["args"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .filter(|s| s.contains(":\\") || s.starts_with('/'))
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default();
    if let Some(t) = cfg["tokenizer"].as_str().map(PathBuf::from) {
        // El tokenizador vive dentro del paquete (`packs/<id>/tokenizer`): se va el paquete.
        cands.push(t.parent().map(Path::to_path_buf).unwrap_or(t));
    }
    let mut out: Vec<PathBuf> = Vec::new();
    let push = |p: PathBuf, out: &mut Vec<PathBuf>| {
        if !out.iter().any(|q| under(&p, q)) {
            out.retain(|q| !under(q, &p));
            out.push(p);
        }
    };
    for p in cands {
        if !p.exists() || own.as_ref().is_some_and(|o| under(&p, o)) {
            continue;
        }
        if p.is_dir() {
            if !protected_dir(&p)
                && p.parent()
                    .and_then(|x| x.file_name())
                    .is_some_and(|n| n.eq_ignore_ascii_case("packs"))
            {
                push(p, &mut out);
            }
            continue;
        }
        match p.parent() {
            Some(d)
                if !protected_dir(d)
                    && strata_owned_dir(d)
                    && !own.as_ref().is_some_and(|o| under(o, d)) =>
            {
                push(d.to_path_buf(), &mut out)
            }
            _ => {
                let done = PathBuf::from(format!("{}.done", p.display()));
                push(p, &mut out);
                if done.exists() {
                    push(done, &mut out);
                }
            }
        }
    }
    // Sus ajustes en la carpeta de instalación de Strata.
    if let (Some(dir), Some(name)) = (
        config.parent(),
        cfg["model_name"].as_str().or(config
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.trim_start_matches("strata-"))),
    ) {
        let id = config
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .trim_start_matches("strata-")
            .to_string();
        let _ = name;
        for f in [
            format!("strata-{id}.json"),
            format!("run-{id}.bat"),
            format!("run-{id}.sh"),
            format!("strata-{id}.log"),
        ] {
            let p = dir.join(f);
            if p.is_file() {
                push(p, &mut out);
            }
        }
    }
    let items = out
        .into_iter()
        .map(|p| RemovalItem {
            bytes: size_of(&p),
            dir: p.is_dir(),
            path: p,
        })
        .collect();
    Ok((cfg, items))
}

/// Modelos instalados en Strata con lo que ocupan.
pub fn installed_models(root: &Path) -> Result<Vec<InstalledModel>, String> {
    let out = run(
        root,
        &["models", "list", "--installed", "--output", "json"],
        Duration::from_secs(60),
    )?;
    let v = parse_json_out(&out)?;
    let mut list = Vec::new();
    for m in v["models"].as_array().cloned().unwrap_or_default() {
        let Some(cfg_path) = m["source_config"].as_str().map(PathBuf::from) else {
            continue;
        };
        let Ok((cfg, items)) = removal_items(&cfg_path) else {
            continue;
        };
        let total_bytes = items.iter().map(|i| i.bytes).sum();
        list.push(InstalledModel {
            id: m["id"].as_str().unwrap_or("").to_string(),
            name: m["name"].as_str().unwrap_or("").to_string(),
            context_tokens: m["context_tokens"].as_u64(),
            config: cfg_path,
            own_dir: cfg["own_gguf_dir"].as_str().map(PathBuf::from),
            items,
            total_bytes,
        });
    }
    Ok(list)
}

/// Quita un modelo instalado: lo manda a la Papelera de reciclaje (Windows).
/// Lo que se borra se vuelve a calcular aquí (no se fía de la interfaz).
pub fn remove_installed(root: &Path, id: &str) -> Result<InstalledModel, String> {
    let m = installed_models(root)?
        .into_iter()
        .find(|m| m.id == id)
        .ok_or_else(|| format!("Strata no tiene instalado «{id}»"))?;
    if m.items.is_empty() {
        return Err("no hay nada que quitar".into());
    }
    #[cfg(windows)]
    {
        let list =
            std::env::temp_dir().join(format!("llmcc-strata-remove-{}.txt", std::process::id()));
        let text: String = m
            .items
            .iter()
            .map(|i| format!("{}\n", i.path.display()))
            .collect();
        std::fs::write(&list, text).map_err(|e| e.to_string())?;
        const PS: &str = "Add-Type -AssemblyName Microsoft.VisualBasic; $ErrorActionPreference='Stop'; \
            foreach ($p in Get-Content -LiteralPath $env:LLMCC_LIST -Encoding UTF8) { if (-not $p) { continue }; \
            if (Test-Path -LiteralPath $p -PathType Container) { [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory($p, 'OnlyErrorDialogs', 'SendToRecycleBin') } \
            elseif (Test-Path -LiteralPath $p) { [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($p, 'OnlyErrorDialogs', 'SendToRecycleBin') } }";
        let mut c = crate::proc::cmd("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-Command", PS])
            .env("LLMCC_LIST", &list)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        no_window(&mut c);
        let o = c.output().map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&list);
        let left: Vec<_> = m
            .items
            .iter()
            .filter(|i| i.path.exists())
            .map(|i| i.path.display().to_string())
            .collect();
        if !left.is_empty() {
            return Err(format!(
                "no se pudo quitar todo ({}): {}",
                left.join(", "),
                String::from_utf8_lossy(&o.stderr).trim()
            ));
        }
    }
    #[cfg(not(windows))]
    for i in &m.items {
        if i.dir {
            std::fs::remove_dir_all(&i.path)
        } else {
            std::fs::remove_file(&i.path)
        }
        .map_err(|e| e.to_string())?;
    }
    Ok(m)
}

/// `strata scan` de varias carpetas a la vez (para listar solo lo que Strata sirve).
pub fn scan_dirs(root: &Path, dirs: &[PathBuf]) -> Vec<serde_json::Value> {
    let hs: Vec<_> = dirs
        .iter()
        .filter(|d| d.is_dir())
        .take(24)
        .map(|d| {
            let (root, d) = (root.to_path_buf(), d.clone());
            std::thread::spawn(move || scan(&root, &d.to_string_lossy()).ok())
        })
        .collect();
    hs.into_iter()
        .filter_map(|h| h.join().ok().flatten())
        .collect()
}

#[cfg(test)]
mod removal_tests {
    use super::*;

    #[test]
    fn removal_keeps_own_files_and_takes_strata_dirs() {
        let base = std::env::temp_dir().join(format!("llmcc-rm-{}", std::process::id()));
        let own = base.join("mine").join("UD-IQ4_XS");
        let prep = base
            .join("data")
            .join("models")
            .join("q4")
            .join("prepared")
            .join("UD-IQ4_XS");
        let pack = base.join("data").join("packs").join("q4-ud-iq4_xs");
        let dl = base.join("data").join("models").join("ink");
        let inst = base.join("install");
        for d in [&own, &prep, &pack.join("tokenizer"), &dl, &inst] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(own.join("m-00002.gguf"), "x").unwrap();
        std::fs::write(prep.join("trunk.gguf"), "xx").unwrap();
        std::fs::write(dl.join("m.strata"), "xxx").unwrap();
        std::fs::write(dl.join("m.strata.done"), "").unwrap();
        let cfg = serde_json::json!({
            "args": ["--pack", pack, "--native", prep.join("trunk.gguf"), "--ple-gguf", own.join("m-00002.gguf"), "--x", dl.join("m.strata")],
            "tokenizer": pack.join("tokenizer"), "own_gguf_dir": own, "model_name": "q4-ud-iq4_xs"
        });
        let cp = inst.join("strata-q4-ud-iq4_xs.json");
        std::fs::write(&cp, cfg.to_string()).unwrap();
        std::fs::write(inst.join("run-q4-ud-iq4_xs.bat"), "").unwrap();
        let (_, items) = removal_items(&cp).unwrap();
        let paths: Vec<_> = items.iter().map(|i| i.path.clone()).collect();
        assert!(
            paths.contains(&prep) && paths.contains(&pack) && paths.contains(&dl),
            "{paths:?}"
        );
        assert!(paths.contains(&cp) && paths.contains(&inst.join("run-q4-ud-iq4_xs.bat")));
        assert!(!paths.iter().any(|p| under(p, &own)), "nunca tus archivos");
        assert_eq!(items.iter().find(|i| i.path == dl).unwrap().bytes, 3);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    #[ignore]
    fn installed_real() {
        let root = terminal_root().unwrap();
        for m in installed_models(&root).unwrap() {
            println!(
                "{} {:.1} GB own={:?}",
                m.id,
                m.total_bytes as f64 / 1e9,
                m.own_dir
            );
            for i in &m.items {
                println!("   {} {}", i.path.display(), i.bytes);
            }
        }
    }
}
