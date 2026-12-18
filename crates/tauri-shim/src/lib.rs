//! Cuña de Tauri para `llmcc-server`.
//!
//! Los comandos de la app (`app/src-tauri/src/lib.rs`) se compilan tal cual
//! dentro del servidor. Esta cuña da lo que usan de Tauri: `State`, `AppHandle`
//! (los eventos van a un canal que el servidor reenvía al navegador por SSE),
//! `async_runtime` y `#[command]`. Lo que abre ventanas no existe aquí: esos
//! comandos se excluyen con `#[cfg(not(llmcc_server))]`.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

pub use llmcc_tauri_shim_macros::command;
pub use url::Url;

pub type __Json = serde_json::Value;

#[derive(Debug)]
pub struct Error(pub String);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

/// Un evento para el navegador: nombre y contenido.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Event {
    pub event: String,
    pub payload: serde_json::Value,
}

#[derive(Default)]
struct Inner {
    states: RwLock<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
    events: Option<tokio::sync::broadcast::Sender<Event>>,
}

#[derive(Clone)]
pub struct AppHandle(Arc<Inner>);

impl AppHandle {
    pub fn new(events: tokio::sync::broadcast::Sender<Event>) -> Self {
        Self(Arc::new(Inner {
            states: Default::default(),
            events: Some(events),
        }))
    }
    /// Sale del proceso (como `AppHandle::exit` de Tauri).
    pub fn exit(&self, code: i32) {
        std::process::exit(code)
    }
}

/// Referencia al estado gestionado (como `tauri::State`).
pub struct State<'a, T: Send + Sync + 'static> {
    inner: Arc<T>,
    _p: std::marker::PhantomData<&'a ()>,
}
impl<T: Send + Sync + 'static> std::ops::Deref for State<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.inner
    }
}
impl<T: Send + Sync + 'static> Clone for State<'_, T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            _p: Default::default(),
        }
    }
}

pub trait Manager {
    fn manage<T: Send + Sync + 'static>(&self, value: T) -> bool;
    fn state<T: Send + Sync + 'static>(&self) -> State<'_, T>;
}

impl Manager for AppHandle {
    fn manage<T: Send + Sync + 'static>(&self, value: T) -> bool {
        let mut m = self.0.states.write().unwrap();
        if m.contains_key(&TypeId::of::<T>()) {
            return false;
        }
        m.insert(TypeId::of::<T>(), Arc::new(value));
        true
    }
    fn state<T: Send + Sync + 'static>(&self) -> State<'_, T> {
        let any = self
            .0
            .states
            .read()
            .unwrap()
            .get(&TypeId::of::<T>())
            .cloned()
            .expect("estado sin registrar");
        State {
            inner: any.downcast::<T>().expect("tipo de estado"),
            _p: Default::default(),
        }
    }
}

pub trait Emitter {
    fn emit<S: serde::Serialize + Clone>(&self, event: &str, payload: S) -> Result<()>;
}

impl Emitter for AppHandle {
    fn emit<S: serde::Serialize + Clone>(&self, event: &str, payload: S) -> Result<()> {
        let payload = serde_json::to_value(payload).map_err(|e| Error(e.to_string()))?;
        if let Some(tx) = &self.0.events {
            let _ = tx.send(Event {
                event: event.to_string(),
                payload,
            });
        }
        Ok(())
    }
}

pub mod async_runtime {
    pub use tokio::task::JoinHandle;
    pub fn spawn<F>(f: F) -> JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        tokio::spawn(f)
    }
    pub fn spawn_blocking<F, R>(f: F) -> JoinHandle<R>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        tokio::task::spawn_blocking(f)
    }
    pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
        tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f))
    }
}

// Tipos de ventanas: existen para que compilen los `use`, pero aquí no hay ventanas.
pub enum WebviewUrl {
    External(Url),
}
pub struct WebviewWindowBuilder;

// --- Para el envoltorio que genera #[command] ---------------------------------

#[doc(hidden)]
pub fn __arg<T: serde::de::DeserializeOwned>(
    args: &serde_json::Value,
    key: &str,
) -> std::result::Result<T, String> {
    let v = args.get(key).cloned().unwrap_or(serde_json::Value::Null);
    serde_json::from_value(v).map_err(|e| format!("argumento «{key}» no válido: {e}"))
}

#[doc(hidden)]
pub struct __Ret<T>(pub T);

#[doc(hidden)]
pub trait __RetResult {
    fn __conv(self) -> std::result::Result<serde_json::Value, String>;
}
impl<T: serde::Serialize, E: std::fmt::Display> __RetResult for __Ret<std::result::Result<T, E>> {
    fn __conv(self) -> std::result::Result<serde_json::Value, String> {
        match self.0 {
            Ok(v) => serde_json::to_value(v).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[doc(hidden)]
pub trait __RetPlain {
    fn __conv(self) -> std::result::Result<serde_json::Value, String>;
}
impl<T: serde::Serialize> __RetPlain for &__Ret<T> {
    fn __conv(self) -> std::result::Result<serde_json::Value, String> {
        serde_json::to_value(&self.0).map_err(|e| e.to_string())
    }
}
