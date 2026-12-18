//! Biblioteca local: busca `.gguf` en las carpetas configuradas y los registra
//! en la base de datos.
//!
//! * Un modelo dividido (`-00001-of-0000N.gguf`) es una sola entrada: la
//!   primera parte; el resto se ignora al recorrer.
//! * Los proyectores multimodales (`mmproj*.gguf` o arquitectura `clip`) no
//!   son modelos: se emparejan con el modelo de su carpeta (el único, o el de
//!   nombre más parecido).
//! * Si el tamaño y la fecha no cambian, no se vuelve a leer la cabecera.
//! * Lo que ya no aparece se marca como `missing`, no se borra: conserva sus
//!   perfiles y ejecuciones por si la carpeta vuelve (un disco externo).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;

use crate::estimate::{self, Assessment, Assumptions, Budget, Estimate, EstimateParams};
use crate::gguf::read_model;
use crate::store::{ModelRecord, Profile, Run, Store, StoreError};

/// Profundidad máxima al recorrer una carpeta.
pub const MAX_DEPTH: usize = 5;

#[derive(Debug, Default, Clone, Serialize)]
pub struct ScanReport {
    /// Carpetas recorridas (las que no existen van en `errors`).
    pub dirs: Vec<PathBuf>,
    pub found: usize,
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub missing: usize,
    pub mmproj_paired: usize,
    /// Archivos que no se pudieron leer, con el motivo.
    pub errors: Vec<(PathBuf, String)>,
}

/// Número de parte si el nombre sigue el patrón `-0000X-of-0000N.gguf`.
pub fn split_part(path: &Path) -> Option<(u32, u32)> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let stem = name.strip_suffix(".gguf")?;
    let (head, total) = stem.rsplit_once("-of-")?;
    let (_, part) = head.rsplit_once('-')?;
    if part.len() != 5 || total.len() != 5 {
        return None;
    }
    Some((part.parse().ok()?, total.parse().ok()?))
}

fn is_mmproj_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.to_ascii_lowercase().contains("mmproj"))
        .unwrap_or(false)
}

fn mtime_of(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Todos los `.gguf` bajo `dir` (sin ocultos ni la caché de blobs de Ollama).
pub fn find_gguf(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    walk(dir, 0, &mut out, true)?;
    out.sort();
    Ok(out)
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>, root: bool) -> std::io::Result<()> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        // Una subcarpeta sin permisos no debe tirar todo el escaneo.
        Err(_) if !root => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in rd.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name.eq_ignore_ascii_case("blobs") {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        if ft.is_dir() {
            if depth < MAX_DEPTH {
                walk(&path, depth + 1, out, false)?;
            }
        } else if ft.is_file() && name.to_ascii_lowercase().ends_with(".gguf") {
            out.push(path);
        }
    }
    Ok(())
}

/// Elige el modelo al que pertenece un mmproj: el único de la carpeta o el de
/// prefijo común más largo con el nombre del proyector sin "mmproj".
fn pair_mmproj(mmproj: &Path, models: &[PathBuf]) -> Option<PathBuf> {
    let dir = mmproj.parent()?;
    let same: Vec<&PathBuf> = models.iter().filter(|m| m.parent() == Some(dir)).collect();
    match same.len() {
        0 => None,
        1 => Some(same[0].clone()),
        _ => {
            let key = mmproj
                .file_stem()?
                .to_string_lossy()
                .to_ascii_lowercase()
                .replace("mmproj", "")
                .trim_matches(|c: char| c == '-' || c == '_' || c == '.')
                .to_string();
            let common = |m: &PathBuf| {
                let s = m
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                s.chars()
                    .zip(key.chars())
                    .take_while(|(a, b)| a == b)
                    .count()
            };
            // En una carpeta con muchos modelos, solo si el nombre se parece.
            same.into_iter()
                .map(|m| (common(m), m))
                .filter(|(c, _)| *c >= 4)
                .max_by_key(|(c, _)| *c)
                .map(|(_, m)| m.clone())
        }
    }
}

/// Recorre las carpetas y sincroniza la tabla de modelos.
pub fn scan(store: &Store, dirs: &[PathBuf]) -> Result<ScanReport, StoreError> {
    let mut rep = ScanReport::default();
    let mut model_paths: Vec<PathBuf> = Vec::new();
    let mut mmprojs: Vec<PathBuf> = Vec::new();
    let mut seen_dirs = HashSet::new();

    let known: HashMap<PathBuf, ModelRecord> = store
        .models()?
        .into_iter()
        .map(|m| (m.path.clone(), m))
        .collect();

    for dir in dirs {
        if !seen_dirs.insert(dir.clone()) {
            continue;
        }
        let files = match find_gguf(dir) {
            Ok(f) => f,
            // La carpeta propia de LLMCC no existe hasta la primera descarga.
            Err(_) if *dir == crate::paths::models_dir() && !dir.exists() => continue,
            Err(e) => {
                rep.errors
                    .push((dir.clone(), format!("no se pudo leer la carpeta: {e}")));
                continue;
            }
        };
        rep.dirs.push(dir.clone());
        for path in files {
            if matches!(split_part(&path), Some((p, _)) if p != 1) {
                continue;
            }
            if is_mmproj_name(&path) {
                mmprojs.push(path);
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            let mtime = mtime_of(&meta);
            if let Some(k) = known.get(&path) {
                let first_size = k
                    .parts
                    .first()
                    .and_then(|p| std::fs::metadata(p).ok())
                    .map(|m| m.len());
                if k.mtime == mtime && first_size == Some(meta.len()) && !k.missing {
                    rep.unchanged += 1;
                    model_paths.push(path);
                    continue;
                }
            }
            match read_model(&path) {
                Ok(info) if info.architecture == "clip" => mmprojs.push(path),
                Ok(info) => {
                    let mut rec = ModelRecord::from_info(&info, mtime);
                    rec.path = path.clone();
                    // Conserva el emparejamiento anterior hasta recalcularlo.
                    rec.mmproj = known.get(&path).and_then(|k| k.mmproj.clone());
                    store.upsert_model(&rec)?;
                    if known.contains_key(&path) {
                        rep.updated += 1;
                    } else {
                        rep.added += 1;
                    }
                    model_paths.push(path);
                }
                Err(e) => rep.errors.push((path, e.to_string())),
            }
        }
    }
    rep.found = model_paths.len();

    // Emparejar proyectores.
    let mut pairs: HashMap<PathBuf, PathBuf> = HashMap::new();
    for mp in &mmprojs {
        if let Some(m) = pair_mmproj(mp, &model_paths) {
            pairs.entry(m).or_insert_with(|| mp.clone());
        }
    }
    rep.mmproj_paired = pairs.len();

    // Marcar desaparecidos (solo los que estaban dentro de una carpeta
    // escaneada o cuyo archivo ya no existe) y actualizar mmproj.
    let present: HashSet<&PathBuf> = model_paths.iter().collect();
    for m in store.models()? {
        if present.contains(&m.path) {
            let want = pairs.get(&m.path);
            if m.mmproj.as_ref() != want {
                store.set_model_mmproj(m.id, want.map(|p| p.as_path()))?;
            }
        } else {
            let under_scanned = rep.dirs.iter().any(|d| m.path.starts_with(d));
            if (under_scanned || !m.path.exists()) && !m.missing {
                store.set_model_missing(m.id, true)?;
            }
            if under_scanned || !m.path.exists() {
                rep.missing += 1;
            }
        }
    }
    Ok(rep)
}

/// Registra un único archivo (por ejemplo, el que se acaba de abrir o
/// descargar) sin escanear carpetas. Devuelve su id.
pub fn register(store: &Store, path: &Path) -> Result<i64, StoreError> {
    let path = match split_part(path) {
        Some((p, _)) if p != 1 => {
            return Err(StoreError::Other(
                "abre la primera parte del modelo (-00001-of-…)".into(),
            ));
        }
        _ => path.to_path_buf(),
    };
    let meta = std::fs::metadata(&path)
        .map_err(|e| StoreError::Other(format!("{}: {e}", path.display())))?;
    let info = read_model(&path).map_err(|e| StoreError::Other(e.to_string()))?;
    if info.architecture == "clip" {
        return Err(StoreError::Other(
            "es un proyector multimodal (mmproj), no un modelo".into(),
        ));
    }
    let mut rec = ModelRecord::from_info(&info, mtime_of(&meta));
    rec.path = path.clone();
    if let Some(k) = store.model_by_path(&path)? {
        rec.mmproj = k.mmproj;
    }
    store.upsert_model(&rec)
}

/// Veredicto de un modelo en este equipo con unos parámetros concretos.
#[derive(Debug, Clone, Serialize)]
pub struct Fit {
    /// Perfil usado (`None` = parámetros por defecto).
    pub profile: Option<String>,
    pub params: EstimateParams,
    pub estimate: Estimate,
    pub assessment: Assessment,
}

/// Una fila de la pantalla Biblioteca.
#[derive(Debug, Clone, Serialize)]
pub struct LibraryEntry {
    pub model: ModelRecord,
    pub profiles: Vec<Profile>,
    pub last_run: Option<Run>,
    pub runs: usize,
    /// Se calcula al momento (la memoria libre cambia); `None` si falta el
    /// archivo o no se pudo leer.
    pub fit: Option<Fit>,
    pub error: Option<String>,
}

/// Evalúa un modelo con unos parámetros contra un presupuesto.
pub fn fit(
    path: &Path,
    params: &EstimateParams,
    budget: &Budget,
    a: &Assumptions,
) -> Result<(Estimate, Assessment), String> {
    let m = read_model(path).map_err(|e| e.to_string())?;
    let e = estimate::estimate(&m, params, budget, a);
    let s = estimate::assess(&m, params, &e, budget, a);
    Ok((e, s))
}

/// Todo lo que muestra la Biblioteca. El veredicto usa el primer perfil del
/// modelo (por nombre) o, si no tiene, los parámetros por defecto.
pub fn entries(
    store: &Store,
    budget: &Budget,
    a: &Assumptions,
) -> Result<Vec<LibraryEntry>, StoreError> {
    let mut out = Vec::new();
    for model in store.models()? {
        let profiles = store.profiles(model.id)?;
        let runs = store.runs(Some(model.id), 1000)?;
        let (profile, params) = match profiles.first() {
            Some(p) => (Some(p.name.clone()), p.params.clone()),
            None => (None, EstimateParams::default()),
        };
        let (fit, error) = if model.missing || model.draft {
            (None, None)
        } else {
            match fit(&model.path, &params, budget, a) {
                Ok((estimate, assessment)) => (
                    Some(Fit {
                        profile,
                        params,
                        estimate,
                        assessment,
                    }),
                    None,
                ),
                Err(e) => (None, Some(e)),
            }
        };
        out.push(LibraryEntry {
            model,
            profiles,
            runs: runs.len(),
            last_run: runs.into_iter().next(),
            fit,
            error,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gguf::test_writer::tiny_llama;

    fn copy(src: &Path, dst: &Path) {
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        std::fs::copy(src, dst).unwrap();
    }

    #[test]
    fn split_part_parses_names() {
        assert_eq!(
            split_part(Path::new("a/Qwen-Q4-00002-of-00003.gguf")),
            Some((2, 3))
        );
        assert_eq!(split_part(Path::new("a/model.gguf")), None);
        assert_eq!(split_part(Path::new("a/x-2-of-3.gguf")), None);
    }

    #[test]
    fn scan_registers_pairs_skips_and_marks_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tiny_llama(tmp.path());
        let lib = tmp.path().join("lib");
        copy(&src, &lib.join("a").join("Tiny-Q4_K_M.gguf"));
        copy(&src, &lib.join("a").join("mmproj-Tiny-F16.gguf"));
        copy(&src, &lib.join("b").join("deep").join("Other.gguf"));
        copy(&src, &lib.join(".hidden").join("x.gguf"));
        copy(&src, &lib.join("blobs").join("y.gguf"));
        std::fs::write(lib.join("broken.gguf"), b"nope").unwrap();

        let store = Store::open_in_memory().unwrap();
        let r = scan(&store, std::slice::from_ref(&lib)).unwrap();
        assert_eq!(r.found, 2, "{r:?}");
        assert_eq!(r.added, 2);
        assert_eq!(r.errors.len(), 1);
        assert_eq!(r.mmproj_paired, 1);
        let models = store.models().unwrap();
        let tiny = models
            .iter()
            .find(|m| m.path.ends_with("Tiny-Q4_K_M.gguf"))
            .unwrap();
        assert!(
            tiny.mmproj
                .as_ref()
                .unwrap()
                .ends_with("mmproj-Tiny-F16.gguf")
        );
        assert_eq!(tiny.name.as_deref(), Some("Tiny"));

        // Segundo escaneo: nada cambia.
        let r = scan(&store, std::slice::from_ref(&lib)).unwrap();
        assert_eq!((r.added, r.updated, r.unchanged), (0, 0, 2));

        // Borrar un archivo lo marca como desaparecido sin perder el registro.
        std::fs::remove_file(lib.join("b").join("deep").join("Other.gguf")).unwrap();
        let r = scan(&store, std::slice::from_ref(&lib)).unwrap();
        assert_eq!(r.missing, 1);
        let models = store.models().unwrap();
        assert_eq!(models.len(), 2);
        assert!(models.iter().any(|m| m.missing));

        // Si vuelve, deja de estarlo.
        copy(&src, &lib.join("b").join("deep").join("Other.gguf"));
        scan(&store, std::slice::from_ref(&lib)).unwrap();
        assert!(store.models().unwrap().iter().all(|m| !m.missing));
    }

    #[test]
    fn missing_dir_is_reported_not_fatal() {
        let store = Store::open_in_memory().unwrap();
        let r = scan(&store, &[PathBuf::from("Z:/no/existe/llmcc")]).unwrap();
        assert_eq!(r.errors.len(), 1);
        assert!(r.dirs.is_empty());
    }

    #[test]
    fn mmproj_pairs_by_longest_prefix() {
        let models = vec![
            PathBuf::from("/m/gemma-3-4b-Q4.gguf"),
            PathBuf::from("/m/qwen2.5-vl-7b-Q4.gguf"),
        ];
        let got = pair_mmproj(Path::new("/m/mmproj-qwen2.5-vl-7b-f16.gguf"), &models).unwrap();
        assert!(got.ends_with("qwen2.5-vl-7b-Q4.gguf"));
        assert_eq!(
            pair_mmproj(Path::new("/m/mmproj-llava-f16.gguf"), &models),
            None
        );
    }

    #[test]
    fn entries_use_first_profile_for_the_verdict() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tiny_llama(tmp.path());
        let store = Store::open_in_memory().unwrap();
        let id = register(&store, &src).unwrap();
        let budget = Budget {
            ram_total: 16 << 30,
            ram_available: 8 << 30,
            ..Default::default()
        };
        let a = Assumptions::default();
        let e = &entries(&store, &budget, &a).unwrap()[0];
        assert!(e.fit.as_ref().unwrap().profile.is_none());
        let p = EstimateParams {
            n_ctx: 2048,
            ..Default::default()
        };
        store.save_profile(id, "Corto", &p, 18500).unwrap();
        let e = &entries(&store, &budget, &a).unwrap()[0];
        let f = e.fit.as_ref().unwrap();
        assert_eq!(f.profile.as_deref(), Some("Corto"));
        assert_eq!(f.estimate.n_ctx, 2048);
    }

    #[test]
    fn register_single_file() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tiny_llama(tmp.path());
        let store = Store::open_in_memory().unwrap();
        let id = register(&store, &src).unwrap();
        assert_eq!(register(&store, &src).unwrap(), id);
        assert!(register(&store, Path::new("x-00002-of-00003.gguf")).is_err());
    }
}
