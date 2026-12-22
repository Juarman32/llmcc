//! LLMCC Server: LLMCC sin ventana, para un servidor (Proxmox, TrueNAS, una VM…).
//!
//! - La interfaz es la misma de la app de escritorio, servida al navegador.
//! - Los comandos son los mismos: `app/src-tauri/src/lib.rs` se compila aquí
//!   con una cuña de Tauri (`crates/tauri-shim`). Cada `invoke` del navegador
//!   llega a `POST /api/invoke/<comando>` y los eventos salen por SSE
//!   (`GET /api/events`).
//! - Acceso con usuario y contraseña: la cuenta se crea desde la web en el
//!   primer inicio (con un código de un solo uso) y se entra con sesión; los
//!   scripts pueden usar HTTP Basic (`curl -u`). Pensado para una red privada
//!   como Tailscale.
//! - `llmcc-server --router <carpeta>` es el router de modelos para Hermes
//!   (igual que `LLMCC.exe --router`).

#[allow(dead_code, unused_imports, clippy::all)]
#[path = "../../../app/src-tauri/src/lib.rs"]
mod cmds;

mod config;
mod web;

include!(concat!(env!("OUT_DIR"), "/dispatch.rs"));

use std::path::PathBuf;

const HELP: &str = "LLMCC Server

Uso:
  llmcc-server [serve] [--listen DIRECCIÓN:PUERTO] [--data CARPETA]
  llmcc-server setup-code                      (código para crear la cuenta en la web)
  llmcc-server set-password [--user USUARIO]   (lee la contraseña de la entrada estándar)
  llmcc-server --router CARPETA                (router de modelos para Hermes)
  llmcc-server version

Opciones:
  --data CARPETA   datos de LLMCC (también LLMCC_HOME)
  --listen DIR:PTO dirección de la web (también LLMCC_LISTEN; 0.0.0.0:8484)
  --no-auth        sin cuenta ni contraseña (solo en una red de confianza)

Primer inicio: abre la web y crea la cuenta con el código que sale en el
registro del servicio (journalctl -u llmcc) o con «llmcc-server setup-code».
Por defecto los datos van en /var/lib/llmcc (root) o en ~/.local/share/llmcc.";

fn main() {
    llmcc_core::init_tls();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--help` o una opción que no existe: ayuda, sin arrancar nada.
    const FLAGS: [&str; 6] = [
        "--listen",
        "--data",
        "--user",
        "--router",
        "--no-auth",
        "--version",
    ];
    if let Some(a) = args
        .iter()
        .find(|a| a.starts_with('-') && !FLAGS.contains(&a.as_str()))
    {
        if matches!(a.as_str(), "--help" | "-h") {
            println!("{HELP}");
            return;
        }
        if a != "-V" {
            eprintln!("Opción desconocida: {a}\n\n{HELP}");
            std::process::exit(2);
        }
    }
    if args.iter().any(|a| a == "--version") {
        println!("llmcc-server {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let opt = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };

    if let Some(dir) = opt("--router") {
        cmds::run_router(PathBuf::from(dir));
    }
    let data = opt("--data")
        .map(PathBuf::from)
        .unwrap_or_else(config::default_home);
    // Todo lo de LLMCC (base de datos, registros, motores, modelos) va aquí.
    // SAFETY: todavía no hay más hilos.
    unsafe { std::env::set_var("LLMCC_HOME", &data) };
    // El router de Hermes vive en `<datos>/router-hermes` (se crea desde la web):
    // no se busca por el disco y escucha en todas las interfaces para que llegue
    // Hermes desde otra máquina o contenedor (Tailscale).
    if std::env::var_os("LLMCC_HERMES_ROUTER").is_none() {
        unsafe { std::env::set_var("LLMCC_HERMES_ROUTER", data.join("router-hermes")) };
    }
    if std::env::var_os("LLMCC_ROUTER_LISTEN").is_none() {
        unsafe { std::env::set_var("LLMCC_ROUTER_LISTEN", "0.0.0.0") };
    }

    // La orden es el primer argumento que no es opción ni valor de una opción.
    const WITH_VALUE: [&str; 4] = ["--listen", "--data", "--user", "--router"];
    let command = args
        .iter()
        .enumerate()
        .find(|(i, a)| {
            !a.starts_with("--") && (*i == 0 || !WITH_VALUE.contains(&args[i - 1].as_str()))
        })
        .map(|(_, a)| a.as_str());
    match command {
        Some("version") | Some("-V") => println!("llmcc-server {}", env!("CARGO_PKG_VERSION")),
        Some("help") | Some("-h") => println!("{HELP}"),
        Some("setup-code") => match std::fs::read_to_string(data.join(web::SETUP_FILE)) {
            Ok(c) => println!("{}", c.trim()),
            Err(_) => {
                if config::load(&data).has_password() {
                    eprintln!(
                        "La cuenta ya está creada. Para cambiar la contraseña: llmcc-server set-password"
                    );
                } else {
                    eprintln!(
                        "Aún no hay código: arranca el servicio (systemctl start llmcc) y vuelve a probar."
                    );
                }
                std::process::exit(1);
            }
        },
        Some("set-password") => {
            let user = opt("--user").unwrap_or_else(|| "llmcc".into());
            let mut pw = String::new();
            if std::io::stdin().read_line(&mut pw).is_err() || pw.trim().is_empty() {
                eprintln!("Escribe la contraseña (una línea) por la entrada estándar.");
                std::process::exit(2);
            }
            match config::set_password(&data, &user, pw.trim_end_matches(['\r', '\n'])) {
                Ok(p) => println!("Contraseña guardada en {}", p.display()),
                Err(e) => {
                    eprintln!("No se pudo guardar: {e}");
                    std::process::exit(1);
                }
            }
        }
        None | Some("serve") => {
            let cfg = config::load(&data);
            let listen = opt("--listen")
                .or_else(|| std::env::var("LLMCC_LISTEN").ok())
                .or(cfg.listen.clone())
                .unwrap_or_else(|| "0.0.0.0:8484".into());
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("tokio");
            if let Err(e) = rt.block_on(web::serve(
                listen,
                data,
                cfg,
                args.iter().any(|a| a == "--no-auth"),
            )) {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        Some(other) => {
            eprintln!("Orden desconocida: {other}\n\n{HELP}");
            std::process::exit(2);
        }
    }
}
