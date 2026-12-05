//! UI Automation `TextPattern.GetSelection` en un hilo MTA dedicado con timeout.
//!
//! Cada captura crea su propio hilo: si la app objetivo está colgada, el hilo se abandona (termina
//! solo cuando UIA agota su propio timeout de transacción) y el llamador nunca queda bloqueado.
//! Para no acumular hilos si una app se cuelga repetidamente, con [`MAX_IN_FLIGHT`] hilos aún vivos
//! se salta UIA y se pasa directamente al portapapeles.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomation2, IUIAutomationTextPattern, UIA_TextPatternId,
};
use windows::core::Interface;

/// Hilos UIA vivos a partir de los cuales se deja de intentar UIA.
const MAX_IN_FLIGHT: usize = 4;
/// Timeouts internos de UIA: un hilo abandonado termina como mucho en este tiempo.
const UIA_CONNECTION_TIMEOUT_MS: u32 = 2_000;
const UIA_TRANSACTION_TIMEOUT_MS: u32 = 2_000;

static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug)]
pub(super) enum Outcome {
    /// Texto de la selección (puede estar vacío si solo hay caret).
    Text(String),
    /// El elemento con el foco es un campo de contraseña.
    Password,
    /// El elemento con el foco no expone TextPattern o UIA falló.
    Unavailable(String),
    /// El hilo no contestó a tiempo y se abandonó.
    TimedOut,
}

/// Decrementa el contador de hilos vivos al terminar el hilo (también si hace panic).
struct InFlight;

impl Drop for InFlight {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(super) fn selected_text(timeout: Duration) -> Outcome {
    if IN_FLIGHT.fetch_add(1, Ordering::SeqCst) >= MAX_IN_FLIGHT {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
        return Outcome::Unavailable("demasiados hilos UIA colgados".into());
    }
    let guard = InFlight;
    let (tx, rx) = mpsc::sync_channel(1);
    let spawned = thread::Builder::new().name("ac-selection-uia".into()).spawn(move || {
        let _guard = guard;
        let _ = tx.send(run());
    });
    if let Err(e) = spawned {
        // El cierre `move` (con el guard) se descarta al fallar el spawn: el contador ya bajó.
        return Outcome::Unavailable(format!("no se pudo crear el hilo UIA: {e}"));
    }
    match rx.recv_timeout(timeout) {
        Ok(outcome) => outcome,
        Err(mpsc::RecvTimeoutError::Timeout) => Outcome::TimedOut,
        Err(mpsc::RecvTimeoutError::Disconnected) => Outcome::Unavailable("el hilo UIA terminó sin respuesta".into()),
    }
}

/// Inicializa COM (MTA) en el hilo actual y lo libera al salir.
struct ComApartment;

impl ComApartment {
    fn init() -> windows::core::Result<Self> {
        // SAFETY: inicialización COM del hilo actual; se empareja con CoUninitialize en Drop.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(ComApartment)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: emparejado con el CoInitializeEx que tuvo éxito.
        unsafe { CoUninitialize() };
    }
}

fn run() -> Outcome {
    let _com = match ComApartment::init() {
        Ok(c) => c,
        Err(e) => return Outcome::Unavailable(format!("CoInitializeEx: {}", e.message())),
    };
    // Los objetos COM se crean y liberan dentro de `query`, antes de CoUninitialize.
    match query() {
        Ok(o) => o,
        Err(e) => Outcome::Unavailable(e.message().to_string()),
    }
}

fn query() -> windows::core::Result<Outcome> {
    // SAFETY: llamadas COM en un apartamento MTA inicializado; los punteros los gestiona windows-rs.
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        if let Ok(uia2) = uia.cast::<IUIAutomation2>() {
            let _ = uia2.SetConnectionTimeout(UIA_CONNECTION_TIMEOUT_MS);
            let _ = uia2.SetTransactionTimeout(UIA_TRANSACTION_TIMEOUT_MS);
        }
        let element = uia.GetFocusedElement()?;
        if element.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
            return Ok(Outcome::Password);
        }
        let pattern = match element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
            Ok(p) => p,
            Err(e) => {
                let class = element.CurrentClassName().map(|b| b.to_string()).unwrap_or_default();
                let control = element.CurrentControlType().map(|c| c.0).unwrap_or_default();
                return Ok(Outcome::Unavailable(format!(
                    "el elemento con el foco no expone TextPattern (clase {class:?}, tipo {control}): {}",
                    e.message()
                )));
            }
        };
        let ranges = pattern.GetSelection()?;
        let mut parts = Vec::new();
        for i in 0..ranges.Length()? {
            let text = ranges.GetElement(i)?.GetText(-1)?.to_string();
            if !text.is_empty() {
                parts.push(text);
            }
        }
        Ok(Outcome::Text(parts.join("\n")))
    }
}
