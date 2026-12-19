//! Pop-ups flotantes de herramientas (Escora y ETC), con el mismo comportamiento que ClipNotes:
//! sin marco, fuera de la barra de tareas, siempre encima y colocados en la esquina superior derecha del
//! monitor donde está el cursor. El atajo los alterna y se ocultan al perder el foco, salvo que el usuario
//! los fije con la chincheta (útil para copiar datos de otra aplicación sin que la calculadora desaparezca).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, PhysicalPosition, WebviewWindow, Window};

use crate::windows::{self, WindowKind};

/// Clic en la bandeja o atajo justo después de ocultar por pérdida de foco: se considera el mismo gesto.
const BLUR_TOGGLE_GRACE: Duration = Duration::from_millis(400);
/// Margen respecto al borde del área de trabajo (píxeles lógicos).
const EDGE_MARGIN: f64 = 12.0;

/// Estado de los pop-ups: cuáles están fijados y cuándo se ocultaron por perder el foco.
#[derive(Default)]
pub struct PopupState {
    pinned: Mutex<HashSet<&'static str>>,
    hidden_on_blur: Mutex<HashMap<&'static str, Instant>>,
}

impl PopupState {
    pub fn is_pinned(&self, kind: WindowKind) -> bool {
        self.pinned.lock().map(|p| p.contains(kind.label())).unwrap_or(false)
    }

    pub fn set_pinned(&self, kind: WindowKind, pinned: bool) {
        if let Ok(mut p) = self.pinned.lock() {
            if pinned {
                p.insert(kind.label());
            } else {
                p.remove(kind.label());
            }
        }
    }

    fn mark_hidden_on_blur(&self, kind: WindowKind) {
        if let Ok(mut h) = self.hidden_on_blur.lock() {
            h.insert(kind.label(), Instant::now());
        }
    }

    fn recently_hidden_on_blur(&self, kind: WindowKind) -> bool {
        self.hidden_on_blur
            .lock()
            .ok()
            .and_then(|h| h.get(kind.label()).copied())
            .is_some_and(|t| t.elapsed() < BLUR_TOGGLE_GRACE)
    }
}

/// Ventanas que se comportan como pop-up flotante.
pub fn is_popup(kind: WindowKind) -> bool {
    matches!(kind, WindowKind::Heel | WindowKind::Etc)
}

/// Atajo: oculta si está visible y enfocado; enfoca si está visible detrás de otra ventana (fijado);
/// muestra si está oculto (salvo que acabe de ocultarse por el mismo gesto).
pub fn toggle(app: &AppHandle, kind: WindowKind) {
    if !crate::tools::window_enabled(app, kind) {
        return;
    }
    if let Some(w) = app.get_webview_window(kind.label())
        && w.is_visible().unwrap_or(false)
    {
        if w.is_focused().unwrap_or(false) {
            let _ = w.hide();
        } else {
            let _ = w.set_focus();
        }
        return;
    }
    if app
        .try_state::<PopupState>()
        .is_some_and(|s| s.recently_hidden_on_blur(kind))
    {
        return;
    }
    show(app, kind);
}

/// Muestra el pop-up en la esquina superior derecha del monitor del cursor y lo enfoca.
pub fn show(app: &AppHandle, kind: WindowKind) {
    let w = match windows::get_or_create(app, kind) {
        Ok(w) => w,
        Err(e) => {
            tracing::error!(window = kind.label(), error = %e, "no se pudo crear el pop-up");
            return;
        }
    };
    // Si ya estaba visible (fijado), no se mueve: el usuario pudo colocarlo en otro sitio.
    if !w.is_visible().unwrap_or(false) {
        position_top_right(app, &w);
    }
    let _ = w.show();
    let _ = w.unminimize();
    let _ = w.set_focus();
}

/// Pérdida de foco: se oculta salvo que esté fijado.
pub fn on_blur(window: &Window, kind: WindowKind) {
    let app = window.app_handle();
    let Some(state) = app.try_state::<PopupState>() else {
        return;
    };
    if state.is_pinned(kind) || !window.is_visible().unwrap_or(false) {
        return;
    }
    let _ = window.hide();
    state.mark_hidden_on_blur(kind);
}

/// Coloca la ventana arriba a la derecha del área de trabajo del monitor del cursor.
fn position_top_right(app: &AppHandle, w: &WebviewWindow) {
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|c| app.monitor_from_point(c.x, c.y).ok().flatten())
        .or_else(|| w.current_monitor().ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(m) = monitor else { return };
    let wa = *m.work_area();
    let margin = (EDGE_MARGIN * m.scale_factor()).round() as i32;
    let place = |w: &WebviewWindow| {
        let size = w.outer_size().unwrap_or_default();
        let x = wa.position.x + wa.size.width as i32 - size.width as i32 - margin;
        let y = wa.position.y + margin;
        let _ = w.set_position(PhysicalPosition::new(x.max(wa.position.x), y));
    };
    // Dos pasos: al cambiar de monitor con otro DPI, Windows reescala la ventana al moverla.
    place(w);
    place(w);
}

/// Fija o suelta el pop-up que llama (chincheta de la barra de título).
#[tauri::command]
pub fn popup_set_pinned(app: AppHandle, window: WebviewWindow, pinned: bool) -> Result<(), String> {
    let kind = WindowKind::from_label(window.label())
        .filter(|k| is_popup(*k))
        .ok_or_else(|| "notPopup".to_string())?;
    app.state::<PopupState>().set_pinned(kind, pinned);
    Ok(())
}

/// ¿Está fijado el pop-up que llama?
#[tauri::command]
pub fn popup_pinned(app: AppHandle, window: WebviewWindow) -> bool {
    WindowKind::from_label(window.label())
        .filter(|k| is_popup(*k))
        .is_some_and(|k| app.state::<PopupState>().is_pinned(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_marine_tools_are_popups() {
        assert!(is_popup(WindowKind::Heel));
        assert!(is_popup(WindowKind::Etc));
        for k in [
            WindowKind::ClipNotes,
            WindowKind::Translator,
            WindowKind::Converter,
            WindowKind::Settings,
            WindowKind::About,
        ] {
            assert!(!is_popup(k), "{k:?}");
        }
    }

    #[test]
    fn pin_state_and_blur_grace() {
        let s = PopupState::default();
        assert!(!s.is_pinned(WindowKind::Heel));
        s.set_pinned(WindowKind::Heel, true);
        assert!(s.is_pinned(WindowKind::Heel));
        assert!(!s.is_pinned(WindowKind::Etc), "cada pop-up tiene su chincheta");
        s.set_pinned(WindowKind::Heel, false);
        assert!(!s.is_pinned(WindowKind::Heel));

        assert!(!s.recently_hidden_on_blur(WindowKind::Etc));
        s.mark_hidden_on_blur(WindowKind::Etc);
        assert!(s.recently_hidden_on_blur(WindowKind::Etc));
        assert!(!s.recently_hidden_on_blur(WindowKind::Heel));
    }
}
