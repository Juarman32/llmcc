//! Servidor HTTP: interfaz web, `invoke`, eventos (SSE), explorador de
//! carpetas del servidor y descargas de lo exportado.

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use futures_util::StreamExt;
use include_dir::{Dir, include_dir};
use serde::{Deserialize, Serialize};
use tokio_stream::wrappers::BroadcastStream;

use crate::config::{self, Config};
use axum::extract::ConnectInfo;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

static WEB: Dir<'_> = include_dir!("$OUT_DIR/web");

struct Ctx {
    app: tauri::AppHandle,
    events: tokio::sync::broadcast::Sender<tauri::Event>,
    cfg: RwLock<Config>,
    auth: bool,
    home: PathBuf,
    /// Sesiones de la web: token → (usuario, caduca).
    sessions: Mutex<HashMap<String, (String, Instant)>>,
    /// Código para crear la cuenta en el primer inicio (si aún no hay).
    setup_code: Mutex<Option<String>>,
    /// Intentos fallidos por IP: (cuántos, desde cuándo).
    fails: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    /// HTTP Basic ya comprobado hace poco (sha256 de «usuario:contraseña»):
    /// la contraseña lleva muchas vueltas de hash y curl la manda en cada orden.
    basic_ok: Mutex<HashMap<String, Instant>>,
}

const COOKIE: &str = "llmcc_session";
const SESSION_TTL: Duration = Duration::from_secs(30 * 24 * 3600);
const MAX_FAILS: u32 = 8;
const FAIL_WINDOW: Duration = Duration::from_secs(10 * 60);
pub const SETUP_FILE: &str = "setup-code";

type Shared = State<Arc<Ctx>>;

pub async fn serve(
    listen: String,
    home: PathBuf,
    cfg: Config,
    no_auth: bool,
) -> Result<(), String> {
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    // Primer inicio: la cuenta se crea desde la web con un código de un solo
    // uso (en `<datos>/setup-code` y en el registro del servicio), para que
    // nadie más que quien instaló pueda adueñarse del servidor.
    let setup_code = if !cfg.has_password() && !no_auth {
        let code = new_setup_code();
        let p = home.join(SETUP_FILE);
        std::fs::write(&p, format!("{code}\n")).map_err(|e| format!("{}: {e}", p.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
        }
        println!(
            "Primer inicio: abre la web y crea tu cuenta con el código {code}\n(también en {})",
            p.display()
        );
        Some(code)
    } else {
        let _ = std::fs::remove_file(home.join(SETUP_FILE));
        None
    };
    llmcc_core::applog::prune();
    llmcc_core::applog::write(
        "app",
        &format!(
            "LLMCC Server {} arrancado · {} {} · {listen}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
    );
    let (events, _) = tokio::sync::broadcast::channel(512);
    let app = tauri::AppHandle::new(events.clone());
    crate::cmds::server_init(&app);
    let ctx = Arc::new(Ctx {
        app: app.clone(),
        events,
        cfg: RwLock::new(cfg),
        auth: !no_auth,
        home: home.clone(),
        sessions: Mutex::new(HashMap::new()),
        setup_code: Mutex::new(setup_code),
        fails: Mutex::new(HashMap::new()),
        basic_ok: Mutex::new(HashMap::new()),
    });

    start_router_if_wanted(&home);

    let api = Router::new()
        .route("/api/invoke/{cmd}", post(invoke))
        .route("/api/events", get(events_sse))
        .route("/api/fs", get(fs_list))
        .route("/api/download", get(download))
        .route("/api/info", get(info))
        .route("/api/auth/state", get(auth_state))
        .route("/api/auth/setup", post(auth_setup))
        .route("/api/auth/login", post(auth_login))
        .route("/api/auth/logout", post(auth_logout))
        .route("/api/auth/password", post(auth_password));
    let router = Router::new()
        .merge(api)
        .fallback(get(static_file))
        .layer(middleware::from_fn_with_state(ctx.clone(), auth))
        .with_state(ctx);

    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .map_err(|e| format!("No se puede escuchar en {listen}: {e}"))?;
    println!(
        "LLMCC Server en http://{listen}  (datos: {})",
        home.display()
    );
    let shutdown = async move {
        let _ = tokio::signal::ctrl_c().await;
        #[cfg(unix)]
        {}
    };
    let res = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        #[cfg(unix)]
        {
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("SIGTERM");
            tokio::select! { _ = shutdown => {}, _ = term.recv() => {} }
        }
        #[cfg(not(unix))]
        shutdown.await;
    })
    .await
    .map_err(|e| e.to_string());
    llmcc_core::applog::write("app", "LLMCC Server detenido");
    crate::cmds::server_shutdown(&app).await;
    res
}

/// Si hay un router de Hermes creado por LLMCC y no está en marcha, se arranca
/// con el servidor (en Linux no hay «arranque con Windows»).
fn start_router_if_wanted(_home: &Path) {
    let Some(dir) = std::env::var_os("LLMCC_HERMES_ROUTER").map(PathBuf::from) else {
        return;
    };
    let cfg = dir.join(llmcc_core::router::CONFIG);
    let Ok(text) = std::fs::read_to_string(&cfg) else {
        return;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    if v["arrancar_con_servidor"].as_bool() == Some(false)
        || llmcc_core::router::running_pid(&dir).is_some()
    {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe)
            .arg("--router")
            .arg(&dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        llmcc_core::applog::write(
            "app",
            &format!("router de Hermes arrancado ({})", dir.display()),
        );
    }
}

fn new_setup_code() -> String {
    // 8 caracteres sin los que se confunden (0/O, 1/I/L): «K7QX-2MPD».
    const A: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).expect("generador aleatorio del sistema");
    let s: String = b.iter().map(|x| A[*x as usize % A.len()] as char).collect();
    format!("{}-{}", &s[..4], &s[4..])
}

fn eq_ct(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn config_key(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn cookie_token(h: &HeaderMap) -> Option<String> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v.to_string())
}

impl Ctx {
    /// Usuario de la petición: por la cookie de sesión o por HTTP Basic (curl -u).
    fn user_of(&self, h: &HeaderMap) -> Option<String> {
        if let Some(t) = cookie_token(h) {
            let mut s = self.sessions.lock().unwrap();
            match s.get(&t) {
                Some((u, exp)) if *exp > Instant::now() => return Some(u.clone()),
                Some(_) => {
                    s.remove(&t);
                }
                None => {}
            }
        }
        let (u, p) = h
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Basic "))
            .and_then(|b| {
                base64::engine::general_purpose::STANDARD
                    .decode(b.trim())
                    .ok()
            })
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|s| {
                s.split_once(':')
                    .map(|(u, p)| (u.to_string(), p.to_string()))
            })?;
        let key = {
            use sha2::Digest;
            config_key(&sha2::Sha256::digest(format!("{u}:{p}").as_bytes()))
        };
        if let Some(t) = self.basic_ok.lock().unwrap().get(&key)
            && t.elapsed() < Duration::from_secs(300)
        {
            return Some(u);
        }
        let ok = self.cfg.read().unwrap().check(&u, &p);
        if ok {
            let mut m = self.basic_ok.lock().unwrap();
            m.retain(|_, t| t.elapsed() < Duration::from_secs(300));
            m.insert(key, Instant::now());
        }
        ok.then_some(u)
    }

    fn new_session(&self, user: &str) -> String {
        let t = config::random_hex(32);
        let mut s = self.sessions.lock().unwrap();
        let now = Instant::now();
        s.retain(|_, (_, exp)| *exp > now);
        s.insert(t.clone(), (user.to_string(), now + SESSION_TTL));
        t
    }

    /// `Err` con la respuesta 429 si esta IP ha fallado demasiadas veces.
    fn too_many(&self, ip: IpAddr) -> Result<(), Response> {
        let f = self.fails.lock().unwrap();
        match f.get(&ip) {
            Some((n, since)) if *n >= MAX_FAILS && since.elapsed() < FAIL_WINDOW => Err((
                StatusCode::TOO_MANY_REQUESTS,
                axum::Json("Demasiados intentos fallidos: espera unos minutos."),
            )
                .into_response()),
            _ => Ok(()),
        }
    }
    fn failed(&self, ip: IpAddr) {
        let mut f = self.fails.lock().unwrap();
        let e = f.entry(ip).or_insert((0, Instant::now()));
        if e.1.elapsed() >= FAIL_WINDOW {
            *e = (0, Instant::now());
        }
        e.0 += 1;
    }
}

/// IP de quien pide. Detrás de un proxy en este mismo equipo (`tailscale
/// serve`, Caddy, nginx) todo llega desde 127.0.0.1: entonces vale la de
/// `X-Forwarded-For`, que solo se cree si la conexión es local.
fn client_ip(addr: SocketAddr, h: &HeaderMap) -> IpAddr {
    if addr.ip().is_loopback()
        && let Some(ip) = h
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .and_then(|v| v.trim().parse::<IpAddr>().ok())
    {
        return ip;
    }
    addr.ip()
}

/// Detrás de un proxy HTTPS (`tailscale serve`), la cookie va con `Secure`.
fn is_https(h: &HeaderMap) -> bool {
    h.get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("https"))
}

fn with_cookie(mut r: Response, token: Option<&str>, h: &HeaderMap) -> Response {
    let secure = if is_https(h) { "; Secure" } else { "" };
    let v = match token {
        Some(t) => format!(
            "{COOKIE}={t}; Path=/; HttpOnly; SameSite=Strict{secure}; Max-Age={}",
            SESSION_TTL.as_secs()
        ),
        None => format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Strict{secure}; Max-Age=0"),
    };
    if let Ok(h) = HeaderValue::from_str(&v) {
        r.headers_mut().insert(header::SET_COOKIE, h);
    }
    r
}

fn bad(code: StatusCode, msg: &str) -> Response {
    (code, axum::Json(msg.to_string())).into_response()
}

async fn auth(State(ctx): Shared, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    // La interfaz (HTML/JS) y /api/auth/* no piden sesión: así se puede
    // enseñar la pantalla de crear cuenta o de entrar.
    if !ctx.auth || !path.starts_with("/api/") || path.starts_with("/api/auth/") {
        return next.run(req).await;
    }
    if ctx.user_of(req.headers()).is_some() {
        return next.run(req).await;
    }
    // Sin cabecera WWW-Authenticate: el navegador no saca su ventanita; la web
    // enseña su propia pantalla. curl -u sigue funcionando.
    bad(StatusCode::UNAUTHORIZED, "Inicia sesión en LLMCC Server")
}

#[derive(Serialize)]
struct AuthState {
    /// `false` = falta crear la cuenta (primer inicio).
    configured: bool,
    /// Sin contraseña (`--no-auth`).
    open: bool,
    user: Option<String>,
}

async fn auth_state(State(ctx): Shared, h: HeaderMap) -> axum::Json<AuthState> {
    let configured = ctx.cfg.read().unwrap().has_password();
    axum::Json(AuthState {
        configured: configured || !ctx.auth,
        open: !ctx.auth,
        user: if ctx.auth {
            ctx.user_of(&h)
        } else {
            Some("—".into())
        },
    })
}

#[derive(Deserialize)]
struct SetupReq {
    code: String,
    user: String,
    password: String,
}

async fn auth_setup(
    State(ctx): Shared,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    axum::Json(r): axum::Json<SetupReq>,
) -> Response {
    let ip = client_ip(addr, &h);
    if let Err(e) = ctx.too_many(ip) {
        return e;
    }
    let want = ctx.setup_code.lock().unwrap().clone();
    let Some(want) = want else {
        return bad(
            StatusCode::CONFLICT,
            "La cuenta ya está creada: inicia sesión.",
        );
    };
    let got = r.code.trim().to_uppercase().replace(' ', "");
    let got = if got.len() == 8 && !got.contains('-') {
        format!("{}-{}", &got[..4], &got[4..])
    } else {
        got
    };
    if !eq_ct(&got, &want) {
        ctx.failed(ip);
        return bad(StatusCode::FORBIDDEN, "El código no es correcto.");
    }
    let user = r.user.trim();
    if !config::valid_user(user) {
        return bad(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Usuario no válido: letras, números, punto, guion o guion bajo.",
        );
    }
    if r.password.chars().count() < 8 {
        return bad(
            StatusCode::UNPROCESSABLE_ENTITY,
            "La contraseña debe tener al menos 8 caracteres.",
        );
    }
    let home = ctx.home.clone();
    let (u, p) = (user.to_string(), r.password.clone());
    match tokio::task::spawn_blocking(move || config::set_password(&home, &u, &p)).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => return bad(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        Err(e) => return bad(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
    *ctx.cfg.write().unwrap() = config::load(&ctx.home);
    *ctx.setup_code.lock().unwrap() = None;
    let _ = std::fs::remove_file(ctx.home.join(SETUP_FILE));
    llmcc_core::applog::write("app", &format!("cuenta «{user}» creada desde {}", ip));
    let t = ctx.new_session(user);
    with_cookie(axum::Json(true).into_response(), Some(&t), &h)
}

#[derive(Deserialize)]
struct LoginReq {
    user: String,
    password: String,
}

async fn auth_login(
    State(ctx): Shared,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    axum::Json(r): axum::Json<LoginReq>,
) -> Response {
    let ip = client_ip(addr, &h);
    if let Err(e) = ctx.too_many(ip) {
        return e;
    }
    let c = ctx.cfg.read().unwrap().clone();
    let (u, p) = (r.user.trim().to_string(), r.password);
    let ok = tokio::task::spawn_blocking(move || c.check(&u, &p))
        .await
        .unwrap_or(false);
    if !ok {
        ctx.failed(ip);
        llmcc_core::applog::write("app", &format!("inicio de sesión fallido desde {}", ip));
        return bad(
            StatusCode::UNAUTHORIZED,
            "Usuario o contraseña incorrectos.",
        );
    }
    let t = ctx.new_session(r.user.trim());
    with_cookie(axum::Json(true).into_response(), Some(&t), &h)
}

async fn auth_logout(State(ctx): Shared, h: HeaderMap) -> Response {
    if let Some(t) = cookie_token(&h) {
        ctx.sessions.lock().unwrap().remove(&t);
    }
    with_cookie(axum::Json(true).into_response(), None, &h)
}

#[derive(Deserialize)]
struct PasswordReq {
    current: String,
    new: String,
}

async fn auth_password(
    State(ctx): Shared,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    axum::Json(r): axum::Json<PasswordReq>,
) -> Response {
    let ip = client_ip(addr, &h);
    if !ctx.auth {
        return bad(
            StatusCode::CONFLICT,
            "El servidor está sin contraseña (--no-auth).",
        );
    }
    let Some(user) = ctx.user_of(&h) else {
        return bad(StatusCode::UNAUTHORIZED, "Inicia sesión en LLMCC Server");
    };
    if let Err(e) = ctx.too_many(ip) {
        return e;
    }
    let c = ctx.cfg.read().unwrap().clone();
    let (u, cur) = (user.clone(), r.current.clone());
    if !tokio::task::spawn_blocking(move || c.check(&u, &cur))
        .await
        .unwrap_or(false)
    {
        ctx.failed(ip);
        return bad(
            StatusCode::FORBIDDEN,
            "La contraseña actual no es correcta.",
        );
    }
    if r.new.chars().count() < 8 {
        return bad(
            StatusCode::UNPROCESSABLE_ENTITY,
            "La contraseña nueva debe tener al menos 8 caracteres.",
        );
    }
    let home = ctx.home.clone();
    let (u, p) = (user.clone(), r.new);
    if let Ok(Err(e)) | Err(e) =
        tokio::task::spawn_blocking(move || config::set_password(&home, &u, &p))
            .await
            .map_err(|e| std::io::Error::other(e.to_string()))
    {
        return bad(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
    }
    *ctx.cfg.write().unwrap() = config::load(&ctx.home);
    // Se cierran las demás sesiones; esta sigue con un token nuevo.
    ctx.sessions.lock().unwrap().clear();
    ctx.basic_ok.lock().unwrap().clear();
    let t = ctx.new_session(&user);
    llmcc_core::applog::write("app", &format!("contraseña de «{user}» cambiada"));
    with_cookie(axum::Json(true).into_response(), Some(&t), &h)
}

async fn invoke(
    State(ctx): Shared,
    UrlPath(cmd): UrlPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let args: serde_json::Value = if body.is_empty() {
        serde_json::json!({})
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(format!("JSON no válido: {e}")),
                )
                    .into_response();
            }
        }
    };
    match crate::dispatch(ctx.app.clone(), &cmd, args).await {
        Some(Ok(v)) => axum::Json(v).into_response(),
        Some(Err(e)) => (StatusCode::UNPROCESSABLE_ENTITY, axum::Json(e)).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            axum::Json(format!(
                "«{cmd}» no está disponible en LLMCC Server (es de la versión de Windows)."
            )),
        )
            .into_response(),
    }
}

async fn events_sse(
    State(ctx): Shared,
) -> Sse<impl futures_util::Stream<Item = Result<SseEvent, Infallible>>> {
    let rx = BroadcastStream::new(ctx.events.subscribe());
    let s = rx.filter_map(|e| async move {
        let e = e.ok()?;
        SseEvent::default().json_data(&e).ok().map(Ok)
    });
    Sse::new(s).keep_alive(KeepAlive::default())
}

#[derive(Serialize)]
struct Info {
    version: &'static str,
    os: &'static str,
    home: PathBuf,
    commands: usize,
    hostname: Option<String>,
}

async fn info(State(ctx): Shared) -> axum::Json<Info> {
    axum::Json(Info {
        version: env!("CARGO_PKG_VERSION"),
        os: std::env::consts::OS,
        home: ctx.home.clone(),
        commands: crate::COMMANDS.len(),
        hostname: std::fs::read_to_string("/etc/hostname")
            .ok()
            .map(|s| s.trim().to_string())
            .or_else(|| std::env::var("COMPUTERNAME").ok()),
    })
}

#[derive(Deserialize)]
struct FsQuery {
    path: Option<String>,
}

#[derive(Serialize)]
struct FsEntry {
    name: String,
    dir: bool,
    size: u64,
}

#[derive(Serialize)]
struct FsList {
    path: PathBuf,
    parent: Option<PathBuf>,
    entries: Vec<FsEntry>,
}

/// Explorador de carpetas del servidor (para elegir modelos, carpetas, etc.).
async fn fs_list(State(ctx): Shared, Query(q): Query<FsQuery>) -> Response {
    let path = q
        .path
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| ctx.home.clone());
    let res = tokio::task::spawn_blocking(move || -> Result<FsList, String> {
        let rd = std::fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut entries: Vec<FsEntry> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    return None;
                }
                let md = std::fs::metadata(e.path()).ok()?;
                Some(FsEntry {
                    name,
                    dir: md.is_dir(),
                    size: if md.is_dir() { 0 } else { md.len() },
                })
            })
            .collect();
        entries.sort_by(|a, b| {
            b.dir
                .cmp(&a.dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(FsList {
            parent: path.parent().map(Path::to_path_buf),
            path,
            entries,
        })
    })
    .await;
    match res {
        Ok(Ok(l)) => axum::Json(l).into_response(),
        Ok(Err(e)) => (StatusCode::UNPROCESSABLE_ENTITY, axum::Json(e)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(e.to_string())).into_response(),
    }
}

/// Descarga un archivo de la carpeta de datos (lo exportado desde la web).
async fn download(State(ctx): Shared, Query(q): Query<FsQuery>) -> Response {
    let Some(p) = q.path.map(PathBuf::from) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let (Ok(real), Ok(home)) = (std::fs::canonicalize(&p), std::fs::canonicalize(&ctx.home)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !real.starts_with(&home) || !real.is_file() {
        return (
            StatusCode::FORBIDDEN,
            "Solo se descargan archivos de la carpeta de datos de LLMCC",
        )
            .into_response();
    }
    match tokio::fs::read(&real).await {
        Ok(bytes) => {
            let name = real
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut h = HeaderMap::new();
            h.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
            if let Ok(v) = HeaderValue::from_str(&format!(
                "attachment; filename=\"{}\"",
                name.replace('"', "")
            )) {
                h.insert(header::CONTENT_DISPOSITION, v);
            }
            (h, bytes).into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn static_file(uri: axum::http::Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let file = WEB.get_file(path).or_else(|| WEB.get_file("index.html"));
    let Some(f) = file else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = mime_guess::from_path(f.path()).first_or_octet_stream();
    let mut r = Response::new(Body::from(f.contents()));
    if let Ok(v) = HeaderValue::from_str(mime.as_ref()) {
        r.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    let cache = if f.path().starts_with("assets") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    r
}
