//! `llmcc`: CLI de Local LLM Control Center.
//!
//! ```text
//! llmcc hardware                         # qué tiene este PC
//! llmcc inspect modelo.gguf              # metadatos del modelo
//! llmcc simulate modelo.gguf --ctx 16384 # ¿cabe? ¿cuántas capas en GPU?
//! llmcc run modelo.gguf --server C:\llama\llama-server.exe
//! llmcc library scan                     # busca modelos en las carpetas
//! llmcc library list                     # lo que hay en la biblioteca
//! llmcc engines list                     # versiones de llama.cpp instaladas
//! llmcc engines available                # paquete recomendado de la última build
//! llmcc check --port 18500               # quién ocupa la GPU y el puerto
//! llmcc hf search qwen3                  # repos GGUF en Hugging Face
//! llmcc hf files org/repo-GGUF           # cuantizaciones y veredicto en este PC
//! llmcc hf download org/repo-GGUF Q4_K_M # descarga verificada a la biblioteca
//! ```

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use llmcc_core::engine::{self, Engine, LaunchConfig};
use llmcc_core::estimate::{
    self, Assumptions, Confidence, EstimateParams, GIB, GpuLayers, MIB, Split, Verdict,
};
use llmcc_core::ggml::CacheType;
use llmcc_core::params::{self, Catalog, Options};
use llmcc_core::{
    HardwareReport, ModelInfo, advise, calibrate, detect_hardware, read_model, rules,
};

/// Supuestos del backend con la calibración de este PC (si la hay y está activada).
fn assumptions(backend: llmcc_core::hardware::Backend) -> Assumptions {
    let store = llmcc_core::Store::open_default().ok();
    calibrate::assumptions_for(store.as_ref(), backend).0
}

#[derive(Parser)]
#[command(name = "llmcc", version, about = "Local LLM Control Center")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Analiza CPU, RAM, GPU (VRAM dedicada y compartida) y discos.
    Hardware {
        #[arg(long)]
        json: bool,
    },
    /// Muestra los metadatos de un GGUF sin cargarlo.
    Inspect {
        model: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Estima RAM/VRAM y dice si cabe en este equipo.
    Simulate {
        model: PathBuf,
        #[command(flatten)]
        p: SimArgs,
        #[arg(long)]
        json: bool,
        /// Por qué esta cifra: origen y rango de cada parte (consulta a
        /// llama.cpp con llama-fit-params si encuentra el motor) y cómo reducirla.
        #[arg(long)]
        explain: bool,
        /// llama-server cuyo llama-fit-params se usa con --explain.
        #[arg(long)]
        server: Option<PathBuf>,
    },
    /// Escenarios (priorizar GPU, equilibrio, RAM/CPU, contexto reducido, agente)
    /// y contexto máximo que cabe por tipo de KV.
    Scenarios {
        model: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Lanza llama-server con la configuración estimada y lo supervisa.
    Run {
        model: PathBuf,
        #[command(flatten)]
        p: SimArgs,
        /// Ruta a llama-server (por defecto: $LLMCC_LLAMA_SERVER o el PATH).
        #[arg(long)]
        server: Option<PathBuf>,
        #[arg(long, default_value_t = 8080)]
        port: u16,
    },
    /// Catálogo de parámetros del llama-server instalado (sale de su `--help`).
    Params {
        /// Filtra por texto en el flag o la descripción.
        search: Option<String>,
        /// Ruta a llama-server (por defecto: el último usado por LLMCC o el PATH).
        #[arg(long)]
        server: Option<PathBuf>,
        /// Incluye los que gestiona LLMCC, los excluidos y los retirados.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Versiones de llama.cpp: instaladas, disponibles e instalación.
    Engines {
        #[command(subcommand)]
        cmd: EngCmd,
    },
    /// Prueba de velocidad contra un llama-server en marcha (prefill y generación).
    Bench {
        #[arg(long, default_value_t = 8080)]
        port: u16,
        #[arg(long)]
        json: bool,
    },
    /// Precisión del estimador en este PC y ajuste automático de la sobrecarga.
    Calibration {
        /// Activa el ajuste automático.
        #[arg(long, conflicts_with = "off")]
        on: bool,
        /// Desactiva el ajuste automático (se usan los supuestos por defecto).
        #[arg(long)]
        off: bool,
        /// Vuelve a estimar las ejecuciones medidas con el estimador actual y
        /// compara con lo que se estimó entonces y con lo medido.
        #[arg(long)]
        recheck: bool,
        #[arg(long)]
        json: bool,
    },
    /// Benchmarks guardados desde la app.
    Benchmarks {
        #[arg(long)]
        json: bool,
    },
    /// Malla de reglas: con un modelo (o --all, toda la biblioteca) comprueba que la
    /// configuración es la que llama.cpp usará de verdad (capas, KV, contexto, MoE,
    /// plantilla, coherencia simulado/lanzado). Sin modelo: procesos en la GPU,
    /// otros llama-server y el puerto.
    Check {
        model: Option<PathBuf>,
        /// Todos los modelos de la biblioteca, con la configuración por defecto y sus perfiles.
        #[arg(long)]
        all: bool,
        /// No pregunta a llama-fit-params (en seco).
        #[arg(long)]
        no_fit: bool,
        /// Además, una carga real corta de cada modelo que quepa (de uno en uno).
        #[arg(long)]
        load: bool,
        /// Solo carga modelos de hasta este tamaño (GiB).
        #[arg(long, default_value_t = 16.0)]
        max_load_gib: f64,
        #[arg(long)]
        server: Option<PathBuf>,
        #[arg(long, default_value_t = 8080)]
        port: u16,
        /// Guarda el informe en Markdown (y el JSON al lado).
        #[arg(long)]
        report: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Hugging Face: buscar, ver cuantizaciones con su veredicto y descargar.
    Hf {
        #[command(subcommand)]
        cmd: HfCmd,
    },
    /// Diagnóstico: comprueba motor, drivers, disco, VRAM ocupada y puerto; con
    /// --log explica por qué falló llama-server.
    Diagnose {
        /// Registro de llama-server a explicar.
        #[arg(long)]
        log: Option<PathBuf>,
        #[arg(long)]
        server: Option<PathBuf>,
        /// Modelo (para el disco y para comparar el contexto con el de entrenamiento).
        #[arg(long)]
        model: Option<PathBuf>,
        /// Contexto que se pidió (-c) en ese lanzamiento.
        #[arg(long)]
        ctx: Option<u64>,
        #[arg(long)]
        port: Option<u16>,
        /// Saca el informe para copiar (sin rutas privadas ni tokens).
        #[arg(long)]
        report: bool,
        #[arg(long)]
        json: bool,
    },
    /// Focus (Soft, Deep, Maximum): liberar memoria con tu permiso y restaurarlo todo.
    Focus {
        #[command(subcommand)]
        cmd: FocusCmd,
    },
    /// Perfiles: plantillas por tarea, exportar e importar (YAML o JSON).
    Profile {
        #[command(subcommand)]
        cmd: ProfileCmd,
    },
    /// Biblioteca local de modelos (base de datos en la carpeta de datos de LLMCC).
    Library {
        #[command(subcommand)]
        cmd: LibCmd,
    },
    /// Enviar a Hermes: añade modelos de la biblioteca al router de Hermes y a su
    /// selector de modelos (con copia, diff y deshacer).
    Hermes {
        #[command(subcommand)]
        cmd: HermesCmd,
        #[command(flatten)]
        loc: HermesLoc,
    },
    /// Chat agéntico: prueba de tool calling, preguntas y coste de las tools.
    Agent {
        #[command(subcommand)]
        cmd: AgentCmd,
    },
}

#[derive(Subcommand)]
enum FocusCmd {
    /// Aplicaciones abiertas por RAM liberable (solo lee). Con --model, qué
    /// pasaría con el veredicto al cerrarlas.
    Preview {
        /// Muestra también las protegidas.
        #[arg(long)]
        all: bool,
        /// Modelo para calcular el efecto de cerrar cada aplicación.
        #[arg(long)]
        model: Option<PathBuf>,
        #[command(flatten)]
        p: SimArgs,
        #[arg(long)]
        json: bool,
    },
    /// Pide el cierre (WM_CLOSE) de las aplicaciones indicadas, o de las que
    /// tienen la regla «cerrar», y espera. Nunca cierra las protegidas.
    Activate {
        /// Aplicación por ejecutable (p. ej. chrome.exe); se puede repetir.
        #[arg(long = "app")]
        apps: Vec<String>,
        /// Proceso concreto; se puede repetir.
        #[arg(long = "pid")]
        pids: Vec<u32>,
        /// Segundos de espera a que se cierren.
        #[arg(long, default_value_t = 10)]
        wait: u64,
        /// Pone el plan de energía de alto rendimiento (se restaura con `restore`).
        #[arg(long)]
        power: bool,
        /// Sube la prioridad de este llama-server (debe ser el de LLMCC).
        #[arg(long)]
        raise_pid: Option<u32>,
        /// Nivel: soft (cerrar apps), deep (además servicios autorizados,
        /// prioridad y afinidad) o maximum (además prioridad alta, plan de
        /// máximo rendimiento y aviso de procesos que usan la GPU).
        #[arg(long, default_value = "soft")]
        level: String,
        /// Afinidad de --raise-pid en deep/maximum: `reserve-first` (deja el
        /// primer núcleo al sistema) o una máscara hexadecimal (0xFFFC).
        #[arg(long)]
        affinity: Option<String>,
        /// Servicio autorizado a parar (deep/maximum); se puede repetir. Sin
        /// ninguno, se paran todos los autorizados.
        #[arg(long = "service")]
        services: Vec<String>,
        /// Cierra también las aplicaciones que LLMCC recomienda cerrar en este nivel
        /// (navegadores, chat, launchers…; nunca las de regla «mantener»).
        #[arg(long)]
        recommended: bool,
        /// En maximum, no cambia los efectos visuales.
        #[arg(long)]
        no_visual: bool,
        /// Termina lo que siga abierto tras la espera (pide confirmación).
        #[arg(long)]
        terminate: bool,
        /// Confirma la terminación sin preguntar.
        #[arg(long, requires = "terminate")]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    /// Reabre lo que cerró Focus, arranca los servicios que paró y restaura
    /// plan de energía, prioridad y afinidad.
    Restore {
        #[arg(long)]
        json: bool,
    },
    /// Servicios que se pueden autorizar para Deep/Maximum (los del sistema no salen).
    Services {
        #[arg(long)]
        json: bool,
    },
    /// Autoriza un servicio de usuario a pararse con Deep/Maximum Focus.
    Authorize { name: String },
    /// Retira la autorización de un servicio.
    Deauthorize { name: String },
    /// Procesos que usan la GPU ahora mismo.
    Gpu,
    /// Regla para una aplicación: close, keep, ask o clear.
    Rule { app: String, action: String },
    /// Reglas guardadas.
    Rules,
    /// Registro de Focus.
    Log {
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
}

#[derive(Subcommand)]
enum HfCmd {
    /// Busca repos con GGUF, ordenados por descargas.
    Search {
        query: String,
        #[arg(long, default_value_t = 15)]
        limit: u32,
    },
    /// Cuantizaciones de un repo; con --check lee sus cabeceras y da el veredicto.
    Files {
        repo: String,
        #[arg(long)]
        check: bool,
        #[arg(long, default_value_t = 8192)]
        ctx: u64,
    },
    /// Compara las cuantizaciones de un repo: tamaño, memoria, contexto máximo y calidad.
    Compare {
        repo: String,
        #[arg(long, default_value_t = 8192)]
        ctx: u64,
        #[arg(long)]
        json: bool,
    },
    /// Descarga una cuantización (todas sus partes), verificada y reanudable.
    Download { repo: String, quant: String },
}

#[derive(Subcommand)]
enum EngCmd {
    /// Instalaciones encontradas en el equipo.
    List,
    /// Paquete oficial más reciente para el backend recomendado (o el indicado).
    Available {
        #[arg(long)]
        backend: Option<String>,
    },
    /// Descarga e instala la última build en la carpeta de LLMCC.
    Install {
        #[arg(long)]
        backend: Option<String>,
    },
}

#[derive(Subcommand)]
enum ProfileCmd {
    /// Perfiles guardados de un modelo (o de todos).
    List {
        /// Modelo: id, ruta o parte del nombre.
        model: Option<String>,
    },
    /// Plantillas de tarea (Chat, Programación, Escritura, Razonamiento, Agente,
    /// Visión) adaptadas al modelo y a este PC.
    Tasks {
        model: String,
        /// Guarda la plantilla como perfil del modelo (chat, code, writing, reasoning, agent, vision).
        #[arg(long)]
        save: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Exporta un perfil a YAML (o JSON si el archivo acaba en .json).
    Export {
        /// Modelo: id, ruta o parte del nombre.
        model: String,
        /// Nombre del perfil.
        profile: String,
        /// Archivo de salida (por defecto, la salida estándar).
        #[arg(long, short)]
        out: Option<PathBuf>,
        /// Incluye el último benchmark guardado del modelo.
        #[arg(long)]
        with_benchmark: bool,
        /// Calcula el SHA-256 del modelo (tarda en modelos grandes).
        #[arg(long)]
        sha256: bool,
        /// Incluye rutas completas y secretos (no lo compartas).
        #[arg(long)]
        include_private: bool,
    },
    /// Valida un perfil, muestra los cambios y lo adapta a este PC. Con --apply lo guarda.
    Import {
        file: PathBuf,
        /// Modelo de la biblioteca al que aplicarlo (por defecto, el del perfil).
        #[arg(long)]
        model: Option<String>,
        /// Nombre con el que guardarlo (por defecto, el del perfil).
        #[arg(long)]
        name: Option<String>,
        /// Guarda el perfil adaptado.
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Subcommand)]
enum LibCmd {
    /// Busca .gguf en las carpetas configuradas (o en las indicadas).
    Scan {
        /// Carpetas a recorrer en lugar de las configuradas.
        dirs: Vec<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Lista los modelos registrados.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Muestra o cambia las carpetas de modelos.
    Dirs {
        /// Nuevas carpetas (sustituyen a las actuales).
        set: Vec<PathBuf>,
        /// Vuelve a las carpetas por defecto.
        #[arg(long)]
        reset: bool,
    },
}

#[derive(Args, Clone)]
struct SimArgs {
    /// Tamaño de contexto (0 = el de entrenamiento del modelo).
    #[arg(long, default_value_t = 8192)]
    ctx: u64,
    /// Capas en GPU: auto, all o un número.
    #[arg(long, default_value = "auto")]
    ngl: String,
    #[arg(long, default_value = "f16")]
    ctk: CacheType,
    #[arg(long, default_value = "f16")]
    ctv: CacheType,
    #[arg(long, default_value_t = 512)]
    ubatch: u64,
    #[arg(long, default_value_t = 2048)]
    batch: u64,
    /// Desactiva Flash Attention en la estimación.
    #[arg(long)]
    no_fa: bool,
    /// Deja en CPU los expertos MoE de las N primeras capas.
    #[arg(long, default_value_t = 0)]
    ncmoe: u32,
    #[arg(long, default_value_t = 1)]
    parallel: u64,
    /// Cargar con mmap (por defecto LLMCC usa --load-mode none: en Windows
    /// mmap deja el archivo entero en RAM aunque esté en la GPU).
    #[arg(long)]
    mmap: bool,
    /// Opción avanzada de llama-server, repetible: `--set temp=0.7`, `--set no-warmup`
    /// (ver `llmcc params`).
    #[arg(long = "set", value_name = "FLAG[=VALOR]")]
    set: Vec<String>,
}

impl SimArgs {
    fn params(&self) -> Result<EstimateParams> {
        let gpu_layers = match self.ngl.as_str() {
            "auto" => GpuLayers::Auto,
            "all" => GpuLayers::All,
            n => GpuLayers::Count(n.parse().context("--ngl debe ser auto, all o un número")?),
        };
        Ok(EstimateParams {
            n_ctx: self.ctx,
            gpu_layers,
            cache_type_k: self.ctk,
            cache_type_v: self.ctv,
            n_batch: self.batch,
            n_ubatch: self.ubatch,
            flash_attn: !self.no_fa,
            n_parallel: self.parallel,
            n_cpu_moe: self.ncmoe,
            swa_full: false,
            kv_offload: true,
            mmap: self.mmap,
        })
    }

    fn options(&self) -> Options {
        parse_sets(&self.set)
    }
}

/// `temp=0.7` → (`--temp`, `0.7`); `no-warmup` → (`--no-warmup`, ``).
fn parse_sets(sets: &[String]) -> Options {
    sets.iter()
        .map(|s| {
            let (k, v) = s.split_once('=').unwrap_or((s, ""));
            let k = k.trim();
            let k = if k.starts_with('-') {
                k.to_string()
            } else {
                format!("--{k}")
            };
            (k, v.trim().to_string())
        })
        .collect()
}

/// llama-server a usar: el indicado, el que usó LLMCC por última vez o el del PATH.
#[allow(clippy::too_many_arguments)]
fn diagnose_cmd(
    log: Option<PathBuf>,
    server: Option<PathBuf>,
    model: Option<PathBuf>,
    ctx: Option<u64>,
    port: Option<u16>,
    report: bool,
    json: bool,
) -> Result<()> {
    use llmcc_core::diagnose::{self, Status};
    let checks = diagnose::checks(&diagnose::CheckInput {
        server: server_bin(server).ok(),
        model: model.clone(),
        port,
        managed_pid: None,
    });
    let mut lines = Vec::new();
    let mut findings = Vec::new();
    if let Some(path) = &log {
        let bytes =
            std::fs::read(path).with_context(|| format!("no se pudo leer {}", path.display()))?;
        let tail = &bytes[bytes.len().saturating_sub(2 << 20)..];
        lines = String::from_utf8_lossy(tail)
            .lines()
            .map(String::from)
            .collect();
        let info = model.as_deref().and_then(|m| read_model(m).ok());
        let lctx = diagnose::LoadContext {
            n_ctx: ctx,
            n_ctx_train: info.as_ref().and_then(|m| m.context_length),
            has_chat_template: info.as_ref().map(|m| m.has_chat_template),
            port,
            ..Default::default()
        };
        findings = diagnose::analyze(&lines, &lctx);
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &serde_json::json!({ "checks": checks, "findings": findings })
            )?
        );
        return Ok(());
    }
    if report {
        let r = diagnose::Report {
            checks,
            findings,
            system: diagnose::system_summary(&detect_hardware()),
            log_tail: lines
                .iter()
                .skip(lines.len().saturating_sub(30))
                .map(|l| diagnose::redact(l))
                .collect(),
        };
        print!("{}", r.to_text());
        return Ok(());
    }
    println!("Comprobaciones");
    for c in &checks {
        let st = match c.status {
            Status::Ok => "  OK ",
            Status::Warn => "AVISO",
            Status::Fail => "FALLO",
            Status::Skip => "  -  ",
        };
        println!("  [{st}] {:<26} {}", c.label, c.detail);
        if let Some(f) = &c.fix {
            println!("          → {f}");
        }
    }
    if log.is_some() {
        println!();
        if findings.is_empty() {
            println!("El registro no muestra ningún fallo conocido.");
        }
        for f in &findings {
            println!(
                "{} {}",
                if f.severity == diagnose::Severity::Error {
                    "✗"
                } else {
                    "!"
                },
                f.title
            );
            println!("  {}", f.explanation);
            if let Some(e) = &f.evidence {
                println!("  Registro: {e}");
            }
            for x in &f.fixes {
                println!("  · {x}");
            }
        }
    }
    Ok(())
}

fn server_bin(server: Option<PathBuf>) -> Result<PathBuf> {
    server
        .or_else(|| {
            llmcc_core::Store::open_default()
                .ok()?
                .setting::<PathBuf>(llmcc_core::store::keys::SERVER_PATH)
                .ok()
                .flatten()
                .filter(|p| p.is_file())
        })
        .or_else(|| {
            llmcc_core::installs::candidates(&[])
                .into_iter()
                .find(|(p, src)| *src == "llmcc" && p.is_file())
                .map(|(p, _)| p)
        })
        .or_else(engine::find_server_binary)
        .context("no encuentro llama-server: usa --server o define LLMCC_LLAMA_SERVER")
}

async fn catalog(bin: &std::path::Path) -> Result<Catalog> {
    let store = llmcc_core::Store::open_default()
        .ok()
        .map(std::sync::Mutex::new);
    Ok(params::load_catalog(bin, store.as_ref()).await?)
}

/// Escribe los avisos de validación; devuelve `true` si hay errores.
fn print_issues(issues: &[params::Issue]) -> bool {
    for i in issues {
        let tag = match i.level {
            params::Level::Error => "error",
            params::Level::Warning => "aviso",
            params::Level::Info => "nota",
        };
        println!("  {tag}: {}", i.message);
    }
    params::has_errors(issues)
}

fn gib(b: u64) -> String {
    format!("{:.2} GiB", b as f64 / GIB as f64)
}

fn print_hardware(h: &HardwareReport) {
    println!("Sistema   {}", h.os);
    println!(
        "CPU       {} · {} núcleos / {} hilos · {}",
        h.cpu.brand,
        h.cpu.physical_cores.map_or("?".into(), |n| n.to_string()),
        h.cpu.logical_cores,
        h.cpu.features.join(" ")
    );
    println!(
        "RAM       {} total · {} disponible",
        gib(h.memory.total),
        gib(h.memory.available)
    );
    if h.gpus.is_empty() {
        println!("GPU       ninguna detectada");
    }
    for (i, g) in h.gpus.iter().enumerate() {
        println!(
            "GPU {i}     {}{} · VRAM dedicada {} (libre {}) · compartida {} [{}]",
            g.name,
            if g.integrated { " (integrada)" } else { "" },
            gib(g.dedicated_vram),
            g.dedicated_available().map_or("?".into(), gib),
            gib(g.shared_memory),
            g.source
        );
    }
    for d in &h.disks {
        println!(
            "Disco     {} · {} libres de {}",
            d.mount_point,
            gib(d.available),
            gib(d.total)
        );
    }
    println!(
        "Backend   {:?}: {}",
        h.recommended_backend, h.backend_reason
    );
    for w in &h.warnings {
        println!("Aviso     {w}");
    }
}

fn print_model(m: &ModelInfo) {
    println!(
        "Modelo        {}",
        m.name.as_deref().unwrap_or("(sin nombre)")
    );
    println!(
        "Arquitectura  {} · {:.2} B parámetros · {}",
        m.architecture,
        m.n_params as f64 / 1e9,
        m.quantization.as_deref().unwrap_or("cuantización ?")
    );
    println!(
        "Archivo       {} en {} parte(s)",
        gib(m.file_size_bytes),
        m.files.len()
    );
    println!(
        "Capas         {} · embd {} · heads {} · KV heads {}",
        m.n_layer,
        m.n_embd,
        m.n_head.first().copied().unwrap_or(0),
        m.n_head_kv.iter().max().copied().unwrap_or(0)
    );
    println!(
        "Contexto      {} (entrenamiento)",
        m.context_length.map_or("?".into(), |c| c.to_string())
    );
    if m.is_moe() {
        println!(
            "MoE           {} expertos, {} activos",
            m.expert_count.unwrap_or(0),
            m.expert_used_count.unwrap_or(0)
        );
    }
    if let Some(w) = m.sliding_window {
        println!("SWA           ventana {w}");
    }
    if m.recurrent_layers.is_some() {
        let (attn, rec) = m.layer_kinds();
        println!("Híbrido       {attn} capas de atención, {rec} recurrentes");
    }
    if m.nextn_layers > 0 {
        println!(
            "MTP           {} capa(s) NextN (no se cargan sin decodificación especulativa)",
            m.nextn_layers
        );
    }
    println!(
        "Plantilla     {}",
        if m.has_chat_template {
            "sí"
        } else {
            "no (el chat puede fallar)"
        }
    );
    for w in &m.warnings {
        println!("Aviso         {w}");
    }
}

fn verdict_label(v: Verdict) -> &'static str {
    match v {
        Verdict::Comfortable => "CABE CÓMODAMENTE",
        Verdict::Tight => "CABE JUSTO",
        Verdict::NeedsFocus => "NECESITA LIBERAR RAM",
        Verdict::VramOverflow => "NO CABE EN VRAM",
        Verdict::NotRecommended => "NO RECOMENDABLE",
    }
}

fn row(name: &str, s: &Split) {
    println!("  {name:<12} {:>12} {:>12}", gib(s.ram), gib(s.vram));
}

fn ctx_k(c: u64) -> String {
    if c.is_multiple_of(1024) {
        format!("{}K", c / 1024)
    } else {
        c.to_string()
    }
}

fn scenarios(model: &std::path::Path, json: bool) -> Result<()> {
    let m = read_model(model)?;
    let hw = detect_hardware();
    let budget = hw.budget(None);
    let a = assumptions(hw.recommended_backend);
    let list = llmcc_core::scenarios::scenarios(&m, &EstimateParams::default(), &budget, &a);
    let row = llmcc_core::scenarios::compare_quant(
        m.quantization.as_deref().unwrap_or("?"),
        m.file_size_bytes,
        &m,
        &EstimateParams::default(),
        &budget,
        &a,
    );
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &serde_json::json!({ "scenarios": list, "max_context": row })
            )?
        );
        return Ok(());
    }
    for s in &list {
        println!(
            "{} {} — {:?}, {:?}",
            if s.feasible { "✓" } else { "✗" },
            s.name,
            s.assessment.verdict,
            s.speed
        );
        println!("  {}", s.summary);
        println!(
            "  ctx {} · -ngl {}/{} · KV {} · n-cpu-moe {} · VRAM {} · RAM {}",
            ctx_k(s.params.n_ctx),
            s.estimate.gpu_layers,
            m.n_layer + 1,
            s.params.cache_type_k.as_arg(),
            s.params.n_cpu_moe,
            gib(s.estimate.total.vram),
            gib(s.estimate.total.ram)
        );
        for t in &s.tradeoffs {
            println!("    · {t}");
        }
    }
    let c = |v: Option<u64>| v.map(ctx_k).unwrap_or_else(|| "no cabe".into());
    println!(
        "Contexto máximo todo en GPU: KV f16 {} · q8_0 {} · q4_0 {}; repartiendo con la CPU: {}",
        c(row.max_ctx_gpu[0].ctx),
        c(row.max_ctx_gpu[1].ctx),
        c(row.max_ctx_gpu[2].ctx),
        c(row.max_ctx_any)
    );
    Ok(())
}

fn focus_cmd(cmd: FocusCmd) -> Result<()> {
    use llmcc_core::focus::{self, Action, Ctx, Options};
    let store = llmcc_core::Store::open_default().ok();
    let ctx = Ctx::current(None);
    let allow = focus::test_allowlist();
    let mib = |b: u64| format!("{:.0} MiB", b as f64 / (1u64 << 20) as f64);
    let print_report = |r: &focus::Report| {
        for l in &r.log {
            println!("  {l}");
        }
    };
    match cmd {
        FocusCmd::Preview {
            all,
            model,
            p,
            json,
        } => {
            let pv = focus::preview(store.as_ref(), &ctx);
            // Efecto en el veredicto de cerrar cada aplicación (y todas las «cerrar»).
            let impacts = match &model {
                Some(path) => {
                    let m = read_model(path)?;
                    let hw = detect_hardware();
                    let b = hw.budget(None);
                    let a = assumptions(hw.recommended_backend);
                    let params = p.params()?;
                    let per: Vec<_> = pv
                        .apps
                        .iter()
                        .map(|g| focus::impact(&m, &params, &b, &a, g.freeable_ram, g.vram))
                        .collect();
                    let close: Vec<_> = pv
                        .apps
                        .iter()
                        .filter(|g| g.action == Action::Close)
                        .collect();
                    let total = focus::impact(
                        &m,
                        &params,
                        &b,
                        &a,
                        close.iter().map(|g| g.freeable_ram).sum(),
                        close.iter().map(|g| g.vram).sum(),
                    );
                    Some((per, total, close.len()))
                }
                None => None,
            };
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "preview": pv,
                        "impacts": impacts.as_ref().map(|(p, _, _)| p),
                        "close_rules_impact": impacts.as_ref().map(|(_, t, _)| t),
                    }))?
                );
                return Ok(());
            }
            if let Some(t) = &pv.test_pids {
                println!("MODO PRUEBA: solo se actuará sobre los PID {t:?}");
            }
            println!(
                "{:<28} {:>5} {:>10} {:>10} {:>9} {:>4}  {:<9} ruta",
                "aplicación", "proc", "liberable", "privada", "VRAM", "vent", "acción"
            );
            for (i, g) in pv.apps.iter().enumerate() {
                let act = match g.action {
                    Action::Close => "cerrar",
                    Action::Keep => "mantener",
                    Action::Ask => "preguntar",
                };
                println!(
                    "{:<28} {:>5} {:>10} {:>10} {:>9} {:>4}  {:<9} {}",
                    g.name,
                    g.pids.len(),
                    mib(g.freeable_ram),
                    mib(g.private),
                    mib(g.vram),
                    if g.windows > 0 { "sí" } else { "no" },
                    act,
                    focus::display_path(g.exe.as_deref())
                );
                if let Some(a) = &g.advice {
                    let when = [
                        focus::Level::Soft,
                        focus::Level::Deep,
                        focus::Level::Maximum,
                    ]
                    .into_iter()
                    .find(|&l| focus::preselected(g, l))
                    .map(|l| format!("se marca desde {}", l.label()))
                    .unwrap_or_else(|| "no se marca".into());
                    println!(
                        "{:<28} {} · {}{}: {}",
                        "",
                        a.category,
                        when,
                        if g.unsaved {
                            " (parece tener algo sin guardar)"
                        } else {
                            ""
                        },
                        a.reason
                    );
                }
                if let Some((per, _, _)) = &impacts
                    && per[i].changes()
                {
                    println!(
                        "{:<28} si la cierras: {} → {}",
                        "",
                        focus::verdict_label(per[i].before.verdict),
                        focus::verdict_label(per[i].after.verdict)
                    );
                }
            }
            if all {
                println!("\nProtegidas (no se tocan):");
                for g in &pv.protected {
                    println!(
                        "  {:<28} {:<26} {:>10}  {}",
                        g.name,
                        g.protected_label.as_deref().unwrap_or(""),
                        mib(g.ws),
                        focus::display_path(g.exe.as_deref())
                    );
                }
            } else {
                println!(
                    "\n{} aplicaciones protegidas y {} procesos de servicio no se muestran (--all).",
                    pv.protected.len(),
                    pv.services
                );
            }
            if let Some((_, total, n)) = &impacts {
                println!(
                    "Cerrando las {n} con regla «cerrar»: {} → {}",
                    focus::verdict_label(total.before.verdict),
                    focus::verdict_label(total.after.verdict)
                );
            }
            let vis: Vec<&llmcc_core::tweaks::PlanItem> =
                pv.visual_plan.iter().filter(|x| x.changes).collect();
            if !vis.is_empty() {
                println!(
                    "
Maximum además pondría al mínimo {} efecto(s) visual(es):",
                    vis.len()
                );
                for v in vis {
                    println!(
                        "  {:<44} {} → {}",
                        v.label,
                        v.current.label(),
                        v.target.label()
                    );
                }
            }
            if !pv.elevated {
                println!(
                    "
LLMCC no corre como administrador: {}",
                    pv.needs_admin.join(" ")
                );
            }
            if let Some(s) = &pv.session {
                println!(
                    "Hay una sesión de Focus activa ({} cerradas): `llmcc focus restore` para deshacerla.",
                    s.closed.len()
                );
            }
        }
        FocusCmd::Activate {
            apps,
            pids,
            wait,
            power,
            raise_pid,
            level,
            affinity,
            services,
            recommended,
            no_visual,
            terminate,
            yes,
            json,
        } => {
            let level = focus::Level::parse(&level).context("nivel: soft, deep o maximum")?;
            let pv = focus::preview(store.as_ref(), &ctx);
            let mut targets: Vec<u32> = pids;
            let wanted: Vec<String> = apps.iter().map(|a| a.to_ascii_lowercase()).collect();
            for g in &pv.apps {
                let named = wanted
                    .iter()
                    .any(|w| *w == g.key || *w == g.name.to_ascii_lowercase());
                if named
                    || (wanted.is_empty() && targets.is_empty() && g.action == Action::Close)
                    || (recommended && focus::preselected(g, level))
                {
                    targets.extend(&g.pids);
                }
            }
            for w in &wanted {
                if let Some(g) = pv.protected.iter().find(|g| g.key == *w) {
                    println!(
                        "{} está protegida ({}): no se toca.",
                        g.name,
                        g.protected_label.as_deref().unwrap_or("")
                    );
                }
            }
            if targets.is_empty() && !power && raise_pid.is_none() && level == focus::Level::Soft {
                println!("Nada que cerrar: indica --app/--pid o guarda reglas «cerrar».");
                return Ok(());
            }
            let affinity = match affinity.as_deref() {
                None => None,
                Some("reserve-first") => {
                    let pid = raise_pid.context("--affinity necesita --raise-pid")?;
                    Some(focus::reserve_first_core_for(pid).map_err(|e| anyhow::anyhow!(e))?)
                }
                Some(x) => Some(
                    u64::from_str_radix(x.trim_start_matches("0x"), 16)
                        .context("máscara hexadecimal no válida")?,
                ),
            };
            let opts = Options {
                wait_secs: wait,
                power,
                raise_pid,
                level,
                affinity,
                services: (!services.is_empty()).then_some(services),
                origin: "cli".into(),
                visual: no_visual.then_some(false),
            };
            let r = focus::activate(store.as_ref(), &ctx, &targets, &opts, allow.as_ref());
            let mut t = None;
            if terminate && !r.remaining.is_empty() {
                let list: Vec<String> = r
                    .remaining
                    .iter()
                    .map(|t| format!("{} ({})", t.name, t.pid))
                    .collect();
                let ok = yes
                    || {
                        println!(
                            "Siguen abiertos: {}. Terminarlos puede perder trabajo sin guardar. Escribe «si» para terminarlos:",
                            list.join(", ")
                        );
                        let mut line = String::new();
                        std::io::stdin().read_line(&mut line)?;
                        matches!(line.trim().to_lowercase().as_str(), "si" | "sí")
                    };
                if ok {
                    let pids: Vec<u32> = r.remaining.iter().map(|t| t.pid).collect();
                    t = Some(focus::terminate(
                        store.as_ref(),
                        &ctx,
                        &pids,
                        allow.as_ref(),
                    ));
                }
            }
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({ "activate": r, "terminate": t })
                    )?
                );
            } else {
                println!(
                    "{}: {} cerrados, {} siguen abiertos, {} no se tocan.",
                    r.level.label(),
                    r.closed.len(),
                    r.remaining.len(),
                    r.refused.len()
                );
                if level >= focus::Level::Deep {
                    println!(
                        "Servicios: {} parados, {} no.",
                        r.services_stopped.len(),
                        r.services_refused.len()
                    );
                    for g in &r.gpu_users {
                        println!(
                            "  Aviso: {} (PID {}) sigue usando {} de VRAM{}",
                            g.name,
                            g.pid,
                            mib(g.vram),
                            g.protected
                                .as_deref()
                                .map(|p| format!(" [protegido: {p}]"))
                                .unwrap_or_default()
                        );
                    }
                }
                print_report(&r);
                if let Some(t) = &t {
                    print_report(t);
                }
                println!("Para deshacerlo: llmcc focus restore");
            }
        }
        FocusCmd::Restore { json } => {
            let store = store.context("no se pudo abrir la base de datos de LLMCC")?;
            let r = focus::restore(&store);
            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                for l in &r.log {
                    println!("  {l}");
                }
                if r.session_id.is_some() {
                    println!("{}", r.warning);
                }
            }
        }
        FocusCmd::Services { json } => {
            let store = store.context("no se pudo abrir la base de datos de LLMCC")?;
            let auth: Vec<String> = store.service_auth()?.into_iter().map(|a| a.name).collect();
            let (list, hidden) =
                llmcc_core::services::candidates(&llmcc_core::services::Scm, &auth)
                    .map_err(|e| anyhow::anyhow!(e))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({ "services": list, "system_hidden": hidden })
                    )?
                );
            } else {
                for c in &list {
                    println!(
                        "{} {:<34} {:<9} {}{}",
                        if c.authorized { "[x]" } else { "[ ]" },
                        c.info.name,
                        format!("{:?}", c.info.state).to_lowercase(),
                        c.info.display,
                        c.protected
                            .as_deref()
                            .map(|p| format!("  (del sistema: {p}; no se parará)"))
                            .unwrap_or_default()
                    );
                }
                println!(
                    "{hidden} servicios del sistema no se muestran: Focus nunca los para. \
                     Autoriza con `llmcc focus authorize NOMBRE`."
                );
            }
        }
        FocusCmd::Authorize { name } => {
            let store = store.context("no se pudo abrir la base de datos de LLMCC")?;
            let scm = llmcc_core::services::Scm;
            use llmcc_core::services::ServiceControl;
            let info = scm.query(&name).map_err(|e| anyhow::anyhow!(e))?;
            if let Some(why) =
                llmcc_core::services::system_reason(&info, &llmcc_core::services::windir())
            {
                anyhow::bail!("{name} es del sistema ({why}): Focus no lo parará nunca");
            }
            let display = scm
                .list()
                .ok()
                .and_then(|l| l.into_iter().find(|s| s.name.eq_ignore_ascii_case(&name)))
                .map(|s| s.display)
                .unwrap_or_else(|| name.clone());
            store.set_service_auth(&info.name, &display, true)?;
            println!(
                "Autorizado: {display} ({}). Deep y Maximum Focus lo pararán y lo arrancarán al restaurar.",
                info.name
            );
        }
        FocusCmd::Deauthorize { name } => {
            let store = store.context("no se pudo abrir la base de datos de LLMCC")?;
            store.set_service_auth(&name, "", false)?;
            println!("{name} ya no está autorizado.");
        }
        FocusCmd::Gpu => {
            let procs = focus::sys::snapshot();
            let list = focus::gpu_users(&procs, &ctx);
            if list.is_empty() {
                println!(
                    "Ningún proceso usa más de {} de VRAM.",
                    mib(focus::GPU_USER_MIN)
                );
            }
            for g in list {
                println!(
                    "{:>7} {:<32} {:>10}{}",
                    g.pid,
                    g.name,
                    mib(g.vram),
                    g.protected
                        .map(|p| format!("  [protegido: {p}]"))
                        .unwrap_or_default()
                );
            }
        }
        FocusCmd::Rule { app, action } => {
            let store = store.context("no se pudo abrir la base de datos de LLMCC")?;
            let app = app.to_ascii_lowercase();
            let app = if app.ends_with(".exe") {
                app
            } else {
                format!("{app}.exe")
            };
            if action == "clear" {
                store.set_focus_rule(&app, None)?;
                println!("Regla de {app} borrada.");
            } else {
                let a = Action::parse(&action).context("acción: close, keep, ask o clear")?;
                store.set_focus_rule(&app, Some(a.as_str()))?;
                println!("{app}: {}", a.as_str());
            }
        }
        FocusCmd::Rules => {
            let store = store.context("no se pudo abrir la base de datos de LLMCC")?;
            let rules = store.focus_rules()?;
            if rules.is_empty() {
                println!("Sin reglas: todas las aplicaciones se preguntan.");
            }
            for (k, v) in rules {
                println!("{k:<32} {v}");
            }
        }
        FocusCmd::Log { limit } => {
            let store = store.context("no se pudo abrir la base de datos de LLMCC")?;
            for e in store.focus_logs(limit)?.into_iter().rev() {
                println!(
                    "{} [{}] {}",
                    e.ts,
                    e.session_id.map(|x| x.to_string()).unwrap_or("-".into()),
                    e.message
                );
            }
        }
    }
    Ok(())
}

/// El llama-server que usó LLMCC por última vez, o el del PATH.
fn stored_server() -> Option<PathBuf> {
    llmcc_core::Store::open_default()
        .ok()
        .and_then(|s| {
            s.setting::<PathBuf>(llmcc_core::store::keys::SERVER_PATH)
                .ok()
                .flatten()
        })
        .filter(|p| p.is_file())
        .or_else(engine::find_server_binary)
}

/// Antes/después: lo que se estimó al lanzar, lo que estima ahora y lo medido.
fn recheck_runs(json: bool) -> Result<()> {
    use llmcc_core::engine::MeasuredMemory;
    use llmcc_core::estimate::{self, Estimate, EstimateParams, GpuLayers};
    let store = llmcc_core::Store::open_default()?;
    let hw = detect_hardware();
    let budget = hw.budget(None);
    let (a, _) = calibrate::assumptions_for(Some(&store), hw.recommended_backend);
    let mut rows = Vec::new();
    for r in store.runs(None, 500)? {
        let (Some(est), Some(meas)) = (&r.estimate, &r.measured) else {
            continue;
        };
        let Ok(old) = serde_json::from_value::<Estimate>(est.clone()) else {
            continue;
        };
        let Ok(m) = serde_json::from_value::<MeasuredMemory>(meas.clone()) else {
            continue;
        };
        let Ok(mut p) = serde_json::from_value::<EstimateParams>(r.params.clone()) else {
            continue;
        };
        let Ok(info) = read_model(&r.model_path) else {
            continue;
        };
        p.gpu_layers = GpuLayers::Count(old.gpu_layers);
        let new = estimate::estimate(&info, &p, &budget, &a);
        let before = advise::run_error(&old, &m, r.proc_vram);
        let after = advise::run_error(&new, &m, r.proc_vram);
        let comp = |e: &advise::RunError, id: &str| {
            e.components
                .iter()
                .find(|c| c.id == id)
                .map(|c| (c.estimated, c.measured))
        };
        rows.push(serde_json::json!({
            "run": r.id,
            "model": r.model_path.file_name().map(|n| n.to_string_lossy().to_string()),
            "complete": !before.incomplete,
            "partial": old.gpu_layers <= old.n_layer || p.n_cpu_moe > 0,
            "measured_vram": r.proc_vram,
            "before_total": before.estimated_total,
            "after_total": after.estimated_total,
            "compute_before": comp(&before, "compute").map(|c| c.0),
            "compute_after": comp(&after, "compute").map(|c| c.0),
            "compute_measured": comp(&after, "compute").map(|c| c.1),
        }));
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    let mib = |v: &serde_json::Value| {
        v.as_u64()
            .map(|b| format!("{}", b >> 20))
            .unwrap_or("—".into())
    };
    let pct = |e: &serde_json::Value, m: &serde_json::Value| match (e.as_u64(), m.as_u64()) {
        (Some(e), Some(m)) if m > 0 => {
            format!("{:+.1} %", (e as f64 - m as f64) / m as f64 * 100.0)
        }
        _ => "—".into(),
    };
    println!(
        "{:>4}  {:<44} {:>9} {:>9} {:>9} {:>9} {:>9}  notas",
        "run", "modelo", "medido", "antes", "error", "ahora", "error"
    );
    for r in &rows {
        let note = match (r["complete"].as_bool(), r["partial"].as_bool()) {
            (Some(false), _) => "incompleta (cortada)",
            (_, Some(true)) => "descarga parcial",
            _ => "",
        };
        println!(
            "{:>4}  {:<44} {:>9} {:>9} {:>9} {:>9} {:>9}  {}  cómputo {}→{} (medido {}) MiB",
            r["run"],
            r["model"]
                .as_str()
                .unwrap_or("?")
                .chars()
                .take(44)
                .collect::<String>(),
            mib(&r["measured_vram"]),
            mib(&r["before_total"]),
            pct(&r["before_total"], &r["measured_vram"]),
            mib(&r["after_total"]),
            pct(&r["after_total"], &r["measured_vram"]),
            note,
            mib(&r["compute_before"]),
            mib(&r["compute_after"]),
            mib(&r["compute_measured"]),
        );
    }
    Ok(())
}

fn simulate(
    model: &std::path::Path,
    a: &SimArgs,
    json: bool,
    explain: Option<Option<PathBuf>>,
) -> Result<()> {
    let m = read_model(model)?;
    if m.is_projector() {
        bail!(
            "{} es un proyector de visión (mmproj), no un modelo: simula el modelo y añade este archivo con --mmproj",
            model.display()
        );
    }
    let hw = detect_hardware();
    let budget = hw.budget(None);
    let store = llmcc_core::Store::open_default().ok();
    let (assume, cal) = calibrate::assumptions_for(store.as_ref(), hw.recommended_backend);
    let p = a.params()?;
    let e = estimate::estimate(&m, &p, &budget, &assume);
    let s = estimate::assess(&m, &p, &e, &budget, &assume);
    let explained = explain.map(|server| {
        let fit = server
            .as_deref()
            .and_then(|sv| advise::dry_run(sv, model, &p, m.llama_ngl(e.gpu_layers)));
        (
            advise::precision(&m, &p, &e, cal.applied.is_some(), fit),
            advise::advise(&m, &p, &budget, &assume),
        )
    });
    if json {
        let sweep = estimate::context_sweep(&m, &p, &budget, &assume);
        let mut v = serde_json::json!({
            "estimate": e, "assessment": s, "budget": budget, "assumptions": assume, "sweep": sweep
        });
        if let Some((pr, ad)) = &explained {
            v["precision"] = serde_json::to_value(pr)?;
            v["advice"] = serde_json::to_value(ad)?;
        }
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    println!(
        "{} · {} · ctx {} · -ngl {}/{}",
        m.name.as_deref().unwrap_or("modelo"),
        m.quantization.as_deref().unwrap_or("?"),
        e.n_ctx,
        e.gpu_layers,
        m.n_layer + 1
    );
    println!("  {:<12} {:>12} {:>12}", "", "RAM", "VRAM");
    row("Pesos", &e.weights);
    row("KV cache", &e.kv_cache);
    row("Cómputo*", &e.compute);
    row("Sobrecarga*", &e.overhead);
    row("TOTAL", &e.total);
    println!("  * heurístico. Confianza: {:?}", e.confidence);
    for n in &e.notes {
        println!("  nota: {n}");
    }
    println!(
        "\nEquipo: RAM libre {} de {} · VRAM libre {}",
        gib(budget.ram_available),
        gib(budget.ram_total),
        budget.vram_available.map_or("sin GPU".into(), gib)
    );
    println!("{}: {}", verdict_label(s.verdict), s.summary);
    if let Some((pr, ad)) = &explained {
        let mib = |b: u64| b / estimate::MIB;
        println!(
            "
Por qué esta cifra (VRAM probable {}–{} MiB):",
            mib(pr.vram_low),
            mib(pr.vram_high)
        );
        for c in &pr.components {
            let src = match c.source {
                advise::Source::Exact => "exacto (llama.cpp)",
                advise::Source::File => "del archivo",
                advise::Source::Formula => "fórmula",
                advise::Source::Calibrated => "calibrado",
            };
            println!(
                "  {:<24} {:>7} MiB  [{:>6}–{:<6}]  {src}",
                c.label,
                mib(c.vram),
                mib(c.low),
                mib(c.high)
            );
            if let Some(n) = &c.note {
                println!("    {n}");
            }
        }
        match &pr.fit {
            Some(f) => {
                let g = f.gpu();
                println!(
                    "  llama-fit-params: pesos {} · contexto {} · cómputo {} MiB (peor caso)",
                    mib(g.model),
                    mib(g.context),
                    mib(g.compute)
                );
            }
            None => println!("  (sin llama-fit-params: usa --server con un motor que lo incluya)"),
        }
        if pr.measure {
            println!("  Recomendado medir de verdad: {}", pr.reasons.join("; "));
        }
        if !ad.is_empty() {
            println!(
                "
Cómo reducirla:"
            );
            for x in ad {
                println!(
                    "  {:>+7} MiB  {}{}  ({})",
                    -(x.saves_vram / estimate::MIB as i64),
                    x.title,
                    if x.fits { " · cabe" } else { "" },
                    x.cost
                );
            }
        }
    }

    println!("\nContextos (mismos ajustes, -ngl automático si --ngl auto):");
    for (e, s) in estimate::context_sweep(&m, &p, &budget, &assume) {
        println!(
            "  {:>7}  RAM {:>10}  VRAM {:>10}  ngl {:>3}  {}",
            e.n_ctx,
            gib(e.total.ram),
            gib(e.total.vram),
            e.gpu_layers,
            verdict_label(s.verdict)
        );
    }
    let opts = a.options();
    let issues = params::validate(
        None,
        &opts,
        &params::Context {
            params: &p,
            model: Some(&m),
            gpu: budget.vram_available.is_some(),
        },
    );
    if !issues.is_empty() {
        println!("\nConfiguración:");
        print_issues(&issues);
    }
    let mut cfg = LaunchConfig::from_params(
        PathBuf::from("llama-server"),
        model.to_path_buf(),
        8080,
        &p,
        m.llama_ngl(e.gpu_layers),
    );
    cfg.options = opts;
    println!("\nComando equivalente:\n  {}", cfg.command_line());
    if e.confidence != Confidence::High {
        println!(
            "\nEstimación de confianza {:?}: compárala con `llmcc run`.",
            e.confidence
        );
    }
    Ok(())
}

async fn run(model: PathBuf, a: SimArgs, server: Option<PathBuf>, port: u16) -> Result<()> {
    let bin = server_bin(server)?;
    let caps = engine::probe_server(&bin).await?;
    println!(
        "llama-server {}",
        caps.version.as_deref().unwrap_or("(versión desconocida)")
    );

    let m = read_model(&model)?;
    let hw = detect_hardware();
    let budget = hw.budget(None);
    let assume = assumptions(hw.recommended_backend);
    let p = a.params()?;
    let est = estimate::estimate(&m, &p, &budget, &assume);
    let verdict = estimate::assess(&m, &p, &est, &budget, &assume);
    println!("{}: {}", verdict_label(verdict.verdict), verdict.summary);
    if verdict.verdict == Verdict::NotRecommended {
        bail!("no lanzo un modelo que no cabe; ajusta --ctx, --ngl o la cuantización");
    }

    let opts = a.options();
    let cat = catalog(&bin).await?;
    let issues = params::validate(
        Some(&cat),
        &opts,
        &params::Context {
            params: &p,
            model: Some(&m),
            gpu: budget.vram_available.is_some(),
        },
    );
    if print_issues(&issues) {
        bail!("corrige la configuración antes de lanzar");
    }
    let mut cfg = LaunchConfig::from_params(bin, model, port, &p, m.llama_ngl(est.gpu_layers));
    let mut est = est;
    if advise::apply_pinned_limit(
        &mut est,
        &budget,
        hw.recommended_backend == llmcc_core::hardware::Backend::Vulkan,
    ) && caps.supports("--no-host")
    {
        cfg.extra_args.push("--no-host".into());
    }
    cfg.options = opts;
    println!("$ {}", cfg.command_line());
    let engine = Engine::start(cfg, Some(&caps)).await?;
    println!("Cargando el modelo…");
    let ready = tokio::select! {
        r = engine.wait_ready(Duration::from_secs(600)) => r,
        _ = tokio::signal::ctrl_c() => { engine.stop().await; bail!("cancelado"); }
    };
    if let Err(e) = ready {
        engine.stop().await;
        return Err(e.into());
    }
    println!(
        "\nListo en {}  (chat web incluido en esa URL)",
        engine.base_url()
    );

    let measured_mem = engine.measured();
    let measured = measured_mem.split();
    // Lo comparable con los buffers de llama.cpp: pesos + KV + cómputo (sin sobrecarga).
    let est_buffers = Split {
        ram: est.total.ram - est.overhead.ram,
        vram: est.total.vram - est.overhead.vram,
    };
    let err = |e: u64, m: u64| {
        if m == 0 {
            "    -".to_string()
        } else {
            format!("{:+.1} %", (e as f64 - m as f64) / m as f64 * 100.0)
        }
    };
    println!("\n  {:<12} {:>12} {:>12}", "", "RAM", "VRAM");
    row("Estimado", &est_buffers);
    row("Medido*", &measured);
    println!(
        "  {:<12} {:>12} {:>12}",
        "Error",
        err(est_buffers.ram, measured.ram),
        err(est_buffers.vram, measured.vram)
    );
    println!("  * buffers que informa llama.cpp; no incluye la sobrecarga del driver.");
    if measured_mem.by_buffer.is_empty() {
        println!("  (llama-server no escribió tamaños de buffer: ¿versión sin --log-verbosity?)");
    }
    for (name, b) in &measured_mem.by_buffer {
        let mib = |x: u64| x as f64 / MIB as f64;
        println!(
            "    {name:<12} {:>9.1} MiB  (modelo {:.1} · KV {:.1} · cómputo {:.1} · salida {:.1})",
            mib(b.total()),
            mib(b.model),
            mib(b.kv),
            mib(b.compute),
            mib(b.output),
        );
    }
    if let Some((a, b)) = measured_mem.offloaded_layers {
        println!("  capas en GPU: {a}/{b}");
    }
    if let Some(pg) = engine
        .pid()
        .and_then(llmcc_core::hardware::process_gpu_memory)
        .filter(|_| measured.vram > 0)
    {
        let real = pg.dedicated_total();
        println!(
            "  VRAM dedicada del proceso (PDH): {}  → sobrecarga real {:+.0} MiB (supuesto: {:.0} MiB)",
            gib(real),
            (real as f64 - measured.vram as f64) / MIB as f64,
            est.overhead.vram as f64 / MIB as f64
        );
    }

    println!("\nCtrl+C (o «q» + Intro) para detener.");
    let mut rx = engine.subscribe();
    // «q» por la entrada estándar: permite detenerlo desde scripts y terminales sin
    // Ctrl+C. El fin de la entrada (stdin vacío o cerrado) no detiene nada.
    let (q_tx, q_rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            match line {
                Ok(l) if l.trim().eq_ignore_ascii_case("q") => {
                    let _ = q_tx.send(());
                    return;
                }
                Ok(_) => {}
                Err(_) => return,
            }
        }
        // Mantener vivo el emisor: si se suelta, el receptor despertaría.
        std::mem::forget(q_tx);
    });
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = q_rx => {}
        _ = async { while rx.changed().await.is_ok() { if !rx.borrow().is_running() { break; } } } => {
            println!("llama-server terminó: {:?}", engine.state());
            println!("{}", engine.logs(10).join("\n"));
        }
    }
    engine.stop().await;
    println!("Detenido.");
    Ok(())
}

/// Resultado de la malla para un modelo y una configuración.
#[derive(serde::Serialize)]
struct CheckRow {
    model: String,
    path: PathBuf,
    config: String,
    params: EstimateParams,
    command_line: String,
    verdict: Option<String>,
    rules: rules::Report,
    fit_vram: Option<u64>,
    est_vram: Option<u64>,
    load: Option<LoadResult>,
    error: Option<String>,
}

#[derive(serde::Serialize)]
struct LoadResult {
    ready: bool,
    secs: f64,
    facts: rules::LoadFacts,
    findings: Vec<rules::Finding>,
    proc_vram: Option<u64>,
    message: Option<String>,
}

#[allow(clippy::too_many_arguments)]
async fn check_cmd(
    model: Option<PathBuf>,
    all: bool,
    with_fit: bool,
    load: bool,
    max_load_gib: f64,
    server: Option<PathBuf>,
    port: u16,
    report: Option<PathBuf>,
    json: bool,
) -> Result<()> {
    let store = llmcc_core::Store::open_default().ok();
    let bin = server_bin(server).ok();
    let caps = match &bin {
        Some(b) => engine::probe_server(b).await.ok(),
        None => None,
    };
    let hw = detect_hardware();
    let budget = hw.budget(None);
    let assume = assumptions(hw.recommended_backend);
    let vulkan = hw.recommended_backend == llmcc_core::hardware::Backend::Vulkan;
    // (nombre, ruta, mmproj, [(config, params, options)])
    type Configs = Vec<(String, EstimateParams, Options)>;
    let mut jobs: Vec<(String, PathBuf, Option<PathBuf>, Configs)> = Vec::new();
    let defaults = || {
        (
            "por defecto".to_string(),
            EstimateParams::default(),
            Options::new(),
        )
    };
    if all {
        let st = store
            .as_ref()
            .context("sin base de datos no hay biblioteca")?;
        for m in st.models()? {
            if m.missing {
                continue;
            }
            let mut cfgs = vec![defaults()];
            for p in st.profiles(m.id)? {
                cfgs.push((
                    format!("perfil «{}»", p.name),
                    p.params.clone(),
                    p.options.flatten(),
                ));
            }
            jobs.push((
                m.name
                    .clone()
                    .unwrap_or_else(|| m.path.display().to_string()),
                m.path.clone(),
                m.mmproj.clone(),
                cfgs,
            ));
        }
    } else if let Some(path) = model {
        let mm = store
            .as_ref()
            .and_then(|s| s.model_by_path(&path).ok().flatten())
            .and_then(|m| m.mmproj);
        jobs.push((path.display().to_string(), path, mm, vec![defaults()]));
    }
    let mut rows: Vec<CheckRow> = Vec::new();
    for (name, path, mmproj, cfgs) in jobs {
        let m = match read_model(&path) {
            Ok(m) => m,
            Err(e) => {
                rows.push(CheckRow {
                    model: name,
                    path,
                    config: "—".into(),
                    params: EstimateParams::default(),
                    command_line: String::new(),
                    verdict: None,
                    rules: Default::default(),
                    fit_vram: None,
                    est_vram: None,
                    load: None,
                    error: Some(e.to_string()),
                });
                continue;
            }
        };
        let facts = bin
            .as_ref()
            .map(|b| rules::engine_facts(b, caps.as_ref(), &m.architecture));
        for (config, p, opts) in cfgs {
            let mut p = p;
            if p.n_ctx == 0 && m.context_length.is_none() {
                p.n_ctx = 8192;
            }
            let mut est = estimate::estimate(&m, &p, &budget, &assume);
            let raw = est.clone();
            let fit = match (&bin, with_fit && !m.is_projector()) {
                (Some(b), true) => advise::dry_run(b, &path, &p, m.llama_ngl(est.gpu_layers)),
                _ => None,
            };
            if let Some(f) = &fit {
                advise::reconcile(&m, &p, &mut est, f);
            }
            advise::apply_pinned_limit(&mut est, &budget, vulkan);
            let verdict = estimate::assess(&m, &p, &est, &budget, &assume);
            let mut cfg = LaunchConfig::from_params(
                bin.clone().unwrap_or_else(|| PathBuf::from("llama-server")),
                path.clone(),
                port,
                &p,
                m.llama_ngl(est.gpu_layers),
            );
            if est.no_host && caps.as_ref().is_none_or(|c| c.supports("--no-host")) {
                cfg.extra_args.push("--no-host".into());
            }
            cfg.options = opts.clone();
            if let Some(c) = &caps {
                cfg.pin_fit(&c.flags);
            }
            let mut cmp = est.clone();
            cmp.total = raw.total.clone();
            let rep = rules::check(&rules::Input {
                engine: facts.as_ref(),
                launch: Some(&cfg),
                estimate: Some(&cmp),
                fit: fit.as_ref(),
                mmproj: mmproj.as_deref(),
                ..rules::Input::new(&m, &p, &opts)
            });
            if let Some(st) = &store {
                let _ = st.add_rule_check(&path, "static", &serde_json::to_string(&rep)?);
            }
            let fits = matches!(verdict.verdict, Verdict::Comfortable | Verdict::Tight);
            let small = (m.file_size_bytes as f64) <= max_load_gib * GIB as f64;
            let mut load_res = None;
            if load
                && rep.errors == 0
                && fits
                && small
                && config == "por defecto"
                && let Some(c) = &caps
            {
                if !json {
                    eprintln!("Cargando {name} ({config})…");
                }
                let t0 = std::time::Instant::now();
                let expect = rules::LoadExpect {
                    ngl: Some(if p.gpu_layers == GpuLayers::All {
                        999
                    } else {
                        m.llama_ngl(est.gpu_layers)
                    }),
                    parallel: Some(p.n_parallel.max(1)),
                    ctx: Some(p.n_ctx).filter(|&x| x > 0),
                    cache_k: Some(p.cache_type_k),
                    vram_estimate: Some(raw.total.vram.saturating_sub(raw.overhead.vram)),
                };
                let lr = match Engine::start(cfg.clone(), Some(c)).await {
                    Ok(e) => {
                        let ready = e.wait_ready(Duration::from_secs(300)).await.is_ok();
                        let proc_vram = e
                            .pid()
                            .and_then(llmcc_core::hardware::process_gpu_memory)
                            .map(|g| g.dedicated_total());
                        let (facts, mut findings) = rules::verify_load(&e.logs(5000), &expect);
                        let message = (!ready).then(|| e.logs(6).join(" | "));
                        if !ready {
                            findings.push(rules::Finding {
                                id: "load.failed".into(),
                                severity: rules::Severity::Error,
                                title: "No llegó a cargar".into(),
                                detail: message.clone().unwrap_or_default(),
                                fixes: vec![],
                            });
                        }
                        e.stop().await;
                        LoadResult {
                            ready,
                            secs: t0.elapsed().as_secs_f64(),
                            facts,
                            findings,
                            proc_vram,
                            message,
                        }
                    }
                    Err(err) => LoadResult {
                        ready: false,
                        secs: 0.0,
                        facts: Default::default(),
                        findings: vec![],
                        proc_vram: None,
                        message: Some(err.to_string()),
                    },
                };
                if let Some(st) = &store {
                    let _ = st.add_rule_check(&path, "load", &serde_json::to_string(&lr)?);
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                load_res = Some(lr);
            }
            rows.push(CheckRow {
                model: name.clone(),
                path: path.clone(),
                config,
                command_line: cfg.command_line(),
                params: p,
                verdict: Some(verdict_label(verdict.verdict).to_string()),
                fit_vram: fit.as_ref().map(|f| f.gpu().total()),
                est_vram: Some(raw.total.vram.saturating_sub(raw.overhead.vram)),
                rules: rep,
                load: load_res,
                error: None,
            });
        }
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
    } else {
        print!(
            "{}",
            check_markdown(&rows, caps.as_ref().and_then(|c| c.version.as_deref()), &hw)
        );
    }
    if let Some(r) = report {
        if let Some(d) = r.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(
            &r,
            check_markdown(&rows, caps.as_ref().and_then(|c| c.version.as_deref()), &hw),
        )?;
        std::fs::write(
            r.with_extension("json"),
            serde_json::to_string_pretty(&rows)?,
        )?;
        eprintln!("Informe: {}", r.display());
    }
    Ok(())
}

fn check_markdown(rows: &[CheckRow], engine: Option<&str>, hw: &HardwareReport) -> String {
    use std::fmt::Write;
    let mut o = String::new();
    let _ = writeln!(o, "# Malla de reglas\n");
    let _ = writeln!(
        o,
        "Motor: llama.cpp {} · GPU: {} · {} reglas.\n",
        engine.unwrap_or("(sin motor)"),
        hw.primary_gpu()
            .map(|(_, g)| g.name.clone())
            .unwrap_or_else(|| "ninguna".into()),
        rules::RULES.len()
    );
    let _ = writeln!(
        o,
        "| Modelo | Configuración | Veredicto | Reglas | VRAM est. / fit | Carga real |"
    );
    let _ = writeln!(o, "|---|---|---|---|---|---|");
    for r in rows {
        let ids: Vec<String> = r
            .rules
            .findings
            .iter()
            .filter(|f| f.severity != rules::Severity::Info)
            .map(|f| {
                format!(
                    "{} `{}`",
                    if f.severity == rules::Severity::Error {
                        "✗"
                    } else {
                        "!"
                    },
                    f.id
                )
            })
            .collect();
        let load = match &r.load {
            None => "—".to_string(),
            Some(l) if l.ready => {
                let off = l
                    .facts
                    .offloaded
                    .map(|(a, b)| format!("{a}/{b} capas"))
                    .unwrap_or_default();
                let bad: Vec<String> = l.findings.iter().map(|f| format!("`{}`", f.id)).collect();
                format!(
                    "lista en {:.0} s, {off}{}",
                    l.secs,
                    if bad.is_empty() {
                        ", coincide".into()
                    } else {
                        format!(", {}", bad.join(" "))
                    }
                )
            }
            Some(l) => format!(
                "falló: {}",
                l.message
                    .clone()
                    .unwrap_or_default()
                    .chars()
                    .take(80)
                    .collect::<String>()
            ),
        };
        let mem = match (r.est_vram, r.fit_vram) {
            (Some(e), Some(f)) => format!("{} / {}", gib(e), gib(f)),
            (Some(e), None) => gib(e),
            _ => "—".into(),
        };
        let _ = writeln!(
            o,
            "| {} | {} | {} | {} | {} | {} |",
            r.model,
            r.config,
            r.error
                .as_deref()
                .map(|e| format!("error: {e}"))
                .or(r.verdict.clone())
                .unwrap_or_default(),
            if r.error.is_some() {
                "—".into()
            } else if ids.is_empty() {
                "✓ verificada".into()
            } else {
                ids.join(" ")
            },
            mem,
            load
        );
    }
    let _ = writeln!(o, "\n## Detalle\n");
    for r in rows.iter().filter(|r| {
        !r.rules.findings.is_empty() || r.load.as_ref().is_some_and(|l| !l.findings.is_empty())
    }) {
        let _ = writeln!(o, "### {} · {}\n", r.model, r.config);
        for f in r
            .rules
            .findings
            .iter()
            .chain(r.load.iter().flat_map(|l| l.findings.iter()))
        {
            let sev = match f.severity {
                rules::Severity::Error => "error",
                rules::Severity::Warning => "aviso",
                rules::Severity::Info => "info",
            };
            let _ = writeln!(o, "- **{sev}** `{}` {}: {}", f.id, f.title, f.detail);
        }
        let _ = writeln!(o);
    }
    o
}

async fn hf(cmd: HfCmd) -> Result<()> {
    use llmcc_core::hf;
    let client = llmcc_core::download::client();
    let token = hf::token();
    let token = token.as_deref();
    match cmd {
        HfCmd::Search { query, limit } => {
            for r in hf::search(&client, &query, limit, token).await? {
                println!(
                    "{:<55} {:>10} desc.  {:<14} {}{}",
                    r.id,
                    r.downloads,
                    r.license.as_deref().unwrap_or("?"),
                    r.last_modified
                        .as_deref()
                        .map(|d| &d[..10.min(d.len())])
                        .unwrap_or(""),
                    if r.gated { "  [restringido]" } else { "" }
                );
            }
        }
        HfCmd::Files { repo, check, ctx } => {
            let quants = hf::list_quants(&client, &repo, token).await?;
            let h = detect_hardware();
            let budget = h.budget(h.primary_gpu().map(|(i, _)| i));
            let a = assumptions(h.recommended_backend);
            let p = EstimateParams {
                n_ctx: ctx,
                ..Default::default()
            };
            for q in &quants {
                let mut line = format!(
                    "{:<14} {:>10} {}{}",
                    q.quant,
                    gib(q.total_size),
                    if q.files.len() > 1 {
                        format!("{} partes  ", q.files.len())
                    } else {
                        String::new()
                    },
                    if q.mmproj { "(mmproj)" } else { "" }
                );
                if check && !q.mmproj {
                    match hf::inspect_remote(&client, &repo, q, token).await {
                        Ok(m) => {
                            let e = estimate::estimate(&m, &p, &budget, &a);
                            let s = estimate::assess(&m, &p, &e, &budget, &a);
                            line.push_str(&format!(
                                "  {:?}: VRAM {} RAM {} (ngl {}/{})",
                                s.verdict,
                                gib(e.total.vram),
                                gib(e.total.ram),
                                e.gpu_layers,
                                e.n_layer + 1
                            ));
                        }
                        Err(e) => line.push_str(&format!("  ! {e}")),
                    }
                }
                println!("{line}");
            }
        }
        HfCmd::Compare { repo, ctx, json } => {
            let quants = hf::list_quants(&client, &repo, token).await?;
            let h = detect_hardware();
            let budget = h.budget(h.primary_gpu().map(|(i, _)| i));
            let a = assumptions(h.recommended_backend);
            let p = EstimateParams {
                n_ctx: ctx,
                ..Default::default()
            };
            let mut rows = Vec::new();
            for q in quants.iter().filter(|q| !q.mmproj) {
                match hf::inspect_remote(&client, &repo, q, token).await {
                    Ok(m) => rows.push(llmcc_core::scenarios::compare_quant(
                        &q.quant,
                        q.total_size,
                        &m,
                        &p,
                        &budget,
                        &a,
                    )),
                    Err(e) => eprintln!("{}: {e}", q.quant),
                }
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                println!(
                    "{:<14} {:>9} {:>9} {:>9}  {:<20} {:>7} {:>7} {:>7} {:>7}  calidad",
                    "cuant.",
                    "tamaño",
                    "VRAM",
                    "RAM",
                    format!("veredicto {}", ctx_k(ctx)),
                    "GPU f16",
                    "q8_0",
                    "q4_0",
                    "mixto"
                );
                for r in &rows {
                    let c = |v: Option<u64>| v.map(ctx_k).unwrap_or_else(|| "—".into());
                    println!(
                        "{:<14} {:>9} {:>9} {:>9}  {:<20} {:>7} {:>7} {:>7} {:>7}  {}",
                        r.quant,
                        gib(r.size),
                        gib(r.estimate.total.vram),
                        gib(r.estimate.total.ram),
                        format!("{:?}", r.assessment.verdict),
                        c(r.max_ctx_gpu[0].ctx),
                        c(r.max_ctx_gpu[1].ctx),
                        c(r.max_ctx_gpu[2].ctx),
                        c(r.max_ctx_any),
                        r.quality.as_deref().unwrap_or("?")
                    );
                }
                println!(
                    "Contexto máximo: «GPU» con todo en VRAM según el tipo de KV; «mixto» repartiendo capas con la CPU."
                );
            }
        }
        HfCmd::Download { repo, quant } => {
            let quants = hf::list_quants(&client, &repo, token).await?;
            let Some(q) = quants.iter().find(|q| q.quant.eq_ignore_ascii_case(&quant)) else {
                bail!("no hay {quant} en {repo}");
            };
            let dir = hf::repo_dir(&repo);
            println!(
                "Descargando {} ({}) a {}",
                q.first().path,
                gib(q.total_size),
                dir.display()
            );
            let progress = llmcc_core::download::Progress::new();
            let path = hf::download_quant(&client, &repo, q, &dir, token, &progress).await?;
            let store = llmcc_core::Store::open_default()?;
            let id = llmcc_core::library::register(&store, &path)?;
            store.set_model_origin(id, &repo, &q.first().path)?;
            println!("Listo: {} (id {id} en la biblioteca)", path.display());
        }
    }
    Ok(())
}

async fn engines(cmd: EngCmd) -> Result<()> {
    use llmcc_core::installs;
    let backend = |b: Option<String>| {
        b.unwrap_or_else(|| {
            installs::backend_tag(detect_hardware().recommended_backend).to_string()
        })
    };
    match cmd {
        EngCmd::List => {
            let saved: Vec<PathBuf> = llmcc_core::Store::open_default()
                .ok()
                .and_then(|s| {
                    s.setting(llmcc_core::store::keys::SERVER_PATH)
                        .ok()
                        .flatten()
                })
                .into_iter()
                .collect();
            for i in installs::detect(&saved).await {
                println!(
                    "{:<8} {:<20} {:<9} {}",
                    i.build.map(|b| format!("b{b}")).unwrap_or("?".into()),
                    i.backends.join(","),
                    i.source,
                    i.path.display()
                );
            }
        }
        EngCmd::Available { backend: b } => {
            let b = backend(b);
            let client = llmcc_core::download::client();
            let rel = installs::releases(&client, 5).await?;
            let pkg = rel.iter().find_map(|r| installs::pick_package(r, &b));
            match pkg {
                Some(p) => {
                    println!("{} ({}): {}", p.tag, p.backend, gib(p.total_size));
                    for a in std::iter::once(&p.main).chain(&p.extra) {
                        println!(
                            "  {}  {}  {}",
                            a.name,
                            gib(a.size),
                            a.digest.as_deref().unwrap_or("sin huella")
                        );
                    }
                }
                None => println!("No hay paquete {b} para este sistema en las últimas versiones."),
            }
        }
        EngCmd::Install { backend: b } => {
            let b = backend(b);
            let client = llmcc_core::download::client();
            let rel = installs::releases(&client, 5).await?;
            let Some(p) = rel.iter().find_map(|r| installs::pick_package(r, &b)) else {
                bail!("No hay paquete {b} para este sistema");
            };
            println!("Descargando {} ({})…", p.main.name, gib(p.total_size));
            let progress = llmcc_core::download::Progress::new();
            let i = installs::install(&client, &p, &progress).await?;
            println!("Instalado en {}", i.path.display());
        }
    }
    Ok(())
}

fn library(cmd: LibCmd) -> Result<()> {
    use llmcc_core::store::keys;
    let store = llmcc_core::Store::open_default()?;
    match cmd {
        LibCmd::Scan { dirs, json } => {
            let dirs = if dirs.is_empty() {
                store.model_dirs()?
            } else {
                dirs
            };
            let r = llmcc_core::library::scan(&store, &dirs)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                for d in &r.dirs {
                    println!("  {}", d.display());
                }
                println!(
                    "{} modelos: {} nuevos, {} actualizados, {} sin cambios, {} desaparecidos, {} con mmproj",
                    r.found, r.added, r.updated, r.unchanged, r.missing, r.mmproj_paired
                );
                for (p, e) in &r.errors {
                    println!("  ! {}: {e}", p.display());
                }
            }
        }
        LibCmd::List { json } => {
            let models = store.models()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&models)?);
            } else if models.is_empty() {
                println!("La biblioteca está vacía: prueba `llmcc library scan`.");
            } else {
                for m in &models {
                    println!(
                        "{:>4}  {:<40} {:<8} {:>9}  {}{}{}",
                        m.id,
                        m.display_name(),
                        m.quantization.as_deref().unwrap_or("?"),
                        gib(m.size_bytes),
                        m.path.display(),
                        if m.parts.len() > 1 {
                            format!("  ({} partes)", m.parts.len())
                        } else {
                            String::new()
                        },
                        if m.missing {
                            "  [no encontrado]"
                        } else if m.mmproj.is_some() {
                            "  [visión]"
                        } else {
                            ""
                        },
                    );
                }
            }
        }
        LibCmd::Dirs { set, reset } => {
            if reset {
                store.delete_setting(keys::MODEL_DIRS)?;
            } else if !set.is_empty() {
                store.set_setting(keys::MODEL_DIRS, &set)?;
            }
            for d in store.model_dirs()? {
                println!(
                    "{}{}",
                    d.display(),
                    if d.is_dir() { "" } else { "  (no existe)" }
                );
            }
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    llmcc_core::engine::quiet_system_errors();
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Hardware { json } => {
            let h = detect_hardware();
            if json {
                println!("{}", serde_json::to_string_pretty(&h)?);
            } else {
                print_hardware(&h);
            }
        }
        Cmd::Inspect { model, json } => {
            let m = read_model(&model)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&m)?);
            } else {
                print_model(&m);
            }
        }
        Cmd::Simulate {
            model,
            p,
            json,
            explain,
            server,
        } => simulate(
            &model,
            &p,
            json,
            explain.then(|| server.or_else(stored_server)),
        )?,
        Cmd::Scenarios { model, json } => scenarios(&model, json)?,
        Cmd::Run {
            model,
            p,
            server,
            port,
        } => run(model, p, server, port).await?,
        Cmd::Params {
            search,
            server,
            all,
            json,
        } => params_cmd(search, server, all, json).await?,
        Cmd::Profile { cmd } => profile_cmd(cmd).await?,
        Cmd::Library { cmd } => library(cmd)?,
        Cmd::Hermes { cmd, loc } => hermes_cmd(cmd, loc).await?,
        Cmd::Agent { cmd } => agent_cmd(cmd).await?,
        Cmd::Focus { cmd } => focus_cmd(cmd)?,
        Cmd::Diagnose {
            log,
            server,
            model,
            ctx,
            port,
            report,
            json,
        } => diagnose_cmd(log, server, model, ctx, port, report, json)?,
        Cmd::Engines { cmd } => engines(cmd).await?,
        Cmd::Hf { cmd } => hf(cmd).await?,
        Cmd::Bench { port, json } => {
            let url = format!("http://127.0.0.1:{port}");
            let client = llmcc_core::download::client();
            let b = llmcc_core::monitor::quick_bench(&client, &url)
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
            let avg = llmcc_core::monitor::fetch_counters(&client, &url).await;
            if json {
                println!("{}", serde_json::to_string_pretty(&b)?);
            } else {
                println!(
                    "Prefill:    {:>8.1} tok/s  ({} tokens)",
                    b.prompt_tps, b.prompt_tokens
                );
                println!(
                    "Generación: {:>8.1} tok/s  ({} tokens)",
                    b.gen_tps, b.gen_tokens
                );
                if avg.is_none() {
                    println!(
                        "(sin /metrics: lanza llama-server con --metrics para la media en vivo)"
                    );
                }
            }
        }
        Cmd::Calibration {
            recheck: true,
            json,
            ..
        } => recheck_runs(json)?,
        Cmd::Calibration { on, off, json, .. } => {
            let store = llmcc_core::Store::open_default()?;
            if on || off {
                store.set_setting(
                    llmcc_core::store::keys::CALIBRATION,
                    if on { "on" } else { "off" },
                )?;
            }
            let backend = detect_hardware().recommended_backend;
            let (_, st) = calibrate::assumptions_for(Some(&store), backend);
            if json {
                println!("{}", serde_json::to_string_pretty(&st)?);
            } else {
                let p = |x: f64| format!("{:+.1} %", x * 100.0);
                if st.stats.is_empty() {
                    println!("Aún no hay ejecuciones medidas con capas en la GPU.");
                }
                for b in &st.stats {
                    println!(
                        "{:<8} {:>3} ejecuciones  error típico {:>8}  peor {:>8}  sobrecarga medida {} MiB",
                        b.backend,
                        b.runs,
                        p(b.median_error),
                        p(b.worst_error),
                        b.median_overhead / (1 << 20)
                    );
                }
                match (&st.applied, st.enabled) {
                    (Some(c), _) => println!(
                        "Ajuste aplicado ({}): sobrecarga {} MiB en vez de {} MiB, mediana de {} ejecuciones{}.",
                        c.backend,
                        c.overhead / (1 << 20),
                        c.default_overhead / (1 << 20),
                        c.runs,
                        if c.clamped { " (limitada)" } else { "" }
                    ),
                    (None, false) => println!("Ajuste automático desactivado."),
                    (None, true) => println!(
                        "Sin ajuste: hacen falta al menos {} ejecuciones con {}.",
                        calibrate::MIN_SAMPLES,
                        calibrate::backend_name(backend)
                    ),
                }
            }
        }
        Cmd::Benchmarks { json } => {
            let list = llmcc_core::Store::open_default()?.benchmarks(None)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else if list.is_empty() {
                println!("No hay benchmarks guardados.");
            } else {
                let store = llmcc_core::Store::open_default()?;
                for b in &list {
                    let name = b
                        .model_id
                        .and_then(|id| store.model(id).ok().flatten())
                        .and_then(|m| m.name)
                        .unwrap_or_else(|| "?".into());
                    let f = |v: Option<f64>| v.map(|v| format!("{v:.1}")).unwrap_or("—".into());
                    println!(
                        "{:<36} prefill {:>8}  gen {:>7} tok/s  VRAM {:>9}  {}",
                        name,
                        f(b.prompt_tps),
                        f(b.gen_tps),
                        b.proc_vram.map(gib).unwrap_or("—".into()),
                        b.engine_version.as_deref().unwrap_or("")
                    );
                }
            }
        }
        Cmd::Check {
            model,
            all,
            no_fit,
            load,
            max_load_gib,
            server,
            port,
            report,
            json,
        } if model.is_some() || all => {
            check_cmd(
                model,
                all,
                !no_fit,
                load,
                max_load_gib,
                server,
                port,
                report,
                json,
            )
            .await?
        }
        Cmd::Check { port, json, .. } => {
            let h = detect_hardware();
            let luid = h.primary_gpu().and_then(|(_, g)| g.luid.clone());
            let pf = llmcc_core::preflight::check(luid.as_deref(), port, None);
            if json {
                println!("{}", serde_json::to_string_pretty(&pf)?);
            } else {
                println!("Procesos en la GPU:");
                for p in &pf.gpu_processes {
                    println!("  {:>7}  {:<28} {:>10}", p.pid, p.name, gib(p.dedicated));
                }
                println!(
                    "Puerto {port}: {}",
                    if pf.port_free { "libre" } else { "ocupado" }
                );
                for w in &pf.warnings {
                    println!("! {w}");
                }
                for n in &pf.notes {
                    println!("i {n}");
                }
            }
        }
    }
    Ok(())
}

async fn params_cmd(
    search: Option<String>,
    server: Option<PathBuf>,
    all: bool,
    json: bool,
) -> Result<()> {
    let bin = server_bin(server)?;
    let cat = catalog(&bin).await?;
    let q = search.map(|s| s.to_lowercase());
    let list: Vec<&params::Param> = cat
        .params
        .iter()
        .filter(|p| all || matches!(p.status, params::Status::Editable | params::Status::Simple))
        .filter(|p| {
            q.as_ref().is_none_or(|q| {
                p.flags
                    .iter()
                    .chain(&p.negatives)
                    .any(|f| f.contains(q.as_str()))
                    || p.help.to_lowercase().contains(q.as_str())
            })
        })
        .collect();
    if json {
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    println!(
        "llama-server {} · {} parámetros",
        cat.version.as_deref().unwrap_or("?"),
        list.len()
    );
    for g in params::Group::ALL {
        let in_group: Vec<_> = list.iter().filter(|p| p.group == g).collect();
        if in_group.is_empty() {
            continue;
        }
        println!("\n{} ({})", g.label(), g.scope().label().to_lowercase());
        for p in in_group {
            let mut name = p.key.clone();
            if let Some(n) = p.negative() {
                name = format!("{name} / {n}");
            }
            if let Some(v) = &p.placeholder {
                name = format!("{name} {v}");
            }
            let mut tail = String::new();
            if let Some(d) = &p.default {
                tail.push_str(&format!(" [por defecto: {d}]"));
            }
            match &p.status {
                params::Status::Simple => tail.push_str(" (modo sencillo)"),
                params::Status::Managed(_) => tail.push_str(" (lo pone LLMCC)"),
                params::Status::Excluded(_) => tail.push_str(" (no se ofrece)"),
                params::Status::Removed => tail.push_str(" (retirado)"),
                params::Status::Editable => {}
            }
            let help: String = p.help.chars().take(90).collect();
            println!("  {name:<44} {help}{tail}");
        }
    }
    Ok(())
}

/// Modelo de la biblioteca por id, ruta o parte del nombre.
fn resolve_model(store: &llmcc_core::Store, q: &str) -> Result<llmcc_core::store::ModelRecord> {
    let models = store.models()?;
    if let Ok(id) = q.parse::<i64>()
        && let Some(m) = models.iter().find(|m| m.id == id)
    {
        return Ok(m.clone());
    }
    let p = std::path::Path::new(q);
    if p.is_file() {
        let id = match store.model_by_path(p)? {
            Some(m) => m.id,
            None => llmcc_core::library::register(store, p)?,
        };
        return store.model(id)?.context("modelo no encontrado");
    }
    let ql = q.to_lowercase();
    let hits: Vec<_> = models
        .iter()
        .filter(|m| {
            !m.missing
                && (m.display_name().to_lowercase().contains(&ql)
                    || m.path.to_string_lossy().to_lowercase().contains(&ql))
        })
        .collect();
    match hits.as_slice() {
        [m] => Ok((*m).clone()),
        [] => bail!("no hay ningún modelo «{q}» en la biblioteca (`llmcc library list`)"),
        many => bail!(
            "«{q}» coincide con {} modelos: usa el id ({})",
            many.len(),
            many.iter()
                .map(|m| m.id.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Dónde está el router de Hermes (por defecto se busca en D:\AI y C:\AI).
#[derive(Args, Clone)]
struct HermesLoc {
    /// Carpeta del router (con perfiles-ia.json e ia-router.py).
    #[arg(long, global = true)]
    dir: Option<PathBuf>,
    /// config.yaml de Hermes (por defecto %LOCALAPPDATA%\hermes\config.yaml).
    #[arg(long, global = true)]
    hermes_config: Option<PathBuf>,
}

#[derive(Subcommand)]
enum HermesCmd {
    /// Modelos del router de Hermes (los de LLMCC, marcados) y lo que ocupa Hermes.
    List,
    /// Muestra la entrada y el diff de mandar un modelo a Hermes, sin escribir nada.
    Diff(HermesAdd),
    /// Añade un modelo de la biblioteca al router y al selector de Hermes (con
    /// copia de seguridad; se deshace con `llmcc hermes undo`).
    Add(HermesAdd),
    /// Quita un modelo que añadió LLMCC.
    Remove {
        id: String,
        /// Solo muestra el diff.
        #[arg(long)]
        dry_run: bool,
    },
    /// Deshace un cambio (por defecto el último sin deshacer).
    Undo { change: Option<i64> },
    /// Cambios hechos por LLMCC en la configuración de Hermes.
    Changes,
}

#[derive(Args, Clone)]
struct HermesAdd {
    /// Modelo de la biblioteca: id, ruta o parte del nombre.
    model: String,
    /// Perfil del modelo (por defecto: la configuración por defecto).
    #[arg(long)]
    profile: Option<String>,
    /// Contexto (tokens). Hermes pide al menos 64K.
    #[arg(long)]
    ctx: Option<u64>,
    /// Añade aunque no quepa en la VRAM o haya errores.
    #[arg(long)]
    force: bool,
}

fn hermes_paths(loc: &HermesLoc, store: &llmcc_core::Store) -> Result<llmcc_core::hermes::Paths> {
    use llmcc_core::hermes::{Paths, hermes_config_path};
    // --dir, la carpeta elegida en la app, o la típica (D:\AI, C:\AI).
    let saved: Option<std::path::PathBuf> = store
        .setting(llmcc_core::store::keys::HERMES_ROUTER_DIR)
        .ok()
        .flatten();
    let found = match (&loc.dir, saved) {
        (Some(d), _) => Paths::detect(Some(d)),
        (None, Some(d)) => Paths::in_dir(&d, hermes_config_path()).or_else(|| Paths::detect(None)),
        (None, None) => Paths::detect(None),
    };
    let mut p =
        found.context("no se encuentra el router de Hermes (perfiles-ia.json); indica --dir")?;
    if let Some(y) = &loc.hermes_config {
        p.hermes_config = Some(y.clone());
    }
    Ok(p)
}

fn print_notes(notes: &[llmcc_core::hermes::Note]) {
    for n in notes {
        let tag = match n.severity.as_str() {
            "error" => "✗",
            "warning" => "!",
            _ => "i",
        };
        println!("  {tag} {}", n.text);
    }
}

async fn hermes_cmd(cmd: HermesCmd, loc: HermesLoc) -> Result<()> {
    use llmcc_core::hermes;
    let store = llmcc_core::Store::open_default()?;
    let paths = hermes_paths(&loc, &store)?;
    let st = hermes::state(&paths)?;
    match cmd {
        HermesCmd::List => {
            let running = hermes::router_models(st.router_port).await;
            println!("Router: {}", paths.router_config.display());
            if let Some(e) = &st.engine {
                println!("Motor:  {}", e.display());
            }
            println!(
                "Puertos: router {}, llama-server {}.  Hermes: {}",
                st.router_port,
                st.llama_port,
                paths
                    .hermes_config
                    .as_ref()
                    .map(|p| format!(
                        "{} (proveedor {})",
                        p.display(),
                        st.provider.as_deref().unwrap_or("—")
                    ))
                    .unwrap_or_else(|| "sin config.yaml".into())
            );
            println!("Comunes (ganan sobre el perfil): {}", st.common.join(" "));
            println!(
                "Prompt + tools de Hermes: {} tokens ({}{})",
                st.overhead.tokens,
                if st.overhead.source == "measured" {
                    "medido en sus registros"
                } else {
                    "valor por defecto"
                },
                if st.overhead.samples.is_empty() {
                    String::new()
                } else {
                    format!(", {} sesiones", st.overhead.samples.len())
                }
            );
            println!(
                "Router en marcha: {}\n",
                match &running {
                    Some(v) => format!("sí ({} modelos en /v1/models)", v.len()),
                    None => "no".into(),
                }
            );
            for m in &st.models {
                let useful = m
                    .ctx
                    .map(|c| format!("útil {}", hermes::usable_ctx(c, st.overhead.tokens)))
                    .unwrap_or_default();
                println!(
                    "{} {:<34} ctx {:>7} {:<12} {}{}",
                    if m.managed { "L" } else { " " },
                    m.id,
                    m.ctx.map(|c| c.to_string()).unwrap_or("—".into()),
                    useful,
                    std::path::Path::new(&m.model)
                        .file_name()
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    if m.in_aliases {
                        ""
                    } else {
                        "  (no está en el selector de Hermes)"
                    }
                );
                if let Some(e) = &m.last_error {
                    println!(
                        "    ✗ {}",
                        hermes::explain_load_error(e, st.engine.as_deref())
                    );
                }
            }
            println!("\nL = añadido por LLMCC.");
        }
        HermesCmd::Diff(a) => {
            let prep = hermes_prepare(&store, &st, &a).await?;
            print_prepared(&prep);
        }
        HermesCmd::Add(a) => {
            let prep = hermes_prepare(&store, &st, &a).await?;
            print_prepared(&prep);
            let errors = prep.notes.iter().any(|n| n.severity == "error");
            if (errors || !prep.fits) && !a.force {
                bail!("no se añade: corrige lo marcado con ✗ o usa --force");
            }
            let c = hermes::apply(&prep.plan, Some(&store))?;
            println!(
                "\n{} «{}» (cambio {}). Copias: {}{}",
                if prep.plan.kind == "update" {
                    "Actualizado"
                } else {
                    "Añadido"
                },
                c.model_id,
                c.id,
                c.router_backup,
                c.yaml_backup
                    .as_deref()
                    .map(|y| format!(", {y}"))
                    .unwrap_or_default()
            );
            println!(
                "El router lo publica al arrancar o al cambiar de modelo; Hermes lee config.yaml al abrirse. Deshacer: llmcc hermes undo {}",
                c.id
            );
        }
        HermesCmd::Remove { id, dry_run } => {
            let plan = hermes::plan_remove(&st, &id)?;
            println!("{}{}", plan.router_diff, plan.yaml_diff);
            if !dry_run {
                let c = hermes::apply(&plan, Some(&store))?;
                println!("Quitado «{id}» (cambio {}).", c.id);
            }
        }
        HermesCmd::Undo { change } => {
            let list = store.hermes_changes(200)?;
            let c = match change {
                Some(id) => list.into_iter().find(|c| c.id == id),
                None => list.into_iter().find(|c| c.undone_at.is_none()),
            }
            .context("no hay ningún cambio que deshacer")?;
            hermes::undo(&c, Some(&store))?;
            println!(
                "Deshecho el cambio {} ({} {}): archivos restaurados desde las copias.",
                c.id, c.kind, c.model_id
            );
        }
        HermesCmd::Changes => {
            for c in store.hermes_changes(50)? {
                println!(
                    "{:>4}  {}  {:<6} {:<34} {}",
                    c.id,
                    c.at,
                    c.kind,
                    c.model_id,
                    if c.undone_at.is_some() {
                        "deshecho"
                    } else {
                        ""
                    }
                );
            }
        }
    }
    Ok(())
}

async fn hermes_prepare(
    store: &llmcc_core::Store,
    st: &llmcc_core::hermes::State,
    a: &HermesAdd,
) -> Result<llmcc_core::hermes::Prepared> {
    let rec = resolve_model(store, &a.model)?;
    let m = read_model(&rec.path)?;
    let (mut p, opts, pname) = match &a.profile {
        Some(name) => {
            let pf = store
                .profiles(rec.id)?
                .into_iter()
                .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
                .with_context(|| format!("{} no tiene el perfil «{name}»", rec.display_name()))?;
            (pf.params.clone(), pf.options.flatten(), Some(pf.name))
        }
        None => (EstimateParams::default(), Options::new(), None),
    };
    if let Some(c) = a.ctx {
        p.n_ctx = c;
    }
    let hw = detect_hardware();
    let budget = hw.budget(None);
    let assume = assumptions(hw.recommended_backend);
    let caps = match st.engine.as_ref().filter(|e| e.is_file()) {
        Some(e) => engine::probe_server(e).await.ok(),
        None => None,
    };
    let mut prep = llmcc_core::hermes::prepare(
        st,
        &rec.display_name(),
        &rec.path,
        &m,
        &p,
        &opts,
        rec.mmproj.as_deref(),
        pname.as_deref(),
        &budget,
        &assume,
        hw.recommended_backend == llmcc_core::hardware::Backend::Vulkan,
        caps.as_ref(),
    )?;
    llmcc_core::hermes::check_engine(st, &rec.path, &mut prep);
    Ok(prep)
}

fn print_prepared(p: &llmcc_core::hermes::Prepared) {
    println!("Entrada «{}»", p.entry.id);
    println!("  modelo: {}", p.entry.model);
    println!("  args:   {}", p.entry.args.join(" "));
    println!(
        "Contexto: {} − {} de Hermes (prompt + tools) = {} útiles",
        p.ctx, p.overhead, p.usable_ctx
    );
    println!(
        "VRAM con lo que lanza el router: {} GiB → {}",
        format_args!("{:.1}", p.estimate.total.vram as f64 / GIB as f64),
        verdict_label(p.assessment.verdict)
    );
    print_notes(&p.notes);
    for s in &p.suggestions {
        println!("  → {s}");
    }
    println!("\n{}{}", p.plan.router_diff, p.plan.yaml_diff);
}

#[derive(Subcommand)]
enum AgentCmd {
    /// Prueba de tool calling (4 casos en una carpeta temporal). Con --model lo
    /// lanza en --port y lo para al acabar; sin él usa el servidor de --port.
    Probe {
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long, default_value_t = 18505)]
        port: u16,
        /// Contexto al lanzar (por defecto 16384).
        #[arg(long)]
        ctx: Option<u64>,
        #[arg(long)]
        json: bool,
        /// Además web, terminal e intento de inyección (Archivos + Web + Terminal activos).
        #[arg(long)]
        extended: bool,
    },
    /// Una pregunta al agente contra un llama-server en marcha; las
    /// confirmaciones se piden por la consola.
    Ask {
        prompt: String,
        #[arg(long, default_value_t = 18505)]
        port: u16,
        /// Carpeta permitida (se puede repetir).
        #[arg(long)]
        dir: Vec<PathBuf>,
        /// read_only, ask o auto.
        #[arg(long, default_value = "ask")]
        mode: String,
        /// Grupos: files, web, terminal, network, ssh, services.
        #[arg(long, value_delimiter = ',', default_value = "files")]
        tools: Vec<String>,
    },
    /// Tokens que cuesta cada grupo de tools con el modelo de --port.
    Cost {
        #[arg(long, default_value_t = 18505)]
        port: u16,
    },
}

struct ConsoleHost;

impl llmcc_core::agent::Host for ConsoleHost {
    fn emit(&self, e: llmcc_core::agent::Event) {
        use llmcc_core::agent::Event;
        use std::io::Write;
        match e {
            Event::Text { delta } => {
                print!("{delta}");
                let _ = std::io::stdout().flush();
            }
            Event::ToolStart { summary, .. } => println!("\n→ {summary}"),
            Event::Confirm {
                summary,
                preview,
                reason,
                ..
            } => {
                println!("\n? {summary}  ({reason})\n{preview}");
            }
            Event::ToolEnd {
                ok,
                decision,
                output,
                ..
            } => {
                let first: String = output.lines().take(6).collect::<Vec<_>>().join("\n  ");
                println!("{} [{decision}] {first}", if ok { "✓" } else { "✗" });
            }
            Event::Stats {
                tok_s,
                prompt_tokens,
                ..
            } if tok_s > 0.0 => {
                eprintln!("  ({prompt_tokens} tokens de prompt, {tok_s:.1} tok/s)")
            }
            _ => {}
        }
    }
    fn confirm<'a>(
        &'a self,
        _id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        Box::pin(async {
            use std::io::Write;
            print!("¿Permitir? [s/N] ");
            let _ = std::io::stdout().flush();
            let mut l = String::new();
            let _ = std::io::stdin().read_line(&mut l);
            matches!(
                l.trim().to_lowercase().as_str(),
                "s" | "si" | "sí" | "y" | "yes"
            )
        })
    }
    fn audit(&self, _a: llmcc_core::agent::Audit) {}
}

fn parse_groups(v: &[String]) -> Result<Vec<llmcc_core::agent::Group>> {
    use llmcc_core::agent::Group;
    v.iter()
        .map(|g| {
            Ok(match g.trim() {
                "files" => Group::Files,
                "web" => Group::Web,
                "terminal" => Group::Terminal,
                "network" => Group::Network,
                "ssh" => Group::Ssh,
                "services" => Group::Services,
                x => bail!("grupo desconocido: {x}"),
            })
        })
        .collect()
}

/// Lanza un modelo de la biblioteca (con su perfil) con --jinja, listo para tools.
async fn launch_library_model(
    q: &str,
    profile: Option<&str>,
    port: u16,
    ctx: Option<u64>,
) -> Result<Engine> {
    let store = llmcc_core::Store::open_default()?;
    let rec = resolve_model(&store, q)?;
    let (mut p, mut opts) = match profile {
        Some(name) => {
            let pf = store
                .profiles(rec.id)?
                .into_iter()
                .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
                .with_context(|| format!("{} no tiene el perfil «{name}»", rec.display_name()))?;
            (pf.params.clone(), pf.options.flatten())
        }
        None => (EstimateParams::default(), Options::new()),
    };
    if let Some(c) = ctx {
        p.n_ctx = c;
    } else if profile.is_none() {
        p.n_ctx = 16384;
    }
    opts.insert("--jinja".into(), String::new());
    let bin = stored_server().context("no encuentro llama-server")?;
    let caps = engine::probe_server(&bin).await?;
    let m = read_model(&rec.path)?;
    let hw = detect_hardware();
    let budget = hw.budget(None);
    let assume = assumptions(hw.recommended_backend);
    let mut est = estimate::estimate(&m, &p, &budget, &assume);
    let vulkan = hw.recommended_backend == llmcc_core::hardware::Backend::Vulkan;
    advise::apply_pinned_limit(&mut est, &budget, vulkan);
    let mut cfg =
        LaunchConfig::from_params(bin, rec.path.clone(), port, &p, m.llama_ngl(est.gpu_layers));
    if est.no_host && caps.supports("--no-host") {
        cfg.extra_args.push("--no-host".into());
    }
    cfg.options = opts;
    // Sin --mmproj: la prueba no usa visión y así ahorra VRAM.
    cfg.pin_fit(&caps.flags);
    eprintln!("$ {}", cfg.command_line());
    let engine = Engine::start(cfg, Some(&caps)).await?;
    if let Err(e) = engine.wait_ready(Duration::from_secs(600)).await {
        engine.stop().await;
        return Err(e.into());
    }
    Ok(engine)
}

async fn agent_cmd(cmd: AgentCmd) -> Result<()> {
    use llmcc_core::agent::{self, Mode, Policy, Settings};
    match cmd {
        AgentCmd::Probe {
            model,
            profile,
            port,
            ctx,
            json,
            extended,
        } => {
            let eng = match &model {
                Some(q) => Some(launch_library_model(q, profile.as_deref(), port, ctx).await?),
                None => None,
            };
            let base = format!("http://127.0.0.1:{port}");
            let rep = agent::probe::run(&base, extended).await;
            // Se guarda por modelo para la Biblioteca y la recomendación del chat.
            let path = match &eng {
                Some(e) => Some(e.config().model.to_string_lossy().into_owned()),
                None => agent::server_model_path(&base).await,
            };
            if let Some(path) = path {
                let n_ctx = agent::server_ctx(&base).await;
                if let Ok(store) = llmcc_core::Store::open_default() {
                    let _ =
                        store.add_probe(&rep.to_row(&path, profile.as_deref(), n_ctx, extended));
                }
            }
            if let Some(e) = eng {
                e.stop().await;
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                for c in &rep.cases {
                    println!(
                        "{} {:<18} {:>5.1} s {:>6.1} tok/s  {:<40} {}",
                        if c.ok { "✓" } else { "✗" },
                        c.name,
                        c.secs,
                        c.tok_s,
                        c.calls.join(" → "),
                        c.detail
                    );
                }
                println!("{}/{} casos", rep.passed, rep.cases.len());
            }
        }
        AgentCmd::Ask {
            prompt,
            port,
            dir,
            mode,
            tools,
        } => {
            let mode = match mode.as_str() {
                "read_only" => Mode::ReadOnly,
                "auto" => Mode::Auto,
                _ => Mode::Ask,
            };
            let s = Settings::new(
                &format!("http://127.0.0.1:{port}"),
                Policy::new(mode, &dir),
                parse_groups(&tools)?,
            );
            let mut msgs = vec![
                serde_json::json!({"role": "system", "content": agent::system_prompt(&s)}),
                serde_json::json!({"role": "user", "content": prompt}),
            ];
            let no = std::sync::atomic::AtomicBool::new(false);
            let st = agent::run_turn(&s, &mut msgs, &ConsoleHost, &no)
                .await
                .map_err(anyhow::Error::msg)?;
            println!(
                "\n[{} pasos, {:.1} tok/s, fin: {}]",
                st.steps, st.tok_s, st.finish
            );
        }
        AgentCmd::Cost { port } => {
            for (g, n) in agent::tool_costs(&format!("http://127.0.0.1:{port}")).await {
                println!("{:<10} {n:>6} tokens", g.label());
            }
        }
    }
    Ok(())
}

async fn profile_cmd(cmd: ProfileCmd) -> Result<()> {
    use llmcc_core::{portable, tasks};
    let store = llmcc_core::Store::open_default()?;
    match cmd {
        ProfileCmd::List { model } => {
            let models = match model {
                Some(q) => vec![resolve_model(&store, &q)?],
                None => store.models()?,
            };
            for m in models {
                let ps = store.profiles(m.id)?;
                if ps.is_empty() {
                    continue;
                }
                println!("{} (id {})", m.display_name(), m.id);
                for p in ps {
                    let n = p.options.flatten().len();
                    println!(
                        "  {:<28} ctx {:>7}  puerto {}  {}{}",
                        p.name,
                        p.params.n_ctx,
                        p.port,
                        if n > 0 {
                            format!("{n} opciones avanzadas")
                        } else {
                            String::new()
                        },
                        p.task.map(|t| format!("  [{t}]")).unwrap_or_default()
                    );
                }
            }
        }
        ProfileCmd::Tasks { model, save, json } => {
            let rec = resolve_model(&store, &model)?;
            let m = read_model(&rec.path)?;
            let hw = detect_hardware();
            let budget = hw.budget(None);
            let a = calibrate::assumptions_for(Some(&store), hw.recommended_backend).0;
            let cat = match server_bin(None) {
                Ok(b) => catalog(&b).await.ok(),
                Err(_) => None,
            };
            let plans = tasks::plans(
                &m,
                &EstimateParams::default(),
                &budget,
                &a,
                rec.mmproj.as_deref(),
                cat.as_ref(),
            );
            if let Some(t) = save {
                let t = tasks::Task::parse(&t)
                    .context("tarea desconocida: chat, code, writing, reasoning, agent o vision")?;
                let p = plans.iter().find(|p| p.task == t).unwrap();
                if !p.available {
                    bail!(
                        "la plantilla {} no está disponible: {}",
                        p.label,
                        p.notes.join(" ")
                    );
                }
                store.save_profile_full(
                    rec.id,
                    &p.name,
                    &p.params,
                    18500,
                    &p.options,
                    Some(t.id()),
                )?;
                println!("Guardado el perfil «{}» en {}.", p.name, rec.display_name());
                return Ok(());
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&plans)?);
                return Ok(());
            }
            println!(
                "{} · {}",
                rec.display_name(),
                rec.quantization.as_deref().unwrap_or("?")
            );
            for p in &plans {
                println!(
                    "\n{} — {}{}",
                    p.name,
                    verdict_label(p.assessment.verdict),
                    if p.available { "" } else { " (no disponible)" }
                );
                println!("  {}", p.purpose);
                for n in &p.notes {
                    println!("  · {n}");
                }
                let o = p.options.flatten();
                if !o.is_empty() {
                    println!("  opciones: {}", params::option_args(&o).join(" "));
                }
            }
        }
        ProfileCmd::Export {
            model,
            profile,
            out,
            with_benchmark,
            sha256,
            include_private,
        } => {
            let rec = resolve_model(&store, &model)?;
            let p = store
                .profiles(rec.id)?
                .into_iter()
                .find(|p| p.name.eq_ignore_ascii_case(profile.trim()))
                .with_context(|| {
                    format!("{} no tiene el perfil «{profile}»", rec.display_name())
                })?;
            let hw = detect_hardware();
            let bin = server_bin(None).ok();
            let (version, cat) = match &bin {
                Some(b) => (
                    engine::server_version(b).await.ok().flatten(),
                    catalog(b).await.ok(),
                ),
                None => (None, None),
            };
            let bench = if with_benchmark {
                let b = store.benchmarks(Some(rec.id))?.into_iter().next();
                if b.is_none() {
                    eprintln!("Aviso: este modelo no tiene benchmarks guardados.");
                }
                b
            } else {
                None
            };
            let sha = if sha256 {
                eprintln!("Calculando el SHA-256 de {}…", rec.path.display());
                Some(portable::sha256_file(&rec.path)?)
            } else {
                None
            };
            let f = portable::export(&portable::ExportInput {
                profile: &p,
                model: &rec,
                hardware: Some(&hw),
                engine_version: version.as_deref(),
                benchmark: bench.as_ref(),
                catalog: cat.as_ref(),
                sha256: sha,
                include_private,
            });
            let json = out.as_ref().is_some_and(|o| {
                o.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            });
            let text = if json {
                portable::to_json(&f)
            } else {
                portable::to_yaml(&f)
            };
            match out {
                Some(o) => {
                    std::fs::write(&o, text)?;
                    println!("Exportado a {}", o.display());
                    if include_private {
                        println!("Incluye rutas y secretos: no lo compartas.");
                    }
                }
                None => print!("{text}"),
            }
        }
        ProfileCmd::Import {
            file,
            model,
            name,
            apply,
        } => {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("no puedo leer {}", file.display()))?;
            let bin = server_bin(None).ok();
            let cat = match &bin {
                Some(b) => catalog(b).await.ok(),
                None => None,
            };
            if cat.is_none() {
                println!(
                    "Aviso: sin llama-server no puedo comprobar las opciones contra tu versión."
                );
            }
            let imp = match portable::import(&text, cat.as_ref()) {
                Ok(i) => i,
                Err(errs) => {
                    println!("Perfil rechazado:");
                    for e in errs {
                        println!("  · {e}");
                    }
                    bail!("no se ha importado nada");
                }
            };
            let pf = &imp.file.profile;
            println!("Perfil «{}» para {}", pf.name, pf.model.file);
            if let Some(d) = &pf.description {
                println!("  Descripción (del autor): {d}");
            }
            for w in &imp.warnings {
                println!("  aviso: {w}");
            }
            let models = store.models()?;
            let rec = match model {
                Some(q) => resolve_model(&store, &q)?,
                None => portable::find_model(&imp.file, &models)
                    .cloned()
                    .with_context(|| {
                        format!(
                            "no tienes {} en la biblioteca{}; usa --model para elegir otro",
                            pf.model.file,
                            pf.model
                                .repository
                                .as_deref()
                                .map(|r| format!(" (descárgalo de {r})"))
                                .unwrap_or_default()
                        )
                    })?,
            };
            let m = read_model(&rec.path)?;
            let hw = detect_hardware();
            let budget = hw.budget(None);
            let a = calibrate::assumptions_for(Some(&store), hw.recommended_backend).0;
            let ad = portable::adapt(&imp.params, &m, imp.file.hardware.as_ref(), &budget, &a);
            let name = name.unwrap_or_else(|| pf.name.clone());
            let existing = store
                .profiles(rec.id)?
                .into_iter()
                .find(|p| p.name.eq_ignore_ascii_case(&name));
            println!("\nModelo: {} (id {})", rec.display_name(), rec.id);
            if existing.is_some() {
                println!("Sustituye al perfil «{name}» que ya tienes.");
            }
            println!("Cambios:");
            let changes = portable::diff(
                existing.as_ref().map(|p| (&p.params, &p.options, p.port)),
                (&ad.params, &imp.options, pf.port),
            );
            for c in &changes {
                println!(
                    "  {:<22} {} → {}",
                    c.field,
                    c.before.as_deref().unwrap_or("—"),
                    c.after.as_deref().unwrap_or("(se quita)")
                );
            }
            println!(
                "\nEn este PC: {}: {}",
                verdict_label(ad.assessment.verdict),
                ad.assessment.summary
            );
            for n in &ad.notes {
                println!("  · {n}");
            }
            if apply {
                let port = pf
                    .port
                    .or(existing.as_ref().map(|p| p.port))
                    .unwrap_or(18500);
                store.save_profile_full(
                    rec.id,
                    &name,
                    &ad.params,
                    port,
                    &imp.options,
                    pf.task.as_deref(),
                )?;
                println!("\nGuardado como «{name}».");
            } else {
                println!("\nNo se ha guardado nada: repite con --apply para guardarlo.");
            }
        }
    }
    Ok(())
}
