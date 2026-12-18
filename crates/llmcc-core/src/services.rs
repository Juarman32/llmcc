//! Servicios de Windows para Deep y Maximum Focus.
//!
//! Focus solo para servicios que el usuario ha **autorizado uno a uno** y que
//! no son del sistema: nunca controladores, nada instalado en la carpeta de
//! Windows, nada que corra dentro de `svchost.exe`, nada de seguridad ni de la
//! GPU. Lo que para lo vuelve a arrancar al restaurar.
//!
//! El control real va por el Administrador de servicios (SCM) detrás del
//! trait [`ServiceControl`]; los tests usan [`FakeScm`]. Parar un servicio
//! suele exigir permisos de administrador: si no los hay, el SCM responde
//! «acceso denegado» y Focus lo anota sin insistir.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SvcState {
    Running,
    Stopped,
    Starting,
    Stopping,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ServiceInfo {
    /// Nombre corto (clave del SCM).
    pub name: String,
    pub display: String,
    pub state: SvcState,
    /// Tipo de servicio del SCM (bits `SERVICE_*`).
    pub kind: u32,
    /// Ruta del binario con argumentos, tal como la guarda el SCM.
    pub binary: Option<String>,
    /// Acepta la orden de parar.
    pub can_stop: bool,
    pub pid: Option<u32>,
}

/// Acceso al Administrador de servicios.
pub trait ServiceControl: Send + Sync {
    fn list(&self) -> Result<Vec<ServiceInfo>, String>;
    fn query(&self, name: &str) -> Result<ServiceInfo, String>;
    /// Pide parar y espera hasta `wait_ms` a que quede parado.
    fn stop(&self, name: &str, wait_ms: u64) -> Result<(), String>;
    fn start(&self, name: &str) -> Result<(), String>;
}

const DRIVER_BITS: u32 = 0x0000_000F;
const SECURITY: &[&str] = &[
    "defender",
    "antivirus",
    "antimalware",
    "malware",
    "security",
    "firewall",
    "kaspersky",
    "eset",
    "norton",
    "avast",
    "avg",
    "bitdefender",
    "sophos",
    "crowdstrike",
    "sentinel",
    "mcafee",
    "trend micro",
];
const HARDWARE: &[&str] = &[
    "nvidia",
    "nvdisplay",
    "nvcontainer",
    "amd ",
    "amdfendr",
    "amd external",
    "radeon",
    "atiesrxx",
    "igfx",
    "intel(r) graphics",
    "intel graphics",
    "realtek",
    "audio",
    "bluetooth",
    "printer",
    "spooler",
    // Refrigeración y monitorización: pararlos puede dejar ventiladores o bombas sin control.
    "fancontrol",
    "fan control",
    "nzxt",
    "cooler",
    "pump",
    "icue",
    "afterburner",
    "rivatuner",
    "hwinfo",
];
const OURS: &[&str] = &["llmcc", "hermes", "llama"];

/// Por qué un servicio no se puede autorizar (`None` si se puede).
pub fn system_reason(s: &ServiceInfo, windir: &str) -> Option<&'static str> {
    if s.kind & DRIVER_BITS != 0 {
        return Some("controlador");
    }
    let bin = s.binary.as_deref().unwrap_or("").to_ascii_lowercase();
    let bin = bin.trim_start_matches('"');
    let windir = windir.to_ascii_lowercase();
    if bin.is_empty() {
        return Some("sin binario conocido");
    }
    if bin.contains("svchost.exe") {
        return Some("servicio compartido de Windows");
    }
    if !windir.is_empty() && bin.starts_with(&windir) {
        return Some("servicio de Windows");
    }
    if bin.contains("\\microsoft\\") || bin.contains("windowsapps") {
        return Some("servicio de Microsoft");
    }
    let hay = format!("{} {} {bin}", s.name, s.display).to_ascii_lowercase();
    if SECURITY.iter().any(|k| hay.contains(k)) {
        return Some("seguridad");
    }
    if HARDWARE.iter().any(|k| hay.contains(k)) {
        return Some("controladores y hardware");
    }
    if OURS.iter().any(|k| hay.contains(k)) {
        return Some("LLMCC, Hermes o llama.cpp");
    }
    None
}

/// Carpeta de Windows (`C:\Windows`).
pub fn windir() -> String {
    std::env::var("SystemRoot")
        .or_else(|_| std::env::var("windir"))
        .unwrap_or_else(|_| "C:\\Windows".into())
}

/// Un servicio tal como lo ve la UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Candidate {
    pub info: ServiceInfo,
    /// Por qué no se puede autorizar, si no se puede.
    pub protected: Option<String>,
    pub authorized: bool,
}

/// Servicios que se podrían autorizar (no del sistema) más los ya autorizados.
/// Los protegidos se cuentan pero no se listan, salvo que estén autorizados.
pub fn candidates(
    svc: &dyn ServiceControl,
    authorized: &[String],
) -> Result<(Vec<Candidate>, usize), String> {
    let wd = windir();
    let mut out = Vec::new();
    let mut hidden = 0;
    for info in svc.list()? {
        let protected = system_reason(&info, &wd).map(String::from);
        let auth = authorized
            .iter()
            .any(|a| a.eq_ignore_ascii_case(&info.name));
        if protected.is_some() && !auth {
            hidden += 1;
            continue;
        }
        out.push(Candidate {
            info,
            protected,
            authorized: auth,
        });
    }
    out.sort_by(|a, b| {
        b.authorized
            .cmp(&a.authorized)
            .then((b.info.state == SvcState::Running).cmp(&(a.info.state == SvcState::Running)))
            .then_with(|| {
                a.info
                    .display
                    .to_lowercase()
                    .cmp(&b.info.display.to_lowercase())
            })
    });
    Ok((out, hidden))
}

/// Nombres permitidos en modo prueba (`LLMCC_FOCUS_TEST_SERVICES=a,b`).
pub fn test_allowlist() -> Option<Vec<String>> {
    let v = std::env::var("LLMCC_FOCUS_TEST_SERVICES").ok()?;
    Some(
        v.split([',', ';', ' '])
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(String::from)
            .collect(),
    )
}

// --- Falso, para tests ---------------------------------------------------------

/// SCM en memoria. `deny` simula «acceso denegado» al parar.
#[derive(Default)]
pub struct FakeScm {
    pub services: Mutex<HashMap<String, ServiceInfo>>,
    pub deny: Vec<String>,
    pub calls: Mutex<Vec<String>>,
}

impl FakeScm {
    pub fn with(list: Vec<ServiceInfo>) -> Self {
        FakeScm {
            services: Mutex::new(list.into_iter().map(|s| (s.name.clone(), s)).collect()),
            ..Default::default()
        }
    }
    pub fn state(&self, name: &str) -> Option<SvcState> {
        self.services.lock().unwrap().get(name).map(|s| s.state)
    }
}

impl ServiceControl for FakeScm {
    fn list(&self) -> Result<Vec<ServiceInfo>, String> {
        let mut v: Vec<_> = self.services.lock().unwrap().values().cloned().collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(v)
    }
    fn query(&self, name: &str) -> Result<ServiceInfo, String> {
        self.services
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .ok_or_else(|| format!("no existe el servicio {name}"))
    }
    fn stop(&self, name: &str, _: u64) -> Result<(), String> {
        self.calls.lock().unwrap().push(format!("stop {name}"));
        if self.deny.iter().any(|d| d == name) {
            return Err("Acceso denegado (hace falta ser administrador)".into());
        }
        let mut m = self.services.lock().unwrap();
        let s = m.get_mut(name).ok_or("no existe")?;
        s.state = SvcState::Stopped;
        s.pid = None;
        Ok(())
    }
    fn start(&self, name: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(format!("start {name}"));
        let mut m = self.services.lock().unwrap();
        let s = m.get_mut(name).ok_or("no existe")?;
        s.state = SvcState::Running;
        Ok(())
    }
}

// --- Windows ---------------------------------------------------------------------

/// El SCM real.
pub struct Scm;

#[cfg(windows)]
mod win {
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows::Win32::System::Services::*;
    use windows::core::{HSTRING, PCWSTR};

    use super::{ServiceInfo, SvcState};

    struct H(SC_HANDLE);
    impl Drop for H {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseServiceHandle(self.0);
            }
        }
    }

    fn err(e: windows::core::Error) -> String {
        if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
            "Acceso denegado: parar o arrancar este servicio exige ejecutar LLMCC como administrador".into()
        } else {
            e.message().to_string()
        }
    }

    fn manager(access: u32) -> Result<H, String> {
        unsafe {
            OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access)
                .map(H)
                .map_err(err)
        }
    }

    fn open(m: &H, name: &str, access: u32) -> Result<H, String> {
        unsafe {
            OpenServiceW(m.0, &HSTRING::from(name), access)
                .map(H)
                .map_err(err)
        }
    }

    fn state_of(s: SERVICE_STATUS_CURRENT_STATE) -> SvcState {
        match s {
            SERVICE_RUNNING => SvcState::Running,
            SERVICE_STOPPED => SvcState::Stopped,
            SERVICE_START_PENDING | SERVICE_CONTINUE_PENDING => SvcState::Starting,
            SERVICE_STOP_PENDING => SvcState::Stopping,
            _ => SvcState::Other,
        }
    }

    fn binary(m: &H, name: &str) -> Option<String> {
        let h = open(m, name, SERVICE_QUERY_CONFIG).ok()?;
        unsafe {
            let mut need = 0u32;
            let _ = QueryServiceConfigW(h.0, None, 0, &mut need);
            if need == 0 {
                return None;
            }
            let mut buf = vec![0u64; (need as usize).div_ceil(8)];
            let cfg = buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
            QueryServiceConfigW(h.0, Some(cfg), need, &mut need).ok()?;
            let p = (*cfg).lpBinaryPathName;
            if p.is_null() {
                None
            } else {
                p.to_string().ok()
            }
        }
    }

    fn status(h: &H) -> Result<SERVICE_STATUS_PROCESS, String> {
        unsafe {
            let mut st = SERVICE_STATUS_PROCESS::default();
            let mut need = 0u32;
            let buf = std::slice::from_raw_parts_mut(
                &mut st as *mut _ as *mut u8,
                std::mem::size_of::<SERVICE_STATUS_PROCESS>(),
            );
            QueryServiceStatusEx(h.0, SC_STATUS_PROCESS_INFO, Some(buf), &mut need).map_err(err)?;
            Ok(st)
        }
    }

    pub fn list() -> Result<Vec<ServiceInfo>, String> {
        let m = manager(SC_MANAGER_ENUMERATE_SERVICE | SC_MANAGER_CONNECT)?;
        let mut out = Vec::new();
        unsafe {
            let mut need = 0u32;
            let mut count = 0u32;
            let mut resume = 0u32;
            let kinds = SERVICE_WIN32 | SERVICE_USER_OWN_PROCESS | SERVICE_USER_SHARE_PROCESS;
            let _ = EnumServicesStatusExW(
                m.0,
                SC_ENUM_PROCESS_INFO,
                kinds,
                SERVICE_STATE_ALL,
                None,
                &mut need,
                &mut count,
                Some(&mut resume),
                PCWSTR::null(),
            );
            if need == 0 {
                return Ok(out);
            }
            let mut buf = vec![0u64; (need as usize + 4096).div_ceil(8)];
            let bytes = std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, buf.len() * 8);
            resume = 0;
            EnumServicesStatusExW(
                m.0,
                SC_ENUM_PROCESS_INFO,
                kinds,
                SERVICE_STATE_ALL,
                Some(bytes),
                &mut need,
                &mut count,
                Some(&mut resume),
                PCWSTR::null(),
            )
            .map_err(err)?;
            let items = std::slice::from_raw_parts(
                buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW,
                count as usize,
            );
            for it in items {
                let name = it.lpServiceName.to_string().unwrap_or_default();
                let st = it.ServiceStatusProcess;
                out.push(ServiceInfo {
                    display: it.lpDisplayName.to_string().unwrap_or_default(),
                    state: state_of(st.dwCurrentState),
                    kind: st.dwServiceType.0,
                    binary: binary(&m, &name),
                    can_stop: st.dwControlsAccepted & SERVICE_ACCEPT_STOP != 0,
                    pid: (st.dwProcessId != 0).then_some(st.dwProcessId),
                    name,
                });
            }
        }
        Ok(out)
    }

    pub fn query(name: &str) -> Result<ServiceInfo, String> {
        let m = manager(SC_MANAGER_CONNECT)?;
        let h = open(&m, name, SERVICE_QUERY_STATUS)?;
        let st = status(&h)?;
        Ok(ServiceInfo {
            name: name.to_string(),
            display: name.to_string(),
            state: state_of(st.dwCurrentState),
            kind: st.dwServiceType.0,
            binary: binary(&m, name),
            can_stop: st.dwControlsAccepted & SERVICE_ACCEPT_STOP != 0,
            pid: (st.dwProcessId != 0).then_some(st.dwProcessId),
        })
    }

    pub fn stop(name: &str, wait_ms: u64) -> Result<(), String> {
        let m = manager(SC_MANAGER_CONNECT)?;
        let h = open(&m, name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
        unsafe {
            let mut st = SERVICE_STATUS::default();
            ControlService(h.0, SERVICE_CONTROL_STOP, &mut st).map_err(err)?;
        }
        let end = Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let st = status(&h)?;
            if st.dwCurrentState == SERVICE_STOPPED {
                return Ok(());
            }
            if Instant::now() >= end {
                return Err("no terminó de pararse a tiempo".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    pub fn start(name: &str) -> Result<(), String> {
        let m = manager(SC_MANAGER_CONNECT)?;
        let h = open(&m, name, SERVICE_START | SERVICE_QUERY_STATUS)?;
        unsafe { StartServiceW(h.0, None).map_err(err) }
    }
}

#[cfg(windows)]
impl ServiceControl for Scm {
    fn list(&self) -> Result<Vec<ServiceInfo>, String> {
        win::list()
    }
    fn query(&self, name: &str) -> Result<ServiceInfo, String> {
        win::query(name)
    }
    fn stop(&self, name: &str, wait_ms: u64) -> Result<(), String> {
        win::stop(name, wait_ms)
    }
    fn start(&self, name: &str) -> Result<(), String> {
        win::start(name)
    }
}

#[cfg(not(windows))]
impl ServiceControl for Scm {
    fn list(&self) -> Result<Vec<ServiceInfo>, String> {
        Ok(Vec::new())
    }
    fn query(&self, name: &str) -> Result<ServiceInfo, String> {
        Err(format!("{name}: servicios no disponibles en este sistema"))
    }
    fn stop(&self, _: &str, _: u64) -> Result<(), String> {
        Err("servicios no disponibles en este sistema".into())
    }
    fn start(&self, _: &str) -> Result<(), String> {
        Err("servicios no disponibles en este sistema".into())
    }
}

#[cfg(test)]
pub(crate) fn svc(name: &str, bin: &str, state: SvcState) -> ServiceInfo {
    ServiceInfo {
        name: name.into(),
        display: name.into(),
        state,
        kind: 0x10,
        binary: Some(bin.into()),
        can_stop: true,
        pid: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_services_are_protected() {
        let wd = "C:\\Windows";
        let r = |n: &str, b: &str| system_reason(&svc(n, b, SvcState::Running), wd);
        assert_eq!(
            r(
                "Dnscache",
                "C:\\Windows\\system32\\svchost.exe -k NetworkService"
            ),
            Some("servicio compartido de Windows")
        );
        assert_eq!(
            r("Spooler", "C:\\WINDOWS\\System32\\spoolsv.exe"),
            Some("servicio de Windows")
        );
        assert_eq!(
            r(
                "WinDefend",
                "\"C:\\ProgramData\\Microsoft\\Windows Defender\\platform\\MsMpEng.exe\""
            ),
            Some("servicio de Microsoft")
        );
        assert_eq!(
            r(
                "NVDisplay.ContainerLocalSystem",
                "\"C:\\Program Files\\NVIDIA Corporation\\Display.NvContainer\\NVDisplay.Container.exe\""
            ),
            Some("controladores y hardware")
        );
        assert_eq!(
            r(
                "MBAMService",
                "\"C:\\Program Files\\Malwarebytes\\Anti-Malware\\MBAMService.exe\""
            ),
            Some("seguridad")
        );
        let mut d = svc(
            "disk",
            "\\SystemRoot\\System32\\drivers\\disk.sys",
            SvcState::Running,
        );
        d.kind = 1;
        assert_eq!(system_reason(&d, wd), Some("controlador"));
        // Servicios de terceros: se pueden autorizar.
        assert_eq!(
            r(
                "Steam Client Service",
                "\"C:\\Program Files (x86)\\Common Files\\Steam\\steamservice.exe\" /RunAsService"
            ),
            None
        );
        assert_eq!(
            r("LLMCCTestSvc", "C:\\x\\focus-dummy.exe"),
            Some("LLMCC, Hermes o llama.cpp")
        );
        assert_eq!(r("DummySvc", "C:\\tools\\dummy.exe"), None);
        assert_eq!(
            r(
                "FanControl.Service",
                "\"C:\\Program Files (x86)\\FanControl\\FanControl.Service.exe\""
            ),
            Some("controladores y hardware")
        );
    }

    #[test]
    fn candidates_hide_system_and_sort_authorized_first() {
        let scm = FakeScm::with(vec![
            svc("Aaa", "C:\\tools\\a.exe", SvcState::Stopped),
            svc("Bbb", "C:\\tools\\b.exe", SvcState::Running),
            svc(
                "Dns",
                "C:\\Windows\\system32\\svchost.exe -k x",
                SvcState::Running,
            ),
        ]);
        let (c, hidden) = candidates(&scm, &["aaa".into()]).unwrap();
        assert_eq!(hidden, 1);
        assert_eq!(
            c.iter().map(|x| x.info.name.as_str()).collect::<Vec<_>>(),
            ["Aaa", "Bbb"]
        );
        assert!(c[0].authorized);
    }
}

#[cfg(all(test, windows))]
mod live {
    use super::*;

    /// Solo lee: lista los servicios reales y cuáles se podrían autorizar.
    #[test]
    fn list_real_services() {
        let (c, hidden) = candidates(&Scm, &[]).unwrap();
        assert!(
            hidden > 50,
            "debería haber muchos servicios de Windows protegidos"
        );
        for x in &c {
            eprintln!(
                "{:?} {} [{}] {:?}",
                x.info.state, x.info.name, x.info.display, x.info.binary
            );
        }
    }
}
