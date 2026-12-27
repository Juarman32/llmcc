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
    #[cfg(target_os = "linux")]
    webkit_workarounds();
    llmcc_app_lib::run()
}

/// Linux: con el driver propietario de NVIDIA, WebKitGTK pinta la ventana en
/// blanco o parpadea con el renderizado DMA-BUF. Se desactiva solo en ese caso
/// y sin pisar lo que el usuario haya puesto. Antes de crear cualquier hilo.
#[cfg(target_os = "linux")]
fn webkit_workarounds() {
    const VAR: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";
    if std::env::var_os(VAR).is_none()
        && std::path::Path::new("/proc/driver/nvidia/version").exists()
    {
        // SAFETY: aún no hay otros hilos que lean el entorno.
        unsafe { std::env::set_var(VAR, "1") };
    }
}
