//! Capa fina de comandos Tauri sobre `llmcc-core`. Toda la lógica vive en el núcleo
//! para que la CLI y el futuro servicio la compartan.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use llmcc_core::engine::{self, Engine, EngineSnapshot, LaunchConfig};
use llmcc_core::estimate::{self, Assessment, Assumptions, Budget, Estimate, EstimateParams};
use llmcc_core::library::{self, LibraryEntry, ScanReport};
use llmcc_core::monitor::{self, Bench, Counters, Sample};
use llmcc_core::params::{self, Catalog, Options, ProfileOptions};
use llmcc_core::store::{self, NewRun, Profile, Run, RunUpdate, Store, keys};
use llmcc_core::{HardwareReport, ModelInfo, agent, hermes};
use llmcc_core::{
    advise, applog, calibrate, diagnose, download, focus, hf, installs, portable, preflight, rules,
    scenarios, tasks,
};
use serde::{Deserialize, Serialize};
use tauri::{Manager, State, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::Mutex;

type Db = Arc<std::sync::Mutex<Store>>;

/// Instalación de llama.cpp en curso (una cada vez).
struct InstallJob {
    package: installs::Package,
    progress: Arc<download::Progress>,
    result: Option<Result<installs::EngineInstall, String>>,
}

#[derive(Serialize)]
struct InstallStatus {
    tag: String,
    backend: String,
    done: u64,
    total: u64,
    finished: bool,
    error: Option<String>,
    install: Option<installs::EngineInstall>,
}

/// Descarga de un modelo de Hugging Face en curso.
struct HfJob {
    repo: String,
    quant: String,
    progress: Arc<download::Progress>,
    /// Id del modelo en la biblioteca al terminar.
    result: Option<Result<i64, String>>,
}

#[derive(Serialize)]
struct HfJobStatus {
    repo: String,
    quant: String,
    done: u64,
    total: u64,
    finished: bool,
    error: Option<String>,
    model_id: Option<i64>,
}

/// Muestras del motor en marcha (para la gráfica y los benchmarks).
struct Monitor {
    run_id: Option<i64>,
    model_id: Option<i64>,
    params: serde_json::Value,
    estimate: Option<serde_json::Value>,
    engine_version: Option<String>,
    started: std::time::Instant,
    samples: std::collections::VecDeque<Sample>,
    counters: Option<Counters>,
    peak_ram: Option<u64>,
    peak_vram: Option<u64>,
    bench: Option<Bench>,
    saved: Option<i64>,
    /// (VRAM real − estimada) / estimada, con el modelo cargado.
    deviation: Option<f64>,
}

/// 10 minutos a una muestra cada 2 s.
const MAX_SAMPLES: usize = 300;

#[derive(Serialize)]
struct MonitorView {
    model_id: Option<i64>,
    samples: Vec<Sample>,
    peak_ram: Option<u64>,
    peak_vram: Option<u64>,
    /// Medias desde el arranque (de `/metrics`).
    avg_prompt_tps: Option<f64>,
    avg_gen_tps: Option<f64>,
    /// `false` si esta versión de llama-server no da `/metrics`.
    metrics: bool,
    bench: Option<Bench>,
    saved: Option<i64>,
    deviation: Option<f64>,
}

#[derive(Serialize)]
struct HfFit {
    estimate: Estimate,
    assessment: Assessment,
    context_length: Option<u64>,
    architecture: String,
}

struct AppState {
    engine: Mutex<Option<Arc<Engine>>>,
    hf_job: Arc<std::sync::Mutex<Option<HfJob>>>,
    /// Cabeceras remotas ya leídas (repo/archivo → modelo).
    hf_cache: std::sync::Mutex<std::collections::HashMap<String, ModelInfo>>,
    install: Arc<std::sync::Mutex<Option<InstallJob>>>,
    monitor: Arc<std::sync::Mutex<Option<Monitor>>>,
    /// Catálogos de parámetros ya leídos (ruta del binario → fecha del archivo y catálogo).
    catalogs:
        std::sync::Mutex<std::collections::HashMap<PathBuf, (std::time::SystemTime, Arc<Catalog>)>>,
    /// La base de datos, o por qué no se pudo abrir (la app sigue funcionando
    /// sin biblioteca).
    db: Result<Db, String>,
    /// Diagnóstico de la última carga que falló o fue mal (desbordamiento,
    /// lentitud…).
    last_diag: Arc<std::sync::Mutex<Option<LoadDiagnosis>>>,
    /// Verificación de la malla de reglas tras la última carga.
    last_load_check: Arc<std::sync::Mutex<Option<LoadCheck>>>,
    /// Chat agéntico: confirmaciones pendientes y cancelaciones.
    chat: Arc<ChatState>,
}

/// Lo pedido frente a lo que llama-server dijo que hizo al cargar.
#[derive(Clone, Serialize, Deserialize)]
struct LoadCheck {
    at: i64,
    model: String,
    expect: rules::LoadExpect,
    facts: rules::LoadFacts,
    findings: Vec<rules::Finding>,
}

/// Lo que se sabe de una carga que falló o fue mal, ya explicado.
#[derive(Clone, Serialize)]
struct LoadDiagnosis {
    at: i64,
    model: String,
    /// La carga terminó en error (si no, es un aviso sobre una carga que funcionó).
    failed: bool,
    message: Option<String>,
    findings: Vec<diagnose::Finding>,
    /// Últimas líneas del registro, sin rutas privadas.
    log_tail: Vec<String>,
}

fn load_context(
    model: &std::path::Path,
    params: &EstimateParams,
    port: u16,
) -> diagnose::LoadContext {
    let info = llmcc_core::gguf::read_model(model).ok();
    diagnose::LoadContext {
        port: Some(port),
        n_ctx: Some(params.n_ctx),
        n_ctx_train: info.as_ref().and_then(|m| m.context_length),
        has_chat_template: info.as_ref().map(|m| m.has_chat_template),
        model_bytes: info.as_ref().map(|m| m.file_size_bytes),
        mmap: Some(params.mmap),
        ..Default::default()
    }
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Catálogo de un llama-server: en memoria mientras el archivo no cambie; si no,
/// de la caché por versión de la base de datos o de su `--help`.
async fn catalog_for(
    state: &State<'_, AppState>,
    server: &std::path::Path,
) -> CmdResult<Arc<Catalog>> {
    let mtime = std::fs::metadata(server)
        .and_then(|m| m.modified())
        .map_err(|_| format!("no se encuentra llama-server en {}", server.display()))?;
    if let Some((t, c)) = state.catalogs.lock().map_err(err)?.get(server)
        && *t == mtime
    {
        return Ok(c.clone());
    }
    let db = state.db.as_ref().ok().cloned();
    let c = Arc::new(
        params::load_catalog(server, db.as_deref())
            .await
            .map_err(err)?,
    );
    state
        .catalogs
        .lock()
        .map_err(err)?
        .insert(server.to_path_buf(), (mtime, c.clone()));
    Ok(c)
}

// --- Plantillas por tarea e importar/exportar perfiles -----------------------

#[tauri::command]
async fn task_plans(
    state: State<'_, AppState>,
    path: PathBuf,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
    server: Option<PathBuf>,
) -> CmdResult<Vec<tasks::TaskPlan>> {
    let cat = match &server {
        Some(sv) => catalog_for(&state, sv).await.ok(),
        None => None,
    };
    let db = state.db.clone();
    blocking(move || {
        let m = llmcc_core::read_model(&path).map_err(err)?;
        let mmproj = db
            .as_ref()
            .ok()
            .and_then(|d| d.lock().ok()?.model_by_path(&path).ok().flatten())
            .and_then(|r| r.mmproj);
        let budget = hardware.budget(gpu_index);
        let (a, _) = calibrated(&db, hardware.recommended_backend);
        Ok(tasks::plans(
            &m,
            &EstimateParams::default(),
            &budget,
            &a,
            mmproj.as_deref(),
            cat.as_deref(),
        ))
    })
    .await?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn profile_export(
    state: State<'_, AppState>,
    profile_id: i64,
    dest: PathBuf,
    with_benchmark: bool,
    sha256: bool,
    include_private: bool,
    hardware: HardwareReport,
    server: Option<PathBuf>,
) -> CmdResult<String> {
    let (cat, version) = match &server {
        Some(sv) => (
            catalog_for(&state, sv).await.ok(),
            engine::server_version(sv).await.ok().flatten(),
        ),
        None => (None, None),
    };
    let db = state.db()?;
    blocking(move || {
        let s = db.lock().map_err(err)?;
        let p = s
            .profile(profile_id)
            .map_err(err)?
            .ok_or("el perfil ya no existe")?;
        let m = s
            .model(p.model_id)
            .map_err(err)?
            .ok_or("el modelo ya no existe")?;
        let bench = if with_benchmark {
            s.benchmarks(Some(m.id)).map_err(err)?.into_iter().next()
        } else {
            None
        };
        drop(s);
        let sha = if sha256 {
            Some(portable::sha256_file(&m.path).map_err(err)?)
        } else {
            None
        };
        let f = portable::export(&portable::ExportInput {
            profile: &p,
            model: &m,
            hardware: Some(&hardware),
            engine_version: version.as_deref(),
            benchmark: bench.as_ref(),
            catalog: cat.as_deref(),
            sha256: sha,
            include_private,
        });
        let json = dest
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"));
        let text = if json {
            portable::to_json(&f)
        } else {
            portable::to_yaml(&f)
        };
        std::fs::write(&dest, &text).map_err(err)?;
        Ok(text)
    })
    .await?
}

#[derive(Serialize)]
struct ImportPreview {
    /// Lo que se ha leído (validado); `None` si se rechaza.
    imported: Option<portable::Imported>,
    errors: Vec<String>,
    /// Modelo de la biblioteca al que se aplicaría.
    model: Option<store::ModelRecord>,
    /// Ya hay un perfil con ese nombre en el modelo.
    replaces: bool,
    changes: Vec<portable::Change>,
    adapted: Option<portable::Adapted>,
}

#[tauri::command]
async fn profile_import_preview(
    state: State<'_, AppState>,
    path: PathBuf,
    model_id: Option<i64>,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
    server: Option<PathBuf>,
) -> CmdResult<ImportPreview> {
    let cat = match &server {
        Some(sv) => catalog_for(&state, sv).await.ok(),
        None => None,
    };
    let db = state.db.clone();
    blocking(move || {
        let meta = std::fs::metadata(&path).map_err(err)?;
        if meta.len() as usize > portable::MAX_BYTES {
            return Ok(ImportPreview {
                imported: None,
                errors: vec!["El archivo es demasiado grande para ser un perfil.".into()],
                model: None,
                replaces: false,
                changes: vec![],
                adapted: None,
            });
        }
        let text = std::fs::read_to_string(&path).map_err(err)?;
        let imp = match portable::import(&text, cat.as_deref()) {
            Ok(i) => i,
            Err(errors) => {
                return Ok(ImportPreview {
                    imported: None,
                    errors,
                    model: None,
                    replaces: false,
                    changes: vec![],
                    adapted: None,
                });
            }
        };
        let d = db.as_ref().map_err(|e| e.clone())?;
        let s = d.lock().map_err(err)?;
        let models = s.models().map_err(err)?;
        let model = match model_id {
            Some(id) => models.iter().find(|m| m.id == id).cloned(),
            None => portable::find_model(&imp.file, &models).cloned(),
        };
        let existing = match &model {
            Some(m) => s
                .profiles(m.id)
                .map_err(err)?
                .into_iter()
                .find(|p| p.name.eq_ignore_ascii_case(&imp.file.profile.name)),
            None => None,
        };
        drop(s);
        let adapted = match &model {
            Some(m) => {
                let info = llmcc_core::read_model(&m.path).map_err(err)?;
                let budget = hardware.budget(gpu_index);
                let (a, _) = calibrated(&db, hardware.recommended_backend);
                Some(portable::adapt(
                    &imp.params,
                    &info,
                    imp.file.hardware.as_ref(),
                    &budget,
                    &a,
                ))
            }
            None => None,
        };
        let changes = portable::diff(
            existing.as_ref().map(|p| (&p.params, &p.options, p.port)),
            (
                adapted.as_ref().map_or(&imp.params, |a| &a.params),
                &imp.options,
                imp.file.profile.port,
            ),
        );
        Ok(ImportPreview {
            replaces: existing.is_some(),
            imported: Some(imp),
            errors: vec![],
            model,
            changes,
            adapted,
        })
    })
    .await?
}

/// Guarda un perfil importado ya revisado (se valida otra vez).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn profile_import_apply(
    state: State<'_, AppState>,
    path: PathBuf,
    model_id: i64,
    name: String,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
    server: Option<PathBuf>,
) -> CmdResult<Vec<Profile>> {
    let cat = match &server {
        Some(sv) => catalog_for(&state, sv).await.ok(),
        None => None,
    };
    let db = state.db.clone();
    blocking(move || {
        let text = std::fs::read_to_string(&path).map_err(err)?;
        let imp = portable::import(&text, cat.as_deref()).map_err(|e| e.join("\n"))?;
        let d = db.as_ref().map_err(|e| e.clone())?;
        let m = d
            .lock()
            .map_err(err)?
            .model(model_id)
            .map_err(err)?
            .ok_or("el modelo ya no existe")?;
        let info = llmcc_core::read_model(&m.path).map_err(err)?;
        let budget = hardware.budget(gpu_index);
        let (a, _) = calibrated(&db, hardware.recommended_backend);
        let ad = portable::adapt(&imp.params, &info, imp.file.hardware.as_ref(), &budget, &a);
        let s = d.lock().map_err(err)?;
        let port = imp.file.profile.port.unwrap_or(18500);
        s.save_profile_full(
            model_id,
            &name,
            &ad.params,
            port,
            &imp.options,
            imp.file.profile.task.as_deref(),
        )
        .map_err(err)?;
        s.profiles(model_id).map_err(err)
    })
    .await?
}

#[tauri::command]
async fn param_catalog(state: State<'_, AppState>, server: PathBuf) -> CmdResult<Arc<Catalog>> {
    catalog_for(&state, &server).await
}

impl AppState {
    fn db(&self) -> CmdResult<Db> {
        self.db.clone()
    }
}

/// Ejecuta `f` con la base de datos en un hilo aparte.
async fn with_db<T: Send + 'static>(
    state: &State<'_, AppState>,
    f: impl FnOnce(&Store) -> Result<T, store::StoreError> + Send + 'static,
) -> CmdResult<T> {
    let db = state.db()?;
    blocking(move || {
        let s = db.lock().map_err(err)?;
        f(&s).map_err(err)
    })
    .await?
}

type CmdResult<T> = Result<T, String>;

/// Supuestos del backend con la calibración de este PC (si está activada).
fn calibrated(
    db: &Result<Db, String>,
    backend: llmcc_core::hardware::Backend,
) -> (Assumptions, calibrate::Status) {
    let guard = db.as_ref().ok().and_then(|d| d.lock().ok());
    calibrate::assumptions_for(guard.as_deref(), backend)
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)
}

// ---- Strata (servidor de inferencia externo) ----

#[derive(Serialize)]
struct StrataInfo {
    installed: Option<llmcc_core::strata::Installed>,
    latest: Option<String>,
    latest_error: Option<String>,
    update_available: bool,
    /// Lo que está sirviendo `strata launch` (`launch --status --output json`).
    running: Vec<serde_json::Value>,
    default_port: u16,
}

#[tauri::command]
async fn strata_info(check_latest: bool) -> CmdResult<StrataInfo> {
    use llmcc_core::strata;
    let (installed, running) = blocking(|| {
        let inst = strata::installed();
        let running = inst
            .as_ref()
            .and_then(|i| {
                strata::run(
                    &i.root,
                    &["launch", "--status", "--output", "json"],
                    std::time::Duration::from_secs(30),
                )
                .ok()
            })
            .and_then(|o| {
                o.stdout
                    .lines()
                    .find_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok())
            })
            .and_then(|v| v.get("running").and_then(|r| r.as_array()).cloned())
            .unwrap_or_default();
        (inst, running)
    })
    .await?;
    let (latest, latest_error) = if check_latest {
        match strata::latest_release(&download::client()).await {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        }
    } else {
        (None, None)
    };
    let update_available = match (&installed, &latest) {
        (Some(i), Some(l)) => strata::newer(l, &i.version),
        (None, Some(_)) => true,
        _ => false,
    };
    Ok(StrataInfo {
        installed,
        latest,
        latest_error,
        update_available,
        running,
        default_port: strata::DEFAULT_PORT,
    })
}

fn strata_root() -> CmdResult<std::path::PathBuf> {
    llmcc_core::strata::terminal_root().ok_or_else(|| "Strata no está instalado".to_string())
}

#[tauri::command]
async fn strata_plan(opts: llmcc_core::strata::LaunchOptions) -> CmdResult<serde_json::Value> {
    let root = strata_root()?;
    blocking(move || llmcc_core::strata::plan(&root, &opts)).await?
}

/// Arranca (descarga lo que falte); el avance llega como «strata-progress».
#[tauri::command]
async fn strata_start(
    app: tauri::AppHandle,
    opts: llmcc_core::strata::LaunchOptions,
) -> CmdResult<String> {
    use tauri::Emitter;
    let root = strata_root()?;
    blocking(move || {
        llmcc_core::strata::start(&root, &opts, |l| {
            let _ = app.emit("strata-progress", l);
        })
        .map(|o| llmcc_core::strata::tail(&o, 8))
    })
    .await?
}

#[tauri::command]
async fn strata_scan(path: String) -> CmdResult<serde_json::Value> {
    let root = strata_root()?;
    blocking(move || llmcc_core::strata::scan(&root, &path)).await?
}

#[tauri::command]
async fn strata_catalog() -> CmdResult<serde_json::Value> {
    let root = strata_root()?;
    blocking(move || llmcc_core::strata::catalog(&root)).await?
}

#[tauri::command]
async fn strata_download(
    app: tauri::AppHandle,
    family: String,
    model: String,
) -> CmdResult<String> {
    use tauri::Emitter;
    let root = strata_root()?;
    let out = blocking(move || {
        llmcc_core::strata::download(&root, &family, &model, |l| {
            let _ = app.emit("strata-download", l.to_string());
        })
    })
    .await??;
    match out.code {
        Some(0) => Ok("Descargada y preparada.".into()),
        c => Err(format!(
            "la descarga terminó con error {}",
            c.map(|c| c.to_string()).unwrap_or_default()
        ) + &format!(": {}", llmcc_core::strata::tail(&out, 6))),
    }
}

#[tauri::command]
async fn strata_cancel_download() -> CmdResult<bool> {
    blocking(llmcc_core::strata::cancel_download).await?
}

/// Un puerto libre al azar entre 8090 y 8199 para Strata: nunca los de Hermes
/// (8080 router, 8081 llama.cpp), ni los de `avoid` (otros alias), y que de
/// verdad se pueda abrir ahora en 127.0.0.1.
#[tauri::command]
async fn strata_free_port(avoid: Vec<u16>) -> CmdResult<u16> {
    blocking(move || {
        let mut seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(7)
            | 1;
        let mut ports: Vec<u16> = (8090..=8199).filter(|p| !avoid.contains(p)).collect();
        // Fisher-Yates con xorshift (no hace falta más azar que esto).
        for i in (1..ports.len()).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            ports.swap(i, (seed % (i as u64 + 1)) as usize);
        }
        ports
            .into_iter()
            .find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
            .ok_or_else(|| "no hay ningún puerto libre entre 8090 y 8199".to_string())
    })
    .await?
}

/// Modelos instalados en Strata (descargados o preparados) y lo que ocupan.
#[tauri::command]
async fn strata_installed() -> CmdResult<Vec<llmcc_core::strata::InstalledModel>> {
    let root = strata_root()?;
    blocking(move || llmcc_core::strata::installed_models(&root)).await?
}

/// Quita un modelo de Strata (a la Papelera). Nunca uno que esté sirviendo en
/// alguno de `urls` (los servidores que ve la interfaz).
#[tauri::command]
async fn strata_remove_installed(
    id: String,
    urls: Vec<String>,
) -> CmdResult<llmcc_core::strata::InstalledModel> {
    let root = strata_root()?;
    for u in urls
        .iter()
        .filter(|u| u.starts_with("http://127.0.0.1:") || u.starts_with("http://localhost:"))
    {
        if let Ok(t) = llmcc_core::strata::telemetry(&download::client(), u, None).await
            && t["model"]["id"]
                .as_str()
                .is_some_and(|m| m.eq_ignore_ascii_case(&id))
        {
            return Err(format!(
                "«{id}» está sirviendo en {u}: para Strata antes de quitarlo."
            ));
        }
    }
    blocking(move || llmcc_core::strata::remove_installed(&root, &id)).await?
}

/// `strata scan` de varias carpetas (para enseñar solo lo que Strata sirve).
#[tauri::command]
async fn strata_scan_dirs(dirs: Vec<PathBuf>) -> CmdResult<Vec<serde_json::Value>> {
    let root = strata_root()?;
    blocking(move || llmcc_core::strata::scan_dirs(&root, &dirs)).await
}

#[tauri::command]
async fn strata_stop() -> CmdResult<String> {
    let root = strata_root()?;
    blocking(move || llmcc_core::strata::stop(&root)).await?
}

/// Actualiza Strata o, si no está, lo instala con el instalador oficial.
#[tauri::command]
async fn strata_update(app: tauri::AppHandle) -> CmdResult<String> {
    use tauri::Emitter;
    let emit = {
        let app = app.clone();
        move |l: &str| {
            let _ = app.emit("strata-progress", l);
        }
    };
    match llmcc_core::strata::terminal_root() {
        Some(root) => {
            blocking(move || {
                llmcc_core::strata::update(&root, emit).map(|o| llmcc_core::strata::tail(&o, 6))
            })
            .await?
        }
        #[cfg(windows)]
        None => llmcc_core::strata::install(&download::client(), emit)
            .await
            .map(|o| llmcc_core::strata::tail(&o, 6)),
        #[cfg(not(windows))]
        None => Err("instala Strata con install.sh (README de Strata)".into()),
    }
}

#[tauri::command]
async fn strata_telemetry(url: String) -> CmdResult<serde_json::Value> {
    llmcc_core::strata::telemetry(
        &download::client(),
        &url,
        std::env::var("STRATA_TELEMETRY_KEY").ok().as_deref(),
    )
    .await
}

/// Abre la web de Strata (chat, imágenes, actividad…) en una ventana propia de
/// LLMCC: comparte el WebView2 de la app, así que no hace falta abrir el navegador.
/// Solo servidores locales; la página no tiene acceso a los comandos de LLMCC
/// (ninguna capacidad cubre esta ventana) y los enlaces de fuera se abren en el
/// navegador del sistema.
#[cfg(not(llmcc_server))]
#[tauri::command]
async fn strata_open_chat(app: tauri::AppHandle, url: String) -> CmdResult<()> {
    use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, webview::NewWindowResponse};
    let parsed: tauri::Url = url
        .parse()
        .map_err(|e| format!("dirección no válida: {e}"))?;
    let local = |u: &tauri::Url| {
        u.scheme() == "http" && matches!(u.host_str(), Some("127.0.0.1" | "localhost"))
    };
    if !local(&parsed) {
        return Err("solo para servidores locales".into());
    }
    let open_outside = |u: &tauri::Url| {
        if matches!(u.scheme(), "http" | "https") {
            let _ = llmcc_core::proc::open(u.as_str());
        }
    };
    let title = format!(
        "Strata · {}",
        parsed.port().map(|p| p.to_string()).unwrap_or_default()
    );
    if let Some(w) = app.get_webview_window("strata-chat") {
        if w.url().ok().map(|u| u.origin()) != Some(parsed.origin()) {
            w.navigate(parsed).map_err(err)?;
        }
        let _ = w.set_title(&title);
        let _ = w.unminimize();
        let _ = w.show();
        w.set_focus().map_err(err)?;
        return Ok(());
    }
    let origin = parsed.origin();
    let origin2 = origin.clone();
    WebviewWindowBuilder::new(&app, "strata-chat", WebviewUrl::External(parsed))
        .title(title)
        .inner_size(1180.0, 860.0)
        .min_inner_size(560.0, 420.0)
        .on_navigation(move |u| {
            if u.origin() == origin
                || u.scheme() == "about"
                || u.scheme() == "blob"
                || u.scheme() == "data"
            {
                true
            } else {
                open_outside(u);
                false
            }
        })
        .on_new_window(move |u, _| {
            if u.origin() != origin2 {
                open_outside(&u);
            }
            NewWindowResponse::Deny
        })
        .build()
        .map(|_| ())
        .map_err(err)
}

/// Abre el Strata Monitor original (TUI) en una consola aparte.
#[tauri::command]
async fn strata_open_monitor(url: String) -> CmdResult<()> {
    if !cfg!(windows) {
        return Err("Strata solo está disponible en Windows".into());
    }
    let root = strata_root()?;
    if !url.starts_with("http://127.0.0.1:") && !url.starts_with("http://localhost:") {
        return Err("solo para servidores locales".into());
    }
    let cmd = root.join("bin").join("strata.cmd");
    let mut c = llmcc_core::proc::cmd("cmd.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // sin consola para cmd; `start` abre la del monitor
    }
    c.args(["/c", "start", "Strata Monitor"])
        .arg(&cmd)
        .args(["monitor", "--url", &url]);
    c.spawn().map(|_| ()).map_err(err)
}

#[tauri::command]
async fn hardware() -> CmdResult<HardwareReport> {
    blocking(llmcc_core::detect_hardware).await
}

#[tauri::command]
async fn inspect_model(path: PathBuf) -> CmdResult<ModelInfo> {
    blocking(move || llmcc_core::read_model(&path))
        .await?
        .map_err(err)
}

#[derive(Serialize)]
struct Simulation {
    estimate: Estimate,
    assessment: Assessment,
    budget: Budget,
    assumptions: Assumptions,
    /// Ajuste aplicado con lo medido en este PC.
    calibration: Option<calibrate::Calibration>,
    sweep: Vec<(Estimate, Assessment)>,
    command_line: String,
    /// Avisos y errores de la configuración (tipos, rangos, conflictos).
    issues: Vec<params::Issue>,
    /// Cómo bajar la memoria, ordenado por lo que ahorra.
    advice: Vec<advise::Advice>,
    /// Malla de reglas: lo que llama.cpp hará de verdad con esta configuración.
    rules: rules::Report,
}

/// Proyector de visión emparejado en la biblioteca.
fn paired_mmproj(db: &Result<Db, String>, path: &Path) -> Option<PathBuf> {
    let d = db.as_ref().ok()?;
    let s = d.lock().ok()?;
    s.model_by_path(path).ok().flatten().and_then(|m| m.mmproj)
}

/// Reglas de un modelo con unos parámetros (y, si hay motor, su catálogo y su
/// llama-fit-params).
#[allow(clippy::too_many_arguments)]
fn rules_for(
    m: &ModelInfo,
    params: &EstimateParams,
    options: &Options,
    server: Option<&Path>,
    cat: Option<&Catalog>,
    cfg: Option<&LaunchConfig>,
    est: Option<&Estimate>,
    fit: Option<&advise::Fit>,
    mmproj: Option<&Path>,
) -> rules::Report {
    let caps = cat.map(|c| c.caps());
    let facts = server
        .filter(|s| s.is_file())
        .map(|s| rules::engine_facts(s, caps.as_ref(), &m.architecture));
    rules::check(&rules::Input {
        engine: facts.as_ref(),
        launch: cfg,
        estimate: est,
        fit,
        mmproj,
        ..rules::Input::new(m, params, options)
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn simulate(
    state: State<'_, AppState>,
    path: PathBuf,
    params: EstimateParams,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
    server: Option<PathBuf>,
    port: Option<u16>,
    options: Option<Options>,
) -> CmdResult<Simulation> {
    let db = state.db.clone();
    let options = options.unwrap_or_default();
    let cat = match &server {
        Some(sv) => catalog_for(&state, sv).await.ok(),
        None => None,
    };
    blocking(move || {
        let m = llmcc_core::read_model(&path).map_err(err)?;
        if m.is_projector() {
            return Err("Este archivo es un proyector de visión (mmproj), no un modelo: elige el modelo y se añadirá con --mmproj.".into());
        }
        let budget = hardware.budget(gpu_index);
        let (a, cal) = calibrated(&db, hardware.recommended_backend);
        let mut estimate = estimate::estimate(&m, &params, &budget, &a);
        let raw_estimate = estimate.clone();
        // Con el GGUF en local y un motor, se pregunta a llama.cpp en seco (cacheado):
        // el veredicto «cabe» no puede quedarse por debajo de lo que reservará.
        let fit = server.as_ref().filter(|s| s.is_file()).and_then(|sv| cached_fit(sv, &path, &m, &params, estimate.gpu_layers));
        if let Some(fit) = &fit {
            advise::reconcile(&m, &params, &mut estimate, fit);
        }
        advise::apply_pinned_limit(&mut estimate, &budget, hardware.recommended_backend == llmcc_core::hardware::Backend::Vulkan);
        let assessment = estimate::assess(&m, &params, &estimate, &budget, &a);
        let sweep = estimate::context_sweep(&m, &params, &budget, &a);
        let advice = advise::advise(&m, &params, &budget, &a);
        let issues = params::validate(
            cat.as_deref(),
            &options,
            &params::Context {
                params: &params,
                model: Some(&m),
                gpu: budget.vram_available.is_some(),
            },
        );
        let server_given = server.clone();
        let server = server.unwrap_or_else(|| PathBuf::from("llama-server"));
        let mmproj = paired_mmproj(&db, &path);
        let mut cfg =
            LaunchConfig::from_params(server, path, port.unwrap_or(8080), &params, m.llama_ngl(estimate.gpu_layers));
        if estimate.no_host {
            cfg.extra_args.push("--no-host".into());
        }
        cfg.options = options.clone();
        if let Some(c) = cat.as_deref() {
            cfg.pin_fit(&c.caps().flags);
        }
        let command_line = cfg.command_line();
        // La comparación con llama-fit-params va contra la estimación propia (antes de reconciliar).
        let mut cmp = estimate.clone();
        cmp.total = raw_estimate.total.clone();
        let rules = rules_for(&m, &params, &options, server_given.as_deref(), cat.as_deref(), Some(&cfg), Some(&cmp), fit.as_ref(), mmproj.as_deref());
        Ok(Simulation {
            estimate,
            assessment,
            budget,
            assumptions: a,
            calibration: cal.applied,
            sweep,
            command_line,
            issues,
            advice,
            rules,
        })
    })
    .await?
}

/// Aplica las correcciones de la malla de reglas a unos parámetros.
#[derive(Serialize)]
struct Fixed {
    params: EstimateParams,
    options: Options,
}

#[tauri::command]
fn rules_apply(params: EstimateParams, options: Option<Options>, fixes: Vec<rules::Fix>) -> Fixed {
    let (params, options) = rules::apply(&params, &options.unwrap_or_default(), &fixes);
    Fixed { params, options }
}

/// Catálogo de reglas (id → descripción).
#[tauri::command]
fn rules_catalog() -> Vec<(String, String)> {
    rules::RULES
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

/// Última verificación tras una carga.
#[tauri::command]
async fn rules_last_load(state: State<'_, AppState>) -> CmdResult<Option<LoadCheck>> {
    Ok(state.last_load_check.lock().map_err(err)?.clone())
}

/// Resultados de llama-fit-params ya calculados (modelo + tamaño + fecha +
/// parámetros + motor → desglose). Se repiten mucho al mover controles.
fn fit_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, Option<advise::Fit>>>
{
    static C: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, Option<advise::Fit>>>,
    > = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

/// llama-fit-params para estos parámetros, cacheado por modelo, fecha, parámetros y motor.
fn cached_fit(
    sv: &Path,
    path: &Path,
    m: &ModelInfo,
    params: &EstimateParams,
    ngl: u32,
) -> Option<advise::Fit> {
    let meta = std::fs::metadata(path).ok();
    let key = format!(
        "{}|{}|{:?}|{}|{}|{}",
        path.display(),
        meta.as_ref().map(|x| x.len()).unwrap_or(0),
        meta.and_then(|x| x.modified().ok()),
        serde_json::to_string(params).unwrap_or_default(),
        ngl,
        sv.display()
    );
    if let Some(f) = fit_cache().lock().ok().and_then(|c| c.get(&key).cloned()) {
        return f;
    }
    let f = advise::dry_run(sv, path, params, m.llama_ngl(ngl));
    if let Ok(mut c) = fit_cache().lock() {
        c.insert(key, f.clone());
    }
    f
}

/// «Por qué esta cifra»: origen y rango de cada componente. Si hay motor,
/// pregunta a llama.cpp (llama-fit-params, en seco) cuánto reservaría.
#[tauri::command]
async fn precision(
    state: State<'_, AppState>,
    path: PathBuf,
    params: EstimateParams,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
    server: Option<PathBuf>,
) -> CmdResult<advise::Precision> {
    let db = state.db.clone();
    blocking(move || {
        let m = llmcc_core::read_model(&path).map_err(err)?;
        let budget = hardware.budget(gpu_index);
        let (a, cal) = calibrated(&db, hardware.recommended_backend);
        let e = estimate::estimate(&m, &params, &budget, &a);
        let fit = server
            .as_ref()
            .and_then(|sv| cached_fit(sv, &path, &m, &params, e.gpu_layers));
        Ok(advise::precision(
            &m,
            &params,
            &e,
            cal.applied.is_some(),
            fit,
        ))
    })
    .await?
}

/// La última ejecución medida de un modelo: estimado frente a medido por componente.
#[derive(Serialize)]
struct LastRunError {
    run_id: i64,
    started_at: i64,
    error: advise::RunError,
}

#[tauri::command]
async fn last_run_error(
    state: State<'_, AppState>,
    path: PathBuf,
) -> CmdResult<Option<LastRunError>> {
    let db = state.db.clone();
    blocking(move || {
        let Ok(d) = db.as_ref() else { return Ok(None) };
        let s = d.lock().map_err(err)?;
        let runs = s.runs(None, 200).map_err(err)?;
        let Some(r) = runs
            .into_iter()
            .find(|r| r.model_path == path && r.measured.is_some() && r.estimate.is_some())
        else {
            return Ok(None);
        };
        let e: Estimate =
            serde_json::from_value(r.estimate.clone().unwrap_or_default()).map_err(err)?;
        let m: llmcc_core::engine::MeasuredMemory =
            serde_json::from_value(r.measured.clone().unwrap_or_default()).map_err(err)?;
        Ok(Some(LastRunError {
            run_id: r.id,
            started_at: r.started_at,
            error: advise::run_error(&e, &m, r.proc_vram),
        }))
    })
    .await?
}

#[tauri::command]
fn find_server() -> Option<PathBuf> {
    engine::find_server_binary()
}

#[tauri::command]
async fn probe_server(path: PathBuf) -> CmdResult<engine::ServerCapabilities> {
    engine::probe_server(&path).await.map_err(err)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn start_engine(
    state: State<'_, AppState>,
    server: PathBuf,
    model: PathBuf,
    params: EstimateParams,
    gpu_layers: u32,
    port: u16,
    profile_id: Option<i64>,
    estimate: Option<serde_json::Value>,
    options: Option<Options>,
    accept_rules: Option<bool>,
) -> CmdResult<EngineSnapshot> {
    let options = options.unwrap_or_default();
    let mut slot = state.engine.lock().await;
    if let Some(e) = slot.as_ref()
        && e.state().is_running()
    {
        return Err("ya hay un modelo en ejecución; detenlo primero".into());
    }
    applog::write(
        "motor",
        &format!(
            "iniciar {} en el puerto {port} con {}",
            model.display(),
            server.display()
        ),
    );
    if let Some(msg) = router_port_clash(&state, port).await {
        applog::write("motor", &format!("ERROR: {msg}"));
        return Err(msg);
    }
    let caps = engine::probe_server(&server).await.map_err(err)?;
    if !options.is_empty() {
        let cat = catalog_for(&state, &server).await?;
        let issues = params::validate(
            Some(&cat),
            &options,
            &params::Context {
                params: &params,
                model: None,
                gpu: true,
            },
        );
        let errors: Vec<_> = issues
            .iter()
            .filter(|i| i.level == params::Level::Error)
            .map(|i| i.message.clone())
            .collect();
        if !errors.is_empty() {
            return Err(format!("Revisa la configuración:\n{}", errors.join("\n")));
        }
    }
    // El modelo se relee (solo la cabecera) para traducir -ngl al recuento de llama.cpp.
    let info = llmcc_core::read_model(&model).ok();
    let ngl = info
        .as_ref()
        .map(|m| m.llama_ngl(gpu_layers))
        .unwrap_or(gpu_layers);
    let mut cfg = LaunchConfig::from_params(server.clone(), model.clone(), port, &params, ngl);
    // La simulación decidió --no-host (pesos en RAM por encima de lo que Vulkan fija).
    if estimate
        .as_ref()
        .and_then(|e| e.get("no_host"))
        .and_then(|v| v.as_bool())
        == Some(true)
        && caps.supports("--no-host")
    {
        cfg.extra_args.push("--no-host".into());
    }
    cfg.options = options.clone();
    cfg.pin_fit(&caps.flags);
    // Malla de reglas con la línea de comandos final: con un error no se lanza sin confirmación.
    let est: Option<Estimate> = estimate
        .clone()
        .and_then(|v| serde_json::from_value(v).ok());
    if let Some(m) = &info {
        let mmproj = paired_mmproj(&state.db, &model);
        let facts = rules::engine_facts(&server, Some(&caps), &m.architecture);
        let report = rules::check(&rules::Input {
            engine: Some(&facts),
            launch: Some(&cfg),
            estimate: est.as_ref(),
            mmproj: mmproj.as_deref(),
            ..rules::Input::new(m, &params, &options)
        });
        if report.errors > 0 && accept_rules != Some(true) {
            let list: Vec<String> = report
                .findings
                .iter()
                .filter(|f| f.severity == rules::Severity::Error)
                .map(|f| format!("{} ({})", f.title, f.id))
                .collect();
            return Err(format!("REGLAS: {}", list.join(" · ")));
        }
    }
    let expect = rules::LoadExpect {
        ngl: Some(if params.gpu_layers == estimate::GpuLayers::All {
            999
        } else {
            ngl
        }),
        parallel: Some(params.n_parallel.max(1)),
        ctx: Some(params.n_ctx).filter(|&c| c > 0),
        cache_k: Some(params.cache_type_k),
        vram_estimate: est
            .as_ref()
            .map(|e| e.total.vram.saturating_sub(e.overhead.vram)),
    };
    let mut lctx = load_context(&model, &params, port);
    // VRAM libre antes de cargar, para saber luego si algo se fue a memoria compartida.
    lctx.vram_free = blocking(|| llmcc_core::hardware::detect().budget(None).vram_available)
        .await
        .ok()
        .flatten();
    let model_name = file_name(&model);
    let model_path = model.clone();
    let e = match Engine::start(cfg, Some(&caps)).await {
        Ok(e) => Arc::new(e),
        Err(e) => {
            let d = LoadDiagnosis {
                at: store::now(),
                model: file_name(&model),
                failed: true,
                message: Some(diagnose::redact(&e.to_string())),
                findings: diagnose::from_engine_error(&e, &lctx),
                log_tail: Vec::new(),
            };
            *state.last_diag.lock().map_err(err)? = Some(d);
            return Err(err(e));
        }
    };
    let snap = e.snapshot();
    *slot = Some(e.clone());
    drop(slot);

    // Registrar la ejecución (si hay base de datos; si no, el motor funciona igual).
    let db = state.db().ok();
    let mut ids = (None, None);
    if let Some(db) = db.clone() {
        let run = NewRun {
            model_id: None,
            profile_id,
            model_path: model.clone(),
            command_line: snap.command_line.clone(),
            params: run_params(&params, &options),
            estimate: estimate.clone(),
            engine_version: caps.version.clone(),
        };
        let started = blocking(move || -> Result<(i64, i64), store::StoreError> {
            let s = db
                .lock()
                .map_err(|e| store::StoreError::Other(e.to_string()))?;
            s.set_setting(keys::SERVER_PATH, &server)?;
            let model_id = match s.model_by_path(&model)? {
                Some(m) => m.id,
                None => library::register(&s, &model)?,
            };
            let run_id = s.start_run(&NewRun {
                model_id: Some(model_id),
                ..run
            })?;
            Ok((run_id, model_id))
        })
        .await;
        if let Ok(Ok((r, m))) = started {
            ids = (Some(r), Some(m));
        }
    }
    *state.monitor.lock().map_err(err)? = Some(Monitor {
        run_id: ids.0,
        model_id: ids.1,
        params: run_params(&params, &options),
        estimate,
        engine_version: caps.version.clone(),
        started: std::time::Instant::now(),
        samples: Default::default(),
        counters: None,
        peak_ram: None,
        peak_vram: None,
        bench: None,
        saved: None,
        deviation: None,
    });
    tauri::async_runtime::spawn(track_run(db, e.clone(), ids.0, state.monitor.clone()));
    tauri::async_runtime::spawn(watch_load(
        e,
        lctx,
        model_name,
        state.last_diag.clone(),
        (
            expect,
            model_path,
            state.last_load_check.clone(),
            state.db.as_ref().ok().cloned(),
        ),
    ));
    Ok(snap)
}

/// Vigila la carga: mide la memoria compartida de GPU del proceso y el tiempo;
/// si termina en error o va mal (desbordamiento, lentitud), deja el
/// diagnóstico para la página Diagnóstico.
type LoadCheckSink = (
    rules::LoadExpect,
    PathBuf,
    Arc<std::sync::Mutex<Option<LoadCheck>>>,
    Option<Db>,
);

async fn watch_load(
    engine: Arc<Engine>,
    mut lctx: diagnose::LoadContext,
    model: String,
    slot: Arc<std::sync::Mutex<Option<LoadDiagnosis>>>,
    check: LoadCheckSink,
) {
    let t0 = std::time::Instant::now();
    let pid = engine.pid();
    let shared = move || -> Option<u64> {
        let pid = pid?;
        llmcc_core::hardware::process_gpu_memory(pid).map(|m| m.shared.values().sum())
    };
    let base = blocking(shared).await.ok().flatten().unwrap_or(0);
    let mut peak = base;
    let mut rx = engine.subscribe();
    loop {
        let st = engine.state();
        match st {
            engine::EngineState::Ready | engine::EngineState::Exited { .. } => break,
            _ => {}
        }
        if let Ok(Some(s)) = blocking(shared).await {
            peak = peak.max(s);
        }
        let _ = tokio::time::timeout(std::time::Duration::from_millis(700), rx.changed()).await;
    }
    if let Ok(Some(s)) = blocking(shared).await {
        peak = peak.max(s);
    }
    lctx.load_secs = Some(t0.elapsed().as_secs_f64());
    lctx.shared_growth = Some(peak.saturating_sub(base));
    let state = engine.state();
    let failed = matches!(
        state,
        engine::EngineState::Exited {
            requested: false,
            ..
        }
    );
    if let engine::EngineState::Exited { code, .. } = state {
        lctx.exit_code = code;
    }
    let save = |failed: bool,
                message: Option<String>,
                findings: Vec<diagnose::Finding>,
                lines: &[String]| {
        let d = LoadDiagnosis {
            at: store::now(),
            model: model.clone(),
            failed,
            message,
            findings,
            log_tail: lines
                .iter()
                .skip(lines.len().saturating_sub(40))
                .map(|l| diagnose::redact(l))
                .collect(),
        };
        if let Ok(mut g) = slot.lock() {
            *g = Some(d);
        }
    };
    let lines = engine.logs(400);
    let findings = diagnose::analyze(&lines, &lctx);
    if failed || !findings.is_empty() {
        save(
            failed,
            failed.then(|| "llama-server terminó durante la carga".to_string()),
            findings,
            &lines,
        );
    }
    if failed || !matches!(state, engine::EngineState::Ready) {
        return;
    }
    // Malla de reglas tras la carga: lo pedido frente a lo que hizo llama-server.
    {
        let (expect, path, sink, db) = check;
        let (facts, findings) = rules::verify_load(&engine.logs(5000), &expect);
        let lc = LoadCheck {
            at: store::now(),
            model: model.clone(),
            expect,
            facts,
            findings,
        };
        if let Some(db) = db
            && let Ok(s) = db.lock()
        {
            let _ = s.add_rule_check(
                &path,
                "load",
                &serde_json::to_string(&lc).unwrap_or_default(),
            );
        }
        if let Ok(mut g) = sink.lock() {
            *g = Some(lc);
        }
    }
    // Cargó bien: si después termina sin que nadie lo pida (lo cierra otro
    // programa, se cae a mitad de una respuesta…), también se explica.
    loop {
        if let engine::EngineState::Exited { requested, code } = engine.state() {
            if requested {
                return;
            }
            lctx.exit_code = code;
            let lines = engine.logs(400);
            let mut findings = diagnose::analyze(&lines, &lctx);
            // Lo que ya se explicó al cargar (desbordamiento, lentitud) no es la causa.
            findings.retain(|f| {
                !matches!(
                    f.problem,
                    diagnose::Problem::SharedSpill | diagnose::Problem::SlowMmap
                )
            });
            save(
                true,
                Some("llama-server terminó mientras estaba en marcha".to_string()),
                findings,
                &lines,
            );
            return;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

#[tauri::command]
async fn diagnose_last(state: State<'_, AppState>) -> CmdResult<Option<LoadDiagnosis>> {
    Ok(state.last_diag.lock().map_err(err)?.clone())
}

#[tauri::command]
async fn diagnose_checks(
    state: State<'_, AppState>,
    server: Option<PathBuf>,
    model: Option<PathBuf>,
    port: Option<u16>,
) -> CmdResult<Vec<diagnose::Check>> {
    let managed = engine_pid(&state).await;
    blocking(move || {
        diagnose::checks(&diagnose::CheckInput {
            server,
            model,
            port,
            managed_pid: managed,
        })
    })
    .await
}

/// Explica un registro de llama-server guardado en un archivo (p. ej. de otra
/// instalación). Solo se leen los últimos 2 MiB.
#[tauri::command]
async fn diagnose_log(path: PathBuf) -> CmdResult<Vec<diagnose::Finding>> {
    blocking(move || -> Result<Vec<diagnose::Finding>, String> {
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let tail = &bytes[bytes.len().saturating_sub(2 << 20)..];
        let lines: Vec<String> = String::from_utf8_lossy(tail)
            .lines()
            .map(String::from)
            .collect();
        Ok(diagnose::analyze(&lines, &diagnose::LoadContext::default()))
    })
    .await?
}

/// Informe para copiar: equipo, comprobaciones y el último diagnóstico, sin
/// rutas privadas ni tokens.
#[tauri::command]
async fn diagnose_report(
    state: State<'_, AppState>,
    checks: Vec<diagnose::Check>,
    findings: Option<Vec<diagnose::Finding>>,
) -> CmdResult<String> {
    let last = state.last_diag.lock().map_err(err)?.clone();
    blocking(move || {
        let hw = llmcc_core::hardware::detect();
        let r = diagnose::Report {
            checks,
            findings: findings
                .or_else(|| last.as_ref().map(|d| d.findings.clone()))
                .unwrap_or_default(),
            system: diagnose::system_summary(&hw),
            log_tail: last.map(|d| d.log_tail).unwrap_or_default(),
        };
        r.to_text()
    })
    .await
}

/// Parámetros de una ejecución tal como se guardan: los del estimador más las
/// opciones avanzadas (`options`), si las hay.
fn run_params(p: &EstimateParams, o: &Options) -> serde_json::Value {
    let mut v = serde_json::to_value(p).unwrap_or_default();
    if !o.is_empty()
        && let Some(m) = v.as_object_mut()
    {
        m.insert(
            "options".into(),
            serde_json::to_value(o).unwrap_or_default(),
        );
    }
    v
}

/// Sigue la ejecución cada 2 s: muestrea memoria y velocidad para la gráfica,
/// guarda lo medido y el pico de VRAM del proceso, y la cierra al terminar.
async fn track_run(
    db: Option<Db>,
    engine: Arc<Engine>,
    run_id: Option<i64>,
    mon: Arc<std::sync::Mutex<Option<Monitor>>>,
) {
    let client = download::client();
    let base = engine.snapshot().base_url;
    // Lo estimado al lanzar, para comparar con la VRAM real del proceso.
    let launched: Option<Estimate> = mon
        .lock()
        .ok()
        .and_then(|g| g.as_ref()?.estimate.clone())
        .and_then(|v| serde_json::from_value(v).ok());
    // Lectura anterior de /slots y cuándo se hizo, para la generación en vivo.
    let mut prev_slots: Option<(std::time::Instant, Vec<monitor::SlotState>)> = None;
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let state = engine.state();
        let running = state.is_running();
        let pid = engine.pid();
        let mut u = RunUpdate {
            measured: serde_json::to_value(engine.measured()).ok(),
            ..Default::default()
        };
        let (mut ram, mut vram) = (None, None);
        if running && let Some(pid) = pid {
            (ram, vram) = blocking(move || {
                (
                    monitor::process_ram(pid),
                    llmcc_core::hardware::process_gpu_memory(pid).map(|m| m.dedicated_total()),
                )
            })
            .await
            .unwrap_or_default();
            u.proc_vram = vram;
        }
        let ready = matches!(state, engine::EngineState::Ready);
        let deviation = match (&launched, vram) {
            (Some(e), Some(v)) if ready => calibrate::deviation(e, v),
            _ => None,
        };
        if deviation.is_some() {
            u.deviation = deviation;
        }
        let (counters, slots) = if ready {
            tokio::join!(
                monitor::fetch_counters(&client, &base),
                monitor::fetch_slots(&client, &base)
            )
        } else {
            (None, None)
        };
        let now = std::time::Instant::now();
        let live_gen = match (&slots, &prev_slots) {
            (Some(s), Some((t, p))) => {
                let n = monitor::decoded_since(s, p);
                let dt = now.duration_since(*t).as_secs_f64();
                (n > 0 && dt > 0.0).then_some(n as f64 / dt)
            }
            _ => None,
        };
        let generating = slots
            .as_ref()
            .is_some_and(|s| s.iter().any(|x| x.processing));
        prev_slots = slots.map(|s| (now, s));
        if running
            && let Ok(mut g) = mon.lock()
            && let Some(m) = g.as_mut()
        {
            let (prompt_tps, done_gen) = match (&counters, &m.counters) {
                (Some(c), Some(p)) => c.rates_since(p),
                _ => (None, None),
            };
            // En vivo desde /slots; si no hay, la media de las peticiones que
            // acabaron en este intervalo.
            let gen_tps = live_gen.or(done_gen);
            m.samples.push_back(Sample {
                t: m.started.elapsed().as_secs_f64(),
                ram,
                vram,
                prompt_tps,
                gen_tps,
                busy: generating || counters.is_some_and(|c| c.requests_processing > 0.0),
            });
            if m.samples.len() > MAX_SAMPLES {
                m.samples.pop_front();
            }
            if counters.is_some() {
                m.counters = counters;
            }
            if deviation.is_some() {
                m.deviation = deviation;
            }
            m.peak_ram = m.peak_ram.max(ram);
            m.peak_vram = m.peak_vram.max(vram);
        }
        if let engine::EngineState::Exited { code, requested } = state {
            u.ended = true;
            u.exit_code = code;
            u.requested_stop = Some(requested);
        }
        let ended = u.ended;
        if let (Some(db), Some(run_id)) = (db.clone(), run_id) {
            let _ = blocking(move || {
                if let Ok(s) = db.lock() {
                    let _ = s.update_run(run_id, &u);
                }
            })
            .await;
        }
        if ended {
            break;
        }
    }
}

#[tauri::command]
async fn engine_monitor(state: State<'_, AppState>) -> CmdResult<Option<MonitorView>> {
    let g = state.monitor.lock().map_err(err)?;
    Ok(g.as_ref().map(|m| {
        let (avg_prompt_tps, avg_gen_tps) = m.counters.map(|c| c.averages()).unwrap_or_default();
        MonitorView {
            model_id: m.model_id,
            samples: m.samples.iter().cloned().collect(),
            peak_ram: m.peak_ram,
            peak_vram: m.peak_vram,
            avg_prompt_tps,
            avg_gen_tps,
            metrics: m.counters.is_some(),
            bench: m.bench.clone(),
            saved: m.saved,
            deviation: m.deviation,
        }
    }))
}

/// Prueba de velocidad fija (~500 tokens de prompt, 128 generados).
#[tauri::command]
async fn engine_bench(app: tauri::AppHandle, state: State<'_, AppState>) -> CmdResult<Bench> {
    let e = state
        .engine
        .lock()
        .await
        .clone()
        .ok_or("no hay ningún modelo en marcha")?;
    if !matches!(e.state(), engine::EngineState::Ready) {
        return Err("el modelo aún no está listo".into());
    }
    // Avance en vivo (tokens y tok/s) para la interfaz: evento «bench-progress».
    let b = monitor::quick_bench_live(&download::client(), &e.snapshot().base_url, |p| {
        use tauri::Emitter;
        let _ = app.emit("bench-progress", &p);
    })
    .await?;
    if let Some(m) = state.monitor.lock().map_err(err)?.as_mut() {
        m.bench = Some(b.clone());
        m.saved = None;
    }
    Ok(b)
}

/// Guarda la ejecución actual como benchmark: parámetros, estimación, memoria
/// medida y velocidad (la prueba si se hizo; si no, las medias de `/metrics`).
#[tauri::command]
async fn save_benchmark(
    state: State<'_, AppState>,
    hardware: Option<serde_json::Value>,
    notes: Option<String>,
) -> CmdResult<i64> {
    let measured = match state.engine.lock().await.as_ref() {
        Some(e) => serde_json::to_value(e.measured()).ok(),
        None => None,
    };
    let b = {
        let g = state.monitor.lock().map_err(err)?;
        let m = g.as_ref().ok_or("no hay ninguna ejecución que guardar")?;
        let (avg_p, avg_g) = m.counters.map(|c| c.averages()).unwrap_or_default();
        let (prompt_tps, gen_tps) = match &m.bench {
            Some(b) => (Some(b.prompt_tps), Some(b.gen_tps)),
            None => (avg_p, avg_g),
        };
        if prompt_tps.is_none() && gen_tps.is_none() {
            return Err("todavía no hay medidas de velocidad: haz la prueba o usa el chat".into());
        }
        let mut measured = measured;
        if let Some(serde_json::Value::Object(o)) = measured.as_mut() {
            o.insert("peak_ram".into(), m.peak_ram.into());
            o.insert(
                "bench".into(),
                serde_json::to_value(&m.bench).unwrap_or_default(),
            );
        }
        store::Benchmark {
            id: 0,
            run_id: m.run_id,
            model_id: m.model_id,
            created_at: 0,
            params: m.params.clone(),
            estimate: m.estimate.clone(),
            measured,
            proc_vram: m.peak_vram,
            prompt_tps,
            gen_tps,
            engine_version: m.engine_version.clone(),
            hardware,
            notes: notes.filter(|n| !n.trim().is_empty()),
        }
    };
    let id = with_db(&state, move |s| s.add_benchmark(&b)).await?;
    if let Some(m) = state.monitor.lock().map_err(err)?.as_mut() {
        m.saved = Some(id);
    }
    Ok(id)
}

#[tauri::command]
async fn benchmarks(
    state: State<'_, AppState>,
    model_id: Option<i64>,
) -> CmdResult<Vec<store::Benchmark>> {
    with_db(&state, move |s| s.benchmarks(model_id)).await
}

#[tauri::command]
async fn engine_status(state: State<'_, AppState>) -> CmdResult<Option<EngineSnapshot>> {
    Ok(state.engine.lock().await.as_ref().map(|e| e.snapshot()))
}

/// VRAM dedicada que usa de verdad el proceso (PDH en Windows), en bytes.
/// Incluye lo que llama.cpp no anota en sus buffers (contexto del driver).
#[tauri::command]
async fn engine_gpu_memory(state: State<'_, AppState>) -> CmdResult<Option<u64>> {
    let pid = state
        .engine
        .lock()
        .await
        .as_ref()
        .and_then(|e| e.state().is_running().then(|| e.pid()).flatten());
    Ok(match pid {
        Some(pid) => {
            blocking(move || {
                Ok::<_, String>(
                    llmcc_core::hardware::process_gpu_memory(pid).map(|m| m.dedicated_total()),
                )
            })
            .await??
        }
        None => None,
    })
}

#[tauri::command]
async fn engine_logs(state: State<'_, AppState>, last: usize) -> CmdResult<Vec<String>> {
    Ok(state
        .engine
        .lock()
        .await
        .as_ref()
        .map(|e| e.logs(last))
        .unwrap_or_default())
}

#[tauri::command]
async fn stop_engine(state: State<'_, AppState>) -> CmdResult<()> {
    let e = state.engine.lock().await.clone();
    if let Some(e) = e {
        e.stop().await;
    }
    Ok(())
}

/// Abre la interfaz web de llama-server en una ventana propia.
#[cfg(not(llmcc_server))]
#[tauri::command]
async fn open_chat(app: tauri::AppHandle, url: String) -> CmdResult<()> {
    let parsed: tauri::Url = url.parse().map_err(err)?;
    if !matches!(parsed.host_str(), Some("127.0.0.1") | Some("localhost")) {
        return Err("solo se abren chats locales".into());
    }
    if let Some(w) = app.get_webview_window("chat") {
        let _ = w.close();
    }
    WebviewWindowBuilder::new(&app, "chat", WebviewUrl::External(parsed))
        .title("Chat local")
        .inner_size(900.0, 760.0)
        .build()
        .map_err(err)?;
    Ok(())
}

// --- Soft Focus ---------------------------------------------------------------

/// PID del llama-server que gestiona LLMCC, si está en marcha.
async fn engine_pid(state: &State<'_, AppState>) -> Option<u32> {
    state
        .engine
        .lock()
        .await
        .as_ref()
        .and_then(|e| e.state().is_running().then(|| e.pid()).flatten())
}

/// Modelo abierto en el Simulador, para calcular el efecto de cerrar apps.
#[derive(Deserialize)]
struct FocusModel {
    path: PathBuf,
    params: EstimateParams,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
}

#[derive(Serialize)]
struct FocusView {
    preview: focus::Preview,
    /// Efecto de cerrar cada aplicación (mismo orden que `preview.apps`).
    impacts: Vec<Option<focus::Impact>>,
    engine_pid: Option<u32>,
}

fn focus_impact_of(
    db: &Result<Db, String>,
    m: &FocusModel,
    info: &ModelInfo,
    ram: u64,
    vram: u64,
) -> focus::Impact {
    let budget = m.hardware.budget(m.gpu_index);
    let (a, _) = calibrated(db, m.hardware.recommended_backend);
    focus::impact(info, &m.params, &budget, &a, ram, vram)
}

#[tauri::command]
async fn focus_preview(
    state: State<'_, AppState>,
    model: Option<FocusModel>,
) -> CmdResult<FocusView> {
    let pid = engine_pid(&state).await;
    let db = state.db.clone();
    blocking(move || {
        let guard = db.as_ref().ok().and_then(|d| d.lock().ok());
        let preview = focus::preview(guard.as_deref(), &focus::Ctx::current(pid));
        drop(guard);
        let info = model
            .as_ref()
            .and_then(|m| llmcc_core::read_model(&m.path).ok());
        let impacts = preview
            .apps
            .iter()
            .map(|g| match (&model, &info) {
                (Some(m), Some(i)) => Some(focus_impact_of(&db, m, i, g.freeable_ram, g.vram)),
                _ => None,
            })
            .collect();
        FocusView {
            preview,
            impacts,
            engine_pid: pid,
        }
    })
    .await
}

/// Efecto de liberar `ram` y `vram` en el veredicto del modelo.
#[tauri::command]
async fn focus_impact(
    state: State<'_, AppState>,
    model: FocusModel,
    ram: u64,
    vram: u64,
) -> CmdResult<focus::Impact> {
    let db = state.db.clone();
    blocking(move || {
        let info = llmcc_core::read_model(&model.path).map_err(err)?;
        Ok(focus_impact_of(&db, &model, &info, ram, vram))
    })
    .await?
}

#[tauri::command]
async fn focus_set_rule(
    state: State<'_, AppState>,
    app: String,
    action: Option<focus::Action>,
) -> CmdResult<()> {
    with_db(&state, move |s| {
        s.set_focus_rule(&app, action.map(|a| a.as_str()))
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn focus_activate(
    state: State<'_, AppState>,
    pids: Vec<u32>,
    wait_secs: u64,
    power: bool,
    raise_engine: bool,
    level: Option<focus::Level>,
    reserve_core: Option<bool>,
    services: Option<Vec<String>>,
    visual: Option<bool>,
) -> CmdResult<focus::Report> {
    let pid = engine_pid(&state).await;
    let db = state.db.clone();
    blocking(move || {
        let guard = db.as_ref().ok().and_then(|d| d.lock().ok());
        let level = level.unwrap_or_default();
        let raise_pid = if raise_engine || level >= focus::Level::Deep {
            pid
        } else {
            None
        };
        let affinity = match (reserve_core.unwrap_or(false), raise_pid) {
            (true, Some(p)) if level >= focus::Level::Deep => focus::reserve_first_core_for(p).ok(),
            _ => None,
        };
        let opts = focus::Options {
            wait_secs: wait_secs.min(120),
            power,
            raise_pid,
            level,
            affinity,
            services,
            origin: "app".into(),
            visual,
        };
        focus::activate(
            guard.as_deref(),
            &focus::Ctx::current(pid),
            &pids,
            &opts,
            focus::test_allowlist().as_ref(),
        )
    })
    .await
}

/// Termina procesos que no se cerraron: la UI lo pide con una confirmación aparte.
#[tauri::command]
async fn focus_terminate(state: State<'_, AppState>, pids: Vec<u32>) -> CmdResult<focus::Report> {
    let pid = engine_pid(&state).await;
    let db = state.db.clone();
    blocking(move || {
        let guard = db.as_ref().ok().and_then(|d| d.lock().ok());
        focus::terminate(
            guard.as_deref(),
            &focus::Ctx::current(pid),
            &pids,
            focus::test_allowlist().as_ref(),
        )
    })
    .await
}

#[derive(Serialize)]
struct ServiceList {
    services: Vec<llmcc_core::services::Candidate>,
    system_hidden: usize,
}

/// Servicios que se pueden autorizar para Deep/Maximum (los del sistema, no).
#[tauri::command]
async fn focus_services(state: State<'_, AppState>) -> CmdResult<ServiceList> {
    with_db(&state, |s| {
        let auth: Vec<String> = s.service_auth()?.into_iter().map(|a| a.name).collect();
        let (services, system_hidden) =
            llmcc_core::services::candidates(&llmcc_core::services::Scm, &auth)
                .map_err(store::StoreError::Other)?;
        Ok(ServiceList {
            services,
            system_hidden,
        })
    })
    .await
}

#[tauri::command]
async fn focus_authorize(
    state: State<'_, AppState>,
    name: String,
    display: String,
    on: bool,
) -> CmdResult<()> {
    with_db(&state, move |s| {
        if on {
            use llmcc_core::services::ServiceControl;
            let info = llmcc_core::services::Scm
                .query(&name)
                .map_err(store::StoreError::Other)?;
            if let Some(why) =
                llmcc_core::services::system_reason(&info, &llmcc_core::services::windir())
            {
                return Err(store::StoreError::Other(format!(
                    "{name} es del sistema ({why}): Focus no lo parará nunca"
                )));
            }
        }
        s.set_service_auth(&name, &display, on)
    })
    .await
}

/// Sesión de Focus que quedó abierta porque LLMCC se cerró o cayó con Focus activo.
#[tauri::command]
async fn focus_stale(
    state: State<'_, AppState>,
) -> CmdResult<Option<llmcc_core::store::FocusSession>> {
    with_db(&state, |s| Ok(focus::stale_session(s))).await
}

/// Historial de puntos de restauración (sesiones de Focus).
#[tauri::command]
async fn focus_history(
    state: State<'_, AppState>,
) -> CmdResult<Vec<llmcc_core::store::FocusSession>> {
    with_db(&state, |s| Ok(focus::history(s, 20))).await
}

/// Abre LLMCC como administrador (UAC) y cierra esta instancia si se abrió.
#[tauri::command]
async fn relaunch_admin(app: tauri::AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    if let Some(e) = state.engine.lock().await.as_ref()
        && e.state().is_running()
    {
        return Err("Hay un modelo en marcha: detenlo antes de reiniciar LLMCC.".into());
    }
    llmcc_core::tweaks::relaunch_elevated()?;
    app.exit(0);
    Ok(())
}

#[tauri::command]
async fn focus_restore(state: State<'_, AppState>) -> CmdResult<focus::RestoreReport> {
    with_db(&state, |s| Ok(focus::restore(s))).await
}

#[tauri::command]
async fn focus_log(
    state: State<'_, AppState>,
    limit: usize,
) -> CmdResult<Vec<store::FocusLogEntry>> {
    with_db(&state, move |s| s.focus_logs(limit)).await
}

// --- Calibración --------------------------------------------------------------

/// Error histórico del estimador por backend y el ajuste aplicado.
#[tauri::command]
async fn calibration_status(
    state: State<'_, AppState>,
    backend: llmcc_core::hardware::Backend,
) -> CmdResult<calibrate::Status> {
    let db = state.db.clone();
    blocking(move || calibrated(&db, backend).1).await
}

#[tauri::command]
async fn set_calibration(state: State<'_, AppState>, enabled: bool) -> CmdResult<()> {
    with_db(&state, move |s| {
        s.set_setting(keys::CALIBRATION, if enabled { "on" } else { "off" })
    })
    .await
}

// --- Biblioteca, perfiles y ajustes -----------------------------------------

#[tauri::command]
async fn library_entries(
    state: State<'_, AppState>,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
) -> CmdResult<Vec<LibraryEntry>> {
    let budget = hardware.budget(gpu_index);
    let (a, _) = calibrated(&state.db, hardware.recommended_backend);
    with_db(&state, move |s| library::entries(s, &budget, &a)).await
}

/// Malla de reglas de cada modelo de la biblioteca con la configuración que usa
/// la Biblioteca (su primer perfil o la de por defecto). Ruta → informe.
#[tauri::command]
async fn library_rules(
    state: State<'_, AppState>,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
    server: Option<PathBuf>,
) -> CmdResult<std::collections::HashMap<String, rules::Report>> {
    let cat = match server.as_ref().filter(|s| s.is_file()) {
        Some(sv) => catalog_for(&state, sv).await.ok(),
        None => None,
    };
    let db = state.db()?;
    let (a, _) = calibrated(&state.db, hardware.recommended_backend);
    blocking(move || {
        let budget = hardware.budget(gpu_index);
        let vulkan = hardware.recommended_backend == llmcc_core::hardware::Backend::Vulkan;
        let models = db.lock().map_err(err)?.models().map_err(err)?;
        let mut out = std::collections::HashMap::new();
        for rec in models.into_iter().filter(|m| !m.missing) {
            let Ok(m) = llmcc_core::read_model(&rec.path) else {
                continue;
            };
            let (params, options) = {
                let s = db.lock().map_err(err)?;
                match s.profiles(rec.id).ok().and_then(|v| v.into_iter().next()) {
                    Some(p) => (p.params, p.options.flatten()),
                    None => (EstimateParams::default(), Options::new()),
                }
            };
            let mut est = estimate::estimate(&m, &params, &budget, &a);
            advise::apply_pinned_limit(&mut est, &budget, vulkan);
            let mut cfg = LaunchConfig::from_params(
                server
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("llama-server")),
                rec.path.clone(),
                8080,
                &params,
                m.llama_ngl(est.gpu_layers),
            );
            if est.no_host {
                cfg.extra_args.push("--no-host".into());
            }
            cfg.options = options.clone();
            if let Some(c) = cat.as_deref() {
                cfg.pin_fit(&c.caps().flags);
            }
            let r = rules_for(
                &m,
                &params,
                &options,
                server.as_deref(),
                cat.as_deref(),
                Some(&cfg),
                Some(&est),
                None,
                rec.mmproj.as_deref(),
            );
            out.insert(rec.path.display().to_string(), r);
        }
        Ok(out)
    })
    .await?
}

#[tauri::command]
async fn library_scan(state: State<'_, AppState>) -> CmdResult<ScanReport> {
    with_db(&state, |s| {
        let dirs = s.model_dirs()?;
        library::scan(s, &dirs)
    })
    .await
}

/// Registra un archivo suelto (el abierto en el Simulador) y devuelve su id.
#[tauri::command]
async fn library_register(state: State<'_, AppState>, path: PathBuf) -> CmdResult<i64> {
    with_db(&state, move |s| match s.model_by_path(&path)? {
        Some(m) if !m.missing => Ok(m.id),
        _ => library::register(s, &path),
    })
    .await
}

/// Quita un modelo de la biblioteca (no borra el archivo).
#[tauri::command]
async fn library_forget(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    with_db(&state, move |s| s.delete_model(id)).await
}

#[derive(Serialize)]
struct ModelDirs {
    dirs: Vec<PathBuf>,
    custom: bool,
    defaults: Vec<PathBuf>,
}

#[tauri::command]
async fn model_dirs(state: State<'_, AppState>) -> CmdResult<ModelDirs> {
    with_db(&state, |s| {
        Ok(ModelDirs {
            dirs: s.model_dirs()?,
            custom: s.setting::<Vec<PathBuf>>(keys::MODEL_DIRS)?.is_some(),
            defaults: llmcc_core::paths::default_model_dirs(),
        })
    })
    .await
}

/// `None` vuelve a las carpetas por defecto.
#[tauri::command]
async fn set_model_dirs(state: State<'_, AppState>, dirs: Option<Vec<PathBuf>>) -> CmdResult<()> {
    with_db(&state, move |s| match dirs {
        Some(d) => s.set_setting(keys::MODEL_DIRS, &d),
        None => s.delete_setting(keys::MODEL_DIRS),
    })
    .await
}

#[tauri::command]
async fn saved_server_path(state: State<'_, AppState>) -> CmdResult<Option<PathBuf>> {
    with_db(&state, |s| s.setting(keys::SERVER_PATH)).await
}

#[tauri::command]
async fn profiles(state: State<'_, AppState>, model_id: i64) -> CmdResult<Vec<Profile>> {
    with_db(&state, move |s| s.profiles(model_id)).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn save_profile(
    state: State<'_, AppState>,
    model_id: i64,
    name: String,
    params: EstimateParams,
    port: u16,
    options: Option<Options>,
    task: Option<String>,
    server: Option<PathBuf>,
) -> CmdResult<Vec<Profile>> {
    let cat = match &server {
        Some(sv) => catalog_for(&state, sv).await.ok(),
        None => None,
    };
    let options = ProfileOptions::split(cat.as_deref(), &options.unwrap_or_default());
    with_db(&state, move |s| {
        s.save_profile_full(model_id, &name, &params, port, &options, task.as_deref())?;
        s.profiles(model_id)
    })
    .await
}

#[tauri::command]
async fn delete_profile(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    with_db(&state, move |s| s.delete_profile(id)).await
}

#[tauri::command]
async fn runs(
    state: State<'_, AppState>,
    model_id: Option<i64>,
    limit: u32,
) -> CmdResult<Vec<Run>> {
    with_db(&state, move |s| s.runs(model_id, limit)).await
}

// --- Versiones de llama.cpp y comprobaciones --------------------------------

#[tauri::command]
async fn engines_detect(state: State<'_, AppState>) -> CmdResult<Vec<installs::EngineInstall>> {
    let saved = saved_servers(&state).await;
    Ok(installs::detect(&saved).await)
}

/// llama-server guardado y los encontrados con «Buscar en todo el PC».
async fn saved_servers(state: &State<'_, AppState>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = with_db(state, |s| s.setting::<PathBuf>(keys::SERVER_PATH))
        .await
        .ok()
        .flatten()
        .into_iter()
        .collect();
    v.extend(
        with_db(state, |s| s.setting::<Vec<PathBuf>>(keys::SERVER_FOUND))
            .await
            .ok()
            .flatten()
            .unwrap_or_default(),
    );
    v
}

/// Busca llama-server en todos los discos (puede tardar hasta ~45 s) y
/// recuerda lo encontrado para las próximas veces.
#[tauri::command]
async fn engines_scan(state: State<'_, AppState>) -> CmdResult<Vec<installs::EngineInstall>> {
    let found = tauri::async_runtime::spawn_blocking(installs::scan_all)
        .await
        .map_err(err)?;
    let keep = found.clone();
    with_db(&state, move |s| s.set_setting(keys::SERVER_FOUND, &keep)).await?;
    let saved = saved_servers(&state).await;
    Ok(installs::detect(&saved).await)
}

/// Paquetes oficiales de la última build con binarios, uno por backend
/// disponible para este sistema (el recomendado primero).
#[tauri::command]
async fn engines_available(recommended: String) -> CmdResult<Vec<installs::Package>> {
    let client = download::client();
    let rel = installs::releases(&client, 5).await.map_err(err)?;
    let mut out: Vec<installs::Package> = Vec::new();
    let mut order = vec![recommended];
    for b in ["vulkan", "cuda", "rocm", "cpu", "sycl", "metal"] {
        if !order.iter().any(|x| x == b) {
            order.push(b.into());
        }
    }
    if let Some(r) = rel.first() {
        for b in order {
            if let Some(p) = installs::pick_package(r, &b) {
                out.push(p);
            }
        }
    }
    Ok(out)
}

#[tauri::command]
fn engine_install(state: State<'_, AppState>, package: installs::Package) -> CmdResult<()> {
    let mut job = state.install.lock().map_err(err)?;
    if job.as_ref().is_some_and(|j| j.result.is_none()) {
        return Err("ya hay una descarga en curso".into());
    }
    let progress = download::Progress::new();
    *job = Some(InstallJob {
        package: package.clone(),
        progress: progress.clone(),
        result: None,
    });
    let slot = state.install.clone();
    tauri::async_runtime::spawn(async move {
        let r = installs::install(&download::client(), &package, &progress)
            .await
            .map_err(err);
        if let Ok(mut j) = slot.lock()
            && let Some(j) = j.as_mut()
        {
            j.result = Some(r);
        }
    });
    Ok(())
}

#[tauri::command]
fn engine_install_status(state: State<'_, AppState>) -> CmdResult<Option<InstallStatus>> {
    let job = state.install.lock().map_err(err)?;
    Ok(job.as_ref().map(|j| {
        let (done, total) = j.progress.snapshot();
        InstallStatus {
            tag: j.package.tag.clone(),
            backend: j.package.backend.clone(),
            done,
            total,
            finished: j.result.is_some(),
            error: j.result.as_ref().and_then(|r| r.as_ref().err().cloned()),
            install: j.result.as_ref().and_then(|r| r.as_ref().ok().cloned()),
        }
    }))
}

#[tauri::command]
fn engine_install_cancel(state: State<'_, AppState>) -> CmdResult<()> {
    if let Some(j) = state.install.lock().map_err(err)?.as_ref() {
        j.progress.cancel();
    }
    Ok(())
}

#[tauri::command]
fn engine_install_clear(state: State<'_, AppState>) -> CmdResult<()> {
    let mut job = state.install.lock().map_err(err)?;
    if job.as_ref().is_some_and(|j| j.result.is_some()) {
        *job = None;
    }
    Ok(())
}

/// Borra una versión instalada por LLMCC (nunca una ajena).
#[tauri::command]
async fn engine_remove(state: State<'_, AppState>, path: PathBuf) -> CmdResult<()> {
    let running = state
        .engine
        .lock()
        .await
        .as_ref()
        .is_some_and(|e| e.state().is_running() && e.config().server_bin == path);
    if running {
        return Err("esa versión está en uso: detén el modelo primero".into());
    }
    blocking(move || installs::remove(&path).map_err(err)).await?
}

/// Quién ocupa la GPU, otros llama-server y si el puerto está libre.
#[tauri::command]
async fn preflight_check(
    state: State<'_, AppState>,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
    port: u16,
) -> CmdResult<preflight::Preflight> {
    let managed = state
        .engine
        .lock()
        .await
        .as_ref()
        .filter(|e| e.state().is_running())
        .and_then(|e| e.pid());
    let luid = gpu_index
        .and_then(|i| hardware.gpus.get(i))
        .and_then(|g| g.luid.clone());
    blocking(move || preflight::check(luid.as_deref(), port, managed)).await
}

// --- Hugging Face -------------------------------------------------------------

#[tauri::command]
async fn hf_search(query: String) -> CmdResult<Vec<hf::Repo>> {
    let token = hf::token();
    hf::search(&download::client(), &query, 40, token.as_deref())
        .await
        .map_err(err)
}

#[tauri::command]
async fn hf_quants(repo: String) -> CmdResult<Vec<hf::Quant>> {
    let token = hf::token();
    hf::list_quants(&download::client(), &repo, token.as_deref())
        .await
        .map_err(err)
}

/// Veredicto de una cuantización remota leyendo solo su cabecera.
/// Cabecera de un GGUF remoto (leída una vez por sesión).
async fn remote_model(
    state: &State<'_, AppState>,
    repo: &str,
    quant: &hf::Quant,
) -> CmdResult<ModelInfo> {
    let key = format!("{repo}/{}", quant.first().path);
    if let Some(m) = state.hf_cache.lock().map_err(err)?.get(&key).cloned() {
        return Ok(m);
    }
    let token = hf::token();
    let m = hf::inspect_remote(&download::client(), repo, quant, token.as_deref())
        .await
        .map_err(err)?;
    state.hf_cache.lock().map_err(err)?.insert(key, m.clone());
    Ok(m)
}

#[derive(Serialize)]
struct ScenarioSet {
    scenarios: Vec<scenarios::Scenario>,
    /// Contexto máximo por tipo de KV (y la memoria con los parámetros dados).
    limits: scenarios::QuantRow,
}

fn scenario_set(
    m: &ModelInfo,
    quant: &str,
    size: u64,
    params: &EstimateParams,
    hardware: &HardwareReport,
    gpu_index: Option<usize>,
    a: &Assumptions,
) -> ScenarioSet {
    let budget = hardware.budget(gpu_index);
    ScenarioSet {
        scenarios: scenarios::scenarios(m, params, &budget, a),
        limits: scenarios::compare_quant(quant, size, m, params, &budget, a),
    }
}

/// Escenarios de un modelo local.
#[tauri::command]
async fn model_scenarios(
    state: State<'_, AppState>,
    path: PathBuf,
    params: EstimateParams,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
) -> CmdResult<ScenarioSet> {
    let db = state.db.clone();
    blocking(move || {
        let m = llmcc_core::read_model(&path).map_err(err)?;
        let q = m.quantization.clone().unwrap_or_default();
        let (a, _) = calibrated(&db, hardware.recommended_backend);
        Ok(scenario_set(
            &m,
            &q,
            m.file_size_bytes,
            &params,
            &hardware,
            gpu_index,
            &a,
        ))
    })
    .await?
}

/// Escenarios de una cuantización de Hugging Face (solo la cabecera).
#[tauri::command]
async fn hf_scenarios(
    state: State<'_, AppState>,
    repo: String,
    quant: hf::Quant,
    params: EstimateParams,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
) -> CmdResult<ScenarioSet> {
    let m = remote_model(&state, &repo, &quant).await?;
    let (a, _) = calibrated(&state.db, hardware.recommended_backend);
    blocking(move || {
        scenario_set(
            &m,
            &quant.quant,
            quant.total_size,
            &params,
            &hardware,
            gpu_index,
            &a,
        )
    })
    .await
}

/// Fila del comparador para una cuantización de Hugging Face.
#[tauri::command]
async fn hf_compare(
    state: State<'_, AppState>,
    repo: String,
    quant: hf::Quant,
    params: EstimateParams,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
) -> CmdResult<scenarios::QuantRow> {
    let m = remote_model(&state, &repo, &quant).await?;
    let (a, _) = calibrated(&state.db, hardware.recommended_backend);
    blocking(move || {
        let budget = hardware.budget(gpu_index);
        scenarios::compare_quant(&quant.quant, quant.total_size, &m, &params, &budget, &a)
    })
    .await
}

#[tauri::command]
async fn hf_fit(
    state: State<'_, AppState>,
    repo: String,
    quant: hf::Quant,
    params: EstimateParams,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
) -> CmdResult<HfFit> {
    let m = remote_model(&state, &repo, &quant).await?;
    let budget = hardware.budget(gpu_index);
    let (a, _) = calibrated(&state.db, hardware.recommended_backend);
    let estimate = estimate::estimate(&m, &params, &budget, &a);
    let assessment = estimate::assess(&m, &params, &estimate, &budget, &a);
    Ok(HfFit {
        estimate,
        assessment,
        context_length: m.context_length,
        architecture: m.architecture,
    })
}

#[tauri::command]
fn hf_download(state: State<'_, AppState>, repo: String, quant: hf::Quant) -> CmdResult<()> {
    let mut job = state.hf_job.lock().map_err(err)?;
    if job.as_ref().is_some_and(|j| j.result.is_none()) {
        return Err("ya hay una descarga en curso".into());
    }
    let db = state.db()?;
    let progress = download::Progress::new();
    *job = Some(HfJob {
        repo: repo.clone(),
        quant: quant.quant.clone(),
        progress: progress.clone(),
        result: None,
    });
    let slot = state.hf_job.clone();
    tauri::async_runtime::spawn(async move {
        let token = hf::token();
        let dir = hf::repo_dir(&repo);
        let r = match hf::download_quant(
            &download::client(),
            &repo,
            &quant,
            &dir,
            token.as_deref(),
            &progress,
        )
        .await
        {
            Ok(path) => {
                let first = quant.first().path.clone();
                blocking(move || -> Result<i64, String> {
                    let s = db.lock().map_err(err)?;
                    let id = library::register(&s, &path).map_err(err)?;
                    s.set_model_origin(id, &repo, &first).map_err(err)?;
                    Ok(id)
                })
                .await
                .and_then(|r| r)
            }
            Err(e) => Err(e.to_string()),
        };
        if let Ok(mut j) = slot.lock()
            && let Some(j) = j.as_mut()
        {
            j.result = Some(r);
        }
    });
    Ok(())
}

#[tauri::command]
fn hf_download_status(state: State<'_, AppState>) -> CmdResult<Option<HfJobStatus>> {
    let job = state.hf_job.lock().map_err(err)?;
    Ok(job.as_ref().map(|j| {
        let (done, total) = j.progress.snapshot();
        HfJobStatus {
            repo: j.repo.clone(),
            quant: j.quant.clone(),
            done,
            total,
            finished: j.result.is_some(),
            error: j.result.as_ref().and_then(|r| r.as_ref().err().cloned()),
            model_id: j.result.as_ref().and_then(|r| r.as_ref().ok().copied()),
        }
    }))
}

#[tauri::command]
fn hf_download_cancel(state: State<'_, AppState>) -> CmdResult<()> {
    if let Some(j) = state.hf_job.lock().map_err(err)?.as_ref() {
        j.progress.cancel();
    }
    Ok(())
}

#[tauri::command]
fn hf_download_clear(state: State<'_, AppState>) -> CmdResult<()> {
    let mut job = state.hf_job.lock().map_err(err)?;
    if job.as_ref().is_some_and(|j| j.result.is_some()) {
        *job = None;
    }
    Ok(())
}

#[tauri::command]
fn recommend_quant(
    candidates: Vec<llmcc_core::recommend::Candidate>,
    ctx_label: String,
) -> Option<llmcc_core::recommend::Recommendation> {
    llmcc_core::recommend::recommend(&candidates, &ctx_label)
}

/// ¿Hay token guardado? (Nunca se devuelve el token.)
#[tauri::command]
async fn hf_has_token() -> CmdResult<bool> {
    blocking(|| hf::token().is_some()).await
}

#[tauri::command]
async fn hf_set_token(token: Option<String>) -> CmdResult<()> {
    blocking(move || hf::set_token(token.as_deref()).map_err(err)).await?
}

/// Abre un enlace en el navegador predeterminado.
#[tauri::command]
fn open_url(url: String) -> CmdResult<()> {
    // Solo http(s) y sin nada que el shell pueda interpretar como otro argumento.
    let ok = (url.starts_with("https://") || url.starts_with("http://"))
        && url.len() < 2048
        && !url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "\"'<>^`|".contains(c));
    if !ok {
        return Err("Solo se abren enlaces http(s).".into());
    }
    llmcc_core::proc::open(&url).map_err(err)
}

/// Muestra un archivo en el Explorador (o abre su carpeta en otros sistemas).
#[tauri::command]
fn reveal_path(path: PathBuf) -> CmdResult<()> {
    if !path.exists() {
        return Err(format!("no existe: {}", path.display()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // `/select,` necesita la ruta pegada a la coma, sin comillas extra.
        let mut arg = std::ffi::OsString::from("/select,");
        arg.push(path.as_os_str());
        llmcc_core::proc::cmd("explorer")
            .raw_arg(&arg)
            .spawn()
            .map_err(err)?;
    }
    #[cfg(not(windows))]
    {
        let dir = if path.is_dir() {
            path.clone()
        } else {
            path.parent().map(PathBuf::from).unwrap_or_default()
        };
        llmcc_core::proc::open(dir).map_err(err)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Enviar a Hermes

// ---------------------------------------------------------------------------
// Registros (Diagnóstico)
// ---------------------------------------------------------------------------

async fn router_logs_dir(state: &State<'_, AppState>) -> Option<PathBuf> {
    hermes_detect(state).await.and_then(|p| p.logs)
}

#[tauri::command]
async fn logs_list(state: State<'_, AppState>) -> CmdResult<Vec<applog::LogFile>> {
    let r = router_logs_dir(&state).await;
    blocking(move || applog::list(r.as_deref())).await
}

#[tauri::command]
async fn logs_read(
    state: State<'_, AppState>,
    path: PathBuf,
    max_kb: Option<u64>,
) -> CmdResult<String> {
    // Solo los archivos que lista logs_list.
    let r = router_logs_dir(&state).await;
    blocking(move || {
        if !applog::list(r.as_deref()).iter().any(|l| l.path == path) {
            return Err("Ese archivo no es un registro de LLMCC.".to_string());
        }
        applog::tail(&path, max_kb.unwrap_or(512) * 1024).map_err(err)
    })
    .await?
}

#[tauri::command]
async fn logs_open_dir() -> CmdResult<()> {
    let d = applog::dir();
    std::fs::create_dir_all(&d).map_err(err)?;
    open_folder(&d)
}

fn open_folder(d: &Path) -> CmdResult<()> {
    llmcc_core::proc::open(d).map_err(err)
}

/// Línea del frontend (errores y avisos que ve el usuario).
#[tauri::command]
fn log_event(source: String, msg: String) {
    applog::write(&source, &msg);
}

/// Zip con todos los registros y un resumen del equipo. Devuelve su ruta.
#[tauri::command]
async fn logs_export(
    state: State<'_, AppState>,
    dest: PathBuf,
    extra: Option<String>,
) -> CmdResult<PathBuf> {
    let paths = hermes_detect(&state).await;
    let last = state.last_diag.lock().map_err(err)?.clone();
    let installs = installs::detect(&saved_servers(&state).await).await;
    blocking(move || {
        let now = applog::Stamp::now();
        let hw = llmcc_core::hardware::detect();
        let mut s = String::new();
        use std::fmt::Write as _;
        let _ = writeln!(
            s,
            "Registros de LLMCC {} · {} {}",
            env!("CARGO_PKG_VERSION"),
            now.date(),
            now.time()
        );
        let _ = writeln!(
            s,
            "Sistema: {} {}\n",
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        let _ = writeln!(
            s,
            "== Equipo ==\n{}\n",
            diagnose::system_summary(&hw).join("\n")
        );
        let _ = writeln!(s, "== llama-server encontrados ==");
        for i in &installs {
            let _ = writeln!(
                s,
                "- {} · {} · {}{}",
                i.path.display(),
                i.version.as_deref().unwrap_or("versión desconocida"),
                i.backends.join("+"),
                i.problem
                    .as_deref()
                    .map(|p| format!(" · NO ARRANCA: {p}"))
                    .unwrap_or_default()
            );
        }
        if let Some(e) = &extra {
            let _ = writeln!(s, "\n== En la app ==\n{e}");
        }
        let _ = writeln!(s, "\n== Router de Hermes ==");
        match &paths {
            Some(p) => {
                let _ = writeln!(
                    s,
                    "Carpeta: {}",
                    p.router_config
                        .parent()
                        .map(|d| d.display().to_string())
                        .unwrap_or_default()
                );
                let _ = writeln!(
                    s,
                    "config.yaml de Hermes: {}",
                    p.hermes_config
                        .as_ref()
                        .map(|y| y.display().to_string())
                        .unwrap_or("no encontrado".into())
                );
                let _ = writeln!(
                    s,
                    "\n--- perfiles-ia.json ---\n{}",
                    std::fs::read_to_string(&p.router_config).unwrap_or_default()
                );
            }
            None => {
                let _ = writeln!(s, "No hay router de Hermes.");
            }
        }
        if let Some(d) = &last {
            let _ = writeln!(s, "\n== Última carga ({}) ==", d.model);
            if let Some(m) = &d.message {
                let _ = writeln!(s, "{m}");
            }
            for f in &d.findings {
                let _ = writeln!(s, "- {}: {}", f.title, f.explanation);
            }
            let _ = writeln!(s, "\n{}", d.log_tail.join("\n"));
        }
        let files = applog::list(paths.as_ref().and_then(|p| p.logs.as_deref()));
        applog::export(&dest, &files, &s).map_err(err)?;
        applog::write("app", &format!("registros exportados a {}", dest.display()));
        Ok(dest)
    })
    .await?
}

/// Si `port` es uno de los puertos del router de Hermes, el aviso para el usuario.
async fn router_port_clash(state: &State<'_, AppState>, port: u16) -> Option<String> {
    let p = hermes_detect(state).await?;
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&p.router_config).ok()?).ok()?;
    let used: Vec<u16> = ["puerto_router", "puerto_llama"]
        .iter()
        .filter_map(|k| v[*k].as_u64().map(|n| n as u16))
        .collect();
    if !used.contains(&port) {
        return None;
    }
    let free = (8090..8200)
        .find(|q| !used.contains(q) && std::net::TcpListener::bind(("127.0.0.1", *q)).is_ok())
        .unwrap_or(8090);
    Some(format!(
        "El puerto {port} es del router de Hermes ({}): ahí le pide Hermes los modelos. \
         Cambia el puerto del Simulador (abajo, junto a «Iniciar modelo»), por ejemplo a {free}.",
        p.router_config
            .parent()
            .map(|d| d.display().to_string())
            .unwrap_or_default()
    ))
}

/// Puertos libres para un router nuevo: 8080/8081 si se puede (y si no es el
/// del Simulador, `avoid`); si no, una pareja libre entre 8082 y 8199.
#[tauri::command]
async fn hermes_router_ports(avoid: Option<u16>) -> CmdResult<(u16, u16)> {
    blocking(move || {
        let free =
            |p: u16| Some(p) != avoid && std::net::TcpListener::bind(("127.0.0.1", p)).is_ok();
        let mut p = 8080;
        while p < 8199 {
            if free(p) && free(p + 1) {
                return (p, p + 1);
            }
            p += 2;
        }
        (8180, 8181)
    })
    .await
}

/// Router de Hermes: la carpeta elegida en LLMCC o, si no hay, la típica.
async fn hermes_detect(state: &State<'_, AppState>) -> Option<hermes::Paths> {
    let saved: Option<PathBuf> = with_db(state, |s| s.setting(store::keys::HERMES_ROUTER_DIR))
        .await
        .ok()
        .flatten();
    saved
        .and_then(|d| hermes::Paths::in_dir(&d, hermes::hermes_config_path()))
        .or_else(|| hermes::Paths::detect(None))
}

/// Elige (o borra con `null`) la carpeta del router de Hermes.
#[tauri::command]
async fn hermes_set_router_dir(state: State<'_, AppState>, dir: Option<PathBuf>) -> CmdResult<()> {
    if let Some(d) = &dir
        && hermes::Paths::in_dir(d, None).is_none()
    {
        return Err(format!(
            "En {} no hay perfiles-ia.json: elige la carpeta del router de Hermes.",
            d.display()
        ));
    }
    with_db(&state, move |s| match &dir {
        Some(d) => s.set_setting(store::keys::HERMES_ROUTER_DIR, d),
        None => s.set_setting(store::keys::HERMES_ROUTER_DIR, &Option::<PathBuf>::None),
    })
    .await
}

/// Busca el router de Hermes (`perfiles-ia.json`) en todos los discos. Si
/// encuentra uno y no había ninguno elegido, lo deja elegido.
#[tauri::command]
async fn hermes_scan_router(state: State<'_, AppState>) -> CmdResult<Vec<PathBuf>> {
    let found = tauri::async_runtime::spawn_blocking(hermes::Paths::scan)
        .await
        .map_err(err)?;
    let dirs: Vec<PathBuf> = found
        .iter()
        .filter_map(|p| p.router_config.parent().map(Path::to_path_buf))
        .collect();
    if let Some(d) = dirs.first().cloned()
        && hermes_detect(&state).await.is_none()
    {
        with_db(&state, move |s| {
            s.set_setting(store::keys::HERMES_ROUTER_DIR, &d)
        })
        .await?;
    }
    Ok(dirs)
}

// ---------------------------------------------------------------------------
// Router de Hermes propio de LLMCC (`LLMCC.exe --router <carpeta>`)

/// Modo router: lo llama `main` antes de abrir la ventana (y antes del candado
/// de instancia única, que si no lo convertiría en «enfocar la ventana»).
pub fn run_router(dir: PathBuf) -> ! {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build();
    let res = match rt {
        Ok(rt) => rt.block_on(llmcc_core::router::serve(dir.clone())),
        Err(e) => Err(e.to_string()),
    };
    if let Err(e) = res {
        let _ = std::fs::create_dir_all(dir.join("logs"));
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("logs").join("router.log"))
            .and_then(|mut f| {
                std::io::Write::write_all(&mut f, format!("[inicio] ERROR: {e}\n").as_bytes())
            });
        std::process::exit(1);
    }
    std::process::exit(0)
}

const RUN_VALUE: &str = "LLMCC router de Hermes";

fn router_command(dir: &Path) -> CmdResult<String> {
    let exe = llmcc_core::proc::self_exe().map_err(err)?;
    #[cfg(windows)]
    return Ok(format!(
        "\"{}\" --router \"{}\"",
        exe.display(),
        dir.display()
    ));
    #[cfg(not(windows))]
    Ok(llmcc_core::router::autostart::command_line(&[
        exe.as_os_str(),
        "--router".as_ref(),
        dir.as_os_str(),
    ]))
}

/// Lo que hay ahora en el arranque de Windows para el router.
fn autostart_value() -> Option<String> {
    llmcc_core::router::autostart::get(RUN_VALUE)
}

fn set_autostart(dir: Option<&Path>) -> CmdResult<()> {
    match dir {
        Some(d) => llmcc_core::router::autostart::set(RUN_VALUE, Some(&router_command(d)?)),
        None => llmcc_core::router::autostart::set(RUN_VALUE, None),
    }
    .map_err(|e| format!("No se pudo activar el arranque con el sistema: {e}"))
}

fn spawn_router(dir: &Path) -> CmdResult<()> {
    let exe = llmcc_core::proc::self_exe().map_err(err)?;
    let mut c = llmcc_core::proc::cmd(exe);
    c.arg("--router")
        .arg(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
        c.creation_flags(0x0000_0008 | 0x0000_0200 | 0x0800_0000);
    }
    // Linux: en su propia sesión, para que siga vivo al cerrar LLMCC.
    llmcc_core::proc::detach(&mut c);
    c.spawn().map_err(err)?;
    Ok(())
}

#[derive(Serialize)]
struct RouterStatus {
    /// Carpeta del router elegido o encontrado.
    dir: Option<PathBuf>,
    /// Lo creó LLMCC (lo arranca LLMCC.exe --router).
    llmcc: bool,
    /// PID del router de LLMCC en marcha.
    pid: Option<u32>,
    /// Arranca con Windows (para esta carpeta).
    autostart: bool,
    /// Carpeta por defecto para uno nuevo.
    default_dir: PathBuf,
}

#[tauri::command]
async fn hermes_router_status(state: State<'_, AppState>) -> CmdResult<RouterStatus> {
    let dir = hermes_detect(&state)
        .await
        .and_then(|p| p.router_config.parent().map(Path::to_path_buf));
    let llmcc = dir
        .as_ref()
        .and_then(|d| std::fs::read_to_string(d.join(llmcc_core::router::CONFIG)).ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .is_some_and(|v| v["llmcc_router"].as_bool().unwrap_or(false));
    let (pid, autostart) = match &dir {
        Some(d) if llmcc => {
            let d2 = d.clone();
            let pid = blocking(move || llmcc_core::router::running_pid(&d2)).await?;
            let want = router_command(d).ok();
            let auto = blocking(autostart_value).await?;
            (pid, auto.is_some() && auto == want)
        }
        _ => (None, false),
    };
    Ok(RouterStatus {
        dir,
        llmcc,
        pid,
        autostart,
        default_dir: llmcc_core::paths::local_dir().join("router-hermes"),
    })
}

/// Crea un router nuevo en `dir` (sin pisar uno existente), lo deja elegido,
/// opcionalmente con arranque automático (si falla, solo avisa), y lo arranca.
#[tauri::command]
async fn hermes_router_create(
    state: State<'_, AppState>,
    dir: PathBuf,
    server: PathBuf,
    router_port: u16,
    llama_port: u16,
    autostart: bool,
) -> CmdResult<Option<String>> {
    if !server.is_file() {
        return Err(format!(
            "No existe {}: elige un llama-server en Motor.",
            server.display()
        ));
    }
    if router_port == llama_port {
        return Err("El router y llama-server necesitan puertos distintos.".into());
    }
    if let (_, Some(problem)) = llmcc_core::installs::check_version(&server).await {
        return Err(problem);
    }
    let d = dir.clone();
    blocking(move || {
        // Si un intento anterior ya creó aquí un router de LLMCC, se reutiliza.
        let cfg = d.join(llmcc_core::router::CONFIG);
        let ours = std::fs::read_to_string(&cfg)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .is_some_and(|v| v["llmcc_router"] == true);
        if ours {
            Ok(cfg)
        } else {
            llmcc_core::router::create(&d, &server, router_port, llama_port)
        }
    })
    .await?
    .map_err(err)?;
    let d = dir.clone();
    with_db(&state, move |s| {
        s.set_setting(store::keys::HERMES_ROUTER_DIR, &d)
    })
    .await?;
    spawn_router(&dir)?;
    applog::write(
        "router",
        &format!(
            "router creado y arrancado en {} (puertos {router_port}/{llama_port})",
            dir.display()
        ),
    );
    // El arranque con Windows es opcional: si falla (p. ej. lo bloquea un
    // antivirus), el router ya está creado y en marcha; solo se avisa.
    Ok(if autostart {
        set_autostart(Some(&dir)).err()
    } else {
        None
    })
}

/// Arranca o para el router de LLMCC elegido.
#[tauri::command]
async fn hermes_router_run(state: State<'_, AppState>, run: bool) -> CmdResult<()> {
    let st = hermes_router_status(state).await?;
    let dir = st
        .dir
        .filter(|_| st.llmcc)
        .ok_or("El router elegido no es de LLMCC: arráncalo o páralo como lo hagas siempre.")?;
    if run {
        if st.pid.is_some() {
            return Ok(());
        }
        spawn_router(&dir)
    } else {
        if let Some(pid) = st.pid {
            blocking(move || {
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    let _ = llmcc_core::proc::cmd("taskkill")
                        .args(["/PID", &pid.to_string(), "/T", "/F"])
                        .creation_flags(0x0800_0000)
                        .output();
                }
                // Linux (llmcc-server): SIGINT, para que el router pare antes su llama-server.
                #[cfg(unix)]
                {
                    let _ = llmcc_core::proc::cmd("kill")
                        .args(["-INT", &pid.to_string()])
                        .output();
                }
            })
            .await?;
        }
        Ok(())
    }
}

#[tauri::command]
async fn hermes_router_autostart(state: State<'_, AppState>, enable: bool) -> CmdResult<()> {
    let st = hermes_router_status(state).await?;
    let dir = st
        .dir
        .filter(|_| st.llmcc)
        .ok_or("El router elegido no es de LLMCC.")?;
    set_autostart(enable.then_some(dir.as_path()))
}

/// Cambia el llama-server que usa el router de LLMCC (`llama_server`).
#[tauri::command]
async fn hermes_router_set_engine(state: State<'_, AppState>, server: PathBuf) -> CmdResult<()> {
    let st = hermes_router_status(state).await?;
    let dir = st
        .dir
        .filter(|_| st.llmcc)
        .ok_or("El router elegido no es de LLMCC.")?;
    blocking(move || -> CmdResult<()> {
        let p = dir.join(llmcc_core::router::CONFIG);
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&p).map_err(err)?).map_err(err)?;
        v["llama_server"] = serde_json::json!(server);
        std::fs::write(&p, serde_json::to_string_pretty(&v).map_err(err)? + "\n").map_err(err)
    })
    .await?
}

#[derive(Serialize)]
struct HermesInfo {
    /// Router y Hermes leídos (None = no hay router de Hermes en este PC).
    state: Option<hermes::State>,
    /// Modelos que publica ahora el router (None = no responde).
    running: Option<Vec<String>>,
    changes: Vec<store::HermesChange>,
    error: Option<String>,
    /// `config.yaml` de Hermes, aunque no haya router (Hermes instalado).
    hermes_config: Option<PathBuf>,
}

#[tauri::command]
async fn hermes_info(state: State<'_, AppState>) -> CmdResult<HermesInfo> {
    let changes = with_db(&state, |s| s.hermes_changes(30))
        .await
        .unwrap_or_default();
    let hermes_config = hermes::hermes_config_path();
    let Some(paths) = hermes_detect(&state).await else {
        return Ok(HermesInfo {
            state: None,
            running: None,
            changes,
            error: None,
            hermes_config,
        });
    };
    let st = match blocking(move || hermes::state(&paths)).await? {
        Ok(s) => s,
        Err(e) => {
            return Ok(HermesInfo {
                state: None,
                running: None,
                changes,
                error: Some(e.to_string()),
                hermes_config,
            });
        }
    };
    let running = hermes::router_models(st.router_port).await;
    Ok(HermesInfo {
        state: Some(st),
        running,
        changes,
        error: None,
        hermes_config,
    })
}

/// Lo que el Simulador enseña de Hermes para el modelo elegido.
#[derive(Serialize)]
struct HermesSim {
    overhead: hermes::Overhead,
    session: Option<hermes::SessionBreakdown>,
    engine: Option<PathBuf>,
    loaded: Option<hermes::Loaded>,
    /// Entradas del router con este mismo archivo de modelo.
    entries: Vec<hermes::RouterModel>,
    /// El motor del router no carga este modelo (error de llama.cpp).
    engine_error: Option<String>,
    engine_explained: Option<String>,
}

#[tauri::command]
async fn hermes_sim(
    state: State<'_, AppState>,
    path: Option<PathBuf>,
) -> CmdResult<Option<HermesSim>> {
    let Some(paths) = hermes_detect(&state).await else {
        return Ok(None);
    };
    blocking(move || {
        let st = hermes::state(&paths).map_err(err)?;
        let session = hermes::session_breakdown(&paths, st.overhead.tokens);
        let same = |m: &hermes::RouterModel| {
            path.as_ref().is_some_and(|p| {
                Path::new(&m.model).eq(p.as_path())
                    || m.model.eq_ignore_ascii_case(&p.to_string_lossy())
            })
        };
        let entries: Vec<_> = st.models.iter().filter(|m| same(m)).cloned().collect();
        let engine_error = match (&st.engine, &path) {
            (Some(e), Some(p)) => hermes::engine_loads(e, p).err(),
            _ => None,
        };
        Ok(Some(HermesSim {
            engine_explained: engine_error
                .as_deref()
                .map(|e| hermes::explain_load_error(e, st.engine.as_deref())),
            overhead: st.overhead.clone(),
            session,
            engine: st.engine.clone(),
            loaded: st.loaded.clone(),
            entries,
            engine_error,
        }))
    })
    .await?
}

/// Prepara el envío (entrada, avisos, contexto útil, VRAM y diffs) sin escribir.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn hermes_prepare(
    state: State<'_, AppState>,
    path: PathBuf,
    params: Option<EstimateParams>,
    options: Option<Options>,
    profile_id: Option<i64>,
    ctx: Option<u64>,
    hardware: HardwareReport,
    gpu_index: Option<usize>,
) -> CmdResult<hermes::Prepared> {
    let paths = hermes_detect(&state)
        .await
        .ok_or("No se encuentra el router de Hermes (perfiles-ia.json): elige su carpeta en la página Hermes.")?;
    let st = blocking(move || hermes::state(&paths))
        .await?
        .map_err(err)?;
    let caps = match st.engine.as_ref().filter(|e| e.is_file()) {
        Some(e) => catalog_for(&state, e).await.ok().map(|c| c.caps()),
        None => None,
    };
    let db = state.db.clone();
    let (a, _) = calibrated(&db, hardware.recommended_backend);
    blocking(move || {
        let m = llmcc_core::read_model(&path).map_err(err)?;
        if m.is_projector() {
            return Err("Es un proyector de visión (mmproj): elige el modelo.".into());
        }
        let (rec, prof) = {
            let d = db.as_ref().map_err(|e| e.clone())?;
            let s = d.lock().map_err(err)?;
            let rec = s.model_by_path(&path).map_err(err)?;
            let prof = match (profile_id, &rec) {
                (Some(id), Some(r)) => s
                    .profiles(r.id)
                    .map_err(err)?
                    .into_iter()
                    .find(|p| p.id == id),
                _ => None,
            };
            (rec, prof)
        };
        let (mut p, opts, pname) = match prof {
            Some(pf) => (pf.params.clone(), pf.options.flatten(), Some(pf.name)),
            None => (
                params.unwrap_or_default(),
                options.unwrap_or_default(),
                None,
            ),
        };
        if let Some(c) = ctx {
            p.n_ctx = c;
        }
        let name = rec
            .as_ref()
            .map(|r| r.display_name())
            .or_else(|| m.name.clone())
            .unwrap_or_else(|| {
                path.file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
        let budget = hardware.budget(gpu_index);
        let mut prep = hermes::prepare(
            &st,
            &name,
            &path,
            &m,
            &p,
            &opts,
            rec.as_ref().and_then(|r| r.mmproj.as_deref()),
            pname.as_deref(),
            &budget,
            &a,
            hardware.recommended_backend == llmcc_core::hardware::Backend::Vulkan,
            caps.as_ref(),
        )
        .map_err(err)?;
        hermes::check_engine(&st, &path, &mut prep);
        Ok(prep)
    })
    .await?
}

/// Escribe un plan ya revisado (copia, validación y registro para deshacer).
#[tauri::command]
async fn hermes_apply(
    state: State<'_, AppState>,
    plan: hermes::Plan,
) -> CmdResult<store::HermesChange> {
    let db = state.db()?;
    let what = format!("{} {}", plan.kind, plan.id);
    let r = blocking(move || {
        let s = db.lock().map_err(err)?;
        hermes::apply(&plan, Some(&s)).map_err(err)
    })
    .await?;
    applog::write(
        "hermes",
        &match &r {
            Ok(c) => format!("aplicado: {what} (cambio {})", c.id),
            Err(e) => format!("ERROR al aplicar {what}: {e}"),
        },
    );
    r
}

/// Plan para quitar un modelo que añadió LLMCC.
#[tauri::command]
async fn hermes_plan_remove(state: State<'_, AppState>, id: String) -> CmdResult<hermes::Plan> {
    let paths = hermes_detect(&state)
        .await
        .ok_or("No se encuentra el router de Hermes.")?;
    blocking(move || {
        let st = hermes::state(&paths).map_err(err)?;
        hermes::plan_remove(&st, &id).map_err(err)
    })
    .await?
}

fn hermes_config() -> CmdResult<PathBuf> {
    hermes::hermes_config_path()
        .filter(|p| p.is_file())
        .ok_or_else(|| "No se encuentra config.yaml de Hermes.".to_string())
}

/// Alias de Hermes que apuntan a un servidor de Strata.
#[tauri::command]
async fn hermes_strata_aliases() -> CmdResult<Vec<hermes::StrataAlias>> {
    let Ok(p) = hermes_config() else {
        return Ok(vec![]);
    };
    blocking(move || hermes::strata_aliases(&p).map_err(err)).await?
}

/// Plan para dar de alta en Hermes el modelo que sirve Strata (no escribe).
#[tauri::command]
async fn hermes_strata_plan_add(model: String, port: u16, ctx: u32) -> CmdResult<hermes::Plan> {
    let p = hermes_config()?;
    blocking(move || hermes::strata_plan_add(&p, &model, port, ctx).map_err(err)).await?
}

#[tauri::command]
async fn hermes_strata_plan_remove(id: String) -> CmdResult<hermes::Plan> {
    let p = hermes_config()?;
    blocking(move || hermes::strata_plan_remove(&p, &id).map_err(err)).await?
}

/// `strata connect hermes --check`: un prompt y una llamada a una tool, como
/// los haría Hermes, contra el servidor que corre (no escribe nada).
#[tauri::command]
async fn strata_check_hermes(url: String) -> CmdResult<String> {
    if !url.starts_with("http://127.0.0.1:") && !url.starts_with("http://localhost:") {
        return Err("solo para servidores locales".into());
    }
    let root = strata_root()?;
    let out = blocking(move || {
        llmcc_core::strata::run(
            &root,
            &["connect", "hermes", "--check", "--url", &url],
            std::time::Duration::from_secs(240),
        )
    })
    .await??;
    let text = format!("{}\n{}", out.stdout.trim(), out.stderr.trim())
        .trim()
        .to_string();
    if out.code == Some(0) {
        Ok(text)
    } else {
        Err(text)
    }
}

#[tauri::command]
async fn hermes_undo(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    let db = state.db()?;
    let r = blocking(move || {
        let s = db.lock().map_err(err)?;
        let c = s
            .hermes_changes(500)
            .map_err(err)?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or("No se encuentra ese cambio.")?;
        hermes::undo(&c, Some(&s)).map_err(err)
    })
    .await?;
    applog::write(
        "hermes",
        &match &r {
            Ok(()) => format!("deshecho el cambio {id}"),
            Err(e) => format!("ERROR al deshacer el cambio {id}: {e}"),
        },
    );
    r
}

// ---------------------------------------------------------------------------
// Chat agéntico

/// Confirmaciones pendientes y cancelaciones del chat.
#[derive(Default)]
struct ChatState {
    pending:
        std::sync::Mutex<std::collections::HashMap<String, tokio::sync::oneshot::Sender<bool>>>,
    cancels: std::sync::Mutex<std::collections::HashMap<i64, Arc<std::sync::atomic::AtomicBool>>>,
}

/// Ajustes de una conversación (se guardan en JSON).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChatSettings {
    #[serde(default)]
    mode: agent::Mode,
    #[serde(default)]
    allowed: Vec<PathBuf>,
    #[serde(default = "default_groups")]
    groups: Vec<agent::Group>,
    #[serde(default)]
    search: agent::web::SearchEngine,
    #[serde(default)]
    temperature: Option<f32>,
    /// Servidores MCP activos en la conversación (por nombre).
    #[serde(default)]
    mcp: Vec<String>,
}

fn default_groups() -> Vec<agent::Group> {
    vec![agent::Group::Files]
}

impl Default for ChatSettings {
    fn default() -> Self {
        Self {
            mode: agent::Mode::Ask,
            allowed: vec![],
            groups: default_groups(),
            search: Default::default(),
            temperature: None,
            mcp: vec![],
        }
    }
}

#[derive(Clone, Serialize)]
struct AgentEventMsg {
    conv: i64,
    event: agent::Event,
}

#[derive(Clone, Serialize)]
struct AgentEndMsg {
    conv: i64,
    error: Option<String>,
    stats: Option<agent::TurnStats>,
}

struct TauriHost {
    app: tauri::AppHandle,
    conv: i64,
    db: Option<Db>,
    chat: Arc<ChatState>,
    /// Resultado de cada llamada (id → decisión, ok) para guardarlo con el mensaje.
    results: std::sync::Mutex<std::collections::HashMap<String, (String, bool, String)>>,
}

impl agent::Host for TauriHost {
    fn emit(&self, e: agent::Event) {
        use tauri::Emitter;
        if let agent::Event::ToolEnd {
            id,
            decision,
            ok,
            name,
            ..
        } = &e
        {
            self.results
                .lock()
                .unwrap()
                .insert(id.clone(), (decision.clone(), *ok, name.clone()));
        }
        let _ = self.app.emit(
            "agent-event",
            AgentEventMsg {
                conv: self.conv,
                event: e,
            },
        );
    }
    fn confirm<'a>(
        &'a self,
        id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.chat.pending.lock().unwrap().insert(id.to_string(), tx);
        Box::pin(async move { rx.await.unwrap_or(false) })
    }
    fn audit(&self, a: agent::Audit) {
        if let Some(db) = &self.db
            && let Ok(s) = db.lock()
        {
            let _ = s.add_audit(
                Some(self.conv),
                &a.tool,
                &a.args,
                &a.summary,
                &a.decision,
                a.ok,
                a.ms as i64,
            );
        }
    }
}

/// Quita secretos de un mensaje OpenAI antes de guardarlo.
fn redact_message(m: &serde_json::Value) -> serde_json::Value {
    let mut m = m.clone();
    if let Some(c) = m["content"].as_str() {
        m["content"] = serde_json::json!(agent::redact::redact(c));
    }
    if let Some(calls) = m["tool_calls"].as_array_mut() {
        for c in calls {
            if let Some(a) = c["function"]["arguments"].as_str() {
                c["function"]["arguments"] = serde_json::json!(agent::redact::redact(a));
            }
        }
    }
    m
}

#[derive(Serialize)]
struct ChatConv {
    id: i64,
    title: String,
    updated_at: i64,
    settings: ChatSettings,
}

#[tauri::command]
async fn chat_list(state: State<'_, AppState>) -> CmdResult<Vec<ChatConv>> {
    with_db(&state, |s| {
        Ok(s.chat_conversations()?
            .into_iter()
            .map(|c| ChatConv {
                id: c.id,
                title: c.title,
                updated_at: c.updated_at,
                settings: serde_json::from_value(c.settings).unwrap_or_default(),
            })
            .collect())
    })
    .await
}

#[tauri::command]
async fn chat_create(state: State<'_, AppState>, settings: Option<ChatSettings>) -> CmdResult<i64> {
    let s = serde_json::to_value(settings.unwrap_or_default()).map_err(err)?;
    with_db(&state, move |db| db.chat_create("Nueva conversación", &s)).await
}

#[tauri::command]
async fn chat_update(
    state: State<'_, AppState>,
    id: i64,
    title: Option<String>,
    settings: Option<ChatSettings>,
) -> CmdResult<()> {
    let s = match settings {
        Some(x) => Some(serde_json::to_value(x).map_err(err)?),
        None => None,
    };
    with_db(&state, move |db| {
        db.chat_update(id, title.as_deref(), s.as_ref())
    })
    .await
}

#[tauri::command]
async fn chat_delete(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    with_db(&state, move |db| db.chat_delete(id)).await
}

#[derive(Serialize)]
struct ChatItem {
    message: serde_json::Value,
    meta: Option<serde_json::Value>,
}

#[tauri::command]
async fn chat_messages(state: State<'_, AppState>, id: i64) -> CmdResult<Vec<ChatItem>> {
    with_db(&state, move |db| {
        Ok(db
            .chat_messages(id)?
            .into_iter()
            .map(|(message, meta)| ChatItem { message, meta })
            .collect())
    })
    .await
}

#[derive(Serialize)]
struct ChatServer {
    base_url: String,
    /// Ruta del GGUF en marcha (la de la Biblioteca).
    path: String,
    model: Option<String>,
    n_ctx: Option<u64>,
}

async fn engine_url(state: &State<'_, AppState>) -> Option<(String, PathBuf)> {
    let g = state.engine.lock().await;
    let e = g.as_ref()?;
    e.state()
        .is_running()
        .then(|| (e.base_url(), e.config().model.clone()))
}

/// El modelo en marcha (o None) con su contexto.
#[tauri::command]
async fn chat_server(state: State<'_, AppState>) -> CmdResult<Option<ChatServer>> {
    let Some((base, model)) = engine_url(&state).await else {
        return Ok(None);
    };
    let n_ctx = agent::server_ctx(&base).await;
    Ok(Some(ChatServer {
        base_url: base,
        path: model.to_string_lossy().into_owned(),
        model: model.file_stem().map(|s| s.to_string_lossy().into_owned()),
        n_ctx,
    }))
}

/// Coste en tokens de cada grupo de tools con el modelo en marcha.
#[tauri::command]
async fn chat_tool_costs(state: State<'_, AppState>) -> CmdResult<Vec<(agent::Group, u64)>> {
    let (base, _) = engine_url(&state)
        .await
        .ok_or("No hay ningún modelo en marcha.")?;
    Ok(agent::tool_costs(&base).await)
}

/// Tokens del prompt de sistema con unos ajustes.
#[tauri::command]
async fn chat_system_tokens(
    state: State<'_, AppState>,
    settings: ChatSettings,
) -> CmdResult<Option<u64>> {
    let Some((base, _)) = engine_url(&state).await else {
        return Ok(None);
    };
    let s = agent_settings(&base, &settings);
    Ok(agent::count_tokens(&base, &agent::system_prompt(&s)).await)
}

fn agent_settings(base: &str, cs: &ChatSettings) -> agent::Settings {
    let mut s = agent::Settings::new(
        base,
        agent::Policy::new(cs.mode, &cs.allowed),
        cs.groups.clone(),
    );
    s.ctx.search = cs.search.clone();
    s.temperature = cs.temperature;
    s
}

/// Envía un mensaje; el turno sigue en segundo plano y avisa con eventos
/// `agent-event` y, al acabar, `agent-end`.
#[tauri::command]
async fn chat_send(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: i64,
    text: String,
) -> CmdResult<()> {
    let (base, _) = engine_url(&state)
        .await
        .ok_or("No hay ningún modelo en marcha: inicia uno desde la Biblioteca.")?;
    let db = state.db()?;
    let (conv, history) = {
        let s = db.lock().map_err(err)?;
        let conv = s
            .chat_conversations()
            .map_err(err)?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or("No existe esa conversación.")?;
        (conv, s.chat_messages(id).map_err(err)?)
    };
    let cs: ChatSettings = serde_json::from_value(conv.settings.clone()).unwrap_or_default();
    let mut settings = agent_settings(&base, &cs);
    let mcp_cfgs: Vec<agent::mcp::ServerConfig> = {
        let s = db.lock().map_err(err)?;
        s.setting::<Vec<agent::mcp::ServerConfig>>(store::keys::MCP_SERVERS)
            .ok()
            .flatten()
            .unwrap_or_default()
    };
    let mcp_cfgs: Vec<_> = mcp_cfgs
        .into_iter()
        .filter(|c| cs.mcp.contains(&c.name))
        .collect();
    let user = serde_json::json!({"role": "user", "content": text});
    {
        let s = db.lock().map_err(err)?;
        s.chat_append(id, &[(redact_message(&user), None)])
            .map_err(err)?;
        if conv.title == "Nueva conversación" {
            let t: String = text.lines().next().unwrap_or("").chars().take(60).collect();
            let _ = s.chat_update(
                id,
                Some(if t.trim().is_empty() {
                    "Conversación"
                } else {
                    t.trim()
                }),
                None,
            );
        }
    }
    let mut messages =
        vec![serde_json::json!({"role": "system", "content": agent::system_prompt(&settings)})];
    messages.extend(history.into_iter().map(|(m, _)| m));
    messages.push(user);
    let start = messages.len();
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    state
        .chat
        .cancels
        .lock()
        .map_err(err)?
        .insert(id, cancel.clone());
    let chat = state.chat.clone();
    tauri::async_runtime::spawn(async move {
        use tauri::Emitter;
        let host = TauriHost {
            app: app.clone(),
            conv: id,
            db: Some(db.clone()),
            chat: chat.clone(),
            results: Default::default(),
        };
        // Los servidores MCP viven lo que dura el turno.
        if !mcp_cfgs.is_empty() {
            let (clients, errors) = agent::mcp::start_all(&mcp_cfgs).await;
            settings.mcp = clients;
            for e in errors {
                agent::Host::emit(
                    &host,
                    agent::Event::Text {
                        delta: format!("_(MCP: {e})_\n\n"),
                    },
                );
            }
            // El prompt de sistema cuenta las tools MCP que sí arrancaron.
            if let Some(m) = messages.first_mut() {
                m["content"] = serde_json::json!(agent::system_prompt(&settings));
            }
        }
        let r = agent::run_turn(&settings, &mut messages, &host, &cancel).await;
        settings.mcp.clear();
        // Se guarda lo que haya, también si se canceló o falló a medias.
        let results = host.results.lock().unwrap().clone();
        let new: Vec<(serde_json::Value, Option<serde_json::Value>)> = messages[start..]
            .iter()
            .map(|m| {
                let meta = m["tool_call_id"]
                    .as_str()
                    .and_then(|cid| results.get(cid))
                    .map(
                        |(d, ok, name)| serde_json::json!({"decision": d, "ok": ok, "name": name}),
                    );
                (redact_message(m), meta)
            })
            .collect();
        if let Ok(s) = db.lock() {
            let _ = s.chat_append(id, &new);
        }
        chat.cancels.lock().unwrap().remove(&id);
        let (error, stats) = match r {
            Ok(st) => (None, Some(st)),
            Err(e) => (Some(e), None),
        };
        let _ = app.emit(
            "agent-end",
            AgentEndMsg {
                conv: id,
                error,
                stats,
            },
        );
    });
    Ok(())
}

#[tauri::command]
fn chat_confirm(state: State<'_, AppState>, call_id: String, allow: bool) -> CmdResult<()> {
    let tx = state
        .chat
        .pending
        .lock()
        .map_err(err)?
        .remove(&call_id)
        .ok_or("Esa confirmación ya no está pendiente.")?;
    let _ = tx.send(allow);
    Ok(())
}

#[tauri::command]
fn chat_cancel(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    if let Some(c) = state.chat.cancels.lock().map_err(err)?.get(&id) {
        c.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // Las confirmaciones pendientes se rechazan.
    for (_, tx) in state.chat.pending.lock().map_err(err)?.drain() {
        let _ = tx.send(false);
    }
    Ok(())
}

#[tauri::command]
async fn agent_audit(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> CmdResult<Vec<store::AuditRow>> {
    with_db(&state, move |s| s.audit(limit.unwrap_or(200))).await
}

/// Servidores MCP configurados.
#[tauri::command]
async fn mcp_servers(state: State<'_, AppState>) -> CmdResult<Vec<agent::mcp::ServerConfig>> {
    with_db(&state, |s| {
        Ok(s.setting(store::keys::MCP_SERVERS)?.unwrap_or_default())
    })
    .await
}

#[tauri::command]
async fn mcp_set_servers(
    state: State<'_, AppState>,
    servers: Vec<agent::mcp::ServerConfig>,
) -> CmdResult<()> {
    let mut names = std::collections::HashSet::new();
    for s in &servers {
        s.validate()?;
        if !names.insert(s.name.clone()) {
            return Err(format!("hay dos servidores MCP con el nombre «{}»", s.name));
        }
    }
    with_db(&state, move |s| {
        s.set_setting(store::keys::MCP_SERVERS, &servers)
    })
    .await
}

#[derive(Serialize)]
struct McpTest {
    tools: Vec<agent::mcp::McpTool>,
    /// Tokens que ocupan sus esquemas con el modelo en marcha.
    tokens: Option<u64>,
}

/// Arranca un servidor, lista sus tools y lo cierra.
#[tauri::command]
async fn mcp_test(
    state: State<'_, AppState>,
    server: agent::mcp::ServerConfig,
) -> CmdResult<McpTest> {
    let client = agent::mcp::Client::start(&server).await?;
    let tools = client.tools.clone();
    drop(client);
    let tokens = match engine_url(&state).await {
        Some((base, _)) => {
            let schemas: Vec<_> = tools.iter().map(|t| t.openai_schema()).collect();
            agent::count_tokens(&base, &serde_json::to_string(&schemas).unwrap_or_default()).await
        }
        None => None,
    };
    Ok(McpTest { tools, tokens })
}

/// Última prueba de tool calling de cada modelo.
#[tauri::command]
async fn agent_probes(state: State<'_, AppState>) -> CmdResult<Vec<store::ProbeRow>> {
    with_db(&state, |s| s.probes_latest()).await
}

/// Prueba de tool calling con el modelo en marcha; se guarda por modelo.
#[tauri::command]
async fn agent_probe_run(state: State<'_, AppState>, extended: bool) -> CmdResult<store::ProbeRow> {
    let (base, path) = engine_url(&state)
        .await
        .ok_or("No hay ningún modelo en marcha.")?;
    let rep = agent::probe::run(&base, extended).await;
    let n_ctx = agent::server_ctx(&base).await;
    let mut row = rep.to_row(&path.to_string_lossy(), None, n_ctx, extended);
    let r2 = row.clone();
    row.id = with_db(&state, move |s| s.add_probe(&r2)).await?;
    Ok(row)
}

/// Clave de Brave Search en el Administrador de credenciales (None = borrarla).
#[tauri::command]
async fn agent_set_brave_key(key: Option<String>) -> CmdResult<()> {
    agent::set_brave_key(key.as_deref())
}

/// Estado de la app (lo comparten la app de escritorio y `llmcc-server`).
fn new_state() -> AppState {
    let db = Store::open_default().map_err(err).map(|s| {
        // Ejecuciones que quedaron abiertas si la app se cerró de golpe.
        let _ = s.close_dangling_runs();
        Arc::new(std::sync::Mutex::new(s))
    });
    AppState {
        engine: Mutex::new(None),
        install: Default::default(),
        monitor: Default::default(),
        catalogs: Default::default(),
        hf_job: Default::default(),
        hf_cache: Default::default(),
        db,
        last_diag: Default::default(),
        last_load_check: Default::default(),
        chat: Default::default(),
    }
}

/// Al salir: detener llama-server para no dejar VRAM ocupada y cerrar las ejecuciones.
async fn shutdown(state: &AppState) {
    if let Some(e) = state.engine.lock().await.clone() {
        e.stop().await;
    }
    if let Ok(db) = state.db()
        && let Ok(s) = db.lock()
    {
        let _ = s.end_open_runs();
    }
}

/// Para `llmcc-server`: registra el estado y lo apaga al salir.
#[cfg(llmcc_server)]
pub(crate) fn server_init(app: &tauri::AppHandle) {
    tauri::Manager::manage(app, new_state());
}
#[cfg(llmcc_server)]
pub(crate) async fn server_shutdown(app: &tauri::AppHandle) {
    shutdown(&tauri::Manager::state::<AppState>(app)).await;
}

// ---- Hermes en otra máquina (solo LLMCC Server): config.yaml por SSH ----

#[cfg(llmcc_server)]
use llmcc_core::hermes_remote as hremote;

#[cfg(llmcc_server)]
#[derive(Serialize)]
struct HermesRemoteInfo {
    config: Option<hremote::Config>,
    /// Llave pública de LLMCC (si ya se creó).
    public_key: Option<String>,
    /// Script para el equipo de Hermes, con la llave dentro.
    setup_script: Option<String>,
    /// Huella confirmada del equipo de Hermes.
    trusted: Option<String>,
    changes: Vec<hremote::Change>,
}

#[cfg(llmcc_server)]
fn hremote_info() -> HermesRemoteInfo {
    let public_key = hremote::public_key();
    let mut changes = hremote::history();
    changes.reverse();
    HermesRemoteInfo {
        config: hremote::load_config(),
        setup_script: public_key.as_deref().map(hremote::setup_script),
        public_key,
        trusted: hremote::trusted(),
        changes,
    }
}

#[cfg(llmcc_server)]
fn hremote_config() -> CmdResult<hremote::Config> {
    hremote::load_config().ok_or_else(|| "aún no has conectado el equipo de Hermes".to_string())
}

#[cfg(llmcc_server)]
#[tauri::command]
async fn hermes_remote_info() -> CmdResult<HermesRemoteInfo> {
    blocking(hremote_info).await
}

/// Crea la llave de LLMCC (si no existe).
#[cfg(llmcc_server)]
#[tauri::command]
async fn hermes_remote_keygen() -> CmdResult<HermesRemoteInfo> {
    blocking(|| hremote::ensure_key().map(|_| hremote_info()).map_err(err)).await?
}

/// Llave del equipo de Hermes, para que el usuario compare la huella.
#[cfg(llmcc_server)]
#[tauri::command]
async fn hermes_remote_scan(host: String, port: u16) -> CmdResult<Vec<hremote::HostKey>> {
    blocking(move || hremote::scan(host.trim(), port).map_err(err)).await?
}

/// Guarda el equipo y, si viene, la llave confirmada.
#[cfg(llmcc_server)]
#[tauri::command]
async fn hermes_remote_save(
    config: hremote::Config,
    host_key: Option<hremote::HostKey>,
) -> CmdResult<HermesRemoteInfo> {
    blocking(move || {
        let old = hremote::load_config();
        // Otro equipo: la huella confirmada ya no vale.
        if host_key.is_none()
            && old
                .as_ref()
                .is_some_and(|o| o.host != config.host || o.port != config.port)
        {
            return Err("has cambiado de equipo: vuelve a comprobar su huella".to_string());
        }
        if let Some(k) = &host_key {
            hremote::trust(k).map_err(err)?;
        }
        hremote::save_config(&config).map_err(err)?;
        Ok(hremote_info())
    })
    .await?
}

#[cfg(llmcc_server)]
#[tauri::command]
async fn hermes_remote_test() -> CmdResult<hremote::Info> {
    let c = hremote_config()?;
    blocking(move || hremote::info(&c).map_err(err)).await?
}

/// Prepara el cambio de config.yaml allí con los modelos de LLMCC del router.
#[cfg(llmcc_server)]
#[tauri::command]
async fn hermes_remote_plan(state: State<'_, AppState>) -> CmdResult<hremote::Plan> {
    let c = hremote_config()?;
    let paths = hermes_detect(&state)
        .await
        .ok_or_else(|| "todavía no hay router: créalo primero".to_string())?;
    blocking(move || {
        let st = hermes::state(&paths).map_err(err)?;
        let clave = std::fs::read_to_string(&st.paths.router_config)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v["clave"].as_str().map(String::from));
        let host = if c.router_host.is_empty() {
            "localhost".to_string()
        } else {
            c.router_host.clone()
        };
        let url = format!("http://{host}:{}/v1", st.router_port);
        let models: Vec<(String, u32)> = st
            .models
            .iter()
            .map(|m| (m.id.clone(), m.ctx.unwrap_or(65_536)))
            .collect();
        hremote::plan(&c, &url, &models, clave.as_deref()).map_err(err)
    })
    .await?
}

#[cfg(llmcc_server)]
#[tauri::command]
async fn hermes_remote_apply(plan: hremote::Plan) -> CmdResult<hremote::Change> {
    let c = hremote_config()?;
    blocking(move || {
        let ch = hremote::apply(&c, &plan).map_err(err)?;
        applog::write(
            "hermes",
            &format!(
                "config.yaml de {} actualizado (+{:?} -{:?}), copia {}",
                c.host, ch.added, ch.removed, ch.backup
            ),
        );
        if c.restart_after {
            hremote::restart(&c).map_err(|e| {
                format!("config.yaml escrito, pero no se pudo reiniciar Hermes: {e}")
            })?;
        }
        Ok(ch)
    })
    .await?
}

#[cfg(llmcc_server)]
#[tauri::command]
async fn hermes_remote_undo(id: u32) -> CmdResult<()> {
    let c = hremote_config()?;
    blocking(move || {
        hremote::undo(&c, id).map_err(err)?;
        applog::write(
            "hermes",
            &format!("deshecho el cambio {id} de config.yaml en {}", c.host),
        );
        if c.restart_after {
            hremote::restart(&c)
                .map_err(|e| format!("deshecho, pero no se pudo reiniciar Hermes: {e}"))?;
        }
        Ok(())
    })
    .await?
}

#[cfg(llmcc_server)]
#[tauri::command]
async fn hermes_remote_restart() -> CmdResult<()> {
    let c = hremote_config()?;
    blocking(move || hremote::restart(&c).map_err(err)).await?
}

/// Cerrar LLMCC de verdad (la X con «Cerrar», o «Salir» en la bandeja).
#[cfg(not(llmcc_server))]
#[tauri::command]
fn app_quit(app: tauri::AppHandle) {
    app.exit(0);
}

/// El icono de la bandeja existe y se ve (en Linux, si el escritorio la tiene).
#[cfg(not(llmcc_server))]
static TRAY_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(not(llmcc_server))]
#[derive(Serialize)]
struct PlatformInfo {
    /// "windows", "linux" o "macos".
    os: &'static str,
    /// Se puede dejar la ventana oculta en la bandeja y volver desde el icono.
    tray: bool,
    /// Linux: se ejecuta como AppImage.
    appimage: bool,
    /// Linux: escritorio (`XDG_CURRENT_DESKTOP`), p. ej. «GNOME» o «KDE».
    desktop: Option<String>,
}

#[cfg(not(llmcc_server))]
#[tauri::command]
fn platform() -> PlatformInfo {
    PlatformInfo {
        os: std::env::consts::OS,
        tray: TRAY_OK.load(std::sync::atomic::Ordering::Relaxed),
        appimage: cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_some(),
        desktop: std::env::var("XDG_CURRENT_DESKTOP")
            .ok()
            .filter(|d| !d.is_empty()),
    }
}

/// Linux: ¿hay dónde mostrar el icono? Con un `StatusNotifierWatcher` en el
/// bus de sesión (KDE, Cinnamon, XFCE, MATE, GNOME con la extensión
/// AppIndicator…) sí. Sin él, solo los escritorios con bandeja XEmbed; GNOME
/// y los compositores Wayland puros no la tienen.
#[cfg(all(not(llmcc_server), target_os = "linux"))]
fn linux_tray_visible() -> bool {
    let watcher = llmcc_core::proc::cmd("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.DBus",
            "--object-path",
            "/org/freedesktop/DBus",
            "--method",
            "org.freedesktop.DBus.NameHasOwner",
            "org.kde.StatusNotifierWatcher",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("true"));
    match watcher {
        Some(true) => true,
        Some(false) => {
            let d = std::env::var("XDG_CURRENT_DESKTOP")
                .unwrap_or_default()
                .to_ascii_lowercase();
            let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
            // XEmbed: XFCE, MATE, LXDE/LXQt, Budgie… en X11.
            !wayland && !d.contains("gnome") && !d.contains("ubuntu") && !d.is_empty()
        }
        // Sin gdbus no se puede confirmar: mejor cerrar que dejarla oculta.
        None => false,
    }
}

/// Textos del menú de la bandeja en el idioma de la interfaz.
#[cfg(not(llmcc_server))]
#[tauri::command]
fn tray_labels(app: tauri::AppHandle, open: String, quit: String) -> CmdResult<()> {
    use tauri::menu::{Menu, MenuItem};
    let Some(t) = app.tray_by_id("main") else {
        return Ok(());
    };
    let o = MenuItem::with_id(&app, "open", open, true, None::<&str>).map_err(|e| e.to_string())?;
    let q = MenuItem::with_id(&app, "quit", quit, true, None::<&str>).map_err(|e| e.to_string())?;
    let m = Menu::with_items(&app, &[&o, &q]).map_err(|e| e.to_string())?;
    t.set_menu(Some(m)).map_err(|e| e.to_string())
}

/// Icono en la bandeja del sistema: la ventana puede quedarse oculta ahí.
#[cfg(not(llmcc_server))]
fn tray(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    fn show(app: &tauri::AppHandle) {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        }
    }
    let open = MenuItem::with_id(app, "open", "Abrir LLMCC", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Salir", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let mut b = TrayIconBuilder::with_id("main")
        .tooltip("LLMCC")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id().as_ref() {
            "open" => show(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|t, e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                show(t.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        b = b.icon(icon.clone());
    }
    b.build(app)?;
    Ok(())
}

#[cfg(not(llmcc_server))]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Debe ir el primero: un segundo arranque solo enfoca la ventana abierta.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            match tray(app) {
                Ok(()) => {
                    #[cfg(target_os = "linux")]
                    let visible = linux_tray_visible();
                    #[cfg(not(target_os = "linux"))]
                    let visible = true;
                    if !visible {
                        applog::write(
                            "app",
                            "el escritorio no muestra iconos de bandeja: la X cierra LLMCC",
                        );
                    }
                    TRAY_OK.store(visible, std::sync::atomic::Ordering::Relaxed);
                }
                Err(e) => applog::write("app", &format!("sin icono en la bandeja: {e}")),
            }
            applog::prune();
            applog::write(
                "app",
                &format!(
                    "LLMCC {} arrancado · {} {}",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            );
            // La ventana arranca oculta y la muestra el frontend al pintar. Si
            // el frontend fallara, mostrarla igualmente a los 3 s.
            if let Some(w) = app.get_webview_window("main") {
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    let _ = w.show();
                });
            }
            Ok(())
        })
        .manage(new_state())
        .invoke_handler(tauri::generate_handler![
            app_quit,
            tray_labels,
            platform,
            chat_list,
            chat_create,
            chat_update,
            chat_delete,
            chat_messages,
            chat_server,
            chat_tool_costs,
            chat_system_tokens,
            chat_send,
            chat_confirm,
            chat_cancel,
            agent_audit,
            agent_probes,
            mcp_servers,
            mcp_set_servers,
            mcp_test,
            agent_probe_run,
            agent_set_brave_key,
            hermes_info,
            hermes_sim,
            hermes_set_router_dir,
            hermes_scan_router,
            hermes_router_status,
            logs_list,
            logs_read,
            logs_open_dir,
            logs_export,
            log_event,
            hermes_router_ports,
            hermes_router_create,
            hermes_router_run,
            hermes_router_autostart,
            hermes_router_set_engine,
            engines_scan,
            hermes_prepare,
            hermes_apply,
            hermes_plan_remove,
            hermes_undo,
            strata_info,
            strata_plan,
            strata_start,
            strata_stop,
            strata_scan,
            strata_catalog,
            strata_open_chat,
            strata_download,
            strata_cancel_download,
            strata_installed,
            strata_free_port,
            strata_remove_installed,
            strata_scan_dirs,
            strata_check_hermes,
            hermes_strata_aliases,
            hermes_strata_plan_add,
            hermes_strata_plan_remove,
            strata_update,
            strata_telemetry,
            strata_open_monitor,
            hardware,
            inspect_model,
            simulate,
            find_server,
            probe_server,
            start_engine,
            engine_status,
            engine_gpu_memory,
            engine_logs,
            stop_engine,
            open_chat,
            library_entries,
            calibration_status,
            focus_preview,
            focus_impact,
            focus_set_rule,
            focus_activate,
            focus_terminate,
            focus_restore,
            focus_log,
            focus_services,
            focus_authorize,
            focus_stale,
            rules_apply,
            library_rules,
            focus_history,
            relaunch_admin,
            rules_catalog,
            rules_last_load,
            precision,
            last_run_error,
            diagnose_last,
            diagnose_checks,
            diagnose_log,
            diagnose_report,
            set_calibration,
            library_scan,
            library_register,
            library_forget,
            model_dirs,
            set_model_dirs,
            saved_server_path,
            profiles,
            save_profile,
            param_catalog,
            task_plans,
            profile_export,
            profile_import_preview,
            profile_import_apply,
            delete_profile,
            runs,
            reveal_path,
            open_url,
            engines_detect,
            engines_available,
            engine_install,
            engine_install_status,
            engine_install_cancel,
            engine_install_clear,
            engine_remove,
            preflight_check,
            hf_search,
            hf_quants,
            hf_fit,
            hf_download,
            hf_download_status,
            hf_download_cancel,
            hf_download_clear,
            hf_has_token,
            hf_set_token,
            recommend_quant,
            engine_monitor,
            engine_bench,
            save_benchmark,
            benchmarks,
            model_scenarios,
            hf_scenarios,
            hf_compare
        ])
        .build(tauri::generate_context!())
        .expect("error al iniciar LLMCC")
        .run(|app, event| {
            // Al salir, detener llama-server para no dejar VRAM ocupada.
            if let tauri::RunEvent::Exit = event {
                let state = app.state::<AppState>();
                tauri::async_runtime::block_on(shutdown(&state));
            }
        });
}
