//! Diagnóstico: explica en lenguaje claro por qué falló llama-server y qué
//! hacer, y comprueba el equipo con un clic (motor, drivers, disco, VRAM
//! ocupada por otros, puerto).
//!
//! - [`analyze`] lee el registro de llama-server (y lo que se sabe del
//!   lanzamiento: contexto pedido, el del modelo, memoria compartida durante la
//!   carga…) y devuelve [`Finding`]s ordenados por gravedad.
//! - [`from_engine_error`] hace lo mismo a partir de un [`EngineError`] (puerto
//!   ocupado, flag no admitido, terminó durante la carga…).
//! - [`checks`] son las comprobaciones del sistema.
//! - [`redact`] quita rutas privadas, el nombre de usuario y tokens de un texto:
//!   el informe que se copia ([`Report::to_text`]) pasa siempre por ahí.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::engine::EngineError;

const MIB: u64 = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    VulkanOom,
    CudaOom,
    HostOom,
    AllocFailed,
    PortInUse,
    NoChatTemplate,
    TemplateError,
    UnsupportedFlag,
    ModelMissing,
    CorruptModel,
    MissingSplit,
    UnsupportedArch,
    ContextOverTrain,
    SharedSpill,
    SlowMmap,
    EngineMissing,
    Crashed,
    /// Otro programa terminó el proceso (taskkill /F, un vigilante…).
    KilledExternally,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Finding {
    pub problem: Problem,
    pub severity: Severity,
    pub title: String,
    /// Qué ha pasado, en lenguaje claro.
    pub explanation: String,
    /// Qué hacer, en orden.
    pub fixes: Vec<String>,
    /// La línea del registro que lo delata (sin rutas privadas).
    pub evidence: Option<String>,
}

/// Lo que se sabe del lanzamiento, además del registro.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoadContext {
    pub exit_code: Option<i32>,
    pub port: Option<u16>,
    /// Contexto pedido (`-c`).
    pub n_ctx: Option<u64>,
    /// Contexto de entrenamiento del modelo.
    pub n_ctx_train: Option<u64>,
    pub has_chat_template: Option<bool>,
    pub model_bytes: Option<u64>,
    /// VRAM libre antes de cargar (GPU elegida).
    pub vram_free: Option<u64>,
    /// Crecimiento de la memoria de GPU **compartida** del proceso durante la
    /// carga (contadores PDH).
    pub shared_growth: Option<u64>,
    /// Segundos que tardó en cargar (o en fallar).
    pub load_secs: Option<f64>,
    /// La carga usaba mmap.
    pub mmap: Option<bool>,
    /// El modelo está en un disco giratorio o en red.
    pub slow_disk: Option<bool>,
    pub backend: Option<String>,
}

fn f(
    problem: Problem,
    severity: Severity,
    title: &str,
    explanation: String,
    fixes: &[&str],
    evidence: Option<&str>,
) -> Finding {
    Finding {
        problem,
        severity,
        title: title.into(),
        explanation,
        fixes: fixes.iter().map(|s| s.to_string()).collect(),
        evidence: evidence.map(|e| redact(strip_ts(e).trim())),
    }
}

/// Quita la marca de tiempo y el nivel (`0.00.144.891 E `) del principio de una línea.
fn strip_ts(l: &str) -> &str {
    let t = l.trim_start();
    let mut it = t.splitn(3, ' ');
    match (it.next(), it.next(), it.next()) {
        (Some(ts), Some(lv), Some(rest))
            if ts.chars().all(|c| c.is_ascii_digit() || c == '.')
                && ts.contains('.')
                && lv.len() == 1 =>
        {
            rest
        }
        _ => t,
    }
}

fn find<'a>(lines: &'a [String], pats: &[&str]) -> Option<&'a str> {
    lines.iter().map(|s| s.as_str()).find(|l| {
        let low = l.to_ascii_lowercase();
        pats.iter().any(|p| low.contains(&p.to_ascii_lowercase()))
    })
}

/// Texto entre comillas simples después de `marker`.
fn quoted_after<'a>(l: &'a str, marker: &str) -> Option<&'a str> {
    let i = l.find(marker)? + marker.len();
    let rest = &l[i..];
    let rest = rest.trim_start().strip_prefix('\'')?;
    Some(&rest[..rest.find('\'')?])
}

/// Primer número tras `marker`.
fn number_after(l: &str, marker: &str) -> Option<u64> {
    let i = l.find(marker)? + marker.len();
    let d: String = l[i..]
        .trim_start_matches([' ', '(', '=', ':'])
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    d.parse().ok()
}

/// Bytes de los buffers de GPU que llama-server dice haber reservado
/// (`Vulkan0 model buffer size = 1040.82 MiB`, KV y compute).
pub fn device_buffers(lines: &[String]) -> u64 {
    let mut total = 0.0;
    for l in lines {
        let Some(i) = l.find(" buffer size") else {
            continue;
        };
        let head = &l[..i];
        let dev = head
            .split_whitespace()
            .rev()
            .nth(1)
            .or_else(|| head.split_whitespace().last())
            .unwrap_or("");
        let dev_up = dev.to_ascii_uppercase();
        let gpu = (dev_up.starts_with("VULKAN")
            || dev_up.starts_with("CUDA")
            || dev_up.starts_with("ROCM")
            || dev_up.starts_with("HIP"))
            && !dev_up.contains("HOST");
        if !gpu {
            continue;
        }
        let tail = &l[i..];
        let Some(eq) = tail.find('=') else { continue };
        let num: String = tail[eq + 1..]
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if let Ok(v) = num.parse::<f64>() {
            total += v;
        }
    }
    (total * MIB as f64) as u64
}

/// Explica un registro de llama-server.
pub fn analyze(lines: &[String], ctx: &LoadContext) -> Vec<Finding> {
    let mut out: Vec<Finding> = Vec::new();
    let has = |p: Problem, out: &Vec<Finding>| out.iter().any(|x| x.problem == p);

    // Memoria de la GPU agotada.
    if let Some(l) = find(
        lines,
        &[
            "ErrorOutOfDeviceMemory",
            "ggml_vulkan: Device memory allocation",
            "failed to allocate Vulkan",
            "vk::Device::allocateMemory",
        ],
    ) {
        out.push(f(
            Problem::VulkanOom,
            Severity::Error,
            "La GPU se quedó sin memoria (Vulkan)",
            "llama-server pidió más VRAM de la que el driver pudo darle al cargar el modelo o reservar la caché KV.".into(),
            &[
                "Baja el contexto (-c) o usa caché KV cuantizada (-ctk q8_0 -ctv q8_0, con Flash Attention).",
                "Descarga menos capas en la GPU (-ngl) o, en modelos MoE, deja expertos en la CPU (--n-cpu-moe).",
                "Cierra lo que esté usando la GPU (Diagnóstico → VRAM ocupada) o usa Focus.",
                "Elige una cuantización más pequeña del modelo.",
            ],
            Some(l),
        ));
    }
    if let Some(l) = find(
        lines,
        &[
            "CUDA error: out of memory",
            "cudaMalloc failed",
            "failed to allocate CUDA",
            "CUDA_ERROR_OUT_OF_MEMORY",
        ],
    ) {
        out.push(f(
            Problem::CudaOom,
            Severity::Error,
            "La GPU se quedó sin memoria (CUDA)",
            "CUDA no pudo reservar la VRAM que necesitaban los pesos, la caché KV o los buffers de cálculo.".into(),
            &[
                "Baja el contexto (-c) o cuantiza la caché KV (-ctk q8_0 -ctv q8_0).",
                "Reduce -ngl o, en MoE, sube --n-cpu-moe.",
                "Cierra otras aplicaciones que usen la GPU (juegos, navegadores con aceleración, otro llama-server).",
                "Baja -b/-ub si el fallo es en «compute buffer».",
            ],
            Some(l),
        ));
    }
    if let Some(l) = find(
        lines,
        &[
            "std::bad_alloc",
            "failed to allocate CPU",
            "unable to allocate CPU",
            "not enough memory",
        ],
    ) {
        out.push(f(
            Problem::HostOom,
            Severity::Error,
            "No hay RAM suficiente",
            "El sistema no pudo dar a llama-server la memoria que pidió (pesos en la CPU, caché KV en RAM o buffers).".into(),
            &[
                "Cierra aplicaciones (Focus) o baja el contexto.",
                "Descarga más capas en la GPU si hay VRAM libre.",
                "Usa una cuantización más pequeña.",
            ],
            Some(l),
        ));
    }
    if !has(Problem::VulkanOom, &out)
        && !has(Problem::CudaOom, &out)
        && !has(Problem::HostOom, &out)
        && let Some(l) = find(
            lines,
            &[
                "failed to allocate compute",
                "failed to allocate buffer",
                "failed to allocate output buffer",
                "failed to allocate memory",
            ],
        )
    {
        out.push(f(
            Problem::AllocFailed,
            Severity::Error,
            "No se pudo reservar memoria",
            "Falló una reserva de memoria durante la carga; casi siempre es por falta de VRAM o RAM para esa configuración.".into(),
            &[
                "Baja el contexto o el tamaño de lote (-b/-ub).",
                "Reduce -ngl o cuantiza la caché KV.",
                "Libera memoria con Focus antes de cargar.",
            ],
            Some(l),
        ));
    }

    // Puerto ocupado.
    if let Some(l) = find(
        lines,
        &[
            "couldn't bind HTTP server socket",
            "Failed to bind IP address",
            "address already in use",
            "Only one usage of each socket address",
        ],
    ) {
        let port = number_after(l, "port:").or(ctx.port.map(u64::from));
        out.push(f(
            Problem::PortInUse,
            Severity::Error,
            "El puerto ya está en uso",
            format!(
                "Otro programa (quizá otro llama-server) ya escucha en el puerto{}.",
                port.map(|p| format!(" {p}")).unwrap_or_default()
            ),
            &[
                "Elige otro puerto en el Simulador.",
                "Mira en Diagnóstico qué llama-server sigue en marcha y ciérralo si es tuyo.",
            ],
            Some(l),
        ));
    }

    // Flag no admitido.
    if let Some(l) = find(
        lines,
        &[
            "error: invalid argument:",
            "unknown argument:",
            "error: unknown option",
        ],
    ) {
        let flag = l
            .rsplit(':')
            .next()
            .map(|s| s.trim().to_string())
            .filter(|s| s.starts_with('-'));
        out.push(f(
            Problem::UnsupportedFlag,
            Severity::Error,
            "Esta versión de llama-server no conoce una opción",
            format!(
                "llama-server rechazó {} y se cerró sin cargar nada. Las opciones cambian entre versiones.",
                flag.as_deref().map(|x| format!("«{x}»")).unwrap_or("una opción".into())
            ),
            &[
                "Quita esa opción del perfil (modo avanzado → Solo los cambiados).",
                "Actualiza el motor en la página Motor: el catálogo de opciones se lee de su --help.",
            ],
            Some(l),
        ));
    }

    // Arquitectura.
    if let Some(l) = find(
        lines,
        &[
            "unknown model architecture",
            "unsupported model architecture",
        ],
    ) {
        let arch = quoted_after(l, "architecture:").unwrap_or("?");
        out.push(f(
            Problem::UnsupportedArch,
            Severity::Error,
            "Arquitectura de modelo no soportada",
            format!("Este llama-server no sabe ejecutar modelos «{arch}». Suele pasar con modelos muy nuevos o conversiones experimentales."),
            &[
                "Actualiza llama.cpp a la última versión (página Motor).",
                "Si ya es la última, ese modelo aún no está soportado: busca otra conversión o espera a que lo añadan.",
            ],
            Some(l),
        ));
    }

    // Partes que faltan, modelo inexistente o corrupto.
    let split_line = find(
        lines,
        &[
            "failed to load GGUF split",
            "invalid split count",
            "incomplete model:",
            "invalid split file",
            "missing key",
        ],
    )
    .or_else(|| find(lines, &["failed to open GGUF file"]).filter(|l| is_split_name(l)));
    if let Some(l) = split_line {
        out.push(f(
            Problem::MissingSplit,
            Severity::Error,
            "Faltan partes del modelo",
            "El modelo está dividido en varios archivos (…-00001-of-0000N.gguf) y falta alguno o no se descargó entero.".into(),
            &[
                "Descarga todas las partes en la misma carpeta, con sus nombres originales.",
                "Abre siempre la primera parte (-00001-of-…); llama.cpp carga las demás solo.",
                "Si una parte se cortó, bórrala y vuelve a descargarla (Descubrir reanuda descargas).",
            ],
            Some(l),
        ));
    } else if let Some(l) = find(
        lines,
        &[
            "not within the file bounds",
            "failed to read magic",
            "invalid magic characters",
            "failed to read tensor",
            "failed to read key-value",
            "failed to read header",
            "corrupted or incomplete",
        ],
    ) {
        out.push(f(
            Problem::CorruptModel,
            Severity::Error,
            "El archivo del modelo está dañado o incompleto",
            "Al leer el GGUF faltan datos o la cabecera no es válida: la descarga se cortó o el archivo se dañó.".into(),
            &[
                "Vuelve a descargarlo (en Descubrir se comprueba el SHA-256 si el repositorio lo publica).",
                "Comprueba que el disco tiene espacio libre y no da errores.",
            ],
            Some(l),
        ));
    } else if let Some(l) = find(
        lines,
        &["failed to open GGUF file", "no se encuentra el modelo"],
    ) {
        out.push(f(
            Problem::ModelMissing,
            Severity::Error,
            "No se encuentra el archivo del modelo",
            "La ruta del modelo no existe o no se puede abrir (se movió, se borró o está en un disco desconectado).".into(),
            &[
                "Vuelve a escanear la Biblioteca o arrastra el .gguf al Simulador.",
                "Si está en un disco externo o de red, conéctalo.",
            ],
            Some(l),
        ));
    }

    // Plantilla de chat.
    if let Some(l) = find(
        lines,
        &[
            "chat template parsing error",
            "failed to initialize chat template",
            "failed to apply chat template",
            "supplied chat template is not supported",
            "does not have a chat template",
        ],
    ) {
        out.push(f(
            Problem::TemplateError,
            Severity::Error,
            "Problema con la plantilla de chat",
            "La plantilla de chat del modelo no se pudo interpretar, así que el servidor no sabe dar formato a la conversación.".into(),
            &[
                "Prueba con --jinja (o sin él: --no-jinja) en modo avanzado.",
                "Indica una plantilla conocida con --chat-template (p. ej. chatml) o un archivo con --chat-template-file.",
                "Actualiza llama.cpp: el intérprete de plantillas mejora a menudo.",
            ],
            Some(l),
        ));
    } else if ctx.has_chat_template == Some(false) {
        out.push(f(
            Problem::NoChatTemplate,
            Severity::Warning,
            "El modelo no trae plantilla de chat",
            "El GGUF no incluye tokenizer.chat_template: llama-server usará una genérica y las respuestas pueden salir con formato raro o sin parar.".into(),
            &[
                "Si es un modelo base (no «instruct»), úsalo para completar texto, no para chatear.",
                "Indica la plantilla de su familia con --chat-template (chatml, llama3, gemma…).",
            ],
            None,
        ));
    }

    // Contexto mayor que el de entrenamiento.
    let over = find(
        lines,
        &[
            "possible training context overflow",
            "exceeds the training context",
        ],
    );
    let (req, train) = match over {
        Some(l) => (
            number_after(l, "n_ctx_seq").or(ctx.n_ctx),
            number_after(l, "n_ctx_train").or(ctx.n_ctx_train),
        ),
        None => (ctx.n_ctx, ctx.n_ctx_train),
    };
    if let (Some(r), Some(t)) = (req, train)
        && r > t
        && (over.is_some() || ctx.n_ctx.is_some())
    {
        out.push(f(
            Problem::ContextOverTrain,
            Severity::Warning,
            "Contexto mayor que el de entrenamiento",
            format!("Pediste {r} tokens de contexto y el modelo se entrenó con {t}. Más allá de eso la calidad cae (o el servidor lo recorta) y la caché KV ocupa memoria de más."),
            &[
                "Baja -c al contexto de entrenamiento o menos.",
                "Si de verdad necesitas más, usa escalado RoPE/YaRN (--rope-scaling yarn) sabiendo que pierde calidad.",
            ],
            over,
        ));
    }

    // Desbordamiento a memoria compartida.
    let buffers = device_buffers(lines);
    let spill_pdh = ctx.shared_growth.filter(|g| *g >= 512 * MIB);
    let spill_log = ctx
        .vram_free
        .or_else(|| log_vram_free(lines))
        .filter(|free| buffers > free + 256 * MIB)
        .map(|free| buffers - free);
    if spill_pdh.is_some() || spill_log.is_some() {
        let amount = spill_pdh.or(spill_log).unwrap_or(0);
        out.push(f(
            Problem::SharedSpill,
            Severity::Warning,
            "Parte del modelo se fue a memoria compartida",
            format!(
                "El driver no dio error, pero unos {} MiB que debían ir a la VRAM acabaron en la memoria compartida (RAM a través del bus): todo irá mucho más lento.",
                amount / MIB
            ),
            &[
                "Baja el contexto o cuantiza la caché KV.",
                "Reduce -ngl o sube --n-cpu-moe hasta que quepa en la VRAM dedicada.",
                "Libera VRAM: cierra lo que la use o activa Focus.",
            ],
            None,
        ));
    }

    // Lentitud por mmap.
    let mmap_hint = find(
        lines,
        &[
            "consider using --load-mode none",
            "consider using --no-mmap",
        ],
    );
    let slow = match (ctx.load_secs, ctx.model_bytes, ctx.mmap) {
        (Some(s), Some(b), Some(true)) if s > 20.0 => {
            let mbps = b as f64 / MIB as f64 / s;
            (mbps < 150.0 || ctx.slow_disk == Some(true)).then_some(mbps)
        }
        _ => None,
    };
    if mmap_hint.is_some() || slow.is_some() {
        out.push(f(
            Problem::SlowMmap,
            Severity::Warning,
            "Carga lenta por mmap",
            match slow {
                Some(m) if cfg!(windows) => format!("La carga leyó a unos {m:.0} MB/s con mmap: Windows va trayendo el archivo a trozos desde el disco, y en discos lentos, de red o con poca RAM libre eso se nota mucho."),
                Some(m) => format!("La carga leyó a unos {m:.0} MB/s con mmap: el sistema va trayendo el archivo a trozos desde el disco, y en discos lentos, de red o con poca RAM libre eso se nota mucho."),
                None => "llama-server avisa de que con esta configuración (tensores en la CPU con mmap) la carga y la inferencia son más lentas.".into(),
            },
            &[
                "Prueba «Cargar con mmap» desactivado (--load-mode none / --no-mmap): lee el archivo de una vez.",
                "Mueve el modelo a un SSD local.",
            ],
            mmap_hint,
        ));
    }

    // Cierre brusco.
    let assert_line = find(
        lines,
        &[
            "GGML_ASSERT",
            "pre-allocated tensor",
            ": error: ",
            "abort()",
        ],
    )
    .filter(|l| l.contains(".cpp:") || l.contains("GGML_ASSERT"));
    let crash_code = ctx.exit_code.filter(|c| *c < 0 || *c > 255);
    if out.iter().all(|x| x.severity != Severity::Error)
        && (assert_line.is_some() || crash_code.is_some())
    {
        out.push(f(
            Problem::Crashed,
            Severity::Error,
            "llama-server se cerró de golpe",
            format!(
                "El proceso terminó con un fallo interno{}. Suele deberse a una combinación de opciones que esta versión no soporta, a un modelo raro o a un error del propio llama.cpp.",
                crash_code.map(|c| format!(" (código 0x{:08X})", c as u32)).unwrap_or_default()
            ),
            &[
                "Vuelve a los valores recomendados (Simulador → Restablecer todo) y cambia las opciones de una en una.",
                "Si el contexto es muy grande, bájalo.",
                "Actualiza llama.cpp o prueba otra versión instalada (página Motor).",
            ],
            assert_line,
        ));
    }

    // Terminado desde fuera: código 1 sin ninguna línea de error ni de salida
    // ordenada. Es lo que deja `taskkill /F` (y TerminateProcess con 1).
    let has_error_line = lines
        .iter()
        .any(|l| l.split_whitespace().nth(1) == Some("E"));
    let clean_exit = find(
        lines,
        &[
            "exiting due to",
            "cleaning up before exit",
            "received signal",
        ],
    )
    .is_some();
    // Lo que se deduce de las medidas (memoria compartida, mmap lento…) no sirve
    // si la carga se cortó desde fuera: se quita para no proponer bajar el
    // contexto o la caché cuando el modelo no tenía ningún problema.
    let only_inferred = out.iter().all(|x| {
        matches!(
            x.problem,
            Problem::SharedSpill
                | Problem::SlowMmap
                | Problem::ContextOverTrain
                | Problem::NoChatTemplate
        )
    });
    if ctx.exit_code == Some(1) && only_inferred && !has_error_line && !clean_exit {
        out.retain(|x| !matches!(x.problem, Problem::SharedSpill | Problem::SlowMmap));
        out.push(f(
            Problem::KilledExternally,
            Severity::Error,
            "Otro programa cerró llama-server",
            "El proceso terminó con el código 1 sin escribir ningún error: así acaba cuando otro programa lo termina a la fuerza (taskkill /F). No es un fallo del modelo ni de la configuración.".into(),
            &[
                "Busca otro gestor de IA local que vigile o cierre los llama-server que no ha lanzado él (un vigilante, un router, un script de arranque) y páusalo mientras usas LLMCC.",
                "Si lo cierra cada pocos segundos, lo verás en el registro: la carga se corta siempre en un punto distinto.",
                "Las medidas de esta ejecución (memoria, velocidad) están incompletas: no las tengas en cuenta.",
            ],
            lines.last().map(|l| l.as_str()),
        ));
    }

    out.sort_by_key(|x| std::cmp::Reverse(x.severity));
    out
}

fn is_split_name(l: &str) -> bool {
    let low = l.to_ascii_lowercase();
    low.find("-of-").is_some_and(|i| {
        let before = &low[..i];
        before.len() >= 6
            && before[before.len() - 5..]
                .chars()
                .all(|c| c.is_ascii_digit())
    })
}

/// Diagnóstico de un error al lanzar.
pub fn from_engine_error(e: &EngineError, ctx: &LoadContext) -> Vec<Finding> {
    match e {
        EngineError::PortInUse(p) => analyze(
            &[format!("couldn't bind HTTP server socket, port: {p}")],
            ctx,
        ),
        EngineError::UnsupportedFlags(list) => vec![f(
            Problem::UnsupportedFlag,
            Severity::Error,
            "Esta versión de llama-server no conoce una opción",
            format!("LLMCC no lanzó el motor porque esta versión no admite: {list}."),
            &["Quita esas opciones del perfil o actualiza el motor."],
            None,
        )],
        EngineError::MissingDll(msg) => vec![f(
            Problem::EngineMissing,
            Severity::Error,
            "A llama-server le falta una DLL",
            msg.clone(),
            &[
                "Descarga un motor desde la página Motor (Vulkan funciona con cualquier GPU).",
                "Si es la versión CUDA, descomprime también el zip «cudart» de la misma versión en su carpeta.",
            ],
            None,
        )],
        EngineError::BinaryNotFound(_) | EngineError::Spawn(_) => vec![f(
            Problem::EngineMissing,
            Severity::Error,
            "No se encuentra o no arranca llama-server",
            "La ruta del motor no existe, le falta alguna DLL o el antivirus lo bloquea.".into(),
            &[
                "Instala un motor desde la página Motor o elige otro llama-server.exe.",
                "Si el antivirus lo puso en cuarentena, restáuralo y añade una excepción.",
            ],
            Some(&e.to_string()),
        )],
        EngineError::ModelNotFound(p) => analyze(
            &[format!("failed to open GGUF file '{}'", p.display())],
            ctx,
        ),
        EngineError::ExitedDuringLoad { code, tail } => {
            let lines: Vec<String> = tail.lines().map(String::from).collect();
            let mut c = ctx.clone();
            c.exit_code = *code;
            analyze(&lines, &c)
        }
        EngineError::Timeout(d) => vec![f(
            Problem::SlowMmap,
            Severity::Warning,
            "La carga tardó demasiado",
            format!("llama-server no estuvo listo en {} s.", d.as_secs()),
            &[
                "Si el disco es lento, prueba sin mmap o mueve el modelo a un SSD.",
                if cfg!(windows) {
                    "Si la memoria está al límite, Windows puede estar paginando: libera RAM."
                } else {
                    "Si la memoria está al límite, el sistema puede estar usando la memoria de intercambio (swap): libera RAM."
                },
            ],
            None,
        )],
    }
}

// --- Anonimizar ------------------------------------------------------------------

/// Quita rutas (deja solo el nombre del archivo), el nombre de usuario y
/// tokens/claves de un texto.
pub fn redact(text: &str) -> String {
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_default();
    redact_with(text, &user)
}

pub fn redact_with(text: &str, user: &str) -> String {
    let mut s = redact_paths(text);
    s = redact_secrets(&s);
    if user.len() >= 3 {
        s = replace_ci(&s, user, "<usuario>");
    }
    s
}

fn replace_ci(s: &str, needle: &str, with: &str) -> String {
    let low = s.to_lowercase();
    let n = needle.to_lowercase();
    if low.len() != s.len() {
        return s.replace(needle, with);
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(j) = low[i..].find(&n) {
        out.push_str(&s[i..i + j]);
        out.push_str(with);
        i += j + n.len();
    }
    out.push_str(&s[i..]);
    out
}

fn path_start(b: &[u8], i: usize) -> bool {
    // C:\ o C:/ ; \\servidor ; /home/ /Users/ /mnt/ /media/
    let drive = i + 2 < b.len()
        && b[i].is_ascii_alphabetic()
        && b[i + 1] == b':'
        && (b[i + 2] == b'\\' || b[i + 2] == b'/')
        && (i == 0 || !b[i - 1].is_ascii_alphanumeric());
    let unc = i + 2 < b.len()
        && b[i] == b'\\'
        && b[i + 1] == b'\\'
        && b[i + 2].is_ascii_alphanumeric()
        && (i == 0 || b[i - 1] != b'\\');
    let unix = b[i] == b'/'
        && (i == 0 || matches!(b[i - 1], b' ' | b'\'' | b'"' | b'=' | b'('))
        && ["/home/", "/Users/", "/mnt/", "/media/", "/root/", "/tmp/"]
            .iter()
            .any(|p| b[i..].starts_with(p.as_bytes()));
    drive || unc || unix
}

fn redact_paths(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut last = 0;
    while i < b.len() {
        if path_start(b, i) {
            // Hasta comilla, salto de línea, coma, «, » o « (».
            let mut j = i;
            while j < b.len() {
                let c = b[j];
                if matches!(c, b'\'' | b'"' | b'\n' | b'\r' | b',' | b'<' | b'>' | b'|')
                    || (c == b' ' && j + 1 < b.len() && b[j + 1] == b'(')
                    || (c == b' ' && j + 1 < b.len() && b[j + 1] == b'-')
                {
                    break;
                }
                j += 1;
            }
            let p = text[i..j].trim_end_matches([' ', '.', ')', ':']);
            let end = i + p.len();
            let name = p.rsplit(['\\', '/']).find(|x| !x.is_empty()).unwrap_or("");
            // Una unidad sola («C:\») no es privada.
            if p.len() <= 3 {
                i += 1;
                continue;
            }
            out.push_str(&text[last..i]);
            out.push_str("…\\");
            out.push_str(name);
            last = end;
            i = end.max(i + 1);
        } else {
            i += 1;
        }
    }
    out.push_str(&text[last..]);
    out
}

fn redact_secrets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_flag = false;
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let mut first = true;
        for tok in line.split(' ') {
            if !first {
                out.push(' ');
            }
            first = false;
            let low = tok.to_ascii_lowercase();
            let secret_prefix = ["hf_", "sk-", "ghp_", "gho_", "xoxb-", "glpat-"]
                .iter()
                .any(|p| low.starts_with(p) && tok.len() >= p.len() + 8);
            let after_flag = prev_flag && !tok.starts_with('-');
            if secret_prefix || after_flag {
                out.push_str("<oculto>");
            } else if let Some((k, _)) = tok.split_once('=').filter(|(k, _)| is_secret_flag(k)) {
                out.push_str(k);
                out.push_str("=<oculto>");
            } else {
                out.push_str(tok);
            }
            prev_flag = is_secret_flag(&low) || low == "bearer" || low == "authorization:";
        }
        prev_flag = false;
    }
    out
}

fn is_secret_flag(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    matches!(
        k.as_str(),
        "--api-key"
            | "--hf-token"
            | "-hft"
            | "--api-key-file"
            | "--ssl-key-file"
            | "token"
            | "api_key"
    ) || k.ends_with("_token")
        || k.ends_with("-token")
}

// --- Comprobaciones del sistema -------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Fail,
    Skip,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    pub id: String,
    pub label: String,
    pub status: Status,
    pub detail: String,
    pub fix: Option<String>,
}

fn check(id: &str, label: &str, status: Status, detail: String, fix: Option<&str>) -> Check {
    Check {
        id: id.into(),
        label: label.into(),
        status,
        detail,
        fix: fix.map(String::from),
    }
}

/// Qué comprobar.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CheckInput {
    pub server: Option<PathBuf>,
    pub model: Option<PathBuf>,
    pub port: Option<u16>,
    /// PID del llama-server que gestiona LLMCC (no cuenta como «otros»).
    pub managed_pid: Option<u32>,
}

/// VRAM libre que llama-server vio al elegir dispositivos («using device
/// Vulkan0 (…) - 15419 MiB free»), sumada si usa varios. Sirve cuando se
/// explica un registro guardado y no se midió antes de cargar.
fn log_vram_free(lines: &[String]) -> Option<u64> {
    let mut total = 0u64;
    let mut any = false;
    for l in lines.iter().filter(|l| l.contains("using device ")) {
        let Some(head) = l.trim_end().strip_suffix(" MiB free") else {
            continue;
        };
        if let Some(n) = head
            .rsplit([' ', '-'])
            .next()
            .and_then(|x| x.parse::<u64>().ok())
        {
            total += n * MIB;
            any = true;
        }
    }
    any.then_some(total)
}

/// Dispositivos que ve el motor (`--list-devices`).
pub fn parse_devices(out: &str) -> Vec<(String, String, Option<u64>, Option<u64>)> {
    out.lines()
        .filter_map(|l| {
            let t = l.trim();
            let (dev, rest) = t.split_once(": ")?;
            if dev.contains(' ') || !dev.chars().last()?.is_ascii_digit() {
                return None;
            }
            let (name, mem) = match rest.rfind(" (") {
                Some(i) => (&rest[..i], &rest[i + 2..]),
                None => (rest, ""),
            };
            let nums: Vec<u64> = mem
                .split([',', ' ', ')'])
                .filter_map(|x| x.parse().ok())
                .collect();
            Some((
                dev.to_string(),
                name.to_string(),
                nums.first().map(|m| m * MIB),
                nums.get(1).map(|m| m * MIB),
            ))
        })
        .collect()
}

fn run_capture(bin: &Path, args: &[&str]) -> Option<String> {
    let mut c = crate::proc::cmd(bin);
    crate::engine::lib_dir_env(&mut c);
    c.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let o = c.output().ok()?;
    let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&o.stderr));
    Some(s)
}

/// Comprobaciones de un clic. Tarda unos segundos (lanza `--version` y
/// `--list-devices`).
pub fn checks(input: &CheckInput) -> Vec<Check> {
    let mut v = Vec::new();
    let hw = crate::hardware::detect();

    // Motor.
    let mut devices = Vec::new();
    let mut engine_ran = false;
    match &input.server {
        Some(bin) if bin.is_file() => {
            let ver = run_capture(bin, &["--version"]).unwrap_or_default();
            let line = ver
                .lines()
                .find(|l| l.contains("version"))
                .unwrap_or("")
                .trim()
                .to_string();
            if line.is_empty() {
                v.push(check(
                    "engine",
                    "Motor (llama-server)",
                    Status::Fail,
                    "El ejecutable existe pero no responde a --version (¿le faltan DLL o lo bloquea el antivirus?).".into(),
                    Some("Reinstala el motor desde la página Motor."),
                ));
            } else {
                v.push(check(
                    "engine",
                    "Motor (llama-server)",
                    Status::Ok,
                    format!(
                        "{line} · {}",
                        bin.file_name()
                            .map(|n| n.to_string_lossy())
                            .unwrap_or_default()
                    ),
                    None,
                ));
                devices = parse_devices(&run_capture(bin, &["--list-devices"]).unwrap_or_default());
                engine_ran = true;
            }
        }
        Some(_) => v.push(check(
            "engine",
            "Motor (llama-server)",
            Status::Fail,
            "La ruta del motor no existe.".into(),
            Some("Elige un llama-server.exe o instala uno en la página Motor."),
        )),
        None => v.push(check(
            "engine",
            "Motor (llama-server)",
            Status::Fail,
            "No hay ningún motor configurado.".into(),
            Some("Instala un motor en la página Motor."),
        )),
    }

    // Drivers: Vulkan y CUDA.
    let sys32 = PathBuf::from(crate::services::windir()).join("System32");
    let has_nvidia = hw
        .gpus
        .iter()
        .any(|g| g.vendor == crate::hardware::GpuVendor::Nvidia);
    let vk_dll = sys32.join("vulkan-1.dll").is_file();
    let vk_devs: Vec<_> = devices
        .iter()
        .filter(|d| d.0.starts_with("Vulkan"))
        .collect();
    let cuda_devs: Vec<_> = devices.iter().filter(|d| d.0.starts_with("CUDA")).collect();
    if cfg!(windows) {
        let (st, detail, fix) = if !vk_devs.is_empty() {
            (
                Status::Ok,
                vk_devs
                    .iter()
                    .map(|d| format!("{}: {}", d.0, d.1))
                    .collect::<Vec<_>>()
                    .join(" · "),
                None,
            )
        } else if vk_dll && !engine_ran {
            // Sin motor que funcione no se puede preguntar por dispositivos: el
            // fallo ya está en «Motor»; aquí no se repite como aviso.
            (
                Status::Ok,
                "vulkan-1.dll está instalado (los dispositivos se listan cuando haya un motor)."
                    .into(),
                None,
            )
        } else if vk_dll {
            (
                Status::Warn,
                "vulkan-1.dll está instalado, pero el motor no listó dispositivos Vulkan (puede ser un motor CUDA o CPU).".into(),
                Some("Si usas un motor Vulkan y no ve la GPU, actualiza el driver de la tarjeta gráfica."),
            )
        } else {
            (
                Status::Fail,
                "No está el cargador de Vulkan (vulkan-1.dll).".into(),
                Some("Instala o actualiza el driver de la GPU (AMD Adrenalin, NVIDIA o Intel)."),
            )
        };
        v.push(check("vulkan", "Driver Vulkan", st, detail, fix));
    }
    if has_nvidia || !cuda_devs.is_empty() {
        let nvcuda = sys32.join("nvcuda.dll").is_file();
        let (st, detail, fix) = match (nvcuda, cuda_devs.is_empty()) {
            (true, false) => (
                Status::Ok,
                cuda_devs
                    .iter()
                    .map(|d| format!("{}: {}", d.0, d.1))
                    .collect::<Vec<_>>()
                    .join(" · "),
                None,
            ),
            (true, true) => (
                Status::Ok,
                "Driver NVIDIA con CUDA instalado (el motor actual no es CUDA).".into(),
                None,
            ),
            (false, _) => (
                Status::Fail,
                "Hay una GPU NVIDIA pero falta nvcuda.dll.".into(),
                Some("Instala el driver de NVIDIA."),
            ),
        };
        v.push(check("cuda", "Driver CUDA", st, detail, fix));
    } else {
        v.push(check(
            "cuda",
            "Driver CUDA",
            Status::Skip,
            "No hay GPU NVIDIA: no hace falta.".into(),
            None,
        ));
    }

    // Disco.
    let data_dir = Some(crate::paths::data_dir());
    let model_dir = input
        .model
        .as_ref()
        .and_then(|m| m.parent().map(Path::to_path_buf));
    for (id, label, dir) in [
        ("disk_models", "Disco de los modelos", model_dir),
        ("disk_data", "Disco de datos de LLMCC", data_dir),
    ] {
        let Some(dir) = dir else { continue };
        let disk = hw
            .disks
            .iter()
            .filter(|d| dir.starts_with(&d.mount_point))
            .max_by_key(|d| d.mount_point.len());
        match disk {
            Some(d) => {
                let gib = d.available as f64 / (1u64 << 30) as f64;
                let st = if gib < 5.0 {
                    Status::Fail
                } else if gib < 30.0 {
                    Status::Warn
                } else {
                    Status::Ok
                };
                v.push(check(
                    id,
                    label,
                    st,
                    format!("{} libres en {}", fmt_gib(d.available), d.mount_point),
                    (st != Status::Ok).then_some("Libera espacio: las descargas y la caché de compilación de Vulkan lo necesitan."),
                ));
            }
            None => v.push(check(
                id,
                label,
                Status::Skip,
                "No se pudo identificar el disco.".into(),
                None,
            )),
        }
    }

    // VRAM ocupada por otros y puerto.
    let gpu = hw.primary_gpu().map(|(_, g)| g.clone());
    let pf = crate::preflight::check(
        gpu.as_ref().and_then(|g| g.luid.as_deref()),
        input.port.unwrap_or(8080),
        input.managed_pid,
    );
    let others: Vec<_> = pf.gpu_processes.iter().filter(|p| !p.managed).collect();
    let others_total: u64 = others.iter().map(|p| p.dedicated).sum();
    let total = gpu.as_ref().map(|g| g.dedicated_vram).unwrap_or(0);
    let share = if total > 0 {
        others_total as f64 / total as f64
    } else {
        0.0
    };
    v.push(check(
        "vram_others",
        "VRAM ocupada por otros",
        if share > 0.35 {
            Status::Warn
        } else {
            Status::Ok
        },
        if others.is_empty() {
            "Ningún otro proceso usa más de 256 MiB de VRAM.".into()
        } else {
            format!(
                "{} en total: {}",
                fmt_gib(others_total),
                others
                    .iter()
                    .take(5)
                    .map(|p| format!("{} {}", p.name, fmt_gib(p.dedicated)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        },
        (share > 0.35).then_some("Cierra lo que no necesites o usa Focus antes de cargar."),
    ));
    if !pf.other_servers.is_empty() {
        v.push(check(
            "other_servers",
            "Otros llama-server",
            Status::Warn,
            pf.other_servers
                .iter()
                .map(|p| {
                    format!(
                        "PID {}{}",
                        p.pid,
                        p.port.map(|x| format!(" (puerto {x})")).unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
            Some("Comparten la GPU con el tuyo; LLMCC no los toca."),
        ));
    }
    if let Some(p) = input.port {
        v.push(check(
            "port",
            "Puerto",
            if pf.port_free {
                Status::Ok
            } else {
                Status::Fail
            },
            if pf.port_free {
                format!("{p} libre")
            } else {
                format!("{p} ocupado")
            },
            (!pf.port_free).then_some("Elige otro puerto en el Simulador."),
        ));
    }
    v
}

fn fmt_gib(b: u64) -> String {
    format!("{:.1} GiB", b as f64 / (1u64 << 30) as f64)
}

/// Informe completo para copiar.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Report {
    pub checks: Vec<Check>,
    pub findings: Vec<Finding>,
    /// Resumen del equipo (CPU, GPU, RAM, SO), sin datos personales.
    pub system: Vec<String>,
    /// Últimas líneas del registro (ya anonimizadas).
    pub log_tail: Vec<String>,
}

impl Report {
    /// Texto para «Copiar informe»: sin rutas privadas, usuario ni tokens.
    pub fn to_text(&self) -> String {
        let mut s = String::from("Informe de diagnóstico de LLMCC\n\n");
        if !self.system.is_empty() {
            s.push_str("Equipo\n");
            for l in &self.system {
                s.push_str(&format!("- {l}\n"));
            }
            s.push('\n');
        }
        if !self.checks.is_empty() {
            s.push_str("Comprobaciones\n");
            for c in &self.checks {
                let st = match c.status {
                    Status::Ok => "OK",
                    Status::Warn => "AVISO",
                    Status::Fail => "FALLO",
                    Status::Skip => "—",
                };
                s.push_str(&format!("- [{st}] {}: {}\n", c.label, c.detail));
            }
            s.push('\n');
        }
        if !self.findings.is_empty() {
            s.push_str("Problemas detectados\n");
            for x in &self.findings {
                s.push_str(&format!("- {}: {}\n", x.title, x.explanation));
                if let Some(e) = &x.evidence {
                    s.push_str(&format!("  Registro: {e}\n"));
                }
                for fix in &x.fixes {
                    s.push_str(&format!("  · {fix}\n"));
                }
            }
            s.push('\n');
        }
        if !self.log_tail.is_empty() {
            s.push_str("Últimas líneas de llama-server\n");
            for l in &self.log_tail {
                s.push_str(l);
                s.push('\n');
            }
        }
        redact(&s)
    }
}

/// Resumen del equipo sin datos personales.
pub fn system_summary(hw: &crate::hardware::HardwareReport) -> Vec<String> {
    let mut v = vec![
        hw.os.trim().to_string(),
        format!(
            "CPU: {} ({} hilos)",
            hw.cpu.brand.trim(),
            hw.cpu.logical_cores
        ),
        format!("RAM: {}", fmt_gib(hw.memory.total)),
    ];
    for g in &hw.gpus {
        v.push(format!(
            "GPU: {}{}",
            g.name,
            if g.dedicated_vram > 0 {
                format!(" ({} dedicada)", fmt_gib(g.dedicated_vram))
            } else {
                String::new()
            }
        ));
    }
    v.retain(|l| !l.is_empty());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<String> {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/diag")
            .join(name);
        std::fs::read_to_string(&p)
            .unwrap_or_else(|e| panic!("{}: {e}", p.display()))
            .lines()
            .map(String::from)
            .collect()
    }

    fn first(lines: &[String], ctx: &LoadContext) -> Finding {
        analyze(lines, ctx)
            .into_iter()
            .next()
            .expect("sin diagnóstico")
    }

    #[test]
    fn real_logs_from_controlled_failures() {
        let c = LoadContext::default();
        let t = first(&fixture("gguf-truncado.log"), &c);
        assert_eq!(t.problem, Problem::CorruptModel);
        assert!(t.evidence.unwrap().contains("not within the file bounds"));

        let p = first(&fixture("puerto-ocupado.log"), &c);
        assert_eq!(p.problem, Problem::PortInUse);
        assert!(p.explanation.contains("18502"));

        let fl = first(&fixture("flag-desconocido.log"), &c);
        assert_eq!(fl.problem, Problem::UnsupportedFlag);
        assert!(fl.explanation.contains("--flag-que-no-existe"));

        let a = first(&fixture("arquitectura.log"), &c);
        assert_eq!(a.problem, Problem::UnsupportedArch);
        assert!(a.explanation.contains("qwenX"));

        let s = first(&fixture("partes-faltan.log"), &c);
        assert_eq!(s.problem, Problem::MissingSplit);

        let n = first(&fixture("no-existe.log"), &c);
        assert_eq!(n.problem, Problem::ModelMissing);
        // Ninguna evidencia lleva la ruta completa.
        for name in ["no-existe.log", "partes-faltan.log", "gguf-truncado.log"] {
            for x in analyze(&fixture(name), &c) {
                let e = x.evidence.unwrap_or_default();
                assert!(!e.contains("C:\\Users"), "{e}");
                assert!(!e.contains("scratchpad"), "{e}");
            }
        }
    }

    #[test]
    fn huge_context_and_shared_memory_spill() {
        // LFM3 con -c 1048576: avisa del contexto de entrenamiento.
        let l = fixture("ctx-enorme.log");
        let v = analyze(&l, &LoadContext::default());
        let o = v
            .iter()
            .find(|x| x.problem == Problem::ContextOverTrain)
            .unwrap();
        assert!(o.explanation.contains("1048576") && o.explanation.contains("262144"));
        assert!(device_buffers(&l) > 12_000 * MIB);
        // gpt-oss-20b con 131072 de contexto en f32: 17,5 GB de buffers en una GPU de 16.
        let g = fixture("vram-desborda.log");
        let ctx = LoadContext {
            vram_free: Some(12_900 * MIB),
            ..Default::default()
        };
        let s = analyze(&g, &ctx);
        assert!(s.iter().any(|x| x.problem == Problem::SharedSpill), "{s:?}");
        // Sin medida previa: la VRAM libre sale del propio registro.
        assert_eq!(log_vram_free(&g), Some(15_419 * MIB));
        assert!(
            analyze(&g, &LoadContext::default())
                .iter()
                .any(|x| x.problem == Problem::SharedSpill)
        );
        // Con PDH: crecimiento de la memoria compartida durante la carga.
        let ctx = LoadContext {
            shared_growth: Some(3 << 30),
            ..Default::default()
        };
        assert!(
            analyze(&[], &ctx)
                .iter()
                .any(|x| x.problem == Problem::SharedSpill)
        );
        // Un contexto aún mayor hizo saltar un assert en llama.cpp.
        let c = analyze(
            &fixture("ctx-assert.log"),
            &LoadContext {
                exit_code: Some(-1073740791),
                ..Default::default()
            },
        );
        assert_eq!(c[0].problem, Problem::Crashed);
        assert!(c[0].explanation.contains("0xC0000409"));
    }

    #[test]
    fn killed_from_outside() {
        let g = fixture("gguf-truncado.log");
        // Un registro cortado a mitad de carga, sin errores, y código 1.
        let cut: Vec<String> = g
            .iter()
            .take_while(|l| !l.contains(" E "))
            .cloned()
            .collect();
        let k = analyze(
            &cut,
            &LoadContext {
                exit_code: Some(1),
                ..Default::default()
            },
        );
        assert_eq!(k[0].problem, Problem::KilledExternally, "{k:?}");
        // Con un error real en el registro, no se culpa a otro programa.
        let k = analyze(
            &g,
            &LoadContext {
                exit_code: Some(1),
                ..Default::default()
            },
        );
        assert!(k.iter().all(|x| x.problem != Problem::KilledExternally));
        assert_eq!(k[0].problem, Problem::CorruptModel);
        // Cortado mientras crecía la memoria compartida (caso Inkling): no se
        // le pide bajar el contexto, se le dice que otro programa lo cerró.
        let k = analyze(
            &cut,
            &LoadContext {
                exit_code: Some(1),
                shared_growth: Some(3 << 30),
                load_secs: Some(2.0),
                ..Default::default()
            },
        );
        assert_eq!(k[0].problem, Problem::KilledExternally, "{k:?}");
        assert!(k.iter().all(|x| x.problem != Problem::SharedSpill));
    }

    #[test]
    fn oom_patterns() {
        let l = |s: &str| vec![s.to_string()];
        let c = LoadContext::default();
        assert_eq!(
            first(&l("ggml_vulkan: Device memory allocation of size 4294967296 failed. vk::Device::allocateMemory: ErrorOutOfDeviceMemory"), &c).problem,
            Problem::VulkanOom
        );
        assert_eq!(
            first(
                &l("CUDA error: out of memory\n  current device: 0, in function ggml_cuda_alloc"),
                &c
            )
            .problem,
            Problem::CudaOom
        );
        assert_eq!(
            first(
                &l("terminate called after throwing an instance of 'std::bad_alloc'"),
                &c
            )
            .problem,
            Problem::HostOom
        );
        assert_eq!(
            first(
                &l("llama_init_from_model: failed to allocate compute buffers"),
                &c
            )
            .problem,
            Problem::AllocFailed
        );
        assert_eq!(
            first(
                &l("srv  init: chat template parsing error: Unknown method: startswith"),
                &c
            )
            .problem,
            Problem::TemplateError
        );
        let nt = LoadContext {
            has_chat_template: Some(false),
            ..Default::default()
        };
        assert_eq!(first(&[], &nt).problem, Problem::NoChatTemplate);
        assert_eq!(
            first(&l("llama_model_loader: tensor overrides to CPU are used with mmap enabled - consider using --load-mode none for better performance"), &c).problem,
            Problem::SlowMmap
        );
        let slow = LoadContext {
            load_secs: Some(120.0),
            model_bytes: Some(8 << 30),
            mmap: Some(true),
            ..Default::default()
        };
        assert_eq!(first(&[], &slow).problem, Problem::SlowMmap);
    }

    #[test]
    fn engine_errors() {
        let c = LoadContext::default();
        assert_eq!(
            from_engine_error(&EngineError::PortInUse(18505), &c)[0].problem,
            Problem::PortInUse
        );
        assert_eq!(
            from_engine_error(&EngineError::UnsupportedFlags("--foo".into()), &c)[0].problem,
            Problem::UnsupportedFlag
        );
        let e = EngineError::ExitedDuringLoad {
            code: Some(1),
            tail: fixture("gguf-truncado.log").join("\n"),
        };
        assert_eq!(from_engine_error(&e, &c)[0].problem, Problem::CorruptModel);
    }

    #[test]
    fn redaction() {
        let s = redact_with(
            "loading model 'C:\\Users\\Maria\\AI models\\x.gguf' from D:/m/y.gguf (No such file)\n\
             cmd: llama-server --api-key abc123 --hf-token=hf_abcdefghijkl -m \\\\nas\\share\\z.gguf\n\
             Authorization: Bearer sk-abcdefghijklmnop user maria at /home/maria/m.gguf",
            "Maria",
        );
        assert!(s.contains("'…\\x.gguf'"), "{s}");
        assert!(s.contains("…\\y.gguf (No such file)"), "{s}");
        assert!(s.contains("…\\z.gguf"), "{s}");
        assert!(s.contains("…\\m.gguf"), "{s}");
        assert!(
            !s.contains("abc123") && !s.contains("hf_abcdefghijkl") && !s.contains("sk-abcdef"),
            "{s}"
        );
        assert!(!s.to_lowercase().contains("maria"), "{s}");
        assert!(
            s.contains("--api-key <oculto>") && s.contains("--hf-token=<oculto>"),
            "{s}"
        );
        assert_eq!(redact_with("libres en C:\\", "x"), "libres en C:\\");
    }

    #[test]
    fn devices_list() {
        let d = parse_devices(
            "ggml_vulkan: Found 2 Vulkan devices:\nAvailable devices:\n  Vulkan0: AMD Radeon RX 9070 XT (16304 MiB, 15419 MiB free)\n  Vulkan1: AMD Radeon(TM) Graphics (16186 MiB, 15377 MiB free)\n",
        );
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].1, "AMD Radeon RX 9070 XT");
        assert_eq!(d[0].2, Some(16304 * MIB));
        assert_eq!(d[1].3, Some(15377 * MIB));
    }

    #[test]
    fn report_text_has_no_private_paths() {
        let r = Report {
            findings: analyze(&fixture("no-existe.log"), &LoadContext::default()),
            log_tail: fixture("no-existe.log"),
            ..Default::default()
        };
        let t = r.to_text();
        assert!(t.contains("No se encuentra el archivo del modelo"));
        assert!(!t.contains("C:\\Users\\"), "{t}");
        assert!(t.contains("no-existe.gguf"));
    }
}
