//! Prueba real de Soft Focus en Windows, solo con ventanas `focus-dummy` que
//! lanza la propia prueba (lista de PID permitidos). Si cambia el plan de
//! energía, lo deja como estaba aunque la prueba falle.
#![cfg(windows)]

use std::collections::HashSet;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use llmcc_core::Store;
use llmcc_core::focus::{self, Ctx, Options, sys};

const EXE: &str = env!("CARGO_BIN_EXE_focus-dummy");

struct Dummies(Vec<Child>, Vec<u32>);
impl Drop for Dummies {
    fn drop(&mut self) {
        for c in &mut self.0 {
            let _ = c.kill();
        }
        for &pid in &self.1 {
            if sys::alive(pid) {
                let _ = sys::terminate(pid);
            }
        }
    }
}

/// Deja el plan de energía como estaba, pase lo que pase.
struct PowerGuard(Option<String>);
impl Drop for PowerGuard {
    fn drop(&mut self) {
        if let Some(g) = &self.0
            && sys::active_scheme().as_deref() != Some(g.as_str())
        {
            sys::set_scheme(g).expect("restaurar el plan de energía original");
        }
    }
}

fn spawn(title: &str, ignore: bool) -> Child {
    let mut c = Command::new(EXE);
    if ignore {
        c.arg("--ignore-close");
    }
    c.arg(title).spawn().unwrap()
}

fn wait_windows(pids: &[u32]) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        let w = sys::main_windows();
        if pids.iter().all(|p| w.contains_key(p)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("las ventanas de prueba no aparecieron");
}

#[test]
fn close_terminate_and_restore_only_our_dummies() {
    let original = sys::active_scheme();
    let _power = PowerGuard(original.clone());
    let a = spawn("focus-dummy A", false);
    let b = spawn("focus-dummy B", false);
    let c = spawn("focus-dummy C (ignora WM_CLOSE)", true);
    let d = spawn("focus-dummy D (fuera de la lista)", false);
    let (pa, pb, pc, pd) = (a.id(), b.id(), c.id(), d.id());
    let mut dummies = Dummies(vec![a, b, c, d], vec![]);
    wait_windows(&[pa, pb, pc, pd]);

    let store = Store::open_in_memory().unwrap();
    // Sin "familia" de LLMCC: la prueba es la madre de las ventanas.
    let ctx = Ctx {
        self_pid: u32::MAX,
        managed: Default::default(),
    };
    let allow: HashSet<u32> = [pa, pb, pc].into();

    // La vista previa lista las ventanas de prueba (solo lectura).
    let pv = focus::preview(Some(&store), &ctx);
    let g = pv
        .apps
        .iter()
        .find(|g| g.key == "focus-dummy.exe")
        .expect("grupo focus-dummy");
    assert!(g.pids.contains(&pa) && g.pids.contains(&pd));
    assert!(g.windows >= 4);

    let r = focus::activate(
        Some(&store),
        &ctx,
        &[pa, pb, pc, pd],
        &Options {
            wait_secs: 3,
            power: true,
            raise_pid: None,
            ..Default::default()
        },
        Some(&allow),
    );
    let closed: HashSet<u32> = r.closed.iter().map(|t| t.pid).collect();
    assert_eq!(closed, [pa, pb].into(), "{:?}", r.log);
    assert_eq!(
        r.remaining.iter().map(|t| t.pid).collect::<Vec<_>>(),
        vec![pc]
    );
    assert!(
        r.refused
            .iter()
            .any(|(p, why)| *p == pd && why.contains("modo prueba"))
    );
    assert!(sys::alive(pd), "D no se toca");
    if r.power.is_some() {
        assert_eq!(sys::active_scheme(), sys::performance_scheme(false));
    }

    // Terminar es una llamada aparte.
    let t = focus::terminate(Some(&store), &ctx, &[pc], Some(&allow));
    assert_eq!(t.closed.len(), 1, "{:?}", t.log);
    assert!(!sys::alive(pc));

    let sess = store.open_focus_session().unwrap().unwrap();
    assert_eq!(sess.closed.len(), 3);
    assert!(sess.closed.iter().any(|c| c.how == "terminate"
        && c.args == vec!["--ignore-close", "focus-dummy C (ignora WM_CLOSE)"]));

    // Restaurar reabre las tres y deja el plan de energía como estaba.
    let rr = focus::restore(&store);
    let pids: Vec<u32> = rr.reopened.iter().filter_map(|x| x.pid).collect();
    dummies.1 = pids.clone();
    assert_eq!(pids.len(), 3, "{:?}", rr.log);
    wait_windows(&pids);
    assert_eq!(sys::active_scheme(), original);
    assert!(store.open_focus_session().unwrap().is_none());
    assert!(!store.focus_logs(100).unwrap().is_empty());
    assert!(rr.warning.contains("pestañas"));
}
