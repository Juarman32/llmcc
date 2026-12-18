//! Ventana mínima para probar Soft Focus sin tocar aplicaciones reales.
//!
//! `focus-dummy [--ignore-close] [título]`: abre una ventana con ese título.
//! Con `--ignore-close` no hace caso a `WM_CLOSE` (para probar "terminar").

#[cfg(windows)]
fn main() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::{HSTRING, w};

    static IGNORE: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            match m {
                WM_CLOSE if IGNORE.load(Ordering::Relaxed) => LRESULT(0),
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(h, m, wp, lp),
            }
        }
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    IGNORE.store(
        args.iter().any(|a| a == "--ignore-close"),
        Ordering::Relaxed,
    );
    let title = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .cloned()
        .unwrap_or_else(|| "LLMCC focus-dummy".into());
    unsafe {
        let inst = GetModuleHandleW(None).unwrap();
        let class = w!("LlmccFocusDummy");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: inst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let _ = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            &HSTRING::from(title),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            320,
            160,
            None,
            None,
            Some(inst.into()),
            None,
        )
        .unwrap();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("focus-dummy solo funciona en Windows");
}
