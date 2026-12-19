//! Ventanas: ClipNotes, Traductor y Convertidor se crean ocultas la primera vez y se ocultan al cerrarlas
//! (conservan su estado); Configuración y Acerca de se destruyen al cerrarlas. Escora y ETC son pop-ups
//! flotantes como ClipNotes (sin marco, siempre encima, se ocultan al perder el foco salvo con la chincheta;
//! ver `popup.rs`). Las ventanas de herramientas desactivadas (`tools.rs`) no se abren. Cerrar una ventana
//! nunca termina la app.

use std::time::{Duration, Instant};

use ac_core::settings::UiLanguage;

use tauri::window::Color;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, Theme, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, Window, WindowEvent,
};

use ac_screen::PxRect;

use crate::clipnotes::{self, ClipNotesState};
use crate::state::{AppState, PluginRegistrar};

/// Evento para que una ventana de Configuración ya abierta cambie de pestaña.
pub const SETTINGS_OPEN_TAB: &str = "settings-open-tab";

/// Fondo oscuro (igual que `--bg` en la UI) para evitar el destello blanco al mostrar.
const BG: Color = Color(32, 32, 32, 255);
/// Clic en la bandeja tras ocultar por pérdida de foco: se considera parte del mismo gesto.
const BLUR_TOGGLE_GRACE: Duration = Duration::from_millis(400);
/// Margen respecto al borde del área de trabajo (píxeles lógicos).
const EDGE_MARGIN: f64 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    ClipNotes,
    Translator,
    Converter,
    Heel,
    Etc,
    Settings,
    About,
}

impl WindowKind {
    pub fn label(self) -> &'static str {
        match self {
            WindowKind::ClipNotes => "clipnotes",
            WindowKind::Translator => "translator",
            WindowKind::Converter => "converter",
            WindowKind::Heel => "heel",
            WindowKind::Etc => "etc",
            WindowKind::Settings => "settings",
            WindowKind::About => "about",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Some(match label {
            "clipnotes" => WindowKind::ClipNotes,
            "translator" => WindowKind::Translator,
            "converter" => WindowKind::Converter,
            "heel" => WindowKind::Heel,
            "etc" => WindowKind::Etc,
            "settings" => WindowKind::Settings,
            "about" => WindowKind::About,
            _ => return None,
        })
    }

    /// Ventanas precreadas: se ocultan en vez de destruirse (conservan lo que el usuario escribió).
    pub fn is_persistent(self) -> bool {
        matches!(
            self,
            WindowKind::ClipNotes | WindowKind::Translator | WindowKind::Converter | WindowKind::Heel | WindowKind::Etc
        )
    }

    pub const ALL: [WindowKind; 7] = [
        WindowKind::ClipNotes,
        WindowKind::Translator,
        WindowKind::Converter,
        WindowKind::Heel,
        WindowKind::Etc,
        WindowKind::Settings,
        WindowKind::About,
    ];

    /// Título nativo (barra de título, barra de tareas, Alt+Tab) en el idioma de la UI.
    pub fn title(self, lang: UiLanguage) -> &'static str {
        match (self, lang) {
            (WindowKind::ClipNotes, _) => "ClipNotes",
            (WindowKind::Translator, UiLanguage::Es) => "AgentCompanion — Traductor",
            (WindowKind::Translator, UiLanguage::En) => "AgentCompanion — Translator",
            (WindowKind::Heel, UiLanguage::Es) => "AgentCompanion — Escora por manómetro",
            (WindowKind::Heel, UiLanguage::En) => "AgentCompanion — Heel from manometer",
            (WindowKind::Etc, UiLanguage::Es) => "AgentCompanion — Calculadora ETC",
            (WindowKind::Etc, UiLanguage::En) => "AgentCompanion — ETC calculator",
            (WindowKind::Converter, UiLanguage::Es) => "AgentCompanion — Convertidor a Markdown",
            (WindowKind::Converter, UiLanguage::En) => "AgentCompanion — Markdown converter",
            (WindowKind::Settings, UiLanguage::Es) => "AgentCompanion — Configuración",
            (WindowKind::Settings, UiLanguage::En) => "AgentCompanion — Settings",
            (WindowKind::About, UiLanguage::Es) => "AgentCompanion — Acerca de",
            (WindowKind::About, UiLanguage::En) => "AgentCompanion — About",
        }
    }
}

/// Actualiza el título nativo de las ventanas abiertas al cambiar el idioma.
pub fn apply_titles(app: &AppHandle, lang: UiLanguage) {
    for kind in WindowKind::ALL {
        if let Some(w) = app.get_webview_window(kind.label()) {
            let _ = w.set_title(kind.title(lang));
        }
    }
}

fn build(app: &AppHandle, kind: WindowKind, fragment: Option<&str>) -> tauri::Result<WebviewWindow> {
    let page = match fragment {
        Some(f) => format!("{}.html#{f}", kind.label()),
        None => format!("{}.html", kind.label()),
    };
    let url = WebviewUrl::App(page.into());
    let lang = app.state::<AppState>().store.get().general.ui_language;
    let base = WebviewWindowBuilder::new(app, kind.label(), url)
        .title(kind.title(lang))
        .theme(Some(Theme::Dark))
        .background_color(BG);
    let builder = match kind {
        WindowKind::ClipNotes => {
            let s = app.state::<AppState>().store.get().clipnotes;
            let (w, h) = app
                .try_state::<ClipNotesState>()
                .and_then(|c| c.effective_size())
                .unwrap_or((s.window_width, s.window_height));
            // Sin atajos de navegador (F5/Ctrl+R recargarían la página y perderían el editor).
            // Copiar/pegar y demás atajos de edición no se ven afectados.
            base.browser_accelerator_keys(false)
                .inner_size(w as f64, h as f64)
                .min_inner_size(300.0, 300.0)
                .decorations(false)
                .skip_taskbar(true)
                .always_on_top(s.always_on_top)
                .visible(false)
                .focused(false)
                .maximizable(false)
                .minimizable(false)
        }
        WindowKind::Translator => {
            let s = app.state::<AppState>().store.get().translator;
            let (w, h) = app
                .try_state::<crate::translator::TranslatorState>()
                .map(|t| t.effective_size())
                .unwrap_or((s.window_width, s.window_height));
            // Sin atajos de navegador (F5/Ctrl+R recargarían la página y perderían el texto).
            base.browser_accelerator_keys(false)
                .inner_size(w as f64, h as f64)
                .min_inner_size(420.0, 320.0)
                .decorations(false)
                .skip_taskbar(true)
                .visible(false)
                .focused(false)
                .maximizable(false)
                .minimizable(false)
                .center()
        }
        WindowKind::Converter => base.inner_size(760.0, 540.0).min_inner_size(560.0, 400.0).center(),
        // Pop-ups flotantes como ClipNotes (ver `popup.rs`): sin marco, fuera de la barra de tareas,
        // siempre encima; se colocan al mostrarlos.
        WindowKind::Heel | WindowKind::Etc => {
            let (w, h, min_w, min_h) = if kind == WindowKind::Heel {
                (760.0, 500.0, 600.0, 420.0)
            } else {
                (620.0, 640.0, 480.0, 480.0)
            };
            base.browser_accelerator_keys(false)
                .inner_size(w, h)
                .min_inner_size(min_w, min_h)
                .decorations(false)
                .skip_taskbar(true)
                .always_on_top(true)
                .visible(false)
                .focused(false)
                .maximizable(false)
                .minimizable(false)
        }
        WindowKind::Settings => base.inner_size(900.0, 640.0).min_inner_size(720.0, 480.0).center(),
        WindowKind::About => base
            .inner_size(480.0, 460.0)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .center(),
    };
    builder.build()
}

/// Devuelve la ventana, creándola si no existe.
pub fn get_or_create(app: &AppHandle, kind: WindowKind) -> tauri::Result<WebviewWindow> {
    match app.get_webview_window(kind.label()) {
        Some(w) => Ok(w),
        None => build(app, kind, None),
    }
}

/// Abre Configuración en una pestaña (`general`, `hotkeys`, `clipnotes`, …).
pub fn show_settings_tab(app: &AppHandle, tab: &str) {
    let tab: String = tab.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let label = WindowKind::Settings.label();
    let result = match app.get_webview_window(label) {
        Some(w) => {
            let _ = app.emit_to(label, SETTINGS_OPEN_TAB, &tab);
            Ok(w)
        }
        None => build(app, WindowKind::Settings, Some(&tab)),
    };
    match result {
        Ok(w) => {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        }
        Err(e) => tracing::error!(error = %e, "no se pudo abrir Configuración"),
    }
}

/// Crea ocultas las ventanas que deben aparecer al instante.
pub fn precreate(app: &AppHandle) {
    for kind in [WindowKind::ClipNotes, WindowKind::Translator] {
        if let Err(e) = get_or_create(app, kind) {
            tracing::error!(window = kind.label(), error = %e, "no se pudo precrear la ventana");
        }
    }
}

/// Muestra y enfoca una ventana (la crea si hace falta).
pub fn show(app: &AppHandle, kind: WindowKind) {
    if !crate::tools::window_enabled(app, kind) {
        tracing::info!(window = kind.label(), "herramienta desactivada: no se abre");
        return;
    }
    if kind == WindowKind::ClipNotes {
        show_clipnotes(app);
        return;
    }
    if kind == WindowKind::Translator {
        crate::translator::show(app);
        return;
    }
    if crate::popup::is_popup(kind) {
        crate::popup::show(app, kind);
        return;
    }
    match get_or_create(app, kind) {
        Ok(w) => {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        }
        Err(e) => tracing::error!(window = kind.label(), error = %e, "no se pudo abrir la ventana"),
    }
}

/// Alterna ClipNotes (clic izquierdo en la bandeja y atajo).
pub fn toggle_clipnotes(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(WindowKind::ClipNotes.label())
        && w.is_visible().unwrap_or(false)
    {
        clipnotes::hide_webview(app, &w);
        return;
    }
    let recently_blurred = app
        .state::<AppState>()
        .clipnotes_hidden_on_blur
        .lock()
        .ok()
        .and_then(|g| *g)
        .is_some_and(|t| t.elapsed() < BLUR_TOGGLE_GRACE);
    if recently_blurred {
        return;
    }
    show_clipnotes(app);
}

fn show_clipnotes(app: &AppHandle) {
    let w = match get_or_create(app, WindowKind::ClipNotes) {
        Ok(w) => w,
        Err(e) => {
            tracing::error!(error = %e, "no se pudo crear ClipNotes");
            return;
        }
    };
    position_top_right(app, &w);
    let _ = w.show();
    let _ = w.unminimize();
    let _ = w.set_focus();
    clipnotes::notify_shown(app);
}

/// Coloca la ventana en la esquina superior derecha del área de trabajo del monitor donde está
/// el cursor (o, en su defecto, el actual / el principal).
pub fn position_top_right(app: &AppHandle, w: &WebviewWindow) {
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|c| app.monitor_from_point(c.x, c.y).ok().flatten())
        .or_else(|| w.current_monitor().ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(m) = monitor else { return };
    let wa = *m.work_area();
    let scale = m.scale_factor();
    let margin = (EDGE_MARGIN * scale).round() as i32;
    let cfg = app.state::<AppState>().store.get().clipnotes;
    // Último tamaño conocido (puede no estar aún en disco: se guarda con debounce al ocultar).
    let (width, height) = app
        .state::<ClipNotesState>()
        .effective_size()
        .unwrap_or((cfg.window_width, cfg.window_height));

    let place = |w: &WebviewWindow| {
        let size = w.outer_size().unwrap_or_default();
        let x = wa.position.x + wa.size.width as i32 - size.width as i32 - margin;
        let y = wa.position.y + margin;
        let _ = w.set_position(PhysicalPosition::new(x.max(wa.position.x), y));
    };
    // Primero al monitor destino (Windows reescala la ventana si cambia el DPI), luego tamaño, luego
    // la posición definitiva con el tamaño real.
    place(w);
    let _ = w.set_size(LogicalSize::new(width as f64, height as f64));
    place(w);
}

/// Aplica "siempre al frente" sin reiniciar.
pub fn apply_clipnotes_always_on_top(app: &AppHandle, on_top: bool) {
    if let Some(w) = app.get_webview_window(WindowKind::ClipNotes.label()) {
        let _ = w.set_always_on_top(on_top);
    }
}

/// Overlay del extractor de pantalla: ventana sin bordes y siempre encima, colocada con píxeles físicos
/// sobre el área completa del monitor. Se crea oculta y se muestra al final, ya en su posición.
pub fn open_overlay(app: &AppHandle, label: &str, page: &str, rect: PxRect) -> tauri::Result<WebviewWindow> {
    let w = WebviewWindowBuilder::new(app, label, WebviewUrl::App(page.into()))
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .visible(false)
        .build()?;
    w.set_position(PhysicalPosition::new(rect.x, rect.y))?;
    w.set_size(PhysicalSize::new(rect.w as u32, rect.h as u32))?;
    // Segunda posición tras fijar el tamaño: si el monitor tiene otro DPI, Windows reescala al mover.
    w.set_position(PhysicalPosition::new(rect.x, rect.y))?;
    w.show()?;
    w.set_focus()?;
    Ok(w)
}

/// Oculta y cierra un overlay por etiqueta. Si no existe, no hace nada.
pub fn close_overlay(app: &AppHandle, label: &str) {
    if let Some(w) = app.get_webview_window(label) {
        let _ = w.hide();
        let _ = w.close();
    }
}

/// Manejador global de eventos de ventana.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let Some(kind) = WindowKind::from_label(window.label()) else {
        return;
    };
    match event {
        WindowEvent::CloseRequested { api, .. } if kind.is_persistent() => {
            api.prevent_close();
            if kind == WindowKind::ClipNotes {
                remember_clipnotes_size(window);
            } else if kind == WindowKind::Translator
                && let (Ok(inner), Ok(scale)) = (window.inner_size(), window.scale_factor())
            {
                crate::translator::remember_size(window.app_handle(), inner, scale);
            }
            let _ = window.hide();
            if kind == WindowKind::Translator {
                crate::translator::notify_hidden(window.app_handle());
            }
        }
        WindowEvent::Focused(false) if kind == WindowKind::ClipNotes => {
            // Con un diálogo/editor abierto (o el selector de carpeta) no se oculta.
            if window.state::<ClipNotesState>().is_modal() {
                return;
            }
            if window.is_visible().unwrap_or(false) {
                remember_clipnotes_size(window);
                let _ = window.hide();
                if let Ok(mut g) = window.state::<AppState>().clipnotes_hidden_on_blur.lock() {
                    *g = Some(Instant::now());
                }
            }
        }
        WindowEvent::Focused(false) if crate::popup::is_popup(kind) => crate::popup::on_blur(window, kind),
        WindowEvent::Destroyed if kind == WindowKind::Settings => {
            // Si se cerró en mitad de una captura de atajo, reactivar los atajos.
            let app = window.app_handle();
            let state = app.state::<AppState>();
            if let Ok(mut hk) = state.hotkeys.lock()
                && hk.is_suspended()
            {
                for f in hk.resume(&mut PluginRegistrar(app)) {
                    tracing::warn!(action = %f.action, accelerator = %f.accelerator, "atajo no reactivado: {}", f.message);
                }
            }
        }
        _ => {}
    }
}

fn remember_clipnotes_size(window: &Window) {
    if let (Ok(inner), Ok(scale)) = (window.inner_size(), window.scale_factor()) {
        clipnotes::remember_size(window.app_handle(), inner, scale);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_follow_language() {
        for kind in WindowKind::ALL {
            assert!(kind.title(UiLanguage::Es).len() > 3);
            assert!(kind.title(UiLanguage::En).len() > 3);
        }
        assert_eq!(WindowKind::Settings.title(UiLanguage::En), "AgentCompanion — Settings");
        assert_eq!(
            WindowKind::Settings.title(UiLanguage::Es),
            "AgentCompanion — Configuración"
        );
    }
}
