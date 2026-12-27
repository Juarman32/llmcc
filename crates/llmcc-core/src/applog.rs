//! Registros de LLMCC en disco (`%LOCALAPPDATA%\LLMCC\logs`), para ver y
//! compartir qué pasa en cada equipo:
//!
//! - `llmcc-AAAA-MM-DD.log`: lo que hace la app (arranque, modelos que se
//!   lanzan, errores que ve el usuario, cambios en Hermes…), uno por día.
//! - `llama-server-AAAA-MM-DD_HHMMSS-<modelo>.log`: la salida completa de cada
//!   llama-server que lanza LLMCC.
//!
//! Se borran solos a los [`KEEP_DAYS`] días. La exportación junta todo en un zip
//! ordenado por fecha, con un resumen del equipo.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use serde::Serialize;

/// Días que se guardan los registros.
pub const KEEP_DAYS: u64 = 14;

static LOCK: Mutex<()> = Mutex::new(());

pub fn dir() -> PathBuf {
    crate::paths::local_dir().join("logs")
}

/// Fecha y hora locales.
#[derive(Debug, Clone, Copy)]
pub struct Stamp {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

/// Segundos que la hora local va por delante de UTC en ese instante.
#[cfg(unix)]
#[allow(deprecated)] // libc::time_t en musl
pub fn utc_offset(secs: i64) -> i64 {
    let t = secs as libc::time_t;
    // SAFETY: localtime_r solo escribe en `tm`, que es nuestra.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return 0;
    }
    tm.tm_gmtoff as i64
}

impl Stamp {
    pub fn now() -> Self {
        #[cfg(windows)]
        {
            let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
            Stamp {
                year: t.wYear,
                month: t.wMonth,
                day: t.wDay,
                hour: t.wHour,
                minute: t.wMinute,
                second: t.wSecond,
            }
        }
        #[cfg(unix)]
        {
            // Hora local: desplazamiento de la zona horaria (y del horario de verano).
            let now = crate::store::now();
            Self::utc(now + utc_offset(now))
        }
        #[cfg(not(any(windows, unix)))]
        {
            Self::utc(crate::store::now())
        }
    }

    /// Desde segundos Unix (UTC).
    pub fn utc(secs: i64) -> Self {
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        // Algoritmo de días civiles (Howard Hinnant).
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        Stamp {
            year: year as u16,
            month: month as u16,
            day: day as u16,
            hour: (rem / 3600) as u16,
            minute: (rem % 3600 / 60) as u16,
            second: (rem % 60) as u16,
        }
    }

    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
    pub fn time(&self) -> String {
        format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
    }
    /// Para nombres de archivo: `2026-12-15_165641`.
    pub fn file(&self) -> String {
        format!(
            "{}_{:02}{:02}{:02}",
            self.date(),
            self.hour,
            self.minute,
            self.second
        )
    }
}

/// Apunta una línea en el registro del día. `source` dice de dónde viene
/// (`app`, `motor`, `hermes`, `router`, `interfaz`…). Nunca falla: si no se
/// puede escribir, se pierde la línea.
pub fn write(source: &str, msg: &str) {
    let now = Stamp::now();
    let _g = LOCK.lock();
    let d = dir();
    let _ = std::fs::create_dir_all(&d);
    let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(d.join(format!("llmcc-{}.log", now.date())))
    else {
        return;
    };
    let mut lines = msg.trim_end().lines();
    let first = lines.next().unwrap_or("");
    let _ = writeln!(f, "[{} {}] [{source}] {first}", now.date(), now.time());
    for l in lines {
        let _ = writeln!(f, "    {l}");
    }
}

/// Archivo nuevo para la salida de un llama-server.
pub fn engine_log_file(model: &Path) -> Option<(PathBuf, std::fs::File)> {
    let d = dir();
    std::fs::create_dir_all(&d).ok()?;
    let stem: String = model
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    let p = d.join(format!("llama-server-{}-{stem}.log", Stamp::now().file()));
    let f = std::fs::File::create(&p).ok()?;
    Some((p, f))
}

/// Borra los registros de LLMCC con más de [`KEEP_DAYS`] días.
pub fn prune() {
    let limit = SystemTime::now() - Duration::from_secs(KEEP_DAYS * 86_400);
    if let Ok(rd) = std::fs::read_dir(dir()) {
        for e in rd.flatten() {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t < limit);
            if old && e.path().extension().is_some_and(|x| x == "log") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LogFile {
    pub name: String,
    pub path: PathBuf,
    /// `llmcc`, `llama-server` o `router`.
    pub group: String,
    pub size: u64,
    /// Última modificación (segundos Unix).
    pub modified: i64,
}

fn group_of(name: &str, router: bool) -> &'static str {
    if router {
        "router"
    } else if name.starts_with("llama-server") {
        "llama-server"
    } else {
        "llmcc"
    }
}

/// Registros de LLMCC y, si se da, los de la carpeta `logs` del router de
/// Hermes; del más reciente al más antiguo.
pub fn list(router_logs: Option<&Path>) -> Vec<LogFile> {
    let mut out = Vec::new();
    let own = dir();
    let mut dirs = vec![(own.clone(), false)];
    if let Some(r) = router_logs.filter(|r| *r != own) {
        dirs.push((r.to_path_buf(), true));
    }
    for (d, router) in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let ext_ok = [".log", ".json", ".txt"].iter().any(|x| name.ends_with(x));
            let Ok(m) = e.metadata() else { continue };
            if !m.is_file() || !ext_ok || name.ends_with(".pid") {
                continue;
            }
            let modified = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            out.push(LogFile {
                group: group_of(&name, router).into(),
                name,
                path: e.path(),
                size: m.len(),
                modified,
            });
        }
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.name.cmp(&b.name)));
    out
}

/// Últimos `max_bytes` de un registro (sin cortar una línea por la mitad).
pub fn tail(path: &Path, max_bytes: u64) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let start = len.saturating_sub(max_bytes);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    let mut s = String::from_utf8_lossy(&buf).into_owned();
    if start > 0
        && let Some(i) = s.find('\n')
    {
        s.drain(..=i);
    }
    Ok(s)
}

/// Zip con los registros (carpetas `llmcc`, `llama-server` y `router`, cada
/// archivo con su fecha en el nombre) y `resumen.txt` delante.
pub fn export(dest: &Path, files: &[LogFile], summary: &str) -> std::io::Result<()> {
    let f = std::fs::File::create(dest)?;
    let mut z = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    z.start_file("resumen.txt", opts)?;
    z.write_all(summary.as_bytes())?;
    let mut sorted: Vec<&LogFile> = files.iter().collect();
    sorted.sort_by_key(|l| l.modified);
    for l in sorted {
        let Ok(bytes) = std::fs::read(&l.path) else {
            continue;
        };
        let st = Stamp::utc(l.modified);
        // Los del router no llevan fecha en el nombre: se le pone la de su
        // última modificación para que queden ordenados.
        let name = if l.group == "router" {
            format!("{}_{}", st.date(), l.name)
        } else {
            l.name.clone()
        };
        z.start_file(format!("{}/{name}", l.group), opts)?;
        z.write_all(&bytes)?;
    }
    z.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_dates() {
        let s = Stamp::utc(0);
        assert_eq!(
            (s.date(), s.time()),
            ("1970-01-01".into(), "00:00:00".into())
        );
        let s = Stamp::utc(1_797_350_201); // 2026-12-15 15:56:41 UTC
        assert_eq!(s.date(), "2026-12-15");
        assert_eq!(s.time(), "15:56:41");
        let s = Stamp::utc(951_782_400); // 2000-02-29
        assert_eq!(s.date(), "2000-02-29");
    }

    #[test]
    fn tail_cuts_at_line() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.log");
        std::fs::write(&p, "uno\ndos\ntres\n").unwrap();
        assert_eq!(tail(&p, 7).unwrap(), "tres\n");
        assert_eq!(tail(&p, 100).unwrap(), "uno\ndos\ntres\n");
    }
}
