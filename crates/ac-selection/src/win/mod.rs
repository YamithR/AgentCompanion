//! Implementación Win32 de la captura.

mod clipboard;
mod keys;
mod target;
mod uia;

use std::time::Instant;

use crate::logic::{self, Modifier};
use crate::{CaptureOptions, Captured, Method, Rect, SelectionError};

pub(crate) use target::foreground_window_rect;

pub(crate) fn foreground_process_name() -> Option<String> {
    target::foreground().and_then(|t| t.exe)
}

pub(crate) fn capture(opts: &CaptureOptions) -> Result<Captured, SelectionError> {
    let started = Instant::now();
    let target = target::foreground().ok_or(SelectionError::NothingSelected)?;
    if target.blocked_by_uipi {
        tracing::info!(process = ?target.exe, "selección: ventana objetivo con más privilegios (UIPI)");
        return Err(SelectionError::ElevatedTarget);
    }
    let captured = |text: String, method: Method| Captured {
        text,
        method,
        source_process: target.exe.clone(),
        elevated_target: target.elevated,
    };

    // 1) El atajo global sigue pulsado: esperar a que se suelten los modificadores.
    let stuck = logic::wait_modifiers_released(keys::is_down, opts.modifier_release_timeout, logic::POLL_INTERVAL);
    if !stuck.is_empty() {
        tracing::debug!(?stuck, "selección: modificadores aún pulsados tras la espera");
    }

    // 2) UI Automation en un hilo MTA dedicado.
    let mut uia_timed_out = false;
    if !opts.skip_uia {
        match uia::selected_text(opts.uia_timeout) {
            uia::Outcome::Text(text) if !logic::is_blank(&text) => {
                tracing::debug!(elapsed_ms = started.elapsed().as_millis() as u64, "selección: UIA");
                return Ok(captured(logic::normalize_newlines(text), Method::Uia));
            }
            // Campo de contraseña: nunca se captura (ni por UIA ni con Ctrl+C).
            uia::Outcome::Password => return Err(SelectionError::NothingSelected),
            uia::Outcome::TimedOut => {
                tracing::debug!("selección: UIA no contestó a tiempo; hilo abandonado");
                uia_timed_out = true;
            }
            uia::Outcome::Unavailable(reason) => tracing::debug!(%reason, "selección: UIA no disponible"),
            uia::Outcome::Text(_) => tracing::debug!("selección: UIA sin texto seleccionado"),
        }
    }

    if !opts.allow_clipboard_fallback {
        return Err(if uia_timed_out {
            SelectionError::Timeout
        } else {
            SelectionError::NothingSelected
        });
    }

    // 3) Caída al portapapeles. Se vuelven a leer los modificadores: hay que soltar los que sigan
    //    pulsados para que la app reciba Ctrl+C y no p. ej. Ctrl+Shift+C.
    let stuck: Vec<Modifier> = Modifier::ALL.into_iter().filter(|m| keys::is_down(*m)).collect();
    let text = clipboard::copy_selection(opts.clipboard_timeout, &stuck, Some(target.pid))?;
    tracing::debug!(
        elapsed_ms = started.elapsed().as_millis() as u64,
        "selección: portapapeles"
    );
    Ok(captured(text, Method::Clipboard))
}

impl From<windows::core::Error> for SelectionError {
    fn from(e: windows::core::Error) -> Self {
        SelectionError::Internal(e.message().to_string())
    }
}

/// Convierte un `RECT` Win32 en [`Rect`].
fn to_rect(r: windows::Win32::Foundation::RECT, is_caret: bool) -> Rect {
    Rect {
        x: r.left,
        y: r.top,
        width: r.right - r.left,
        height: r.bottom - r.top,
        is_caret,
    }
}
