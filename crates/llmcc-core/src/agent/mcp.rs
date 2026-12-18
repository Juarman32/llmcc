//! Cliente MCP básico por stdio (JSON-RPC 2.0, un mensaje por línea).
//!
//! Cada servidor se configura con un comando y sus argumentos. En cada turno del
//! chat se arrancan los servidores activos de la conversación, se piden sus
//! tools y se ofrecen al modelo como `mcp__<servidor>__<tool>`. Pasan por la
//! misma política que las tools propias:
//! - `readOnlyHint` → lectura (sin rutas, como una consulta de red);
//! - `destructiveHint` → borrado;
//! - el resto → escritura.
//!
//! Las rutas absolutas que aparezcan en los argumentos cuentan para las carpetas
//! permitidas, y lo que devuelven se trata siempre como contenido externo. Las
//! anotaciones las declara el propio servidor: solo hay que añadir servidores en
//! los que se confíe.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;

use super::policy::Effect;
use super::tools::Prepared;

pub const PREFIX: &str = "mcp__";
const PROTOCOL: &str = "2025-06-18";

/// Un servidor MCP configurado.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ServerConfig {
    /// Nombre corto (letras, números, `-` y `_`); va en el nombre de sus tools.
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
}

impl ServerConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.is_empty()
            || self.name.len() > 24
            || !self
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(format!(
                "nombre de servidor MCP no válido: «{}» (letras, números, - y _; hasta 24)",
                self.name
            ));
        }
        if self.command.trim().is_empty() {
            return Err(format!("el servidor MCP «{}» no tiene comando", self.name));
        }
        Ok(())
    }
}

/// Una tool que ofrece un servidor.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpTool {
    pub server: String,
    pub name: String,
    pub description: String,
    pub schema: Value,
    pub read_only: bool,
    pub destructive: bool,
}

impl McpTool {
    /// Nombre que ve el modelo.
    pub fn full_name(&self) -> String {
        format!("{PREFIX}{}__{}", self.server, self.name)
    }

    pub fn openai_schema(&self) -> Value {
        let mut params = self.schema.clone();
        if !params.is_object() {
            params = json!({"type": "object", "properties": {}});
        }
        json!({"type": "function", "function": {
            "name": self.full_name(),
            "description": format!("[MCP {}] {}", self.server, self.description),
            "parameters": params,
        }})
    }

    /// Lo que necesita la política y la tarjeta de confirmación.
    pub fn prepare(&self, args: &Value) -> Prepared {
        let mut paths = Vec::new();
        collect_paths(args, &mut paths);
        let effect = if self.destructive {
            Effect::Delete
        } else if self.read_only {
            if paths.is_empty() {
                Effect::NetRead
            } else {
                Effect::Read
            }
        } else {
            Effect::Write
        };
        let args_text = serde_json::to_string_pretty(args).unwrap_or_default();
        Prepared {
            effect,
            paths,
            command: None,
            preview: format!(
                "Servidor MCP «{}», tool «{}»\n{args_text}",
                self.server, self.name
            ),
            summary: format!("MCP {}: {}", self.server, clip_line(&compact(args), 110)),
            external: true,
        }
    }
}

fn compact(v: &Value) -> String {
    match v.as_object() {
        Some(o) => o
            .values()
            .map(|x| {
                x.as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| x.to_string())
            })
            .collect::<Vec<_>>()
            .join(" · "),
        None => v.to_string(),
    }
}

fn clip_line(s: &str, n: usize) -> String {
    let s = s.replace('\n', " ");
    if s.chars().count() <= n {
        s
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

/// Rutas absolutas (`C:\…`, `\\servidor\…`) en cualquier argumento de texto.
fn collect_paths(v: &Value, out: &mut Vec<PathBuf>) {
    match v {
        Value::String(s) => {
            let b = s.as_bytes();
            let abs = (b.len() >= 3
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && (b[2] == b'\\' || b[2] == b'/'))
                || s.starts_with("\\\\");
            if abs {
                out.push(super::policy::normalize(std::path::Path::new(s), None));
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_paths(x, out)),
        Value::Object(o) => o.values().for_each(|x| collect_paths(x, out)),
        _ => {}
    }
}

/// Un servidor en marcha. Al soltarlo se termina con todos sus procesos hijos.
pub struct Client {
    pub name: String,
    pub tools: Vec<McpTool>,
    io: Mutex<Io>,
    next: AtomicU64,
    _child: Child,
    #[cfg(windows)]
    _job: Option<crate::engine::win::Job>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("name", &self.name)
            .field("tools", &self.tools.len())
            .finish()
    }
}

struct Io {
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
}

impl Client {
    /// Arranca el servidor, hace el saludo y lista sus tools.
    pub async fn start(cfg: &ServerConfig) -> Result<Arc<Client>, String> {
        cfg.validate()?;
        let mut cmd = command(cfg);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("no se pudo arrancar el servidor MCP «{}»: {e}", cfg.name))?;
        #[cfg(windows)]
        let job = child
            .raw_handle()
            .and_then(|h| crate::engine::win::Job::assign(h).ok());
        let io = Io {
            stdin: child.stdin.take().ok_or("sin stdin")?,
            out: BufReader::new(child.stdout.take().ok_or("sin stdout")?),
        };
        let mut c = Client {
            name: cfg.name.clone(),
            tools: vec![],
            io: Mutex::new(io),
            next: AtomicU64::new(1),
            _child: child,
            #[cfg(windows)]
            _job: job,
        };
        let init = c
            .request(
                "initialize",
                json!({"protocolVersion": PROTOCOL, "capabilities": {},
                       "clientInfo": {"name": "LLMCC", "version": env!("CARGO_PKG_VERSION")}}),
                Duration::from_secs(60),
            )
            .await?;
        if init.get("capabilities").is_none() {
            return Err(format!(
                "el servidor MCP «{}» no respondió al saludo",
                cfg.name
            ));
        }
        c.notify("notifications/initialized", json!({})).await?;
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let params = match &cursor {
                Some(cur) => json!({"cursor": cur}),
                None => json!({}),
            };
            let r = c
                .request("tools/list", params, Duration::from_secs(30))
                .await?;
            for t in r["tools"].as_array().into_iter().flatten() {
                let Some(name) = t["name"].as_str() else {
                    continue;
                };
                c.tools.push(McpTool {
                    server: cfg.name.clone(),
                    name: name.to_string(),
                    description: t["description"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(600)
                        .collect(),
                    schema: t["inputSchema"].clone(),
                    read_only: t["annotations"]["readOnlyHint"].as_bool().unwrap_or(false),
                    destructive: t["annotations"]["destructiveHint"]
                        .as_bool()
                        .unwrap_or(false)
                        && !t["annotations"]["readOnlyHint"].as_bool().unwrap_or(false),
                });
            }
            cursor = r["nextCursor"].as_str().map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(Arc::new(c))
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        let mut io = self.io.lock().await;
        write(
            &mut io.stdin,
            &json!({"jsonrpc": "2.0", "method": method, "params": params}),
        )
        .await
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut io = self.io.lock().await;
        write(
            &mut io.stdin,
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )
        .await?;
        let fut = async {
            let mut buf = Vec::new();
            loop {
                buf.clear();
                let n = io
                    .out
                    .read_until(b'\n', &mut buf)
                    .await
                    .map_err(|e| e.to_string())?;
                if n == 0 {
                    return Err(format!("el servidor MCP «{}» se ha cerrado", self.name));
                }
                // Un servidor mal configurado puede no escribir UTF-8: se aprovecha lo que se pueda.
                let line = String::from_utf8_lossy(&buf);
                let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                // Peticiones del servidor (ping, sampling…): ping se contesta, el resto se rechaza.
                if v.get("method").is_some() {
                    if let Some(rid) = v.get("id") {
                        let reply = if v["method"] == "ping" {
                            json!({"jsonrpc": "2.0", "id": rid, "result": {}})
                        } else {
                            json!({"jsonrpc": "2.0", "id": rid, "error": {"code": -32601, "message": "no soportado por LLMCC"}})
                        };
                        write(&mut io.stdin, &reply).await?;
                    }
                    continue;
                }
                if v["id"].as_u64() != Some(id) {
                    continue;
                }
                if let Some(e) = v.get("error") {
                    return Err(format!(
                        "MCP {}: {}",
                        self.name,
                        e["message"].as_str().unwrap_or(&e.to_string())
                    ));
                }
                return Ok(v["result"].clone());
            }
        };
        tokio::time::timeout(timeout, fut).await.map_err(|_| {
            format!(
                "el servidor MCP «{}» no contesta ({} s)",
                self.name,
                timeout.as_secs()
            )
        })?
    }

    /// Llama a una tool y devuelve su texto. `isError` se devuelve como error.
    pub async fn call(
        &self,
        tool: &str,
        args: &Value,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        let req = self.request(
            "tools/call",
            json!({"name": tool, "arguments": args}),
            Duration::from_secs(120),
        );
        let r = tokio::select! {
            r = req => r?,
            _ = wait_cancel(cancel) => return Err("cancelado".into()),
        };
        let mut text = Vec::new();
        for c in r["content"].as_array().into_iter().flatten() {
            match c["type"].as_str() {
                Some("text") => text.push(c["text"].as_str().unwrap_or_default().to_string()),
                Some("resource") => text.push(
                    c["resource"]["text"]
                        .as_str()
                        .unwrap_or("[recurso]")
                        .to_string(),
                ),
                Some(t) => text.push(format!("[{t} omitido]")),
                None => {}
            }
        }
        if text.is_empty() && !r["structuredContent"].is_null() {
            text.push(r["structuredContent"].to_string());
        }
        let out = text.join("\n");
        if r["isError"].as_bool().unwrap_or(false) {
            Err(out)
        } else {
            Ok(out)
        }
    }
}

async fn wait_cancel(c: &AtomicBool) {
    while !c.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn write(stdin: &mut ChildStdin, v: &Value) -> Result<(), String> {
    let mut s = v.to_string();
    s.push('\n');
    stdin
        .write_all(s.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    stdin.flush().await.map_err(|e| e.to_string())
}

/// En Windows, `npx`, `uvx` y los `.cmd` van a través de `cmd /c`; sin ventana.
fn command(cfg: &ServerConfig) -> tokio::process::Command {
    let direct = cfg.command.to_lowercase().ends_with(".exe") || !cfg!(windows);
    let mut cmd = if direct {
        tokio::process::Command::new(&cfg.command)
    } else {
        let mut c = tokio::process::Command::new("cmd.exe");
        c.arg("/d").arg("/c").arg(&cfg.command);
        c
    };
    cmd.args(&cfg.args).envs(&cfg.env);
    if let Some(d) = &cfg.cwd {
        cmd.current_dir(d);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

/// Arranca varios servidores; los que fallan se devuelven aparte.
pub async fn start_all(cfgs: &[ServerConfig]) -> (Vec<Arc<Client>>, Vec<String>) {
    let mut ok = Vec::new();
    let mut errors = Vec::new();
    for c in cfgs {
        match Client::start(c).await {
            Ok(cl) => ok.push(cl),
            Err(e) => errors.push(e),
        }
    }
    (ok, errors)
}

/// Busca la tool de un nombre `mcp__servidor__tool`.
pub fn find<'a>(clients: &'a [Arc<Client>], full: &str) -> Option<(&'a Arc<Client>, &'a McpTool)> {
    clients.iter().find_map(|c| {
        c.tools
            .iter()
            .find(|t| t.full_name() == full)
            .map(|t| (c, t))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(ro: bool, de: bool) -> McpTool {
        McpTool {
            server: "s".into(),
            name: "t".into(),
            description: String::new(),
            schema: Value::Null,
            read_only: ro,
            destructive: de,
        }
    }

    #[test]
    fn effects_and_paths() {
        let p = tool(true, false).prepare(&json!({"q": "hola"}));
        assert_eq!(
            (p.effect, p.paths.len(), p.external),
            (Effect::NetRead, 0, true)
        );
        let p = tool(true, false).prepare(&json!({"path": "C:\\Temp\\a.txt"}));
        assert_eq!((p.effect, p.paths.len()), (Effect::Read, 1));
        let p = tool(false, false).prepare(&json!({"files": [{"path": "D:/x/y.md"}]}));
        assert_eq!((p.effect, p.paths.len()), (Effect::Write, 1));
        assert_eq!(tool(false, true).prepare(&json!({})).effect, Effect::Delete);
        assert_eq!(tool(false, false).full_name(), "mcp__s__t");
        assert!(tool(false, false).openai_schema()["function"]["parameters"].is_object());
    }

    #[test]
    fn config_validation() {
        let ok = ServerConfig {
            name: "fs_1".into(),
            command: "npx".into(),
            ..Default::default()
        };
        assert!(ok.validate().is_ok());
        assert!(
            ServerConfig {
                name: "con espacio".into(),
                ..ok.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            ServerConfig {
                command: " ".into(),
                ..ok
            }
            .validate()
            .is_err()
        );
    }

    /// Servidor de prueba en Python (`tools/mcp-prueba.py`).
    #[tokio::test]
    async fn python_test_server() {
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/mcp-prueba.py");
        if std::process::Command::new("python")
            .arg("--version")
            .output()
            .is_err()
        {
            eprintln!("sin python: se omite");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let cfg = ServerConfig {
            name: "prueba".into(),
            command: "python".into(),
            args: vec![
                script.display().to_string(),
                dir.path().display().to_string(),
            ],
            ..Default::default()
        };
        let c = Client::start(&cfg).await.unwrap();
        let names: Vec<_> = c.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["sumar", "listar_notas", "crear_nota"]);
        assert!(c.tools[1].read_only && !c.tools[2].read_only);
        let cancel = AtomicBool::new(false);
        assert_eq!(
            c.call("sumar", &json!({"a": 2, "b": 40}), &cancel)
                .await
                .unwrap(),
            "42"
        );
        c.call(
            "crear_nota",
            &json!({"nombre": "hola", "texto": "desde LLMCC"}),
            &cancel,
        )
        .await
        .unwrap();
        assert!(
            c.call("listar_notas", &json!({}), &cancel)
                .await
                .unwrap()
                .contains("hola.txt")
        );
        assert!(
            c.call(
                "crear_nota",
                &json!({"nombre": "../fuera", "texto": "x"}),
                &cancel
            )
            .await
            .is_err()
        );
        assert_eq!(
            find(std::slice::from_ref(&c), "mcp__prueba__sumar").map(|(_, t)| t.name.as_str()),
            Some("sumar")
        );
    }
}
