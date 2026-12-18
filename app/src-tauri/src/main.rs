// Sin consola extra en Windows en modo release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Sin ventanas de error de Windows si un llama-server no arranca (DLL que falta).
    llmcc_core::engine::quiet_system_errors();
    // `LLMCC.exe --router <carpeta>`: router de modelos para Hermes, sin ventana.
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if let Some(i) = args.iter().position(|a| a == "--router")
        && let Some(dir) = args.get(i + 1)
    {
        llmcc_app_lib::run_router(std::path::PathBuf::from(dir));
    }
    llmcc_app_lib::run()
}
