//! Núcleo de Local LLM Control Center: compartido por la CLI, la app de
//! escritorio y el futuro servicio. Sin dependencias de UI.

pub mod advise;
pub mod agent;
pub mod applog;
pub mod calibrate;
pub mod diagnose;
pub mod download;
pub mod engine;
pub mod estimate;
pub mod focus;
pub mod ggml;
pub mod gguf;
pub mod hardware;
pub mod hermes;
pub mod hermes_remote;
pub mod hf;
pub mod installs;
pub mod library;
pub mod monitor;
pub mod params;
pub mod paths;
pub mod portable;
pub mod preflight;
pub mod proc;
pub mod recommend;
pub mod router;
pub mod rules;
pub mod scenarios;
pub mod services;
pub mod store;
pub mod strata;
pub mod tasks;
pub mod trash;
pub mod tweaks;

pub use estimate::{Assessment, Assumptions, Budget, Estimate, EstimateParams, GpuLayers, Verdict};
pub use gguf::{ModelInfo, read_model};
pub use hardware::{HardwareReport, detect as detect_hardware};
pub use store::Store;

/// Prepara TLS antes de la primera petición HTTPS. En Windows no hace nada (se
/// usa el TLS del sistema); en Linux instala rustls con ring.
pub fn init_tls() {
    #[cfg(not(windows))]
    {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

/// Cliente HTTP: asegura antes el proveedor de TLS (en Linux no hay uno por
/// defecto y sin él reqwest se detiene al crear el cliente).
pub(crate) fn http_client() -> reqwest::Client {
    init_tls();
    reqwest::Client::new()
}

/// Como [`http_client`], para configurar el cliente.
pub(crate) fn http_builder() -> reqwest::ClientBuilder {
    init_tls();
    reqwest::Client::builder()
}
