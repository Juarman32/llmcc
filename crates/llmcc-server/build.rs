//! - Compila los comandos de la app con `--cfg llmcc_server`.
//! - Genera `dispatch.rs`: nombre del comando → su envoltorio (`__cmd_<nombre>`),
//!   leyendo `app/src-tauri/src/lib.rs`, menos los que no tienen sentido en un
//!   servidor Linux (Focus, Strata, ventanas, arranque con Windows…).
//! - Copia la interfaz web (`app/dist-web`, `npm run build:web`) para incrustarla.

use std::path::{Path, PathBuf};

/// Comandos que no se ofrecen en el servidor (prefijo o nombre exacto).
const DENY: &[&str] = &[
    "focus_",
    "relaunch_admin",
    "strata_",
    "hermes_strata_",
    "open_chat",
    "open_url",
    "reveal_path",
    "logs_open_dir",
    "hermes_router_autostart",
    "agent_set_brave_key",
];

fn main() {
    println!("cargo:rustc-cfg=llmcc_server");
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let lib = root.join("app/src-tauri/src/lib.rs");
    println!("cargo:rerun-if-changed={}", lib.display());
    let text = std::fs::read_to_string(&lib).expect("lib.rs de la app");
    let lines: Vec<&str> = text.lines().collect();
    let mut names = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if l.trim() != "#[tauri::command]" {
            continue;
        }
        if i > 0 && lines[i - 1].contains("cfg(not(llmcc_server))") {
            continue;
        }
        let Some(name) = lines[i + 1..].iter().take(4).find_map(|l| {
            let l = l.trim_start();
            let l = l.strip_prefix("async ").unwrap_or(l);
            l.strip_prefix("fn ")
                .map(|r| r.split(['(', '<']).next().unwrap().trim().to_string())
        }) else {
            continue;
        };
        if DENY.iter().any(|d| {
            if d.ends_with('_') {
                name.starts_with(d)
            } else {
                name == *d
            }
        }) {
            continue;
        }
        names.push(name);
    }
    let mut out = String::from(
        "/// Ejecuta el comando `cmd` (None si no existe en el servidor).\n\
         pub(crate) async fn dispatch(app: tauri::AppHandle, cmd: &str, args: serde_json::Value) -> Option<Result<serde_json::Value, String>> {\n    Some(match cmd {\n",
    );
    for n in &names {
        out += &format!("        \"{n}\" => Box::pin(crate::cmds::__cmd_{n}(app, args)).await,\n");
    }
    out += "        _ => return None,\n    })\n}\n\n/// Comandos disponibles.\npub(crate) const COMMANDS: &[&str] = &[\n";
    for n in &names {
        out += &format!("    \"{n}\",\n");
    }
    out += "];\n";
    let od = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(od.join("dispatch.rs"), out).unwrap();

    // Interfaz web.
    let web = std::env::var_os("LLMCC_WEB_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("app/dist-web"));
    println!("cargo:rerun-if-env-changed=LLMCC_WEB_DIST");
    println!("cargo:rerun-if-changed={}", web.display());
    let dst = od.join("web");
    let _ = std::fs::remove_dir_all(&dst);
    std::fs::create_dir_all(&dst).unwrap();
    if web.join("index.html").is_file() {
        copy(&web, &dst);
    } else {
        println!(
            "cargo:warning=No está la interfaz web ({}): ejecuta `npm run build:web` en app/",
            web.display()
        );
        std::fs::write(
            dst.join("index.html"),
            "<!doctype html><meta charset=utf-8><title>LLMCC Server</title><p>Esta compilación no incluye la interfaz web (falta <code>npm run build:web</code>).</p>",
        )
        .unwrap();
    }
}

fn copy(from: &Path, to: &Path) {
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        let t = to.join(e.file_name());
        if p.is_dir() {
            std::fs::create_dir_all(&t).unwrap();
            copy(&p, &t);
        } else {
            std::fs::copy(&p, &t).unwrap();
        }
    }
}
