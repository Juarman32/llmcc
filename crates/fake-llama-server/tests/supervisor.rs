//! Prueba el supervisor de llmcc-core contra el falso llama-server.

use std::time::Duration;

use llmcc_core::engine::{Engine, EngineError, EngineState, LaunchConfig, probe_server};
use llmcc_core::estimate::MIB;

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn config(dir: &std::path::Path) -> LaunchConfig {
    let model = dir.join("m.gguf");
    std::fs::write(&model, b"GGUF").unwrap();
    let mut c = LaunchConfig::new(env!("CARGO_BIN_EXE_fake-llama-server"), model);
    c.port = free_port();
    c.ctx_size = Some(8192);
    c
}

#[tokio::test]
async fn start_wait_measure_stop() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path());
    let caps = probe_server(&cfg.server_bin).await.unwrap();
    assert_eq!(caps.version.as_deref(), Some("9999 (fake)"));

    let engine = Engine::start(cfg, Some(&caps)).await.unwrap();
    engine.wait_ready(Duration::from_secs(10)).await.unwrap();
    assert_eq!(engine.state(), EngineState::Ready);

    let snap = engine.snapshot();
    assert_eq!(snap.measured.offloaded_layers, Some((10, 33)));
    assert_eq!(snap.measured.split().vram, (1500 + 320 + 250) * MIB);
    assert_eq!(snap.measured.split().ram, (3000 + 704) * MIB);
    assert_eq!(
        snap.props.unwrap()["default_generation_settings"]["n_ctx"],
        8192
    );

    engine.stop().await;
    assert!(matches!(
        engine.state(),
        EngineState::Exited {
            requested: true,
            ..
        }
    ));
}

#[tokio::test]
async fn reports_crash_with_log_tail() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.env.push(("FAKE_CRASH".into(), "1".into()));
    let engine = Engine::start(cfg, None).await.unwrap();
    let err = engine
        .wait_ready(Duration::from_secs(10))
        .await
        .unwrap_err();
    match err {
        EngineError::ExitedDuringLoad { code, tail } => {
            assert_eq!(code, Some(1));
            assert!(tail.contains("out of memory"), "{tail}");
        }
        e => panic!("error inesperado: {e}"),
    }
}

#[tokio::test]
async fn rejects_flags_unknown_to_installed_version() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    let caps = probe_server(&cfg.server_bin).await.unwrap();
    cfg.n_cpu_moe = Some(8);
    match Engine::start(cfg, Some(&caps)).await {
        Err(EngineError::UnsupportedFlags(f)) => assert_eq!(f, "--n-cpu-moe"),
        other => panic!("esperaba UnsupportedFlags, no {:?}", other.err()),
    }
}

#[tokio::test]
async fn detects_busy_port() {
    let dir = tempfile::tempdir().unwrap();
    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut cfg = config(dir.path());
    cfg.port = busy.local_addr().unwrap().port();
    assert!(matches!(
        Engine::start(cfg, None).await,
        Err(EngineError::PortInUse(_))
    ));
}
