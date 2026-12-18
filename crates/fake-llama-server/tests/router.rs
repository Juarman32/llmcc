//! Router de LLMCC contra el falso llama-server: /v1/models, carga por perfil,
//! cambio de perfil y reenvío.

use std::time::Duration;

use llmcc_core::router;

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[tokio::test]
async fn router_serves_models_and_switches_profiles() {
    llmcc_core::init_tls();
    let dir = tempfile::tempdir().unwrap();
    let (rp, lp) = (free_port(), free_port());
    let fake = std::path::PathBuf::from(env!("CARGO_BIN_EXE_fake-llama-server"));
    router::create(dir.path(), &fake, rp, lp).unwrap();
    // Dos perfiles.
    let cfgp = dir.path().join(router::CONFIG);
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cfgp).unwrap()).unwrap();
    v["modelos"]["llmcc-a-64k"] = "pa".into();
    v["modelos"]["llmcc-b-64k"] = "pb".into();
    v["perfiles"]["pa"] = serde_json::json!({"modelo": "a.gguf", "args": ["-c", "65536"]});
    v["perfiles"]["pb"] = serde_json::json!({"modelo": "b.gguf", "args": ["-c", "65536"]});
    std::fs::write(&cfgp, serde_json::to_string_pretty(&v).unwrap()).unwrap();
    assert!(
        router::create(dir.path(), &fake, rp, lp).is_err(),
        "no pisa uno existente"
    );

    let d = dir.path().to_path_buf();
    tokio::spawn(async move { router::serve(d).await.unwrap() });
    let c = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{rp}");
    let mut models = None;
    for _ in 0..50 {
        if let Ok(r) = c.get(format!("{base}/v1/models")).send().await {
            models = Some(r.json::<serde_json::Value>().await.unwrap());
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let ids: Vec<String> = models.unwrap()["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, vec!["llmcc-a-64k", "llmcc-b-64k"]);
    assert_eq!(
        c.get(format!("{base}/health"))
            .send()
            .await
            .unwrap()
            .status(),
        503
    );

    for want in ["pa", "pb"] {
        let r = c
            .post(format!("{base}/v1/chat/completions"))
            .json(
                &serde_json::json!({"model": format!("llmcc-{}-64k", &want[1..]), "messages": []}),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let j: serde_json::Value = r.json().await.unwrap();
        assert_eq!(
            j["choices"][0]["message"]["content"],
            format!("hola desde {lp}")
        );
        assert_eq!(
            j["echo"]["model"], want,
            "el router cambia el nombre por el perfil"
        );
        let st: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("logs/router-estado.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(st["perfil"], want);
        assert_eq!(st["vivo"], true);
    }
    let log = std::fs::read_to_string(dir.path().join("logs/router.log")).unwrap();
    assert!(log.contains("cambio de perfil: pa -> pb"), "{log}");
    // Que el llama-server del perfil quede cerrado al terminar el test.
    let pid: u32 = std::fs::read_to_string(dir.path().join("logs/llama.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .output();
}
