//! Ajustes visuales de Maximum Focus («ajustar para obtener el mejor
//! rendimiento») y si LLMCC corre como administrador.
//!
//! Todo es de la cuenta del usuario (SystemParametersInfo y `HKCU`): no hace
//! falta ser administrador. [`read_all`] lee el valor exacto de cada ajuste
//! (incluido «no existe» en el registro) y [`apply`] escribe un mapa de
//! valores, así que restaurar es `apply(&antes)` y se puede comprobar que el
//! resultado es idéntico (`read_all() == antes`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Valor de un ajuste. `Dword(None)` / `Str(None)`: el valor no existe en el registro.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "type", content = "value")]
pub enum Val {
    Bool(bool),
    Dword(Option<u32>),
    Str(Option<String>),
}

impl Val {
    pub fn label(&self) -> String {
        match self {
            Val::Bool(true) => "activado".into(),
            Val::Bool(false) => "desactivado".into(),
            Val::Dword(Some(v)) => v.to_string(),
            Val::Str(Some(s)) => s.clone(),
            Val::Dword(None) | Val::Str(None) => "sin definir".into(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Kind {
    /// SystemParametersInfo con BOOL: (GET, SET).
    Spi(u32, u32),
    /// Animación al minimizar y maximizar (ANIMATIONINFO).
    MinAnimate,
    /// DWORD en `HKCU\<ruta>`.
    Dword(&'static str, &'static str),
}

#[derive(Debug, Clone, Copy)]
pub struct Tweak {
    pub key: &'static str,
    pub label: &'static str,
    pub why: &'static str,
    pub kind: Kind,
    /// Valor para el mejor rendimiento.
    pub perf: PerfVal,
}

#[derive(Debug, Clone, Copy)]
pub enum PerfVal {
    Bool(bool),
    Dword(u32),
}

impl PerfVal {
    fn val(self) -> Val {
        match self {
            PerfVal::Bool(b) => Val::Bool(b),
            PerfVal::Dword(d) => Val::Dword(Some(d)),
        }
    }
}

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const DWM: &str = r"Software\Microsoft\Windows\DWM";
const GAMEDVR: &str = r"Software\Microsoft\Windows\CurrentVersion\GameDVR";
const VISUALFX: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\VisualEffects";

/// Ajustes que toca Maximum, con por qué.
pub const TWEAKS: &[Tweak] = &[
    Tweak {
        key: "client_area_animation",
        label: "Animaciones en ventanas y controles",
        why: "El compositor redibuja cada fotograma de la animación con la GPU.",
        kind: Kind::Spi(0x1042, 0x1043),
        perf: PerfVal::Bool(false),
    },
    Tweak {
        key: "min_animate",
        label: "Animar al minimizar y maximizar",
        why: "Animación de ventanas: GPU y memoria del compositor.",
        kind: Kind::MinAnimate,
        perf: PerfVal::Bool(false),
    },
    Tweak {
        key: "menu_animation",
        label: "Animación y fundido de menús",
        why: "Menos trabajo del compositor al abrir menús.",
        kind: Kind::Spi(0x1002, 0x1003),
        perf: PerfVal::Bool(false),
    },
    Tweak {
        key: "combobox_animation",
        label: "Deslizar cuadros combinados",
        why: "Animación innecesaria.",
        kind: Kind::Spi(0x1004, 0x1005),
        perf: PerfVal::Bool(false),
    },
    Tweak {
        key: "listbox_smooth_scrolling",
        label: "Desplazamiento suave de listas",
        why: "Animación innecesaria.",
        kind: Kind::Spi(0x1006, 0x1007),
        perf: PerfVal::Bool(false),
    },
    Tweak {
        key: "tooltip_animation",
        label: "Animación de información sobre herramientas",
        why: "Animación innecesaria.",
        kind: Kind::Spi(0x1016, 0x1017),
        perf: PerfVal::Bool(false),
    },
    Tweak {
        key: "selection_fade",
        label: "Fundido de la selección",
        why: "Animación innecesaria.",
        kind: Kind::Spi(0x1014, 0x1015),
        perf: PerfVal::Bool(false),
    },
    Tweak {
        key: "cursor_shadow",
        label: "Sombra del puntero",
        why: "Composición extra en cada movimiento del ratón.",
        kind: Kind::Spi(0x101A, 0x101B),
        perf: PerfVal::Bool(false),
    },
    Tweak {
        key: "drop_shadow",
        label: "Sombras bajo las ventanas",
        why: "Cada sombra es una superficie más que el compositor mantiene en VRAM.",
        kind: Kind::Spi(0x1024, 0x1025),
        perf: PerfVal::Bool(false),
    },
    Tweak {
        key: "transparency",
        label: "Efectos de transparencia",
        why: "El desenfoque acrílico de la barra de tareas y los menús usa la GPU de forma continua.",
        kind: Kind::Dword(PERSONALIZE, "EnableTransparency"),
        perf: PerfVal::Dword(0),
    },
    Tweak {
        key: "taskbar_animations",
        label: "Animaciones de la barra de tareas",
        why: "Animación innecesaria (se aplica del todo al reiniciar el Explorador).",
        kind: Kind::Dword(ADVANCED, "TaskbarAnimations"),
        perf: PerfVal::Dword(0),
    },
    Tweak {
        key: "aero_peek",
        label: "Vistazo al escritorio (Peek)",
        why: "Miniaturas en vivo del compositor.",
        kind: Kind::Dword(DWM, "EnableAeroPeek"),
        perf: PerfVal::Dword(0),
    },
    Tweak {
        key: "game_dvr",
        label: "Grabación en segundo plano (Game Bar)",
        why: "La captura en segundo plano reserva VRAM y codificador de vídeo.",
        kind: Kind::Dword(GAMEDVR, "AppCaptureEnabled"),
        perf: PerfVal::Dword(0),
    },
    Tweak {
        key: "visual_fx_setting",
        label: "Opción de efectos visuales",
        why: "Marca la configuración como «personalizada» (3), como hace Windows al cambiar efectos sueltos.",
        kind: Kind::Dword(VISUALFX, "VisualFXSetting"),
        perf: PerfVal::Dword(3),
    },
];

/// Lo que no se toca y por qué (se enseña en la vista previa).
pub const NOT_TOUCHED: &[(&str, &str)] = &[
    (
        "Indexador de búsqueda (WSearch)",
        "Es un servicio del sistema: Focus nunca para servicios de Windows. Apenas usa la GPU.",
    ),
    (
        "Suavizado de fuentes",
        "Afecta a la legibilidad y su coste es mínimo.",
    ),
];

/// Un ajuste en la vista previa: valor actual y el de Maximum.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlanItem {
    pub key: String,
    pub label: String,
    pub why: String,
    pub current: Val,
    pub target: Val,
    pub changes: bool,
}

pub fn performance_target() -> BTreeMap<String, Val> {
    TWEAKS
        .iter()
        .map(|t| (t.key.to_string(), t.perf.val()))
        .collect()
}

/// Lo que cambiaría Maximum (con los valores de ahora).
pub fn plan() -> Vec<PlanItem> {
    let now = read_all();
    TWEAKS
        .iter()
        .filter_map(|t| {
            let current = now.get(t.key)?.clone();
            let target = t.perf.val();
            Some(PlanItem {
                key: t.key.into(),
                label: t.label.into(),
                why: t.why.into(),
                changes: current != target,
                current,
                target,
            })
        })
        .collect()
}

/// Lee todos los ajustes (los que no se pueden leer no aparecen).
pub fn read_all() -> BTreeMap<String, Val> {
    TWEAKS
        .iter()
        .filter_map(|t| Some((t.key.to_string(), sys::read(t.kind)?)))
        .collect()
}

/// Escribe los valores dados (solo los de ajustes conocidos y que cambian).
/// Devuelve los errores por ajuste.
pub fn apply(values: &BTreeMap<String, Val>) -> Vec<(String, String)> {
    let now = read_all();
    let mut errors = Vec::new();
    let mut changed = false;
    for t in TWEAKS {
        let Some(v) = values.get(t.key) else { continue };
        if now.get(t.key) == Some(v) {
            continue;
        }
        match sys::write(t.kind, v) {
            Ok(()) => changed = true,
            Err(e) => errors.push((t.key.to_string(), e)),
        }
    }
    if changed {
        sys::broadcast();
    }
    errors
}

/// Diferencias entre dos lecturas (clave, antes, después).
pub fn diff(
    a: &BTreeMap<String, Val>,
    b: &BTreeMap<String, Val>,
) -> Vec<(String, Option<Val>, Option<Val>)> {
    let keys: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    keys.into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .map(|k| (k.clone(), a.get(k).cloned(), b.get(k).cloned()))
        .collect()
}

/// LLMCC corre como administrador.
pub fn is_elevated() -> bool {
    sys::is_elevated()
}

/// Lo que necesita administrador en Focus.
pub const NEEDS_ADMIN: &[&str] = &[
    "Parar la mayoría de servicios autorizados (Deep y Maximum).",
    "Cerrar o terminar aplicaciones que se abrieron como administrador.",
    "Subir la prioridad de procesos de otras cuentas.",
];

/// Vuelve a abrir este ejecutable como administrador (pide confirmación de UAC).
pub fn relaunch_elevated() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    sys::runas(&exe)
}

#[cfg(windows)]
mod sys {
    use super::{Kind, Val};
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE,
        RRF_RT_REG_DWORD, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW,
        RegSetValueExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        ANIMATIONINFO, HWND_BROADCAST, SEND_MESSAGE_TIMEOUT_FLAGS, SMTO_ABORTIFHUNG,
        SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SYSTEM_PARAMETERS_INFO_ACTION,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW, SystemParametersInfoW,
        WM_SETTINGCHANGE,
    };
    use windows::core::{HSTRING, PCWSTR};

    const SPI_GETANIMATION: u32 = 0x0048;
    const SPI_SETANIMATION: u32 = 0x0049;

    fn flags() -> SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS {
        SPIF_UPDATEINIFILE | SPIF_SENDCHANGE
    }

    pub fn read(k: Kind) -> Option<Val> {
        unsafe {
            match k {
                Kind::Spi(get, _) => {
                    let mut v = windows::core::BOOL(0);
                    SystemParametersInfoW(
                        SYSTEM_PARAMETERS_INFO_ACTION(get),
                        0,
                        Some(&mut v as *mut _ as *mut _),
                        Default::default(),
                    )
                    .ok()?;
                    Some(Val::Bool(v.as_bool()))
                }
                Kind::MinAnimate => {
                    let mut a = ANIMATIONINFO {
                        cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
                        iMinAnimate: 0,
                    };
                    SystemParametersInfoW(
                        SYSTEM_PARAMETERS_INFO_ACTION(SPI_GETANIMATION),
                        a.cbSize,
                        Some(&mut a as *mut _ as *mut _),
                        Default::default(),
                    )
                    .ok()?;
                    Some(Val::Bool(a.iMinAnimate != 0))
                }
                Kind::Dword(path, name) => {
                    let mut data = 0u32;
                    let mut size = 4u32;
                    let r = RegGetValueW(
                        HKEY_CURRENT_USER,
                        &HSTRING::from(path),
                        &HSTRING::from(name),
                        RRF_RT_REG_DWORD,
                        None,
                        Some(&mut data as *mut _ as *mut _),
                        Some(&mut size),
                    );
                    Some(Val::Dword(r.is_ok().then_some(data)))
                }
            }
        }
    }

    pub fn write(k: Kind, v: &Val) -> Result<(), String> {
        unsafe {
            match (k, v) {
                (Kind::Spi(_, set), Val::Bool(b)) => {
                    // Estos SET reciben el BOOL en pvParam (como puntero).
                    SystemParametersInfoW(
                        SYSTEM_PARAMETERS_INFO_ACTION(set),
                        0,
                        Some(*b as usize as *mut _),
                        flags(),
                    )
                    .map_err(|e| e.to_string())
                }
                (Kind::MinAnimate, Val::Bool(b)) => {
                    let mut a = ANIMATIONINFO {
                        cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
                        iMinAnimate: *b as i32,
                    };
                    SystemParametersInfoW(
                        SYSTEM_PARAMETERS_INFO_ACTION(SPI_SETANIMATION),
                        a.cbSize,
                        Some(&mut a as *mut _ as *mut _),
                        flags(),
                    )
                    .map_err(|e| e.to_string())
                }
                (Kind::Dword(path, name), Val::Dword(d)) => {
                    let mut key = HKEY::default();
                    RegCreateKeyExW(
                        HKEY_CURRENT_USER,
                        &HSTRING::from(path),
                        None,
                        PCWSTR::null(),
                        REG_OPTION_NON_VOLATILE,
                        KEY_SET_VALUE | KEY_READ,
                        None,
                        &mut key,
                        None,
                    )
                    .ok()
                    .map_err(|e| e.to_string())?;
                    let r = match d {
                        Some(d) => RegSetValueExW(
                            key,
                            &HSTRING::from(name),
                            None,
                            REG_DWORD,
                            Some(&d.to_le_bytes()),
                        ),
                        None => RegDeleteValueW(key, &HSTRING::from(name)),
                    };
                    let _ = RegCloseKey(key);
                    r.ok().map_err(|e| e.to_string())
                }
                _ => Err("tipo de valor que no corresponde al ajuste".into()),
            }
        }
    }

    /// Avisa a las ventanas (transparencia, barra de tareas) del cambio.
    pub fn broadcast() {
        for area in ["ImmersiveColorSet", "WindowMetrics", "TraySettings"] {
            let w: Vec<u16> = area.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe {
                let _ = SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    WPARAM(0),
                    LPARAM(w.as_ptr() as isize),
                    SEND_MESSAGE_TIMEOUT_FLAGS(SMTO_ABORTIFHUNG.0),
                    1000,
                    None,
                );
            }
        }
    }

    pub fn is_elevated() -> bool {
        unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() }
    }

    pub fn runas(exe: &std::path::Path) -> Result<(), String> {
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let r = unsafe {
            ShellExecuteW(
                None,
                &HSTRING::from("runas"),
                &HSTRING::from(exe.as_os_str()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        // ShellExecute devuelve un valor > 32 si funcionó.
        if r.0 as isize > 32 {
            Ok(())
        } else {
            Err(format!(
                "no se pudo abrir como administrador (código {})",
                r.0 as isize
            ))
        }
    }
}

#[cfg(not(windows))]
mod sys {
    use super::{Kind, Val};
    pub fn read(_: Kind) -> Option<Val> {
        None
    }
    pub fn write(_: Kind, _: &Val) -> Result<(), String> {
        Err("no disponible en este sistema".into())
    }
    pub fn broadcast() {}
    pub fn is_elevated() -> bool {
        false
    }
    pub fn runas(_: &std::path::Path) -> Result<(), String> {
        Err("no disponible en este sistema".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_covers_every_tweak() {
        let t = performance_target();
        assert_eq!(t.len(), TWEAKS.len());
        assert_eq!(t["transparency"], Val::Dword(Some(0)));
        assert_eq!(t["drop_shadow"], Val::Bool(false));
    }

    #[test]
    fn diff_finds_changes_and_missing() {
        let mut a = BTreeMap::new();
        a.insert("x".to_string(), Val::Bool(true));
        a.insert("y".to_string(), Val::Dword(None));
        let mut b = a.clone();
        assert!(diff(&a, &b).is_empty());
        b.insert("y".to_string(), Val::Dword(Some(0)));
        assert_eq!(diff(&a, &b).len(), 1);
    }

    /// Lee los ajustes reales del equipo (solo lectura).
    #[cfg(windows)]
    #[test]
    fn reads_real_settings() {
        let now = read_all();
        assert!(now.contains_key("drop_shadow"), "{now:?}");
        assert!(now.contains_key("transparency"));
    }
}

#[cfg(all(test, windows))]
mod live {
    #[test]
    #[ignore]
    fn print_current() {
        for p in super::plan() {
            println!(
                "{:<26} {:<14} -> {:<14} {}",
                p.key,
                p.current.label(),
                p.target.label(),
                if p.changes { "CAMBIA" } else { "" }
            );
        }
        println!("admin: {}", super::is_elevated());
    }
}

/// Prueba real en este equipo: lee, aplica Maximum, comprueba y restaura.
/// `LLMCC_TWEAKS_BACKUP` = archivo donde dejar el estado anterior por si acaso.
#[cfg(all(test, windows))]
mod roundtrip {
    use super::*;

    #[test]
    #[ignore]
    fn apply_and_restore_live() {
        let before = read_all();
        if let Ok(p) = std::env::var("LLMCC_TWEAKS_BACKUP") {
            std::fs::write(p, serde_json::to_string_pretty(&before).unwrap()).unwrap();
        }
        let errs = apply(&performance_target());
        let during = read_all();
        let restore_errs = apply(&before);
        let after = read_all();
        println!("errores al aplicar: {errs:?}");
        println!("aplicado: {:?}", diff(&performance_target(), &during));
        println!("errores al restaurar: {restore_errs:?}");
        let d = diff(&before, &after);
        println!("diferencias tras restaurar: {d:?}");
        assert!(errs.is_empty());
        assert!(
            diff(&performance_target(), &during).is_empty(),
            "no se aplicó todo"
        );
        assert!(d.is_empty(), "no se restauró igual");
    }
}
