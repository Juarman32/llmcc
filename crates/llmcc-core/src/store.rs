//! Base de datos local (SQLite): biblioteca de modelos, perfiles, ejecuciones,
//! benchmarks y ajustes.
//!
//! Las migraciones van en [`MIGRATIONS`] y se aplican en orden según
//! `PRAGMA user_version`. Nunca se edita una migración publicada: se añade otra.
//!
//! Lo que tiene estructura propia en otros módulos (parámetros, estimaciones,
//! memoria medida) se guarda como JSON para no acoplar el esquema a esos tipos.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::estimate::EstimateParams;
use crate::gguf::ModelInfo;
use crate::params::{Catalog, ProfileOptions};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("base de datos: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("no se pudo crear la carpeta de datos {0}: {1}")]
    Dir(PathBuf, std::io::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Migraciones del esquema, en orden. La versión es su posición + 1.
const MIGRATIONS: &[&str] = &[
    // 1: esquema inicial
    r#"
    CREATE TABLE settings (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    CREATE TABLE models (
        id             INTEGER PRIMARY KEY,
        path           TEXT NOT NULL UNIQUE,
        parts          TEXT NOT NULL,
        size_bytes     INTEGER NOT NULL,
        mtime          INTEGER NOT NULL,
        name           TEXT,
        architecture   TEXT NOT NULL,
        quantization   TEXT,
        n_params       INTEGER NOT NULL,
        n_layer        INTEGER NOT NULL,
        context_length INTEGER,
        expert_count   INTEGER,
        has_chat_template INTEGER NOT NULL DEFAULT 0,
        mmproj         TEXT,
        hf_repo        TEXT,
        hf_file        TEXT,
        missing        INTEGER NOT NULL DEFAULT 0,
        added_at       INTEGER NOT NULL,
        updated_at     INTEGER NOT NULL
    );
    CREATE TABLE profiles (
        id         INTEGER PRIMARY KEY,
        model_id   INTEGER NOT NULL REFERENCES models(id) ON DELETE CASCADE,
        name       TEXT NOT NULL,
        params     TEXT NOT NULL,
        port       INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL,
        UNIQUE (model_id, name)
    );
    CREATE TABLE runs (
        id             INTEGER PRIMARY KEY,
        model_id       INTEGER REFERENCES models(id) ON DELETE SET NULL,
        profile_id     INTEGER REFERENCES profiles(id) ON DELETE SET NULL,
        model_path     TEXT NOT NULL,
        command_line   TEXT NOT NULL,
        params         TEXT NOT NULL,
        estimate       TEXT,
        engine_version TEXT,
        started_at     INTEGER NOT NULL,
        ended_at       INTEGER,
        exit_code      INTEGER,
        requested_stop INTEGER,
        measured       TEXT,
        proc_vram      INTEGER
    );
    CREATE INDEX runs_model ON runs(model_id, started_at DESC);
    CREATE TABLE benchmarks (
        id             INTEGER PRIMARY KEY,
        run_id         INTEGER REFERENCES runs(id) ON DELETE SET NULL,
        model_id       INTEGER REFERENCES models(id) ON DELETE SET NULL,
        created_at     INTEGER NOT NULL,
        params         TEXT NOT NULL,
        estimate       TEXT,
        measured       TEXT,
        proc_vram      INTEGER,
        prompt_tps     REAL,
        gen_tps        REAL,
        engine_version TEXT,
        hardware       TEXT,
        notes          TEXT
    );
    "#,
    // 2: desviación de la VRAM real frente a la estimada en cada ejecución
    r#"
    ALTER TABLE runs ADD COLUMN deviation REAL;
    "#,
    // 3: Focus (reglas por aplicación, sesiones, lo cerrado y su registro)
    r#"
    CREATE TABLE focus_rules (
        app    TEXT PRIMARY KEY,
        action TEXT NOT NULL CHECK (action IN ('close', 'keep', 'ask'))
    );
    CREATE TABLE focus_sessions (
        id           INTEGER PRIMARY KEY,
        started_at   INTEGER NOT NULL,
        ended_at     INTEGER,
        power_before TEXT,
        power_set    TEXT,
        prio_pid     INTEGER,
        prio_before  INTEGER
    );
    CREATE TABLE focus_closed (
        id            INTEGER PRIMARY KEY,
        session_id    INTEGER NOT NULL REFERENCES focus_sessions(id) ON DELETE CASCADE,
        app           TEXT NOT NULL,
        pid           INTEGER NOT NULL,
        exe           TEXT,
        args          TEXT NOT NULL DEFAULT '[]',
        cwd           TEXT,
        how           TEXT NOT NULL,
        closed_at     INTEGER NOT NULL,
        restored_at   INTEGER,
        restore_error TEXT
    );
    CREATE INDEX focus_closed_session ON focus_closed(session_id);
    CREATE TABLE focus_log (
        id         INTEGER PRIMARY KEY,
        ts         INTEGER NOT NULL,
        session_id INTEGER,
        message    TEXT NOT NULL
    );
    "#,
    // 4: catálogo de parámetros por versión de llama-server y perfiles por ámbito
    r#"
    CREATE TABLE catalogs (
        version    TEXT PRIMARY KEY,
        data       TEXT NOT NULL,
        created_at INTEGER NOT NULL
    );
    ALTER TABLE profiles ADD COLUMN options TEXT NOT NULL DEFAULT '{}';
    ALTER TABLE profiles ADD COLUMN task TEXT;
    "#,
    // 5: Deep y Maximum Focus (nivel, afinidad, servicios parados y autorizados)
    r#"
    ALTER TABLE focus_sessions ADD COLUMN level TEXT NOT NULL DEFAULT 'soft';
    ALTER TABLE focus_sessions ADD COLUMN owner_pid INTEGER;
    ALTER TABLE focus_sessions ADD COLUMN origin TEXT NOT NULL DEFAULT 'app';
    ALTER TABLE focus_sessions ADD COLUMN affinity_pid INTEGER;
    ALTER TABLE focus_sessions ADD COLUMN affinity_before INTEGER;
    CREATE TABLE focus_services (
        id            INTEGER PRIMARY KEY,
        session_id    INTEGER NOT NULL REFERENCES focus_sessions(id) ON DELETE CASCADE,
        name          TEXT NOT NULL,
        display       TEXT NOT NULL,
        state         TEXT NOT NULL CHECK (state IN ('stopping', 'stopped', 'failed')),
        error         TEXT,
        changed_at    INTEGER NOT NULL,
        restored_at   INTEGER,
        restore_error TEXT
    );
    CREATE TABLE focus_service_auth (
        name     TEXT PRIMARY KEY COLLATE NOCASE,
        display  TEXT NOT NULL,
        added_at INTEGER NOT NULL
    );
    "#,
    // 6: punto de restauración de Focus (efectos visuales y copia en JSON) y la
    // malla de reglas (comprobaciones guardadas, p. ej. tras cada carga)
    r#"
    ALTER TABLE focus_sessions ADD COLUMN visual_before TEXT;
    ALTER TABLE focus_sessions ADD COLUMN snapshot TEXT;
    CREATE TABLE rule_checks (
        id         INTEGER PRIMARY KEY,
        at         INTEGER NOT NULL,
        model_path TEXT NOT NULL,
        kind       TEXT NOT NULL,
        data       TEXT NOT NULL
    );
    CREATE INDEX rule_checks_model ON rule_checks(model_path);
    "#,
    // 7: cambios hechos en la configuración de Hermes (router y config.yaml),
    // con sus copias para deshacerlos
    r#"
    CREATE TABLE hermes_changes (
        id            INTEGER PRIMARY KEY,
        at            INTEGER NOT NULL,
        kind          TEXT NOT NULL,
        model_id      TEXT NOT NULL,
        router_path   TEXT NOT NULL,
        router_backup TEXT NOT NULL,
        router_after  TEXT NOT NULL,
        yaml_path     TEXT,
        yaml_backup   TEXT,
        yaml_after    TEXT,
        undone_at     INTEGER
    );
    "#,
    // 8: chat agéntico (conversaciones, mensajes en formato OpenAI y auditoría)
    r#"
    CREATE TABLE chat_conversations (
        id         INTEGER PRIMARY KEY,
        title      TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL,
        settings   TEXT NOT NULL
    );
    CREATE TABLE chat_messages (
        id      INTEGER PRIMARY KEY,
        conv_id INTEGER NOT NULL REFERENCES chat_conversations(id) ON DELETE CASCADE,
        at      INTEGER NOT NULL,
        message TEXT NOT NULL,
        meta    TEXT
    );
    CREATE INDEX chat_messages_conv ON chat_messages(conv_id, id);
    CREATE TABLE agent_audit (
        id       INTEGER PRIMARY KEY,
        at       INTEGER NOT NULL,
        conv_id  INTEGER,
        tool     TEXT NOT NULL,
        args     TEXT NOT NULL,
        summary  TEXT NOT NULL,
        decision TEXT NOT NULL,
        ok       INTEGER NOT NULL,
        ms       INTEGER NOT NULL
    );
    "#,
    // 9: resultado de la prueba de tool calling por modelo
    r#"
    CREATE TABLE agent_probes (
        id         INTEGER PRIMARY KEY,
        at         INTEGER NOT NULL,
        model_path TEXT NOT NULL,
        profile    TEXT,
        ctx        INTEGER,
        extended   INTEGER NOT NULL,
        passed     INTEGER NOT NULL,
        total      INTEGER NOT NULL,
        tok_s      REAL,
        report     TEXT NOT NULL
    );
    CREATE INDEX agent_probes_model ON agent_probes(model_path, id);
    "#,
];

/// Resultado guardado de `agent probe` para un modelo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProbeRow {
    pub id: i64,
    pub at: i64,
    pub model_path: String,
    pub profile: Option<String>,
    pub ctx: Option<i64>,
    pub extended: bool,
    pub passed: i64,
    pub total: i64,
    pub tok_s: Option<f64>,
    /// Informe completo (casos) en JSON.
    pub report: serde_json::Value,
}

/// Conversación del chat agéntico.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatConversation {
    pub id: i64,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// Ajustes (modo, carpetas, grupos) en JSON.
    pub settings: serde_json::Value,
}

/// Fila de auditoría del agente.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AuditRow {
    pub id: i64,
    pub at: i64,
    pub conv_id: Option<i64>,
    pub tool: String,
    pub args: String,
    pub summary: String,
    pub decision: String,
    pub ok: bool,
    pub ms: i64,
}

/// Un cambio en la configuración de Hermes: rutas, copias de antes y huellas
/// (SHA-256) de cómo quedaron los archivos, para deshacerlo solo si nadie los
/// ha tocado después.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HermesChange {
    pub id: i64,
    pub at: i64,
    pub kind: String,
    pub model_id: String,
    pub router_path: String,
    pub router_backup: String,
    pub router_after: String,
    pub yaml_path: Option<String>,
    pub yaml_backup: Option<String>,
    pub yaml_after: Option<String>,
    pub undone_at: Option<i64>,
}

/// Una sesión de Focus: lo que cambió y cómo volver atrás.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FocusSession {
    pub id: i64,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    /// Plan de energía (GUID) antes de activar Focus, si se cambió.
    pub power_before: Option<String>,
    pub power_set: Option<String>,
    /// llama-server al que se subió la prioridad y su clase anterior.
    pub prio_pid: Option<u32>,
    pub prio_before: Option<u32>,
    /// soft, deep o maximum.
    pub level: String,
    /// Proceso que abrió la sesión (para saber si LLMCC cayó con Focus activo).
    pub owner_pid: Option<u32>,
    /// app o cli.
    pub origin: String,
    /// llama-server al que se cambió la afinidad y su máscara anterior.
    pub affinity_pid: Option<u32>,
    pub affinity_before: Option<u64>,
    /// Efectos visuales antes de Maximum (JSON de [`crate::tweaks::Val`] por ajuste).
    pub visual_before: Option<String>,
    /// Copia del punto de restauración en JSON (`%APPDATA%\LLMCC\focus\…`).
    pub snapshot: Option<String>,
    pub closed: Vec<FocusClosed>,
    pub services: Vec<FocusService>,
}

/// Un servicio que Focus paró (o intentó parar). Se anota **antes** de
/// pararlo, para poder arrancarlo otra vez aunque LLMCC caiga a medias.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FocusService {
    pub id: i64,
    pub name: String,
    pub display: String,
    /// stopping (anotado, aún sin confirmar), stopped o failed.
    pub state: String,
    pub error: Option<String>,
    pub changed_at: i64,
    pub restored_at: Option<i64>,
    pub restore_error: Option<String>,
}

/// Un servicio que el usuario autorizó a parar con Deep/Maximum Focus.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ServiceAuth {
    pub name: String,
    pub display: String,
    pub added_at: i64,
}

/// Un proceso que Focus cerró, con lo necesario para reabrirlo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FocusClosed {
    pub id: i64,
    pub app: String,
    pub pid: u32,
    pub exe: Option<PathBuf>,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// "close" (WM_CLOSE) o "terminate" (forzado con confirmación).
    pub how: String,
    pub closed_at: i64,
    pub restored_at: Option<i64>,
    pub restore_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FocusLogEntry {
    pub ts: i64,
    pub session_id: Option<i64>,
    pub message: String,
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

// ---------------------------------------------------------------------------
// Registros
// ---------------------------------------------------------------------------

/// Un modelo de la biblioteca (la primera parte si está dividido).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelRecord {
    pub id: i64,
    pub path: PathBuf,
    pub parts: Vec<PathBuf>,
    pub size_bytes: u64,
    /// Fecha de modificación del archivo (segundos Unix): si no cambia, no se relee.
    pub mtime: i64,
    pub name: Option<String>,
    pub architecture: String,
    pub quantization: Option<String>,
    pub n_params: u64,
    pub n_layer: u32,
    pub context_length: Option<u64>,
    pub expert_count: Option<u64>,
    pub has_chat_template: bool,
    /// Proyector multimodal (`mmproj-*.gguf`) emparejado en la misma carpeta.
    pub mmproj: Option<PathBuf>,
    pub hf_repo: Option<String>,
    pub hf_file: Option<String>,
    /// El archivo ya no está en ninguna carpeta escaneada.
    pub missing: bool,
    /// Modelo auxiliar para decodificación especulativa (EAGLE, DFlash, MTP,
    /// "assistant"): no se usa solo. Se deduce de la arquitectura, no se guarda.
    #[serde(default)]
    pub draft: bool,
    pub added_at: i64,
    pub updated_at: i64,
}

impl ModelRecord {
    pub fn from_info(info: &ModelInfo, mtime: i64) -> Self {
        let t = now();
        ModelRecord {
            id: 0,
            path: info.files.first().cloned().unwrap_or_default(),
            parts: info.files.clone(),
            size_bytes: info.file_size_bytes,
            mtime,
            name: info.name.clone(),
            architecture: info.architecture.clone(),
            quantization: info.quantization.clone(),
            n_params: info.n_params,
            n_layer: info.n_layer,
            context_length: info.context_length,
            expert_count: info.expert_count,
            has_chat_template: info.has_chat_template,
            mmproj: None,
            hf_repo: None,
            hf_file: None,
            missing: false,
            draft: is_draft_arch(&info.architecture),
            added_at: t,
            updated_at: t,
        }
    }

    /// Nombre para mostrar: el del GGUF o, si no tiene, el del archivo.
    pub fn display_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| {
            self.path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
    }

    fn from_row(r: &Row) -> rusqlite::Result<Self> {
        let parts: String = r.get("parts")?;
        let architecture: String = r.get("architecture")?;
        Ok(ModelRecord {
            draft: is_draft_arch(&architecture),
            id: r.get("id")?,
            path: PathBuf::from(r.get::<_, String>("path")?),
            parts: serde_json::from_str(&parts).unwrap_or_default(),
            size_bytes: r.get::<_, i64>("size_bytes")? as u64,
            mtime: r.get("mtime")?,
            name: r.get("name")?,
            architecture,
            quantization: r.get("quantization")?,
            n_params: r.get::<_, i64>("n_params")? as u64,
            n_layer: r.get("n_layer")?,
            context_length: r.get::<_, Option<i64>>("context_length")?.map(|v| v as u64),
            expert_count: r.get::<_, Option<i64>>("expert_count")?.map(|v| v as u64),
            has_chat_template: r.get("has_chat_template")?,
            mmproj: r.get::<_, Option<String>>("mmproj")?.map(PathBuf::from),
            hf_repo: r.get("hf_repo")?,
            hf_file: r.get("hf_file")?,
            missing: r.get("missing")?,
            added_at: r.get("added_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

/// Arquitecturas que solo sirven como borrador de otro modelo.
pub fn is_draft_arch(arch: &str) -> bool {
    let a = arch.to_ascii_lowercase();
    a.starts_with("eagle")
        || a == "dflash"
        || a.ends_with("-assistant")
        || a.ends_with("_mtp")
        || a == "mtp"
}

/// Perfil guardado de un modelo. Separa los cuatro ámbitos: `params` y `port`
/// son la carga que ve el estimador, `options` el resto (servidor, carga
/// avanzada, generación y agente).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub id: i64,
    pub model_id: i64,
    pub name: String,
    pub params: EstimateParams,
    pub port: u16,
    #[serde(default)]
    pub options: ProfileOptions,
    /// Plantilla de tarea con la que se creó (`chat`, `code`…).
    #[serde(default)]
    pub task: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Datos de una ejecución al arrancar.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NewRun {
    pub model_id: Option<i64>,
    pub profile_id: Option<i64>,
    pub model_path: PathBuf,
    pub command_line: String,
    pub params: serde_json::Value,
    pub estimate: Option<serde_json::Value>,
    pub engine_version: Option<String>,
}

/// Lo que se sabe al terminar (o mientras sigue viva, para actualizar lo medido).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RunUpdate {
    pub measured: Option<serde_json::Value>,
    pub proc_vram: Option<u64>,
    pub ended: bool,
    pub exit_code: Option<i32>,
    pub requested_stop: Option<bool>,
    /// (VRAM real − estimada) / estimada.
    pub deviation: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Run {
    pub id: i64,
    pub model_id: Option<i64>,
    pub profile_id: Option<i64>,
    pub model_path: PathBuf,
    pub command_line: String,
    pub params: serde_json::Value,
    pub estimate: Option<serde_json::Value>,
    pub engine_version: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i32>,
    pub requested_stop: Option<bool>,
    pub measured: Option<serde_json::Value>,
    pub proc_vram: Option<u64>,
    #[serde(default)]
    pub deviation: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Benchmark {
    #[serde(default)]
    pub id: i64,
    pub run_id: Option<i64>,
    pub model_id: Option<i64>,
    #[serde(default)]
    pub created_at: i64,
    pub params: serde_json::Value,
    pub estimate: Option<serde_json::Value>,
    pub measured: Option<serde_json::Value>,
    pub proc_vram: Option<u64>,
    pub prompt_tps: Option<f64>,
    pub gen_tps: Option<f64>,
    pub engine_version: Option<String>,
    pub hardware: Option<serde_json::Value>,
    pub notes: Option<String>,
}

fn json_col(r: &Row, col: &str) -> rusqlite::Result<Option<serde_json::Value>> {
    Ok(r.get::<_, Option<String>>(col)?
        .and_then(|s| serde_json::from_str(&s).ok()))
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

pub struct Store {
    conn: Connection,
}

/// Claves de ajustes conocidas.
pub mod keys {
    pub const MODEL_DIRS: &str = "model_dirs";
    /// Servidores MCP del chat (`Vec<agent::mcp::ServerConfig>`).
    pub const MCP_SERVERS: &str = "mcp_servers";
    /// Carpeta del router de Hermes elegida a mano (`PathBuf`); si no, se busca.
    pub const HERMES_ROUTER_DIR: &str = "hermes_router_dir";
    pub const SERVER_PATH: &str = "server_path";
    /// llama-server encontrados con «Buscar en todo el PC».
    pub const SERVER_FOUND: &str = "server_found";
    pub const ACTIVE_ENGINE: &str = "active_engine";
    /// "off" desactiva el ajuste automático con lo medido.
    pub const CALIBRATION: &str = "calibration";
}

impl Store {
    // --- Focus ----------------------------------------------------------------

    /// Reglas por aplicación (clave = nombre del ejecutable en minúsculas).
    pub fn focus_rules(&self) -> Result<Vec<(String, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT app, action FROM focus_rules ORDER BY app")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Guarda (o con `None` borra) la regla de una aplicación.
    pub fn set_focus_rule(&self, app: &str, action: Option<&str>) -> Result<()> {
        match action {
            Some(a) => self.conn.execute(
                "INSERT INTO focus_rules(app, action) VALUES (?1, ?2)
                 ON CONFLICT(app) DO UPDATE SET action = excluded.action",
                params![app, a],
            )?,
            None => self
                .conn
                .execute("DELETE FROM focus_rules WHERE app = ?1", [app])?,
        };
        Ok(())
    }

    pub fn start_focus_session(&self) -> Result<i64> {
        self.start_focus_session_as("soft", std::process::id(), "app")
    }

    pub fn start_focus_session_as(&self, level: &str, owner: u32, origin: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO focus_sessions(started_at, level, owner_pid, origin) VALUES (?1, ?2, ?3, ?4)",
            params![now(), level, owner, origin],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Sube el nivel de una sesión abierta (nunca lo baja).
    pub fn set_focus_level(&self, id: i64, level: &str) -> Result<()> {
        let rank = |l: &str| match l {
            "maximum" => 2,
            "deep" => 1,
            _ => 0,
        };
        let cur: String = self.conn.query_row(
            "SELECT level FROM focus_sessions WHERE id = ?1",
            [id],
            |r| r.get(0),
        )?;
        if rank(level) > rank(&cur) {
            self.conn.execute(
                "UPDATE focus_sessions SET level = ?2 WHERE id = ?1",
                params![id, level],
            )?;
        }
        Ok(())
    }

    pub fn set_focus_affinity(&self, id: i64, pid: u32, before: u64) -> Result<()> {
        self.conn.execute(
            "UPDATE focus_sessions SET affinity_pid = ?2, affinity_before = ?3 WHERE id = ?1",
            params![id, pid, before as i64],
        )?;
        Ok(())
    }

    /// Anota un servicio antes de pararlo (estado `stopping`).
    pub fn add_focus_service(&self, session: i64, name: &str, display: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO focus_services(session_id, name, display, state, changed_at)
             VALUES (?1, ?2, ?3, 'stopping', ?4)",
            params![session, name, display, now()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn set_focus_service_state(&self, id: i64, state: &str, error: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE focus_services SET state = ?2, error = ?3, changed_at = ?4 WHERE id = ?1",
            params![id, state, error, now()],
        )?;
        Ok(())
    }

    pub fn mark_focus_service_restored(&self, id: i64, error: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE focus_services SET restored_at = ?2, restore_error = ?3 WHERE id = ?1",
            params![id, now(), error],
        )?;
        Ok(())
    }

    fn focus_services_of(&self, session: i64) -> Result<Vec<FocusService>> {
        let mut st = self.conn.prepare(
            "SELECT id, name, display, state, error, changed_at, restored_at, restore_error
             FROM focus_services WHERE session_id = ?1 ORDER BY id",
        )?;
        let rows = st.query_map([session], |r| {
            Ok(FocusService {
                id: r.get(0)?,
                name: r.get(1)?,
                display: r.get(2)?,
                state: r.get(3)?,
                error: r.get(4)?,
                changed_at: r.get(5)?,
                restored_at: r.get(6)?,
                restore_error: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Servicios autorizados para Deep/Maximum Focus.
    pub fn service_auth(&self) -> Result<Vec<ServiceAuth>> {
        let mut st = self
            .conn
            .prepare("SELECT name, display, added_at FROM focus_service_auth ORDER BY name")?;
        let rows = st.query_map([], |r| {
            Ok(ServiceAuth {
                name: r.get(0)?,
                display: r.get(1)?,
                added_at: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn set_service_auth(&self, name: &str, display: &str, on: bool) -> Result<()> {
        if on {
            self.conn.execute(
                "INSERT INTO focus_service_auth(name, display, added_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(name) DO UPDATE SET display = excluded.display",
                params![name, display, now()],
            )?;
        } else {
            self.conn
                .execute("DELETE FROM focus_service_auth WHERE name = ?1", [name])?;
        }
        Ok(())
    }

    pub fn set_focus_power(&self, id: i64, before: &str, set: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE focus_sessions SET power_before = ?2, power_set = ?3 WHERE id = ?1",
            params![id, before, set],
        )?;
        Ok(())
    }

    pub fn set_focus_visual(&self, id: i64, before_json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE focus_sessions SET visual_before = ?2 WHERE id = ?1 AND visual_before IS NULL",
            params![id, before_json],
        )?;
        Ok(())
    }

    pub fn set_focus_snapshot(&self, id: i64, path: &Path) -> Result<()> {
        self.conn.execute(
            "UPDATE focus_sessions SET snapshot = ?2 WHERE id = ?1",
            params![id, path.to_string_lossy()],
        )?;
        Ok(())
    }

    /// Guarda una comprobación de la malla de reglas (`static`, `load`…).
    pub fn add_rule_check(&self, model: &Path, kind: &str, data: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO rule_checks(at, model_path, kind, data) VALUES (?1, ?2, ?3, ?4)",
            params![now(), model.to_string_lossy(), kind, data],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn chat_create(&self, title: &str, settings: &serde_json::Value) -> Result<i64> {
        let t = now();
        self.conn.execute(
            "INSERT INTO chat_conversations(title, created_at, updated_at, settings) VALUES (?1, ?2, ?2, ?3)",
            params![title, t, settings.to_string()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn chat_conversations(&self) -> Result<Vec<ChatConversation>> {
        let mut st = self.conn.prepare(
            "SELECT id, title, created_at, updated_at, settings FROM chat_conversations ORDER BY updated_at DESC",
        )?;
        let rows = st.query_map([], |r| {
            Ok(ChatConversation {
                id: r.get(0)?,
                title: r.get(1)?,
                created_at: r.get(2)?,
                updated_at: r.get(3)?,
                settings: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn chat_update(
        &self,
        id: i64,
        title: Option<&str>,
        settings: Option<&serde_json::Value>,
    ) -> Result<()> {
        if let Some(t) = title {
            self.conn.execute(
                "UPDATE chat_conversations SET title = ?2 WHERE id = ?1",
                params![id, t],
            )?;
        }
        if let Some(s) = settings {
            self.conn.execute(
                "UPDATE chat_conversations SET settings = ?2 WHERE id = ?1",
                params![id, s.to_string()],
            )?;
        }
        self.conn.execute(
            "UPDATE chat_conversations SET updated_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        Ok(())
    }

    pub fn chat_delete(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM chat_messages WHERE conv_id = ?1", [id])?;
        self.conn
            .execute("DELETE FROM chat_conversations WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Añade mensajes (formato OpenAI, ya sin secretos) con sus datos para la interfaz.
    pub fn chat_append(
        &self,
        conv: i64,
        msgs: &[(serde_json::Value, Option<serde_json::Value>)],
    ) -> Result<()> {
        let t = now();
        for (m, meta) in msgs {
            self.conn.execute(
                "INSERT INTO chat_messages(conv_id, at, message, meta) VALUES (?1, ?2, ?3, ?4)",
                params![conv, t, m.to_string(), meta.as_ref().map(|x| x.to_string())],
            )?;
        }
        self.conn.execute(
            "UPDATE chat_conversations SET updated_at = ?2 WHERE id = ?1",
            params![conv, t],
        )?;
        Ok(())
    }

    /// Mensajes de una conversación: (mensaje, datos para la interfaz).
    pub fn chat_messages(
        &self,
        conv: i64,
    ) -> Result<Vec<(serde_json::Value, Option<serde_json::Value>)>> {
        let mut st = self
            .conn
            .prepare("SELECT message, meta FROM chat_messages WHERE conv_id = ?1 ORDER BY id")?;
        let rows = st.query_map([conv], |r| {
            let m: String = r.get(0)?;
            let meta: Option<String> = r.get(1)?;
            Ok((
                serde_json::from_str(&m).unwrap_or_default(),
                meta.and_then(|x| serde_json::from_str(&x).ok()),
            ))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_audit(
        &self,
        conv: Option<i64>,
        tool: &str,
        args: &str,
        summary: &str,
        decision: &str,
        ok: bool,
        ms: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO agent_audit(at, conv_id, tool, args, summary, decision, ok, ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![now(), conv, tool, args, summary, decision, ok, ms],
        )?;
        Ok(())
    }

    pub fn audit(&self, limit: usize) -> Result<Vec<AuditRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, at, conv_id, tool, args, summary, decision, ok, ms FROM agent_audit ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(AuditRow {
                id: r.get(0)?,
                at: r.get(1)?,
                conv_id: r.get(2)?,
                tool: r.get(3)?,
                args: r.get(4)?,
                summary: r.get(5)?,
                decision: r.get(6)?,
                ok: r.get(7)?,
                ms: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Guarda el resultado de una prueba de tool calling.
    pub fn add_probe(&self, p: &ProbeRow) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO agent_probes(at, model_path, profile, ctx, extended, passed, total, tok_s, report)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![p.at, p.model_path, p.profile, p.ctx, p.extended, p.passed, p.total, p.tok_s, p.report.to_string()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// La prueba más reciente de cada modelo; la ampliada manda sobre la básica.
    pub fn probes_latest(&self) -> Result<Vec<ProbeRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, at, model_path, profile, ctx, extended, passed, total, tok_s, report FROM agent_probes p
             WHERE id = (SELECT q.id FROM agent_probes q WHERE q.model_path = p.model_path
                         ORDER BY q.extended DESC, q.id DESC LIMIT 1)
             ORDER BY model_path",
        )?;
        let rows = st.query_map([], |r| {
            let report: String = r.get(9)?;
            Ok(ProbeRow {
                id: r.get(0)?,
                at: r.get(1)?,
                model_path: r.get(2)?,
                profile: r.get(3)?,
                ctx: r.get(4)?,
                extended: r.get(5)?,
                passed: r.get(6)?,
                total: r.get(7)?,
                tok_s: r.get(8)?,
                report: serde_json::from_str(&report).unwrap_or(serde_json::Value::Null),
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Anota un cambio en la configuración de Hermes.
    pub fn add_hermes_change(&self, c: &HermesChange) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO hermes_changes(at, kind, model_id, router_path, router_backup, router_after,
                yaml_path, yaml_backup, yaml_after) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                c.at,
                c.kind,
                c.model_id,
                c.router_path,
                c.router_backup,
                c.router_after,
                c.yaml_path,
                c.yaml_backup,
                c.yaml_after
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Cambios en Hermes, del último al primero.
    pub fn hermes_changes(&self, limit: usize) -> Result<Vec<HermesChange>> {
        let mut st = self.conn.prepare(
            "SELECT id, at, kind, model_id, router_path, router_backup, router_after, yaml_path,
                yaml_backup, yaml_after, undone_at FROM hermes_changes ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(HermesChange {
                id: r.get(0)?,
                at: r.get(1)?,
                kind: r.get(2)?,
                model_id: r.get(3)?,
                router_path: r.get(4)?,
                router_backup: r.get(5)?,
                router_after: r.get(6)?,
                yaml_path: r.get(7)?,
                yaml_backup: r.get(8)?,
                yaml_after: r.get(9)?,
                undone_at: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn set_hermes_undone(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE hermes_changes SET undone_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        Ok(())
    }

    /// Últimas comprobaciones (fecha, modelo, tipo, JSON).
    pub fn rule_checks(&self, limit: usize) -> Result<Vec<(i64, String, String, String)>> {
        let mut st = self.conn.prepare(
            "SELECT at, model_path, kind, data FROM rule_checks ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn set_focus_priority(&self, id: i64, pid: u32, before: u32) -> Result<()> {
        self.conn.execute(
            "UPDATE focus_sessions SET prio_pid = ?2, prio_before = ?3 WHERE id = ?1",
            params![id, pid, before],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_focus_closed(
        &self,
        session: i64,
        app: &str,
        pid: u32,
        exe: Option<&Path>,
        args: &[String],
        cwd: Option<&Path>,
        how: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO focus_closed(session_id, app, pid, exe, args, cwd, how, closed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                session,
                app,
                pid,
                exe.map(|p| p.to_string_lossy().into_owned()),
                serde_json::to_string(args)?,
                cwd.map(|p| p.to_string_lossy().into_owned()),
                how,
                now()
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn mark_focus_restored(&self, closed_id: i64, error: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE focus_closed SET restored_at = ?2, restore_error = ?3 WHERE id = ?1",
            params![closed_id, now(), error],
        )?;
        Ok(())
    }

    pub fn end_focus_session(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE focus_sessions SET ended_at = ?2 WHERE id = ?1 AND ended_at IS NULL",
            params![id, now()],
        )?;
        Ok(())
    }

    fn focus_session_from(&self, r: &Row) -> rusqlite::Result<FocusSession> {
        Ok(FocusSession {
            id: r.get(0)?,
            started_at: r.get(1)?,
            ended_at: r.get(2)?,
            power_before: r.get(3)?,
            power_set: r.get(4)?,
            prio_pid: r.get(5)?,
            prio_before: r.get(6)?,
            level: r.get(7)?,
            owner_pid: r.get(8)?,
            origin: r.get(9)?,
            affinity_pid: r.get(10)?,
            affinity_before: r.get::<_, Option<i64>>(11)?.map(|v| v as u64),
            visual_before: r.get(12)?,
            snapshot: r.get(13)?,
            closed: Vec::new(),
            services: Vec::new(),
        })
    }

    fn focus_closed_of(&self, session: i64) -> Result<Vec<FocusClosed>> {
        let mut st = self.conn.prepare(
            "SELECT id, app, pid, exe, args, cwd, how, closed_at, restored_at, restore_error
             FROM focus_closed WHERE session_id = ?1 ORDER BY id",
        )?;
        let rows = st.query_map([session], |r| {
            let args: String = r.get(4)?;
            Ok(FocusClosed {
                id: r.get(0)?,
                app: r.get(1)?,
                pid: r.get(2)?,
                exe: r.get::<_, Option<String>>(3)?.map(PathBuf::from),
                args: serde_json::from_str(&args).unwrap_or_default(),
                cwd: r.get::<_, Option<String>>(5)?.map(PathBuf::from),
                how: r.get(6)?,
                closed_at: r.get(7)?,
                restored_at: r.get(8)?,
                restore_error: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// La sesión de Focus sin terminar (la más reciente), con lo que cerró.
    pub fn open_focus_session(&self) -> Result<Option<FocusSession>> {
        let s = self
            .conn
            .query_row(
                "SELECT id, started_at, ended_at, power_before, power_set, prio_pid, prio_before,
                        level, owner_pid, origin, affinity_pid, affinity_before, visual_before, snapshot
                 FROM focus_sessions WHERE ended_at IS NULL ORDER BY id DESC LIMIT 1",
                [],
                |r| self.focus_session_from(r),
            )
            .optional()?;
        match s {
            Some(mut s) => {
                s.closed = self.focus_closed_of(s.id)?;
                s.services = self.focus_services_of(s.id)?;
                Ok(Some(s))
            }
            None => Ok(None),
        }
    }

    /// Últimas sesiones de Focus, de la más reciente a la más antigua.
    pub fn focus_sessions(&self, limit: usize) -> Result<Vec<FocusSession>> {
        let mut st = self.conn.prepare(
            "SELECT id, started_at, ended_at, power_before, power_set, prio_pid, prio_before,
                        level, owner_pid, origin, affinity_pid, affinity_before, visual_before, snapshot
             FROM focus_sessions ORDER BY id DESC LIMIT ?1",
        )?;
        let list: Vec<FocusSession> = st
            .query_map([limit as i64], |r| self.focus_session_from(r))?
            .collect::<std::result::Result<_, _>>()?;
        list.into_iter()
            .map(|mut s| {
                s.closed = self.focus_closed_of(s.id)?;
                s.services = self.focus_services_of(s.id)?;
                Ok(s)
            })
            .collect()
    }

    pub fn focus_log(&self, session: Option<i64>, message: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO focus_log(ts, session_id, message) VALUES (?1, ?2, ?3)",
            params![now(), session, message],
        )?;
        Ok(())
    }

    pub fn focus_logs(&self, limit: usize) -> Result<Vec<FocusLogEntry>> {
        let mut st = self
            .conn
            .prepare("SELECT ts, session_id, message FROM focus_log ORDER BY id DESC LIMIT ?1")?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(FocusLogEntry {
                ts: r.get(0)?,
                session_id: r.get(1)?,
                message: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Abre (o crea) la base de datos y aplica las migraciones pendientes.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| StoreError::Dir(dir.to_path_buf(), e))?;
        }
        Self::init(Connection::open(path)?)
    }

    /// La base de datos de siempre (`%APPDATA%\LLMCC\llmcc.db`).
    pub fn open_default() -> Result<Self> {
        Self::open(&crate::paths::database_path())
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let mut s = Store { conn };
        s.migrate()?;
        Ok(s)
    }

    pub fn schema_version(&self) -> Result<u32> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    }

    fn migrate(&mut self) -> Result<()> {
        let current = self.schema_version()? as usize;
        if current > MIGRATIONS.len() {
            return Err(StoreError::Other(format!(
                "la base de datos es de una versión más nueva de LLMCC (esquema {current})"
            )));
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as u32)?;
            tx.commit()?;
        }
        Ok(())
    }

    // --- Ajustes -----------------------------------------------------------

    pub fn setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let v: Option<String> = self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(match v {
            Some(s) => Some(serde_json::from_str(&s)?),
            None => None,
        })
    }

    pub fn set_setting<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM settings WHERE key = ?1", [key])?;
        Ok(())
    }

    /// Carpetas de modelos configuradas, o las de por defecto si no hay.
    pub fn model_dirs(&self) -> Result<Vec<PathBuf>> {
        Ok(self
            .setting::<Vec<PathBuf>>(keys::MODEL_DIRS)?
            .unwrap_or_else(crate::paths::default_model_dirs))
    }

    // --- Modelos -----------------------------------------------------------

    /// Inserta o actualiza por ruta. Conserva el origen HF y la fecha de alta.
    pub fn upsert_model(&self, m: &ModelRecord) -> Result<i64> {
        let id = self.conn.query_row(
            "INSERT INTO models (path, parts, size_bytes, mtime, name, architecture, quantization,
                n_params, n_layer, context_length, expert_count, has_chat_template, mmproj,
                hf_repo, hf_file, missing, added_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, 0, ?16, ?16)
             ON CONFLICT(path) DO UPDATE SET
                parts = excluded.parts, size_bytes = excluded.size_bytes, mtime = excluded.mtime,
                name = excluded.name, architecture = excluded.architecture,
                quantization = excluded.quantization, n_params = excluded.n_params,
                n_layer = excluded.n_layer, context_length = excluded.context_length,
                expert_count = excluded.expert_count, has_chat_template = excluded.has_chat_template,
                mmproj = excluded.mmproj,
                hf_repo = COALESCE(excluded.hf_repo, models.hf_repo),
                hf_file = COALESCE(excluded.hf_file, models.hf_file),
                missing = 0, updated_at = excluded.updated_at
             RETURNING id",
            params![
                path_str(&m.path),
                serde_json::to_string(&m.parts)?,
                m.size_bytes as i64,
                m.mtime,
                m.name,
                m.architecture,
                m.quantization,
                m.n_params as i64,
                m.n_layer,
                m.context_length.map(|v| v as i64),
                m.expert_count.map(|v| v as i64),
                m.has_chat_template,
                m.mmproj.as_deref().map(path_str),
                m.hf_repo,
                m.hf_file,
                now(),
            ],
            |r| r.get(0),
        )?;
        Ok(id)
    }

    pub fn models(&self) -> Result<Vec<ModelRecord>> {
        let mut st = self
            .conn
            .prepare("SELECT * FROM models ORDER BY missing, lower(coalesce(name, path))")?;
        let rows = st.query_map([], ModelRecord::from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn model(&self, id: i64) -> Result<Option<ModelRecord>> {
        Ok(self
            .conn
            .query_row(
                "SELECT * FROM models WHERE id = ?1",
                [id],
                ModelRecord::from_row,
            )
            .optional()?)
    }

    pub fn model_by_path(&self, path: &Path) -> Result<Option<ModelRecord>> {
        Ok(self
            .conn
            .query_row(
                "SELECT * FROM models WHERE path = ?1",
                [path_str(path)],
                ModelRecord::from_row,
            )
            .optional()?)
    }

    pub fn set_model_missing(&self, id: i64, missing: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE models SET missing = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, missing, now()],
        )?;
        Ok(())
    }

    pub fn set_model_mmproj(&self, id: i64, mmproj: Option<&Path>) -> Result<()> {
        self.conn.execute(
            "UPDATE models SET mmproj = ?2 WHERE id = ?1",
            params![id, mmproj.map(path_str)],
        )?;
        Ok(())
    }

    pub fn set_model_origin(&self, id: i64, repo: &str, file: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE models SET hf_repo = ?2, hf_file = ?3 WHERE id = ?1",
            params![id, repo, file],
        )?;
        Ok(())
    }

    /// Borra el registro (no el archivo). Los perfiles se van con él.
    pub fn delete_model(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM models WHERE id = ?1", [id])?;
        Ok(())
    }

    // --- Perfiles ----------------------------------------------------------

    pub fn profiles(&self, model_id: i64) -> Result<Vec<Profile>> {
        let mut st = self
            .conn
            .prepare("SELECT * FROM profiles WHERE model_id = ?1 ORDER BY lower(name)")?;
        let rows = st.query_map([model_id], |r| {
            let p: String = r.get("params")?;
            let o: String = r.get("options")?;
            Ok((
                Profile {
                    id: r.get("id")?,
                    model_id: r.get("model_id")?,
                    name: r.get("name")?,
                    params: EstimateParams::default(),
                    port: r.get("port")?,
                    options: ProfileOptions::default(),
                    task: r.get("task")?,
                    created_at: r.get("created_at")?,
                    updated_at: r.get("updated_at")?,
                },
                p,
                o,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (mut prof, p, o) = row?;
            prof.params = serde_json::from_str(&p)?;
            prof.options = serde_json::from_str(&o).unwrap_or_default();
            out.push(prof);
        }
        Ok(out)
    }

    pub fn profile(&self, id: i64) -> Result<Option<Profile>> {
        let model_id: Option<i64> = self
            .conn
            .query_row("SELECT model_id FROM profiles WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(match model_id {
            Some(m) => self.profiles(m)?.into_iter().find(|p| p.id == id),
            None => None,
        })
    }

    /// Guarda un perfil; si ya hay uno con ese nombre en el modelo, lo sustituye.
    pub fn save_profile(
        &self,
        model_id: i64,
        name: &str,
        params: &EstimateParams,
        port: u16,
    ) -> Result<i64> {
        self.save_profile_full(
            model_id,
            name,
            params,
            port,
            &ProfileOptions::default(),
            None,
        )
    }

    /// Guarda un perfil con sus opciones avanzadas y su plantilla de tarea.
    pub fn save_profile_full(
        &self,
        model_id: i64,
        name: &str,
        params: &EstimateParams,
        port: u16,
        options: &ProfileOptions,
        task: Option<&str>,
    ) -> Result<i64> {
        let name = name.trim();
        if name.is_empty() {
            return Err(StoreError::Other("el perfil necesita un nombre".into()));
        }
        let t = now();
        Ok(self.conn.query_row(
            "INSERT INTO profiles (model_id, name, params, port, options, task, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
             ON CONFLICT(model_id, name) DO UPDATE SET
                params = excluded.params, port = excluded.port, options = excluded.options,
                task = excluded.task, updated_at = excluded.updated_at
             RETURNING id",
            params![
                model_id,
                name,
                serde_json::to_string(params)?,
                port,
                serde_json::to_string(options)?,
                task,
                t
            ],
            |r| r.get(0),
        )?)
    }

    // --- Catálogo de parámetros ----------------------------------------------

    pub fn catalog(&self, version: &str) -> Result<Option<Catalog>> {
        let data: Option<String> = self
            .conn
            .query_row(
                "SELECT data FROM catalogs WHERE version = ?1",
                [version],
                |r| r.get(0),
            )
            .optional()?;
        Ok(data.and_then(|d| serde_json::from_str(&d).ok()))
    }

    pub fn save_catalog(&self, version: &str, c: &Catalog) -> Result<()> {
        self.conn.execute(
            "INSERT INTO catalogs (version, data, created_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(version) DO UPDATE SET data = excluded.data, created_at = excluded.created_at",
            params![version, serde_json::to_string(c)?, now()],
        )?;
        Ok(())
    }

    pub fn delete_profile(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM profiles WHERE id = ?1", [id])?;
        Ok(())
    }

    // --- Ejecuciones -------------------------------------------------------

    pub fn start_run(&self, r: &NewRun) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO runs (model_id, profile_id, model_path, command_line, params, estimate,
                engine_version, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                r.model_id,
                r.profile_id,
                path_str(&r.model_path),
                r.command_line,
                serde_json::to_string(&r.params)?,
                r.estimate.as_ref().map(serde_json::to_string).transpose()?,
                r.engine_version,
                now(),
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Actualiza lo medido y, si `ended`, cierra la ejecución.
    pub fn update_run(&self, id: i64, u: &RunUpdate) -> Result<()> {
        self.conn.execute(
            "UPDATE runs SET
                measured = COALESCE(?2, measured),
                proc_vram = MAX(COALESCE(proc_vram, 0), COALESCE(?3, 0)),
                ended_at = CASE WHEN ?4 THEN COALESCE(ended_at, ?5) ELSE ended_at END,
                exit_code = COALESCE(?6, exit_code),
                requested_stop = COALESCE(?7, requested_stop),
                deviation = COALESCE(?8, deviation)
             WHERE id = ?1",
            params![
                id,
                u.measured.as_ref().map(serde_json::to_string).transpose()?,
                u.proc_vram.map(|v| v as i64),
                u.ended,
                now(),
                u.exit_code,
                u.requested_stop,
                u.deviation,
            ],
        )?;
        Ok(())
    }

    pub fn runs(&self, model_id: Option<i64>, limit: u32) -> Result<Vec<Run>> {
        let mut st = self.conn.prepare(
            "SELECT * FROM runs WHERE (?1 IS NULL OR model_id = ?1)
             ORDER BY started_at DESC, id DESC LIMIT ?2",
        )?;
        let rows = st.query_map(params![model_id, limit], |r| {
            Ok(Run {
                id: r.get("id")?,
                model_id: r.get("model_id")?,
                profile_id: r.get("profile_id")?,
                model_path: PathBuf::from(r.get::<_, String>("model_path")?),
                command_line: r.get("command_line")?,
                params: json_col(r, "params")?.unwrap_or_default(),
                estimate: json_col(r, "estimate")?,
                engine_version: r.get("engine_version")?,
                started_at: r.get("started_at")?,
                ended_at: r.get("ended_at")?,
                exit_code: r.get("exit_code")?,
                requested_stop: r.get("requested_stop")?,
                measured: json_col(r, "measured")?,
                proc_vram: r
                    .get::<_, Option<i64>>("proc_vram")?
                    .filter(|v| *v > 0)
                    .map(|v| v as u64),
                deviation: r.get("deviation")?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Cierra ahora las ejecuciones abiertas (la app sale y detiene el motor).
    pub fn end_open_runs(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE runs SET ended_at = ?1, requested_stop = COALESCE(requested_stop, 1)
             WHERE ended_at IS NULL",
            [now()],
        )?)
    }

    /// Cierra las ejecuciones que quedaron abiertas (la app se cerró de golpe).
    pub fn close_dangling_runs(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE runs SET ended_at = started_at WHERE ended_at IS NULL",
            [],
        )?)
    }

    // --- Benchmarks --------------------------------------------------------

    pub fn add_benchmark(&self, b: &Benchmark) -> Result<i64> {
        let opt = |v: &Option<serde_json::Value>| v.as_ref().map(serde_json::to_string).transpose();
        self.conn.execute(
            "INSERT INTO benchmarks (run_id, model_id, created_at, params, estimate, measured,
                proc_vram, prompt_tps, gen_tps, engine_version, hardware, notes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                b.run_id,
                b.model_id,
                now(),
                serde_json::to_string(&b.params)?,
                opt(&b.estimate)?,
                opt(&b.measured)?,
                b.proc_vram.map(|v| v as i64),
                b.prompt_tps,
                b.gen_tps,
                b.engine_version,
                opt(&b.hardware)?,
                b.notes,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn benchmarks(&self, model_id: Option<i64>) -> Result<Vec<Benchmark>> {
        let mut st = self.conn.prepare(
            "SELECT * FROM benchmarks WHERE (?1 IS NULL OR model_id = ?1) ORDER BY created_at DESC, id DESC",
        )?;
        let rows = st.query_map(params![model_id], |r| {
            Ok(Benchmark {
                id: r.get("id")?,
                run_id: r.get("run_id")?,
                model_id: r.get("model_id")?,
                created_at: r.get("created_at")?,
                params: json_col(r, "params")?.unwrap_or_default(),
                estimate: json_col(r, "estimate")?,
                measured: json_col(r, "measured")?,
                proc_vram: r.get::<_, Option<i64>>("proc_vram")?.map(|v| v as u64),
                prompt_tps: r.get("prompt_tps")?,
                gen_tps: r.get("gen_tps")?,
                engine_version: r.get("engine_version")?,
                hardware: json_col(r, "hardware")?,
                notes: r.get("notes")?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(path: &str) -> ModelRecord {
        ModelRecord {
            id: 0,
            path: path.into(),
            parts: vec![path.into()],
            size_bytes: 1000,
            mtime: 1,
            name: Some("Prueba".into()),
            architecture: "llama".into(),
            quantization: Some("Q4_K_M".into()),
            n_params: 7_000_000_000,
            n_layer: 32,
            context_length: Some(8192),
            expert_count: None,
            has_chat_template: true,
            mmproj: None,
            hf_repo: None,
            hf_file: None,
            missing: false,
            draft: false,
            added_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn migrations_are_applied_once_and_reopen_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sub").join("llmcc.db");
        let s = Store::open(&db).unwrap();
        assert_eq!(s.schema_version().unwrap() as usize, MIGRATIONS.len());
        s.set_setting("x", &42).unwrap();
        drop(s);
        let s = Store::open(&db).unwrap();
        assert_eq!(s.setting::<i32>("x").unwrap(), Some(42));
    }

    #[test]
    fn upsert_keeps_id_origin_and_clears_missing() {
        let s = Store::open_in_memory().unwrap();
        let id = s.upsert_model(&rec("C:/m/a.gguf")).unwrap();
        s.set_model_origin(id, "org/repo-GGUF", "a.gguf").unwrap();
        s.set_model_missing(id, true).unwrap();
        let mut r = rec("C:/m/a.gguf");
        r.size_bytes = 2000;
        assert_eq!(s.upsert_model(&r).unwrap(), id);
        let m = s.model(id).unwrap().unwrap();
        assert_eq!(m.size_bytes, 2000);
        assert_eq!(m.hf_repo.as_deref(), Some("org/repo-GGUF"));
        assert!(!m.missing);
        assert_eq!(s.models().unwrap().len(), 1);
    }

    #[test]
    fn profiles_roundtrip_and_replace_by_name() {
        let s = Store::open_in_memory().unwrap();
        let id = s.upsert_model(&rec("a.gguf")).unwrap();
        let mut p = EstimateParams {
            n_ctx: 65536,
            ..Default::default()
        };
        let a = s.save_profile(id, "Agente 64K", &p, 18500).unwrap();
        p.n_ctx = 32768;
        let b = s.save_profile(id, "Agente 64K", &p, 18501).unwrap();
        assert_eq!(a, b);
        s.save_profile(id, "Chat 8K", &EstimateParams::default(), 18500)
            .unwrap();
        let ps = s.profiles(id).unwrap();
        assert_eq!(ps.len(), 2);
        assert_eq!(ps[0].name, "Agente 64K");
        assert_eq!(ps[0].params.n_ctx, 32768);
        assert_eq!(ps[0].port, 18501);
        assert!(s.save_profile(id, "  ", &p, 1).is_err());
        // Borrar el modelo se lleva sus perfiles.
        s.delete_model(id).unwrap();
        assert!(s.profiles(id).unwrap().is_empty());
    }

    #[test]
    fn runs_record_start_measure_and_end() {
        let s = Store::open_in_memory().unwrap();
        let mid = s.upsert_model(&rec("a.gguf")).unwrap();
        let id = s
            .start_run(&NewRun {
                model_id: Some(mid),
                model_path: "a.gguf".into(),
                command_line: "llama-server -m a.gguf".into(),
                params: serde_json::json!({"n_ctx": 8192}),
                engine_version: Some("b13007".into()),
                ..Default::default()
            })
            .unwrap();
        s.update_run(
            id,
            &RunUpdate {
                proc_vram: Some(500),
                ..Default::default()
            },
        )
        .unwrap();
        s.update_run(
            id,
            &RunUpdate {
                proc_vram: Some(300),
                ..Default::default()
            },
        )
        .unwrap();
        s.update_run(
            id,
            &RunUpdate {
                ended: true,
                exit_code: Some(1),
                requested_stop: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let r = &s.runs(Some(mid), 10).unwrap()[0];
        assert_eq!(r.proc_vram, Some(500), "se guarda el pico");
        assert!(r.ended_at.is_some());
        assert_eq!(r.requested_stop, Some(true));
        assert_eq!(r.engine_version.as_deref(), Some("b13007"));
        assert_eq!(s.close_dangling_runs().unwrap(), 0);
    }

    #[test]
    fn probes_latest_prefers_extended() {
        let s = Store::open_in_memory().unwrap();
        let row = |path: &str, ext: bool, passed: i64, total: i64| ProbeRow {
            id: 0,
            at: 1,
            model_path: path.into(),
            profile: None,
            ctx: Some(16384),
            extended: ext,
            passed,
            total,
            tok_s: Some(70.0),
            report: serde_json::json!({"cases": []}),
        };
        s.add_probe(&row("a.gguf", true, 7, 7)).unwrap();
        s.add_probe(&row("a.gguf", false, 3, 4)).unwrap();
        s.add_probe(&row("b.gguf", false, 4, 4)).unwrap();
        let l = s.probes_latest().unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(
            (l[0].model_path.as_str(), l[0].passed, l[0].total),
            ("a.gguf", 7, 7)
        );
        assert_eq!((l[1].model_path.as_str(), l[1].passed), ("b.gguf", 4));
    }

    #[test]
    fn benchmarks_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        let b = Benchmark {
            params: serde_json::json!({"n_ctx": 4096}),
            prompt_tps: Some(1200.5),
            gen_tps: Some(87.25),
            engine_version: Some("b13007".into()),
            ..Default::default()
        };
        s.add_benchmark(&b).unwrap();
        let got = s.benchmarks(None).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].gen_tps, Some(87.25));
    }
}
