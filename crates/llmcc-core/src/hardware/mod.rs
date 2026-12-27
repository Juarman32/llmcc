//! Inventario de hardware: CPU, RAM, GPU (VRAM dedicada vs. compartida) y discos.
//!
//! * Windows: DXGI para enumerar adaptadores y su memoria dedicada/compartida,
//!   y contadores de rendimiento (PDH) para la VRAM en uso de todo el sistema,
//!   igual que el Administrador de tareas. Funciona con NVIDIA, AMD e Intel.
//! * Linux: `nvidia-smi` y sysfs (amdgpu).
//! * macOS: pendiente (memoria unificada).
//!
//! La memoria compartida **nunca** se suma a la VRAM: se informa aparte.

use serde::{Deserialize, Serialize};
use sysinfo::{Disks, System};

use crate::estimate::{Budget, GIB};

// En tests también se compila en Windows (los tests de sysfs usan carpetas falsas).
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod linux;
#[cfg(windows)]
mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Microsoft,
    Other,
}

impl GpuVendor {
    pub fn from_pci_id(id: u32) -> Self {
        match id {
            0x10DE => GpuVendor::Nvidia,
            0x1002 | 0x1022 => GpuVendor::Amd,
            0x8086 => GpuVendor::Intel,
            0x106B => GpuVendor::Apple,
            0x1414 => GpuVendor::Microsoft,
            _ => GpuVendor::Other,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuInfo {
    pub name: String,
    pub vendor: GpuVendor,
    pub vendor_id: u32,
    /// Memoria física de la tarjeta.
    pub dedicated_vram: u64,
    /// Memoria del sistema que el driver puede usar como desbordamiento (es RAM).
    pub shared_memory: u64,
    /// VRAM dedicada en uso por todo el sistema, si se pudo medir.
    pub dedicated_used: Option<u64>,
    /// Heurística: GPU integrada (memoria unificada con la RAM).
    pub integrated: bool,
    /// De dónde salen los datos (`dxgi`, `dxgi+pdh`, `nvidia-smi`, `sysfs`).
    pub source: String,
    /// Identificador del adaptador en Windows (para cruzar con contadores PDH).
    pub luid: Option<String>,
}

impl GpuInfo {
    pub fn dedicated_available(&self) -> Option<u64> {
        self.dedicated_used
            .map(|u| self.dedicated_vram.saturating_sub(u))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpuInfo {
    pub brand: String,
    pub physical_cores: Option<usize>,
    pub logical_cores: usize,
    /// Extensiones relevantes para elegir el binario de llama.cpp.
    pub features: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryInfo {
    pub total: u64,
    pub available: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskInfo {
    pub mount_point: String,
    pub total: u64,
    pub available: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Cuda,
    Vulkan,
    Hip,
    Metal,
    Cpu,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareReport {
    pub os: String,
    pub cpu: CpuInfo,
    pub memory: MemoryInfo,
    pub gpus: Vec<GpuInfo>,
    pub disks: Vec<DiskInfo>,
    pub recommended_backend: Backend,
    pub backend_reason: String,
    pub warnings: Vec<String>,
}

impl HardwareReport {
    /// GPU principal: la discreta con más VRAM; si no hay, la integrada.
    pub fn primary_gpu(&self) -> Option<(usize, &GpuInfo)> {
        self.gpus
            .iter()
            .enumerate()
            .filter(|(_, g)| g.vendor != GpuVendor::Microsoft)
            .max_by_key(|(_, g)| (!g.integrated, g.dedicated_vram))
    }

    /// Presupuesto para el estimador usando la GPU indicada (o la principal).
    pub fn budget(&self, gpu: Option<usize>) -> Budget {
        let g = match gpu {
            Some(i) => self.gpus.get(i),
            None => self.primary_gpu().map(|(_, g)| g),
        };
        let unified = g.is_some_and(|g| g.integrated);
        Budget {
            ram_total: self.memory.total,
            ram_available: self.memory.available,
            vram_total: g.map(|g| g.dedicated_vram),
            // Si no se pudo medir el uso, suponer que la VRAM está libre salvo 0,5 GiB
            // del escritorio de Windows (DWM) y avisarlo.
            vram_available: g.map(|g| {
                g.dedicated_available()
                    .unwrap_or_else(|| g.dedicated_vram.saturating_sub(GIB / 2))
            }),
            unified_memory: unified,
        }
    }
}

fn cpu_features() -> Vec<String> {
    #[allow(unused_mut)]
    let mut f = Vec::new();
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        macro_rules! feat {
            ($($name:tt),*) => {$(
                if std::arch::is_x86_feature_detected!($name) { f.push($name.to_string()); }
            )*};
        }
        feat!(
            "avx",
            "avx2",
            "fma",
            "f16c",
            "avx512f",
            "avx512bw",
            "avx512vnni"
        );
    }
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("neon") {
            f.push("neon".into());
        }
        if std::arch::is_aarch64_feature_detected!("dotprod") {
            f.push("dotprod".into());
        }
    }
    f
}

fn recommend_backend(gpus: &[GpuInfo]) -> (Backend, String) {
    let discrete = gpus
        .iter()
        .filter(|g| !g.integrated)
        .max_by_key(|g| g.dedicated_vram);
    match discrete.map(|g| (g.vendor, g.name.clone())) {
        Some((GpuVendor::Nvidia, n)) => (
            Backend::Cuda,
            format!("{n}: la build CUDA de llama.cpp es la más rápida en NVIDIA"),
        ),
        Some((GpuVendor::Amd, n)) => (
            Backend::Vulkan,
            format!(
                "{n}: Vulkan funciona con cualquier driver AMD; HIP/ROCm solo en modelos soportados"
            ),
        ),
        Some((GpuVendor::Intel, n)) => (
            Backend::Vulkan,
            format!("{n}: Vulkan (SYCL como alternativa)"),
        ),
        Some((GpuVendor::Apple, _)) => (Backend::Metal, "Apple Silicon: Metal".into()),
        _ if gpus
            .iter()
            .any(|g| g.integrated && g.vendor != GpuVendor::Microsoft) =>
        {
            (
                Backend::Vulkan,
                "GPU integrada: Vulkan puede ayudar en el procesado del prompt; la generación \
             seguirá limitada por el ancho de banda de la RAM"
                    .into(),
            )
        }
        _ => (Backend::Cpu, "Sin GPU utilizable: build CPU".into()),
    }
}

/// Memoria de GPU de todos los procesos, por PID (vacío fuera de Windows).
pub fn all_process_gpu_memory() -> std::collections::HashMap<u32, ProcessGpuMemory> {
    #[cfg(windows)]
    {
        windows::all_process_gpu_memory().unwrap_or_default()
    }
    #[cfg(target_os = "linux")]
    {
        linux::all_process_gpu_memory(None)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Default::default()
    }
}

/// Memoria de GPU asignada a un proceso, por adaptador (clave = LUID, como en
/// [`GpuInfo::luid`]).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ProcessGpuMemory {
    pub dedicated: std::collections::HashMap<String, u64>,
    pub shared: std::collections::HashMap<String, u64>,
}

impl ProcessGpuMemory {
    pub fn dedicated_total(&self) -> u64 {
        self.dedicated.values().sum()
    }
}

/// VRAM que usa de verdad un proceso (Windows: contadores PDH `GPU Process Memory`).
/// `None` si el sistema no da el dato.
pub fn process_gpu_memory(pid: u32) -> Option<ProcessGpuMemory> {
    #[cfg(windows)]
    {
        windows::process_gpu_memory(pid)
    }
    #[cfg(target_os = "linux")]
    {
        // Sin datos (driver sin fdinfo, otro usuario): None, no 0.
        linux::all_process_gpu_memory(Some(pid)).remove(&pid)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

/// Detecta el hardware del equipo. Tarda ~200 ms (muestreo de CPU y contadores).
/// Fabricantes de las GPU de este equipo (rápido: sin RAM ni discos).
pub fn gpu_vendors() -> Vec<GpuVendor> {
    let mut _w = Vec::new();
    #[cfg(windows)]
    let gpus = windows::detect_gpus(&mut _w);
    #[cfg(target_os = "linux")]
    let gpus = linux::detect_gpus(&mut _w);
    #[cfg(not(any(windows, target_os = "linux")))]
    let gpus: Vec<GpuInfo> = Vec::new();
    gpus.into_iter().map(|g| g.vendor).collect()
}

pub fn detect() -> HardwareReport {
    let mut warnings = Vec::new();
    let mut sys = match System::new() {
        Ok(s) => s,
        Err(e) => {
            warnings.push(format!("no se pudo leer la información del sistema: {e}"));
            return HardwareReport::empty(warnings);
        }
    };
    sys.refresh_memory();
    sys.refresh_cpu_all();

    let cpu = CpuInfo {
        brand: sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .unwrap_or_default(),
        physical_cores: System::physical_core_count().ok(),
        logical_cores: sys.cpus().len(),
        features: cpu_features(),
    };
    let memory = MemoryInfo {
        total: sys.total_memory(),
        available: sys.available_memory(),
        swap_total: sys.total_swap(),
        swap_used: sys.used_swap(),
    };
    let disks = Disks::new_with_refreshed_list()
        .map(|d| {
            d.iter()
                .filter(|d| d.total_space() >= GIB)
                .map(disk_info)
                .collect()
        })
        .unwrap_or_default();

    #[cfg(windows)]
    let gpus = windows::detect_gpus(&mut warnings);
    #[cfg(target_os = "linux")]
    let gpus = linux::detect_gpus(&mut warnings);
    #[cfg(not(any(windows, target_os = "linux")))]
    let gpus: Vec<GpuInfo> = {
        warnings.push("detección de GPU aún no implementada en este sistema".into());
        vec![]
    };

    for g in &gpus {
        if g.dedicated_used.is_none() && !g.integrated {
            warnings.push(format!(
                "no se pudo medir la VRAM en uso de {}; se supone casi libre",
                g.name
            ));
        }
    }

    let (recommended_backend, backend_reason) = recommend_backend(&gpus);
    HardwareReport {
        os: System::long_os_version().unwrap_or_else(|_| std::env::consts::OS.into()),
        cpu,
        memory,
        gpus,
        disks,
        recommended_backend,
        backend_reason,
        warnings,
    }
}

fn disk_info(d: &sysinfo::Disk) -> DiskInfo {
    DiskInfo {
        mount_point: d.mount_point().to_string_lossy().into_owned(),
        total: d.total_space(),
        available: d.available_space(),
    }
}

impl HardwareReport {
    fn empty(warnings: Vec<String>) -> Self {
        HardwareReport {
            os: std::env::consts::OS.into(),
            cpu: CpuInfo {
                brand: String::new(),
                physical_cores: None,
                logical_cores: 0,
                features: cpu_features(),
            },
            memory: MemoryInfo {
                total: 0,
                available: 0,
                swap_total: 0,
                swap_used: 0,
            },
            gpus: vec![],
            disks: vec![],
            recommended_backend: Backend::Cpu,
            backend_reason: String::new(),
            warnings,
        }
    }
}

/// Heurística de GPU integrada a partir de fabricante, nombre y VRAM dedicada.
/// El usuario puede corregirla en la interfaz.
pub(crate) fn guess_integrated(vendor: GpuVendor, name: &str, dedicated: u64) -> bool {
    let n = name.to_ascii_lowercase();
    match vendor {
        GpuVendor::Nvidia => false,
        GpuVendor::Apple => true,
        GpuVendor::Intel => {
            !(n.contains("arc(tm) a")
                || n.contains("arc a")
                || n.contains("arc(tm) b")
                || n.contains("arc b"))
        }
        GpuVendor::Amd => {
            dedicated <= 2 * GIB
                && !(n.contains(" rx ") || n.contains("radeon rx") || n.contains("radeon pro"))
        }
        _ => dedicated < GIB,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_runs() {
        let r = detect();
        assert!(r.memory.total > 0);
        assert!(r.cpu.logical_cores > 0);
    }

    #[test]
    fn integrated_heuristics() {
        assert!(!guess_integrated(
            GpuVendor::Nvidia,
            "NVIDIA GeForce RTX 3060",
            12 * GIB
        ));
        assert!(guess_integrated(
            GpuVendor::Intel,
            "Intel(R) UHD Graphics 770",
            128 << 20
        ));
        assert!(!guess_integrated(
            GpuVendor::Intel,
            "Intel(R) Arc(TM) A770 Graphics",
            16 * GIB
        ));
        assert!(guess_integrated(
            GpuVendor::Amd,
            "AMD Radeon(TM) Graphics",
            512 << 20
        ));
        assert!(!guess_integrated(
            GpuVendor::Amd,
            "AMD Radeon RX 7800 XT",
            16 * GIB
        ));
    }

    #[test]
    fn budget_prefers_discrete_gpu() {
        let g = |name: &str, vram, integrated| GpuInfo {
            name: name.into(),
            vendor: GpuVendor::Nvidia,
            vendor_id: 0x10DE,
            dedicated_vram: vram,
            shared_memory: 16 * GIB,
            dedicated_used: Some(GIB),
            integrated,
            source: "test".into(),
            luid: None,
        };
        let r = HardwareReport {
            os: "test".into(),
            cpu: CpuInfo {
                brand: "x".into(),
                physical_cores: Some(8),
                logical_cores: 16,
                features: vec![],
            },
            memory: MemoryInfo {
                total: 32 * GIB,
                available: 20 * GIB,
                swap_total: 0,
                swap_used: 0,
            },
            gpus: vec![g("igpu", GIB / 2, true), g("rtx", 8 * GIB, false)],
            disks: vec![],
            recommended_backend: Backend::Cuda,
            backend_reason: String::new(),
            warnings: vec![],
        };
        let b = r.budget(None);
        assert_eq!(b.vram_total, Some(8 * GIB));
        assert_eq!(b.vram_available, Some(7 * GIB)); // compartida NO se suma
        assert!(!b.unified_memory);
    }
}
