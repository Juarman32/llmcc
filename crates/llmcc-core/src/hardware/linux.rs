//! Detección de GPU en Linux: `nvidia-smi` para NVIDIA y sysfs para AMD e Intel.

use std::path::Path;
use std::process::Command;

use super::{GpuInfo, GpuVendor, guess_integrated};

const MIB: u64 = 1024 * 1024;

pub fn detect_gpus(warnings: &mut Vec<String>) -> Vec<GpuInfo> {
    let mut gpus = nvidia_smi();
    let have_nvidia = !gpus.is_empty();
    gpus.extend(drm_sysfs(
        Path::new("/sys/class/drm"),
        have_nvidia,
        warnings,
    ));
    gpus
}

fn nvidia_smi() -> Vec<GpuInfo> {
    let Ok(out) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total,memory.used",
            "--format=csv,noheader,nounits",
        ])
        .output()
    else {
        return vec![];
    };
    if !out.status.success() {
        return vec![];
    }
    parse_nvidia_smi(&String::from_utf8_lossy(&out.stdout))
}

pub(crate) fn parse_nvidia_smi(s: &str) -> Vec<GpuInfo> {
    s.lines()
        .filter_map(|l| {
            let mut it = l.split(',').map(str::trim);
            let name = it.next()?.to_string();
            let total: u64 = it.next()?.parse().ok()?;
            let used: u64 = it.next()?.parse().ok()?;
            Some(GpuInfo {
                name,
                vendor: GpuVendor::Nvidia,
                vendor_id: 0x10DE,
                dedicated_vram: total * MIB,
                shared_memory: 0,
                dedicated_used: Some(used * MIB),
                integrated: false,
                source: "nvidia-smi".into(),
                luid: None,
            })
        })
        .collect()
}

fn read_u64(p: &Path) -> Option<u64> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

/// GPU de `/sys/class/drm` (AMD, Intel y, si `nvidia-smi` no está, NVIDIA).
///
/// - AMD (`amdgpu`): VRAM total y en uso en `mem_info_vram_*`. Cualquier
///   generación con `amdgpu` sirve para Vulkan (Polaris en adelante, también
///   las APU). Con el driver antiguo `radeon` no hay datos de VRAM ni Vulkan.
/// - Intel: las Arc dedicadas (`xe`/`i915`) se reconocen por su id de PCI; la
///   VRAM sale de sysfs si el driver la publica y, si no, de una tabla.
/// - El nombre sale de `pci.ids` (paquete `pciutils`/`hwdata`) si está.
pub(crate) fn drm_sysfs(
    root: &Path,
    have_nvidia: bool,
    warnings: &mut Vec<String>,
) -> Vec<GpuInfo> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return vec![];
    };
    let ids = PciIds::load();
    let mut seen = std::collections::HashSet::new();
    let mut cards: Vec<_> = entries.flatten().collect();
    cards.sort_by_key(|e| e.file_name());
    let mut gpus = Vec::new();
    for e in cards {
        let card = e.file_name().to_string_lossy().into_owned();
        if !card.starts_with("card") || card.contains('-') {
            continue;
        }
        let dev = e.path().join("device");
        // La misma tarjeta puede salir dos veces (card0 y card1 con simpledrm…).
        // En Linux `device` es un enlace a /sys/devices/pci…/0000:03:00.0.
        let slot = std::fs::canonicalize(&dev).unwrap_or_else(|_| dev.clone());
        if !seen.insert(slot) {
            continue;
        }
        let hex = |f: &str| {
            std::fs::read_to_string(dev.join(f))
                .ok()
                .and_then(|v| u32::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok())
        };
        let (Some(vendor_id), Some(device_id)) = (hex("vendor"), hex("device")) else {
            continue;
        };
        let driver = std::fs::read_link(dev.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let pci_name = ids.name(vendor_id, device_id);
        match vendor_id {
            0x1002 => {
                let name = pci_name
                    .map(|n| format!("AMD {n}"))
                    .unwrap_or_else(|| format!("AMD GPU ({card}, {device_id:04x})"));
                let total = read_u64(&dev.join("mem_info_vram_total"));
                if total.is_none() {
                    warnings.push(if driver == "radeon" {
                        format!("{name}: usa el driver antiguo «radeon»; para Vulkan hace falta «amdgpu» (amdgpu.si_support=1 / cik_support=1 en tarjetas GCN 1-2)")
                    } else {
                        format!("{name}: no se pudo leer su VRAM (driver «{driver}»)")
                    });
                }
                let total = total.unwrap_or(0);
                gpus.push(GpuInfo {
                    integrated: guess_integrated(GpuVendor::Amd, &name, total),
                    name,
                    vendor: GpuVendor::Amd,
                    vendor_id,
                    dedicated_vram: total,
                    shared_memory: read_u64(&dev.join("mem_info_gtt_total")).unwrap_or(0),
                    dedicated_used: read_u64(&dev.join("mem_info_vram_used")),
                    source: "sysfs".into(),
                    luid: None,
                });
            }
            0x8086 => {
                let arc = intel_arc_vram(device_id);
                let name = pci_name
                    .map(|n| format!("Intel {n}"))
                    .or_else(|| arc.map(|(n, _)| format!("Intel {n}")))
                    .unwrap_or_else(|| format!("Intel GPU ({card}, {device_id:04x})"));
                let sys_vram = intel_sysfs_vram(&dev);
                let vram = sys_vram
                    .map(|v| v.0)
                    .or(arc.map(|(_, g)| g * 1024 * MIB))
                    .unwrap_or(0);
                let discrete = arc.is_some() || vram >= super::GIB;
                gpus.push(GpuInfo {
                    integrated: !discrete,
                    name,
                    vendor: GpuVendor::Intel,
                    vendor_id,
                    dedicated_vram: vram,
                    shared_memory: 0,
                    dedicated_used: sys_vram.and_then(|v| v.1),
                    source: if sys_vram.is_some() {
                        "sysfs".into()
                    } else {
                        format!("sysfs+tabla ({driver})")
                    },
                    luid: None,
                });
                if discrete && driver != "xe" && driver != "i915" {
                    warnings.push(format!("{}: sin driver «xe»/«i915» cargado (¿kernel antiguo?). Las Arc B necesitan kernel 6.12 o posterior.", gpus.last().unwrap().name));
                }
            }
            0x10DE if !have_nvidia => {
                let name = pci_name
                    .map(|n| format!("NVIDIA {n}"))
                    .unwrap_or_else(|| format!("NVIDIA GPU ({card})"));
                warnings.push(format!("{name}: no responde nvidia-smi; instala el driver de NVIDIA (y, en un CT, la misma versión sin módulo del kernel)"));
                gpus.push(GpuInfo {
                    integrated: false,
                    name,
                    vendor: GpuVendor::Nvidia,
                    vendor_id,
                    dedicated_vram: 0,
                    shared_memory: 0,
                    dedicated_used: None,
                    source: "sysfs".into(),
                    luid: None,
                });
            }
            _ => {}
        }
    }
    gpus
}

/// VRAM de las Intel Arc dedicadas por id de PCI (GiB), si el driver no la da.
pub(crate) fn intel_arc_vram(device_id: u32) -> Option<(&'static str, u64)> {
    Some(match device_id {
        // Battlemage
        0xE20B => ("Arc B580", 12),
        0xE20C => ("Arc B570", 10),
        0xE211 => ("Arc Pro B60", 24),
        0xE212 => ("Arc Pro B50", 16),
        // Alchemist (la A770 existe con 8 y 16 GiB: se supone 16)
        0x56A0 => ("Arc A770", 16),
        0x56A1 => ("Arc A750", 8),
        0x56A2 => ("Arc A580", 8),
        0x56A5 => ("Arc A380", 6),
        0x56A6 => ("Arc A310", 4),
        0x56B0 | 0x56B1 => ("Arc Pro A30M/A40", 4),
        0x56B2 | 0x56B3 => ("Arc Pro A60", 12),
        0x5690..=0x5692 => ("Arc A770M/A730M", 12),
        0x5693 | 0x5694 | 0x5696 | 0x5697 => ("Arc A370M/A350M", 4),
        _ => return None,
    })
}

/// VRAM (total, en uso) si el driver de Intel la publica en sysfs.
fn intel_sysfs_vram(dev: &Path) -> Option<(u64, Option<u64>)> {
    // xe: device/tile0/vram0/{size?}; i915: lmem_total_bytes / lmem_avail_bytes.
    for (total, avail) in [
        ("tile0/vram0/size", None),
        ("lmem_total_bytes", Some("lmem_avail_bytes")),
        ("drm/lmem_total_bytes", Some("drm/lmem_avail_bytes")),
    ] {
        if let Some(t) = read_u64(&dev.join(total)).filter(|t| *t > 0) {
            let used = avail
                .and_then(|a| read_u64(&dev.join(a)))
                .map(|a| t.saturating_sub(a));
            return Some((t, used));
        }
    }
    None
}

/// Nombres de `pci.ids` (solo AMD, Intel y NVIDIA).
pub(crate) struct PciIds(std::collections::HashMap<(u32, u32), String>);

impl PciIds {
    fn load() -> Self {
        for p in [
            "/usr/share/misc/pci.ids",
            "/usr/share/hwdata/pci.ids",
            "/usr/share/pci.ids",
        ] {
            if let Ok(t) = std::fs::read_to_string(p) {
                return Self::parse(&t);
            }
        }
        Self(Default::default())
    }
    pub(crate) fn parse(text: &str) -> Self {
        let mut m = std::collections::HashMap::new();
        let mut vendor: Option<u32> = None;
        for l in text.lines() {
            if l.starts_with('#') || l.trim().is_empty() {
                continue;
            }
            if l.starts_with("\t\t") {
                continue;
            }
            if let Some(rest) = l.strip_prefix('\t') {
                if let (Some(v), Some((id, name))) = (vendor, rest.split_once("  "))
                    && let Ok(d) = u32::from_str_radix(id.trim(), 16)
                {
                    m.insert((v, d), name.trim().to_string());
                }
                continue;
            }
            if l.starts_with('C') {
                break; // clases de dispositivo: ya no hay fabricantes
            }
            vendor = l
                .split_once("  ")
                .and_then(|(id, _)| u32::from_str_radix(id.trim(), 16).ok())
                .filter(|v| matches!(v, 0x1002 | 0x8086 | 0x10DE));
        }
        Self(m)
    }
    fn name(&self, vendor: u32, device: u32) -> Option<String> {
        let n = self.0.get(&(vendor, device))?;
        // «Navi 48 [Radeon RX 9070 XT]» → «Radeon RX 9070 XT»; «Battlemage G21 [Arc B580]» → «Arc B580».
        Some(match (n.rfind('['), n.rfind(']')) {
            (Some(a), Some(b)) if b > a + 1 => n[a + 1..b].to_string(),
            _ => n.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pci_names_and_arc_table() {
        let ids = super::PciIds::parse(
            "# comentario\n1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t67df  Ellesmere [Radeon RX 470/480/570/570X/580/580X/590]\n\t7550  Navi 48 [Radeon RX 9070/9070 XT/9070 GRE]\n\t\t1002 0b36  sub\n8086  Intel Corporation\n\te20b  Battlemage G21 [Arc B580]\n1234  Otro\n\t0001  Nada\nC 00  Unclassified device\n",
        );
        assert_eq!(
            ids.name(0x1002, 0x7550).as_deref(),
            Some("Radeon RX 9070/9070 XT/9070 GRE")
        );
        assert_eq!(ids.name(0x8086, 0xe20b).as_deref(), Some("Arc B580"));
        assert_eq!(ids.name(0x1234, 0x0001), None);
        assert_eq!(super::intel_arc_vram(0xE20B), Some(("Arc B580", 12)));
        assert_eq!(super::intel_arc_vram(0x9A49), None);
    }

    #[test]
    fn sysfs_amd_and_intel() {
        let d = tempfile::tempdir().unwrap();
        let card = |n: &str, v: &str, dv: &str, files: &[(&str, &str)]| {
            let dev = d.path().join(n).join("device");
            std::fs::create_dir_all(&dev).unwrap();
            std::fs::write(dev.join("vendor"), v).unwrap();
            std::fs::write(dev.join("device"), dv).unwrap();
            for (f, c) in files {
                std::fs::write(dev.join(f), c).unwrap();
            }
        };
        card(
            "card0",
            "0x1002\n",
            "0x7550\n",
            &[
                ("mem_info_vram_total", "17095983104\n"),
                ("mem_info_vram_used", "1000\n"),
            ],
        );
        card("card1", "0x8086\n", "0xe20b\n", &[]);
        card("card2", "0x8086\n", "0x9a49\n", &[]);
        let mut w = Vec::new();
        let g = super::drm_sysfs(d.path(), false, &mut w);
        assert_eq!(g.len(), 3);
        assert_eq!(g[0].dedicated_vram, 17095983104);
        assert!(!g[0].integrated);
        assert_eq!(g[1].dedicated_vram, 12 * 1024 * super::MIB);
        assert!(!g[1].integrated);
        assert!(g[1].name.contains("B580"));
        assert!(g[2].integrated);
    }

    #[test]
    fn parses_nvidia_smi_csv() {
        let g = super::parse_nvidia_smi("NVIDIA GeForce RTX 4070, 12282, 1034\n");
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].dedicated_vram, 12282 * super::MIB);
        assert_eq!(
            g[0].dedicated_available(),
            Some((12282 - 1034) * super::MIB)
        );
    }
}
