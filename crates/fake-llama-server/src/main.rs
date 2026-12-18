//! Falso llama-server para tests: escribe logs con el formato de llama.cpp,
//! responde 503 en /health durante `FAKE_LOAD_MS` y después 200.
//! `FAKE_CRASH=1` simula un fallo de carga (sin memoria).

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let get = |k: &str| {
        args.iter()
            .position(|a| a == k)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    if args.iter().any(|a| a == "--version") {
        println!("version: 9999 (fake)\nbuilt with fake for test");
        return;
    }
    if args.iter().any(|a| a == "--help") {
        println!(
            "-m,    --model FNAME   model path\n       --host HOST\n       --port PORT\n-c,    --ctx-size N\n-ngl,  --gpu-layers, --n-gpu-layers N\n-fa,   --flash-attn [on|off|auto]\n-b,    --batch-size N\n-ub,   --ubatch-size N"
        );
        return;
    }
    let port = get("--port").unwrap_or_else(|| "8080".into());
    let host = get("--host").unwrap_or_else(|| "127.0.0.1".into());
    let load_ms: u64 = std::env::var("FAKE_LOAD_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(800);
    let listener = TcpListener::bind(format!("{host}:{port}")).expect("bind");
    eprintln!("main: HTTP server is listening, hostname: {host}, port: {port}");
    eprintln!("load_tensors: offloaded 10/33 layers to GPU");
    eprintln!("load_tensors:        CUDA0 model buffer size =  1500.00 MiB");
    eprintln!("load_tensors:   CPU_Mapped model buffer size =  3000.00 MiB");
    if std::env::var("FAKE_CRASH").is_ok() {
        eprintln!(
            "ggml_backend_cuda_buffer_type_alloc_buffer: allocating 9000.00 MiB on device 0: cudaMalloc failed: out of memory"
        );
        std::process::exit(1);
    }
    eprintln!("llama_kv_cache:      CUDA0 KV buffer size =   320.00 MiB");
    eprintln!("llama_kv_cache:        CPU KV buffer size =   704.00 MiB");
    eprintln!("llama_context:      CUDA0 compute buffer size =   250.00 MiB");
    let start = Instant::now();
    for stream in listener.incoming().flatten() {
        let mut s = stream;
        let mut first = String::new();
        let mut rd = BufReader::new(&s);
        let _ = rd.read_line(&mut first);
        // Cabeceras y cuerpo (para responder a POST sin cortar la conexión).
        let mut len = 0usize;
        loop {
            let mut h = String::new();
            if rd.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                break;
            }
            if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0u8; len];
        let _ = std::io::Read::read_exact(&mut rd, &mut body);
        let loaded = start.elapsed() >= Duration::from_millis(load_ms);
        let (code, body) = match (first.split_whitespace().nth(1).unwrap_or(""), loaded) {
            ("/health", false) => (
                "503 Service Unavailable",
                r#"{"error":{"code":503,"message":"Loading model","type":"unavailable_error"}}"#
                    .to_string(),
            ),
            ("/health", true) => ("200 OK", r#"{"status":"ok"}"#.to_string()),
            ("/props", _) => (
                "200 OK",
                r#"{"default_generation_settings":{"n_ctx":8192},"total_slots":1}"#.to_string(),
            ),
            ("/v1/chat/completions", true) => (
                "200 OK",
                format!(
                    r#"{{"choices":[{{"message":{{"content":"hola desde {port}"}}}}],"echo":{}}}"#,
                    String::from_utf8_lossy(&body)
                ),
            ),
            _ => ("404 Not Found", "{}".to_string()),
        };
        let _ = write!(
            s,
            "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }
}
