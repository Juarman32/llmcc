//! Detección de GPU en Windows.
//!
//! 1. DXGI (`IDXGIFactory1::EnumAdapters1`) da nombre, fabricante, VRAM
//!    dedicada, memoria compartida y el LUID de cada adaptador.
//! 2. Los contadores PDH `\GPU Adapter Memory(*)\Dedicated Usage` dan la VRAM
//!    dedicada en uso por **todo el sistema** (lo que muestra el Administrador
//!    de tareas), indexada por LUID. DXGI solo sabe el uso de nuestro proceso.
//! 3. `\GPU Process Memory(pid_N_*)` da la memoria de un proceso concreto
//!    (llama-server), con la sobrecarga del driver incluida.

use std::collections::HashMap;

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter1, IDXGIFactory1,
};
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW,
};
use windows::core::{HSTRING, PCWSTR};

use super::{GpuInfo, GpuVendor, ProcessGpuMemory, guess_integrated};

fn luid_key(high: i32, low: u32) -> String {
    format!("luid_0x{:08x}_0x{:08x}", high as u32, low)
}

pub fn detect_gpus(warnings: &mut Vec<String>) -> Vec<GpuInfo> {
    let usage = match dedicated_usage_by_luid() {
        Ok(u) => u,
        Err(e) => {
            warnings.push(format!("contadores de GPU no disponibles: {e}"));
            HashMap::new()
        }
    };

    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(f) => f,
        Err(e) => {
            warnings.push(format!("DXGI no disponible: {e}"));
            return vec![];
        }
    };

    let mut gpus = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for i in 0.. {
        let adapter: IDXGIAdapter1 = match unsafe { factory.EnumAdapters1(i) } {
            Ok(a) => a,
            Err(_) => break, // DXGI_ERROR_NOT_FOUND
        };
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue; // Microsoft Basic Render Driver
        }
        let luid = luid_key(desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart);
        if !seen.insert(luid.clone()) {
            continue;
        }
        let len = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..len])
            .trim()
            .to_string();
        let vendor = GpuVendor::from_pci_id(desc.VendorId);
        let dedicated = desc.DedicatedVideoMemory as u64;
        let used = usage.get(&luid).copied();
        gpus.push(GpuInfo {
            integrated: guess_integrated(vendor, &name, dedicated),
            name,
            vendor,
            vendor_id: desc.VendorId,
            dedicated_vram: dedicated,
            shared_memory: desc.SharedSystemMemory as u64,
            dedicated_used: used,
            source: if used.is_some() { "dxgi+pdh" } else { "dxgi" }.into(),
            luid: Some(luid),
        });
    }
    gpus
}

/// `luid_0x..._0x..._phys_N` o `pid_N_luid_0x..._0x..._phys_N` → `luid_0x..._0x...`.
fn luid_of_instance(name: &str) -> String {
    let from = name.find("luid_").unwrap_or(0);
    let rest = &name[from..];
    rest.split("_phys").next().unwrap_or(rest).to_string()
}

/// Lee `\GPU Adapter Memory(*)\Dedicated Usage` y suma por LUID.
fn dedicated_usage_by_luid() -> Result<HashMap<String, u64>, String> {
    let mut out: HashMap<String, u64> = HashMap::new();
    for (name, v) in pdh_counter_array(r"\GPU Adapter Memory(*)\Dedicated Usage")? {
        *out.entry(luid_of_instance(&name)).or_default() += v;
    }
    Ok(out)
}

/// Memoria de GPU de un proceso según `\GPU Process Memory(pid_N_*)`: lo que el
/// driver le tiene asignado de verdad, incluida su propia sobrecarga.
pub fn process_gpu_memory(pid: u32) -> Option<ProcessGpuMemory> {
    let read = |what: &str| -> Option<HashMap<String, u64>> {
        let path = format!(r"\GPU Process Memory(pid_{pid}_*)\{what}");
        let mut out: HashMap<String, u64> = HashMap::new();
        for (name, v) in pdh_counter_array(&path).ok()? {
            *out.entry(luid_of_instance(&name)).or_default() += v;
        }
        Some(out)
    };
    let dedicated = read("Dedicated Usage")?;
    if dedicated.is_empty() {
        return None;
    }
    let shared = read("Shared Usage").unwrap_or_default();
    Some(ProcessGpuMemory { dedicated, shared })
}

/// Memoria de GPU de todos los procesos (`\GPU Process Memory(*)`), por PID.
pub fn all_process_gpu_memory() -> Result<HashMap<u32, ProcessGpuMemory>, String> {
    let mut out: HashMap<u32, ProcessGpuMemory> = HashMap::new();
    for (what, dedicated) in [("Dedicated Usage", true), ("Shared Usage", false)] {
        let path = format!(r"\GPU Process Memory(*)\{what}");
        for (name, v) in pdh_counter_array(&path)? {
            let Some(pid) = pid_of_instance(&name) else {
                continue;
            };
            let e = out.entry(pid).or_default();
            let map = if dedicated {
                &mut e.dedicated
            } else {
                &mut e.shared
            };
            *map.entry(luid_of_instance(&name)).or_default() += v;
        }
    }
    Ok(out)
}

/// `pid_1234_luid_...` → 1234.
fn pid_of_instance(name: &str) -> Option<u32> {
    name.strip_prefix("pid_")?.split('_').next()?.parse().ok()
}

/// Valores `(instancia, valor)` de un contador PDH con comodín.
fn pdh_counter_array(path: &str) -> Result<Vec<(String, u64)>, String> {
    let path = HSTRING::from(path);
    unsafe {
        let mut query = PDH_HQUERY::default();
        let st = PdhOpenQueryW(None, 0, &mut query);
        if st != 0 {
            return Err(format!("PdhOpenQuery 0x{st:08x}"));
        }
        let result = (|| {
            let mut counter = PDH_HCOUNTER::default();
            let st = PdhAddEnglishCounterW(query, PCWSTR(path.as_ptr()), 0, &mut counter);
            if st != 0 {
                return Err(format!("PdhAddEnglishCounter 0x{st:08x}"));
            }
            let st = PdhCollectQueryData(query);
            if st != 0 {
                return Err(format!("PdhCollectQueryData 0x{st:08x}"));
            }
            let mut size = 0u32;
            let mut count = 0u32;
            let st =
                PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut size, &mut count, None);
            if st != PDH_MORE_DATA {
                return Err(format!("PdhGetFormattedCounterArray 0x{st:08x}"));
            }
            // Búfer alineado para los items (contienen punteros e i64).
            let words = (size as usize).div_ceil(8);
            let mut buf = vec![0u64; words];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            let st = PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_LARGE,
                &mut size,
                &mut count,
                Some(items),
            );
            if st != 0 {
                return Err(format!("PdhGetFormattedCounterArray 0x{st:08x}"));
            }
            Ok(std::slice::from_raw_parts(items, count as usize)
                .iter()
                .map(|item| {
                    let name = item
                        .szName
                        .to_string()
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    (name, item.FmtValue.Anonymous.largeValue.max(0) as u64)
                })
                .collect())
        })();
        let _ = PdhCloseQuery(query);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luid_from_pdh_instances() {
        assert_eq!(
            luid_of_instance("pid_11828_luid_0x00000000_0x000102ec_phys_0"),
            "luid_0x00000000_0x000102ec"
        );
        assert_eq!(
            luid_of_instance("luid_0x00000000_0x000132b0_phys_0"),
            "luid_0x00000000_0x000132b0"
        );
    }

    #[test]
    fn pid_from_pdh_instances() {
        assert_eq!(
            pid_of_instance("pid_11828_luid_0x00000000_0x000102ec_phys_0"),
            Some(11828)
        );
        assert_eq!(pid_of_instance("luid_0x0_0x1_phys_0"), None);
    }

    #[test]
    fn all_processes_counter_does_not_fail() {
        assert!(all_process_gpu_memory().is_ok());
    }

    #[test]
    fn own_process_counter_does_not_fail() {
        // Puede no haber dato (proceso sin GPU), pero nunca debe fallar ni colgarse.
        let _ = process_gpu_memory(std::process::id());
    }
}
