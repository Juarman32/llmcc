//! Hermes en otra máquina (LLMCC Server): se edita su `config.yaml` por SSH.
//!
//! - LLMCC tiene su propia llave ed25519 (`<datos>/hermes-remoto/ssh/`).
//! - En la otra máquina, `server/hermes-ct-setup.sh` crea el usuario
//!   `llmcc-sync`, cuya llave solo puede ejecutar unas pocas órdenes:
//!   `info`, `read`, `write <sha>`, `restore <copia> <sha>`, `backups`, `restart`.
//! - La huella del equipo se confirma una vez y luego se exige
//!   (`StrictHostKeyChecking=yes` con un `known_hosts` propio).
//! - El cambio de `config.yaml` se calcula aquí ([`sync_text`]), se comprueba
//!   que solo toca las entradas de LLMCC ([`verify_sync`]) y se escribe con la
//!   comprobación de que nadie lo ha cambiado entretanto (sha256), dejando una
//!   copia allí para «Deshacer».

use std::path::{Path, PathBuf};
use std::process::Stdio;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::hermes::{
    HermesError, PREFIX, STRATA_PREFIX, add_provider_block, diff, sha256, strip_tmp, yaml_add,
    yaml_parse, yaml_remove,
};

type Result<T> = std::result::Result<T, HermesError>;

/// Nombre del proveedor que se crea en `config.yaml` si no hay uno para el router.
pub const PROVIDER: &str = "ia-llmcc";
/// Usuario que crea el script de la otra máquina.
pub const SYNC_USER: &str = "llmcc-sync";
const SETUP: &str = include_str!("../../../server/hermes-ct-setup.sh");

fn refused(m: impl Into<String>) -> HermesError {
    HermesError::Refused(m.into())
}
fn ioe(what: &Path, e: std::io::Error) -> HermesError {
    HermesError::Io(format!("{}: {e}", what.display()))
}

// ---------------------------------------------------------------------------
// Configuración guardada

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Config {
    /// Equipo de Hermes (nombre o IP de Tailscale).
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Cómo ve Hermes a este servidor (para la URL del router).
    pub router_host: String,
    /// Reiniciar Hermes después de escribir (si el equipo lo permite).
    #[serde(default)]
    pub restart_after: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Change {
    pub id: u32,
    pub at: i64,
    pub host: String,
    pub path: String,
    /// `bak-llmcc-<fecha>` en la carpeta de `config.yaml` de allí.
    pub backup: String,
    pub after_sha: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    #[serde(default)]
    pub undone_at: Option<i64>,
}

pub fn dir() -> PathBuf {
    crate::paths::local_dir().join("hermes-remoto")
}
fn key_path() -> PathBuf {
    dir().join("ssh").join("id_ed25519")
}
fn known_hosts() -> PathBuf {
    dir().join("ssh").join("known_hosts")
}

pub fn load_config() -> Option<Config> {
    let t = std::fs::read_to_string(dir().join("config.json")).ok()?;
    serde_json::from_str(&t).ok()
}

fn write_json<T: Serialize>(name: &str, v: &T) -> Result<()> {
    let d = dir();
    std::fs::create_dir_all(&d).map_err(|e| ioe(&d, e))?;
    let p = d.join(name);
    let t = serde_json::to_string_pretty(v).map_err(|e| HermesError::Io(e.to_string()))?;
    std::fs::write(&p, t).map_err(|e| ioe(&p, e))
}

pub fn history() -> Vec<Change> {
    std::fs::read_to_string(dir().join("historial.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_history(h: &[Change]) -> Result<()> {
    // Las 50 más recientes.
    let from = h.len().saturating_sub(50);
    write_json("historial.json", &h[from..].to_vec())
}

/// Nombre de equipo o IP sin nada que `ssh` pueda leer como opción.
pub fn valid_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && !h.starts_with('-')
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_:".contains(c))
}
fn valid_user(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 32
        && u.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && u.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c))
}

pub fn save_config(c: &Config) -> Result<()> {
    if !valid_host(&c.host) {
        return Err(refused(format!(
            "«{}» no es un nombre de equipo válido",
            c.host
        )));
    }
    if !c.router_host.is_empty() && !valid_host(&c.router_host) {
        return Err(refused(format!(
            "«{}» no es un nombre de equipo válido",
            c.router_host
        )));
    }
    if !valid_user(&c.user) {
        return Err(refused(format!("«{}» no es un usuario válido", c.user)));
    }
    write_json("config.json", c)
}

// ---------------------------------------------------------------------------
// Llaves y huellas

/// Llave pública de LLMCC (`ssh-ed25519 AAAA… llmcc@…`), si ya existe.
pub fn public_key() -> Option<String> {
    let mut p = key_path().into_os_string();
    p.push(".pub");
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
}

/// Crea la llave si no existe y devuelve la pública.
pub fn ensure_key() -> Result<String> {
    if let Some(k) = public_key() {
        return Ok(k);
    }
    let k = key_path();
    let d = k.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&d).map_err(|e| ioe(&d, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
    }
    let host = std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| valid_host(s))
        .unwrap_or_else(|| "server".into());
    let out = crate::proc::cmd("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C"])
        .arg(format!("llmcc@{host}"))
        .arg("-f")
        .arg(&k)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            HermesError::Io(format!(
                "no se pudo ejecutar ssh-keygen (¿falta openssh-client?): {e}"
            ))
        })?;
    if !out.status.success() {
        return Err(HermesError::Io(format!(
            "ssh-keygen: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    public_key().ok_or_else(|| HermesError::Io("ssh-keygen no dejó la llave pública".into()))
}

/// Script para ejecutar como root en el equipo de Hermes, con la llave dentro.
pub fn setup_script(pubkey: &str) -> String {
    SETUP.replace("__LLMCC_PUBKEY__", pubkey.trim())
}

/// `SHA256:…` de una llave `tipo base64` (como `ssh-keygen -lf`).
pub fn fingerprint(key_b64: &str) -> Option<String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(key_b64.trim())
        .ok()?;
    let h = Sha256::digest(&raw);
    Some(format!(
        "SHA256:{}",
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(h)
    ))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostKey {
    /// Línea para `known_hosts` (`[equipo]:puerto ssh-ed25519 AAAA…`).
    pub line: String,
    pub key_type: String,
    pub fingerprint: String,
}

/// Línea de `ssh-keyscan` → llave del equipo.
pub fn parse_keyscan(out: &str) -> Vec<HostKey> {
    out.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (h, t, k) = (it.next()?, it.next()?, it.next()?);
            Some(HostKey {
                line: format!("{h} {t} {k}"),
                key_type: t.to_string(),
                fingerprint: fingerprint(k)?,
            })
        })
        .collect()
}

/// Pregunta al equipo por su llave (para que la confirme el usuario).
pub fn scan(host: &str, port: u16) -> Result<Vec<HostKey>> {
    if !valid_host(host) {
        return Err(refused(format!(
            "«{host}» no es un nombre de equipo válido"
        )));
    }
    let out = crate::proc::cmd("ssh-keyscan")
        .args(["-T", "6", "-t", "ed25519", "-p"])
        .arg(port.to_string())
        .arg(host)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| HermesError::Io(format!("no se pudo ejecutar ssh-keyscan: {e}")))?;
    let keys = parse_keyscan(&String::from_utf8_lossy(&out.stdout));
    if keys.is_empty() {
        return Err(HermesError::Io(format!(
            "{host}:{port} no responde por SSH (¿está encendido, con sshd, y se llega por Tailscale?)"
        )));
    }
    Ok(keys)
}

/// Guarda la llave confirmada del equipo (sustituye la anterior).
pub fn trust(key: &HostKey) -> Result<()> {
    let mut parts = key.line.split_whitespace();
    let (Some(_), Some(_), Some(k), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(refused("línea de llave no válida"));
    };
    if fingerprint(k).as_deref() != Some(key.fingerprint.as_str()) {
        return Err(refused("la huella no corresponde a la llave"));
    }
    let p = known_hosts();
    let d = p.parent().unwrap();
    std::fs::create_dir_all(d).map_err(|e| ioe(d, e))?;
    std::fs::write(&p, format!("{}\n", key.line)).map_err(|e| ioe(&p, e))
}

/// Huella del equipo ya confirmado.
pub fn trusted() -> Option<String> {
    let t = std::fs::read_to_string(known_hosts()).ok()?;
    parse_keyscan(&t).into_iter().next().map(|k| k.fingerprint)
}

// ---------------------------------------------------------------------------
// SSH

fn ssh(c: &Config, args: &[&str], stdin: Option<&str>) -> Result<String> {
    if !valid_host(&c.host) || !valid_user(&c.user) {
        return Err(refused("equipo o usuario no válidos"));
    }
    if trusted().is_none() {
        return Err(refused(
            "aún no has confirmado la huella del equipo de Hermes",
        ));
    }
    let kh = known_hosts();
    let mut cmd = crate::proc::cmd("ssh");
    cmd.arg("-F").arg("none");
    for o in [
        "BatchMode=yes",
        "IdentitiesOnly=yes",
        "StrictHostKeyChecking=yes",
        "PasswordAuthentication=no",
        "KbdInteractiveAuthentication=no",
        "ClearAllForwardings=yes",
        "ConnectTimeout=8",
        "ServerAliveInterval=10",
        "ServerAliveCountMax=3",
        "LogLevel=ERROR",
    ] {
        cmd.arg("-o").arg(o);
    }
    cmd.arg("-o")
        .arg(format!("UserKnownHostsFile={}", kh.display()));
    cmd.arg("-o")
        .arg(format!("GlobalKnownHostsFile={}", kh.display()));
    cmd.arg("-i").arg(key_path());
    cmd.args(["-p", &c.port.to_string(), "-l", &c.user, &c.host, "--"]);
    cmd.args(args);
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|e| {
        HermesError::Io(format!(
            "no se pudo ejecutar ssh (¿falta openssh-client?): {e}"
        ))
    })?;
    if let Some(text) = stdin {
        use std::io::Write;
        let mut w = child.stdin.take().unwrap();
        w.write_all(text.as_bytes())
            .map_err(|e| HermesError::Io(format!("ssh: {e}")))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| HermesError::Io(format!("ssh: {e}")))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(HermesError::Io(explain_ssh_error(&err, out.status.code())))
}

fn explain_ssh_error(err: &str, code: Option<i32>) -> String {
    let e = err.to_ascii_lowercase();
    if e.contains("host key verification failed")
        || e.contains("remote host identification has changed")
    {
        "la llave del equipo de Hermes no es la que confirmaste: si lo has reinstalado, vuelve a confirmar su huella; si no, NO sigas".into()
    } else if e.contains("permission denied") {
        "el equipo de Hermes no acepta la llave de LLMCC: ¿ejecutaste allí el script de preparación? (y la conexión tiene que venir por Tailscale)".into()
    } else if e.contains("connection refused")
        || e.contains("timed out")
        || e.contains("no route")
        || e.contains("could not resolve")
    {
        format!("no se llega al equipo de Hermes por SSH: {err}")
    } else if err.is_empty() {
        format!(
            "el equipo de Hermes respondió con error ({})",
            code.unwrap_or(-1)
        )
    } else {
        err.to_string()
    }
}

fn kv(out: &str) -> std::collections::HashMap<String, String> {
    out.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Info {
    pub path: String,
    pub owner: String,
    /// Servicio que se puede reiniciar (vacío: no).
    pub restart: String,
    /// Allí se valida el YAML antes de escribir.
    pub validates: bool,
}

pub fn info(c: &Config) -> Result<Info> {
    let m = kv(&ssh(c, &["info"], None)?);
    Ok(Info {
        path: m.get("path").cloned().unwrap_or_default(),
        owner: m.get("owner").cloned().unwrap_or_default(),
        restart: m.get("restart").cloned().unwrap_or_default(),
        validates: m.get("validate").is_some_and(|v| v == "yes"),
    })
}

pub fn restart(c: &Config) -> Result<()> {
    ssh(c, &["restart"], None).map(|_| ())
}

// ---------------------------------------------------------------------------
// Cambio de config.yaml

/// Proveedor de `config.yaml` cuya `api` es `url`.
fn provider_for(y: &serde_yaml::Value, url: &str) -> Option<String> {
    let want = url.trim_end_matches('/');
    y["providers"].as_mapping()?.iter().find_map(|(k, v)| {
        let api = v["api"].as_str().or(v["base_url"].as_str())?;
        (api.trim_end_matches('/') == want)
            .then(|| k.as_str().map(String::from))
            .flatten()
    })
}

fn ours(id: &str) -> bool {
    id.starts_with(PREFIX) && !id.starts_with(STRATA_PREFIX)
}

fn keys(v: &serde_yaml::Value) -> Vec<String> {
    v.as_mapping()
        .map(|m| {
            m.keys()
                .filter_map(|k| k.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// Alias de `model_aliases` que apuntan a `url` (los que puso LLMCC).
fn our_aliases(y: &serde_yaml::Value, url: &str) -> Vec<String> {
    let want = url.trim_end_matches('/');
    y["model_aliases"]
        .as_mapping()
        .map(|m| {
            m.iter()
                .filter(|(_, v)| {
                    v["base_url"]
                        .as_str()
                        .is_some_and(|b| b.trim_end_matches('/') == want)
                })
                .filter_map(|(k, _)| k.as_str().map(String::from))
                .filter(|k| ours(k))
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Sync {
    pub after: String,
    pub provider: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// `config.yaml` con los modelos de LLMCC del router (`models`: id y contexto)
/// en el proveedor que apunta a `url` (lo crea si no está) y en `model_aliases`.
/// Quita los de LLMCC que ya no están en el router. No toca nada más.
pub fn sync_text(
    before: &str,
    url: &str,
    models: &[(String, u32)],
    api_key: Option<&str>,
) -> Result<Sync> {
    let y = yaml_parse(before)?;
    let want: Vec<&(String, u32)> = models.iter().filter(|(id, _)| ours(id)).collect();
    let mut text = before.to_string();
    let mut created = false;
    let provider = match provider_for(&y, url) {
        Some(p) => p,
        None if want.is_empty() => {
            return Ok(Sync {
                after: text,
                provider: PROVIDER.into(),
                added: vec![],
                removed: vec![],
            });
        }
        None => {
            text = add_provider_block(&text, &y, PROVIDER, url)?;
            created = true;
            if let Some(k) = api_key.filter(|k| !k.is_empty()) {
                // Debajo de «api: url» del bloque nuevo (el último que hay).
                let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
                let lines: Vec<&str> = text.lines().collect();
                let at = lines
                    .iter()
                    .rposition(|l| l.trim() == format!("api: {url}"))
                    .ok_or_else(|| {
                        HermesError::Format(
                            "config.yaml".into(),
                            "no se encontró el proveedor nuevo".into(),
                        )
                    })?;
                let pad = " ".repeat(lines[at].len() - lines[at].trim_start().len());
                let mut out: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
                out.insert(at + 1, format!("{pad}api_key: '{}'", k.replace('\'', "''")));
                let mut t = out.join(nl);
                if text.ends_with('\n') {
                    t.push_str(nl);
                }
                text = t;
            }
            provider_for(&yaml_parse(&text)?, url).ok_or_else(|| {
                HermesError::Format(
                    "config.yaml".into(),
                    "no se encontró el proveedor nuevo".into(),
                )
            })?
        }
    };
    let y0 = yaml_parse(&text)?;
    let have_models: Vec<String> = keys(&y0["providers"][&provider]["models"])
        .into_iter()
        .filter(|k| ours(k))
        .collect();
    let have_aliases = our_aliases(&y0, url);
    let mut added = Vec::new();
    let mut removed = Vec::new();
    for (id, ctx) in &want {
        let in_m = have_models.contains(id);
        let in_a = have_aliases.contains(id);
        if in_m && in_a {
            continue;
        }
        if in_m || in_a || y0["model_aliases"].get(id.as_str()).is_some() {
            // A medias (o un alias con ese nombre que apunta a otro sitio): se rehace.
            if !in_a && y0["model_aliases"].get(id.as_str()).is_some() {
                return Err(refused(format!(
                    "config.yaml ya tiene un alias «{id}» que apunta a otro sitio: quítalo a mano"
                )));
            }
            text = yaml_remove(&text, Some(&provider), id);
        }
        text = yaml_add(&text, &provider, id, url, *ctx)?;
        added.push(id.clone());
    }
    let gone: Vec<String> = have_models
        .iter()
        .chain(have_aliases.iter())
        .filter(|id| !want.iter().any(|(w, _)| w == *id))
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    for id in &gone {
        // yaml_remove quita también el alias de ese nombre: solo si es nuestro.
        if !have_aliases.contains(id) && y0["model_aliases"].get(id.as_str()).is_some() {
            return Err(refused(format!(
                "config.yaml tiene un alias «{id}» que apunta a otro sitio: quítalo a mano"
            )));
        }
        text = yaml_remove(&text, Some(&provider), id);
        removed.push(id.clone());
    }
    if created {
        text = strip_tmp(&text);
    }
    if added.is_empty() && removed.is_empty() && !created {
        text = before.to_string();
    }
    Ok(Sync {
        after: text,
        provider,
        added,
        removed,
    })
}

/// Comprueba que `after` solo cambia las entradas de LLMCC (modelos `llmcc-*`
/// del proveedor `provider`, alias `llmcc-*` que apuntan a `url` y, si no
/// estaba, el propio proveedor).
pub fn verify_sync(before: &str, after: &str, provider: &str, url: &str) -> Result<()> {
    let mut b = yaml_parse(before)?;
    let mut a = yaml_parse(after)?;
    let had_provider = b["providers"].get(provider).is_some();
    if had_provider && provider_for(&b, url).as_deref() != Some(provider) {
        return Err(refused(format!(
            "el proveedor «{provider}» no apunta al router"
        )));
    }
    let strip = |y: &mut serde_yaml::Value| {
        let al = our_aliases(y, url);
        if let Some(m) = y.get_mut("model_aliases").and_then(|m| m.as_mapping_mut()) {
            for k in al {
                m.remove(k.as_str());
            }
        }
        if let Some(m) = y
            .get_mut("providers")
            .and_then(|p| p.get_mut(provider))
            .and_then(|p| p.get_mut("models"))
            .and_then(|m| m.as_mapping_mut())
        {
            let ks: Vec<String> = m
                .keys()
                .filter_map(|k| k.as_str().map(String::from))
                .filter(|k| ours(k))
                .collect();
            for k in ks {
                m.remove(k.as_str());
            }
        }
        // Vacío y nulo son lo mismo.
        let empty =
            |v: &serde_yaml::Value| v.is_null() || v.as_mapping().is_some_and(|m| m.is_empty());
        if let Some(p) = y
            .get_mut("providers")
            .and_then(|p| p.get_mut(provider))
            .and_then(|p| p.as_mapping_mut())
            && p.get("models").is_some_and(empty)
        {
            p.remove("models");
        }
        if y.get("model_aliases").is_some_and(empty)
            && let Some(m) = y.as_mapping_mut()
        {
            m.remove("model_aliases");
        }
    };
    strip(&mut b);
    strip(&mut a);
    if !had_provider {
        if let Some(m) = a.get_mut("providers").and_then(|p| p.as_mapping_mut()) {
            m.remove(provider);
        }
        let empty = a["providers"].as_mapping().is_some_and(|m| m.is_empty());
        if empty
            && b.get("providers").is_none()
            && let Some(m) = a.as_mapping_mut()
        {
            m.remove("providers");
        }
    }
    if a != b {
        return Err(HermesError::Format(
            "config.yaml".into(),
            "el cambio tocaría algo más que las entradas de LLMCC".into(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Plan {
    pub host: String,
    pub path: String,
    pub url: String,
    pub provider: String,
    pub before: String,
    pub before_sha: String,
    pub after: String,
    pub diff: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.before == self.after
    }
}

/// Lee `config.yaml` de allí y prepara el cambio (no escribe nada).
pub fn plan(
    c: &Config,
    url: &str,
    models: &[(String, u32)],
    api_key: Option<&str>,
) -> Result<Plan> {
    let inf = info(c)?;
    let before = ssh(c, &["read"], None)?;
    let s = sync_text(&before, url, models, api_key)?;
    verify_sync(&before, &s.after, &s.provider, url)?;
    Ok(Plan {
        host: c.host.clone(),
        path: inf.path,
        url: url.into(),
        provider: s.provider,
        before_sha: sha256(&before),
        diff: if before == s.after {
            String::new()
        } else {
            diff(&before, &s.after, "config.yaml")
        },
        before,
        after: s.after,
        added: s.added,
        removed: s.removed,
    })
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Escribe el plan (si `config.yaml` no ha cambiado) y lo apunta en el historial.
pub fn apply(c: &Config, p: &Plan) -> Result<Change> {
    if p.host != c.host {
        return Err(refused(
            "el cambio se preparó para otro equipo: vuelve a prepararlo",
        ));
    }
    if p.is_empty() {
        return Err(refused("no hay nada que cambiar"));
    }
    if sha256(&p.before) != p.before_sha {
        return Err(refused("el cambio no es coherente: vuelve a prepararlo"));
    }
    verify_sync(&p.before, &p.after, &p.provider, &p.url)?;
    let out = kv(&ssh(c, &["write", &p.before_sha], Some(&p.after))?);
    let backup = out
        .get("backup")
        .cloned()
        .ok_or_else(|| HermesError::Io("el equipo de Hermes no dijo dónde dejó la copia".into()))?;
    let mut h = history();
    let ch = Change {
        id: h.iter().map(|c| c.id).max().unwrap_or(0) + 1,
        at: now(),
        host: c.host.clone(),
        path: p.path.clone(),
        backup,
        after_sha: out.get("sha").cloned().unwrap_or_else(|| sha256(&p.after)),
        added: p.added.clone(),
        removed: p.removed.clone(),
        undone_at: None,
    };
    h.push(ch.clone());
    save_history(&h)?;
    Ok(ch)
}

/// Vuelve a dejar `config.yaml` como estaba antes del cambio `id` (si nadie lo
/// ha tocado después).
pub fn undo(c: &Config, id: u32) -> Result<()> {
    let mut h = history();
    let Some(ch) = h.iter_mut().find(|x| x.id == id) else {
        return Err(refused("no está ese cambio"));
    };
    if ch.undone_at.is_some() {
        return Err(refused("ese cambio ya se deshizo"));
    }
    if ch.host != c.host {
        return Err(refused(format!("ese cambio se hizo en {}", ch.host)));
    }
    ssh(c, &["restore", &ch.backup, &ch.after_sha], None)?;
    ch.undone_at = Some(now());
    save_history(&h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "http://llmcc:8090/v1";

    const BASE: &str = "# Hermes\nmodel:\n  default: gpt-x\nproviders:\n  openai:\n    api: https://api.openai.com/v1\n    models:\n      gpt-x: {}\nmodel_aliases:\n  rapido:\n    model: gpt-x\n    provider: openai\n";

    fn m(id: &str, ctx: u32) -> (String, u32) {
        (id.into(), ctx)
    }

    #[test]
    fn adds_provider_and_models_and_verifies() {
        let s = sync_text(
            BASE,
            URL,
            &[m("llmcc-qwen-64k", 65536), m("local-otro", 1)],
            Some("clave"),
        )
        .unwrap();
        assert_eq!(s.provider, PROVIDER);
        assert_eq!(s.added, vec!["llmcc-qwen-64k".to_string()]);
        let y: serde_yaml::Value = serde_yaml::from_str(&s.after).unwrap();
        assert_eq!(y["providers"]["ia-llmcc"]["api"].as_str(), Some(URL));
        assert_eq!(
            y["providers"]["ia-llmcc"]["api_key"].as_str(),
            Some("clave")
        );
        assert_eq!(
            y["providers"]["ia-llmcc"]["models"]["llmcc-qwen-64k"]["context_length"].as_u64(),
            Some(65536)
        );
        assert_eq!(
            y["model_aliases"]["llmcc-qwen-64k"]["base_url"].as_str(),
            Some(URL)
        );
        assert!(s.after.starts_with("# Hermes\n"), "conserva comentarios");
        assert!(!s.after.contains("__llmcc_tmp"));
        verify_sync(BASE, &s.after, &s.provider, URL).unwrap();

        // Segunda vez: nada que hacer.
        let s2 = sync_text(&s.after, URL, &[m("llmcc-qwen-64k", 65536)], None).unwrap();
        assert!(s2.added.is_empty() && s2.removed.is_empty());
        assert_eq!(s2.after, s.after);

        // Quitar el modelo del router lo quita de allí.
        let s3 = sync_text(&s.after, URL, &[], None).unwrap();
        assert_eq!(s3.removed, vec!["llmcc-qwen-64k".to_string()]);
        let y3: serde_yaml::Value = serde_yaml::from_str(&s3.after).unwrap();
        assert!(y3["model_aliases"].get("llmcc-qwen-64k").is_none());
        assert!(y3["model_aliases"].get("rapido").is_some());
        verify_sync(&s.after, &s3.after, &s3.provider, URL).unwrap();
    }

    #[test]
    fn refuses_foreign_changes() {
        let s = sync_text(BASE, URL, &[m("llmcc-a-64k", 65536)], None).unwrap();
        let tampered = s.after.replace("default: gpt-x", "default: otro");
        assert!(verify_sync(BASE, &tampered, &s.provider, URL).is_err());
        let tampered = s.after.replace("rapido:", "lento:");
        assert!(verify_sync(BASE, &tampered, &s.provider, URL).is_err());
    }

    #[test]
    fn empty_config_and_no_models() {
        let s = sync_text("", URL, &[], None).unwrap();
        assert_eq!(s.after, "");
        let s = sync_text(
            "model:\n  default: x\n",
            URL,
            &[m("llmcc-b-32k", 32768)],
            None,
        )
        .unwrap();
        verify_sync("model:\n  default: x\n", &s.after, &s.provider, URL).unwrap();
        let y: serde_yaml::Value = serde_yaml::from_str(&s.after).unwrap();
        assert!(y["providers"]["ia-llmcc"]["models"]["llmcc-b-32k"].is_mapping());
    }

    #[test]
    fn keeps_existing_provider_name() {
        let before = format!("{BASE}  extra: 1\n").replace(
            "providers:\n",
            &format!("providers:\n  mi-llmcc:\n    api: {URL}/\n    models:\n      llmcc-v-8k:\n        context_length: 8192\n"),
        );
        let before = before.replace("  extra: 1\n", "");
        let s = sync_text(
            &before,
            URL,
            &[m("llmcc-v-8k", 8192), m("llmcc-w-8k", 8192)],
            None,
        )
        .unwrap();
        assert_eq!(s.provider, "mi-llmcc");
        // llmcc-v-8k estaba a medias (sin alias): se rehace.
        assert_eq!(
            s.added,
            vec!["llmcc-v-8k".to_string(), "llmcc-w-8k".to_string()]
        );
        verify_sync(&before, &s.after, &s.provider, URL).unwrap();
    }

    #[test]
    fn alias_pointing_elsewhere_is_not_touched() {
        let before = format!("{BASE}  llmcc-x-8k:\n    model: x\n    provider: openai\n");
        assert!(sync_text(&before, URL, &[m("llmcc-x-8k", 8192)], None).is_err());
    }

    #[test]
    fn fingerprints_and_keyscan() {
        // Llave de ejemplo (ssh-keygen -lf da esta huella).
        let k = "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
        let fp = fingerprint(k).unwrap();
        assert!(fp.starts_with("SHA256:") && !fp.ends_with('='));
        let ks = parse_keyscan(&format!("# comentario\n[hermes]:2222 ssh-ed25519 {k}\n"));
        assert_eq!(ks.len(), 1);
        assert_eq!(ks[0].line, format!("[hermes]:2222 ssh-ed25519 {k}"));
        assert_eq!(ks[0].fingerprint, fp);
    }

    #[test]
    fn host_and_user_validation() {
        assert!(valid_host("hermes"));
        assert!(valid_host("100.101.102.103"));
        assert!(valid_host("hermes.tail1234.ts.net"));
        assert!(!valid_host("-oProxyCommand=x"));
        assert!(!valid_host("a b"));
        assert!(valid_user("llmcc-sync"));
        assert!(!valid_user("Root;"));
    }

    #[test]
    fn setup_script_has_key() {
        let s = setup_script("ssh-ed25519 AAAA llmcc@x");
        assert!(s.contains("PUBKEY='ssh-ed25519 AAAA llmcc@x'"));
        assert!(!s.contains("__LLMCC_PUBKEY__'"));
    }
}
