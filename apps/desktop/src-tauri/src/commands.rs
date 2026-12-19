//! Comandos invocables desde la UI.
//!
//! Los comandos que tocan los atajos son **síncronos** a propósito: Tauri los ejecuta en el hilo
//! principal, el mismo donde corre el manejador de atajos, así que el `Mutex` del gestor nunca se
//! disputa entre hilos (el plugin global-shortcut bloquea esperando al hilo principal).

use ac_core::Settings;
use ac_core::logging::tail_recent;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::hotkeys::{self, AcceleratorError, HotkeyAction, HotkeyError, HotkeyFailure};
use crate::state::{AppState, PluginRegistrar};
use crate::validate::{self, FieldError};
use crate::windows::{self, WindowKind};
use crate::{system, tray};

/// Evento emitido a todas las ventanas tras guardar.
pub const SETTINGS_CHANGED: &str = "settings-changed";

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SaveError {
    Validation { error: FieldError },
    Hotkey { error: HotkeyError },
    Io { message: String },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveWarning {
    /// `hotkeyUnavailable` | `autostartFailed` | `trayFailed`
    pub code: &'static str,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<HotkeyAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accelerator: Option<String>,
}

impl From<HotkeyFailure> for SaveWarning {
    fn from(f: HotkeyFailure) -> Self {
        Self {
            code: "hotkeyUnavailable",
            detail: f.message,
            action: Some(f.action),
            accelerator: Some(f.accelerator),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveOutcome {
    pub settings: Settings,
    pub warnings: Vec<SaveWarning>,
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.store.get()
}

#[tauri::command]
pub fn save_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> Result<SaveOutcome, SaveError> {
    let previous = state.store.get();
    let mut new = settings;
    // Campos que la UI no gestiona.
    new.legacy_imported = previous.legacy_imported;
    validate::normalize(&mut new);
    validate::validate_change(&new, &previous).map_err(|error| SaveError::Validation { error })?;

    let mut warnings: Vec<SaveWarning> = Vec::new();
    {
        let mut hk = state.hotkeys.lock().map_err(|_| SaveError::Io {
            message: "estado de atajos envenenado".into(),
        })?;
        let hotkey_warnings = hk
            .apply(
                &mut PluginRegistrar(&app),
                &crate::tools::effective_hotkeys(&new),
                &crate::tools::effective_hotkeys(&previous),
            )
            .map_err(|error| SaveError::Hotkey { error })?;
        if let Err(e) = state.store.replace(new.clone()) {
            // Deshacer los atajos para que coincidan con lo que sigue en disco.
            let _ = hk.apply(
                &mut PluginRegistrar(&app),
                &crate::tools::effective_hotkeys(&previous),
                &crate::tools::effective_hotkeys(&new),
            );
            return Err(SaveError::Io {
                message: format!("{e:#}"),
            });
        }
        warnings.extend(hotkey_warnings.into_iter().map(SaveWarning::from));
    }
    let saved = state.store.get();

    if saved.general.autostart != previous.general.autostart
        && let Err(detail) = system::sync_autostart(&app, saved.general.autostart)
    {
        tracing::error!(%detail, "no se pudo cambiar el autoarranque");
        warnings.push(SaveWarning {
            code: "autostartFailed",
            detail,
            action: None,
            accelerator: None,
        });
    }
    if saved.general.ui_language != previous.general.ui_language {
        windows::apply_titles(&app, saved.general.ui_language);
    }
    // El menú muestra los atajos y solo las herramientas activas.
    if (saved.general.ui_language != previous.general.ui_language
        || saved.hotkeys != previous.hotkeys
        || saved.tools != previous.tools)
        && let Err(e) = tray::rebuild(&app, saved.general.ui_language)
    {
        warnings.push(SaveWarning {
            code: "trayFailed",
            detail: e.to_string(),
            action: None,
            accelerator: None,
        });
    }
    crate::tools::apply(&app, &previous.tools, &saved.tools);
    if saved.clipnotes.always_on_top != previous.clipnotes.always_on_top {
        windows::apply_clipnotes_always_on_top(&app, saved.clipnotes.always_on_top);
    }
    // Abrir la biblioteca puede bloquear (unidad de red): nunca en el hilo principal. Si la UI de
    // ClipNotes pide el estado antes de que termine, `clipnotes_state` espera a esta apertura.
    crate::clipnotes::apply_settings_in_background(&app, saved.clipnotes.clone());
    crate::translator::apply_settings(&app, &previous.translator, &saved.translator);
    if let Err(e) = app.emit(SETTINGS_CHANGED, &saved) {
        tracing::warn!(error = %e, "no se pudo emitir settings-changed");
    }
    tracing::info!(warnings = warnings.len(), "configuración guardada");
    Ok(SaveOutcome {
        settings: saved,
        warnings,
    })
}

/// Validación en vivo de un acelerador. Devuelve la forma canónica (`None` = desactivado).
#[tauri::command]
pub fn validate_hotkey(accelerator: String) -> Result<Option<String>, AcceleratorError> {
    hotkeys::parse(&accelerator).map(|o| o.map(|(c, _)| c))
}

/// Suspende (mientras la UI captura una combinación) o reactiva los atajos globales.
#[tauri::command]
pub fn set_hotkeys_suspended(app: AppHandle, state: State<'_, AppState>, suspended: bool) -> Vec<HotkeyFailure> {
    let Ok(mut hk) = state.hotkeys.lock() else {
        return Vec::new();
    };
    if suspended {
        hk.suspend(&mut PluginRegistrar(&app));
        Vec::new()
    } else {
        hk.resume(&mut PluginRegistrar(&app))
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyStatus {
    pub action: HotkeyAction,
    pub accelerator: String,
    pub registered: bool,
}

/// Estado de los atajos y fallos del arranque.
#[tauri::command]
pub fn get_hotkey_status(state: State<'_, AppState>) -> (Vec<HotkeyStatus>, Vec<HotkeyFailure>) {
    let status = state
        .hotkeys
        .lock()
        .map(|hk| {
            hk.status()
                .into_iter()
                .map(|(action, accelerator, registered)| HotkeyStatus {
                    action,
                    accelerator,
                    registered,
                })
                .collect()
        })
        .unwrap_or_default();
    let failures = state
        .startup_hotkey_failures
        .lock()
        .map(|f| f.clone())
        .unwrap_or_default();
    (status, failures)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub tauri_version: &'static str,
    pub webview_version: Option<String>,
    pub os: String,
    pub debug: bool,
    pub settings_path: String,
    pub logs_dir: String,
    pub resource_dir: Option<String>,
    pub licenses_dir: Option<String>,
}

fn licenses_dir(app: &AppHandle) -> Option<std::path::PathBuf> {
    system::resource_dir(app)
        .map(|d| d.join("licenses"))
        .filter(|d| d.is_dir())
}

fn app_info(app: &AppHandle, state: &AppState) -> AppInfo {
    AppInfo {
        name: ac_core::PRODUCT_NAME,
        version: ac_core::VERSION,
        tauri_version: tauri::VERSION,
        webview_version: tauri::webview_version().ok(),
        os: system::os_description(),
        debug: cfg!(debug_assertions),
        settings_path: state.store.path().display().to_string(),
        logs_dir: state.paths.logs_dir().display().to_string(),
        resource_dir: system::resource_dir(app).map(|p| p.display().to_string()),
        licenses_dir: licenses_dir(app).map(|p| p.display().to_string()),
    }
}

#[tauri::command]
pub fn get_app_info(app: AppHandle, state: State<'_, AppState>) -> AppInfo {
    app_info(&app, &state)
}

/// Copia al portapapeles (y devuelve) el informe de diagnóstico.
#[tauri::command]
pub fn copy_diagnostics(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    let info = app_info(&app, &state);
    let settings = state.store.get();
    let mut out = String::new();
    use std::fmt::Write;
    let _ = writeln!(
        out,
        "{} {}{}",
        info.name,
        info.version,
        if info.debug { " (debug)" } else { "" }
    );
    let _ = writeln!(
        out,
        "Tauri {} · WebView2 {}",
        info.tauri_version,
        info.webview_version.as_deref().unwrap_or("?")
    );
    let _ = writeln!(out, "SO: {}", info.os);
    let _ = writeln!(out, "Configuración: {}", info.settings_path);
    let _ = writeln!(out, "Logs: {}", info.logs_dir);
    let _ = writeln!(out, "Recursos: {}", info.resource_dir.as_deref().unwrap_or("?"));
    let _ = writeln!(
        out,
        "Idioma UI: {:?} · Autoarranque: {}",
        settings.general.ui_language, settings.general.autostart
    );
    if let Ok(hk) = state.hotkeys.lock() {
        for (action, accel, registered) in hk.status() {
            let _ = writeln!(
                out,
                "Atajo {action}: {accel} [{}]",
                if registered { "ok" } else { "NO registrado" }
            );
        }
    }
    let _ = writeln!(out, "{}", crate::translator::diagnostics_line(&app));
    let (desktop_n, worker_n) = (
        ac_core::logging::DIAG_DESKTOP_LINES,
        ac_core::logging::DIAG_WORKER_LINES,
    );
    let tail = tail_recent(&state.paths.logs_dir(), desktop_n, worker_n);
    let (desktop_hdr, worker_hdr, empty) = match settings.general.ui_language {
        ac_core::settings::UiLanguage::En => (
            format!("Desktop log (last {desktop_n} lines)"),
            format!("Worker log (last {worker_n} lines)"),
            "(empty)",
        ),
        ac_core::settings::UiLanguage::Es => (
            format!("Log de escritorio (últimas {desktop_n} líneas)"),
            format!("Log de workers (últimas {worker_n} líneas)"),
            "(vacío)",
        ),
    };
    for (hdr, body) in [(desktop_hdr, &tail.desktop), (worker_hdr, &tail.worker)] {
        let _ = writeln!(out, "\n--- {hdr} ---");
        let _ = writeln!(out, "{}", if body.is_empty() { empty } else { body });
    }
    app.clipboard().write_text(out.clone()).map_err(|e| e.to_string())?;
    Ok(out)
}

#[tauri::command]
pub fn open_logs_folder(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let dir = state.paths.logs_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    app.opener()
        .open_path(dir.display().to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_licenses_folder(app: AppHandle) -> Result<(), String> {
    let dir = licenses_dir(&app).ok_or_else(|| "licensesMissing".to_string())?;
    app.opener()
        .open_path(dir.display().to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Selector de carpeta nativo (asíncrono: el diálogo bloqueante no puede ir en el hilo principal).
#[tauri::command]
pub async fn pick_folder(
    window: WebviewWindow,
    title: Option<String>,
    default_path: Option<String>,
) -> Result<Option<String>, String> {
    let mut dialog = window.dialog().file().set_parent(&window);
    if let Some(t) = title {
        dialog = dialog.set_title(t);
    }
    if let Some(p) = default_path.filter(|p| std::path::Path::new(p).is_dir()) {
        dialog = dialog.set_directory(p);
    }
    let picked = dialog.blocking_pick_folder();
    match picked {
        None => Ok(None),
        Some(fp) => fp
            .into_path()
            .map(|p| Some(p.display().to_string()))
            .map_err(|e| e.to_string()),
    }
}

/// Abre un módulo/ventana por nombre (`settings`, `about`, `converter`, `translator`, `clipnotes`).
/// `tab` (solo Configuración) elige la pestaña inicial.
///
/// Asíncrono a propósito: crear una ventana WebView2 desde un comando síncrono (hilo principal)
/// bloquea la app en Windows (la ventana se queda en `about:blank`).
#[tauri::command]
pub async fn show_window(app: AppHandle, label: String, tab: Option<String>) -> Result<(), String> {
    let kind = WindowKind::from_label(&label).ok_or_else(|| format!("ventana desconocida: {label}"))?;
    match (kind, tab) {
        (WindowKind::Settings, Some(tab)) => windows::show_settings_tab(&app, &tab),
        _ => windows::show(&app, kind),
    }
    Ok(())
}

/// Oculta (persistentes) o cierra (bajo demanda) la ventana que llama.
#[tauri::command]
pub fn close_current_window(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    match WindowKind::from_label(window.label()) {
        Some(WindowKind::ClipNotes) => {
            crate::clipnotes::hide_webview(&app, &window);
            Ok(())
        }
        Some(WindowKind::Translator) => {
            crate::translator::hide(&app, &window);
            Ok(())
        }
        Some(k) if k.is_persistent() => window.hide().map_err(|e| e.to_string()),
        _ => window.close().map_err(|e| e.to_string()),
    }
}

/// Utilidad para el resto del crate: aplica la configuración inicial de atajos.
pub fn register_startup_hotkeys(app: &AppHandle) {
    let state = app.state::<AppState>();
    let hotkeys = crate::tools::effective_hotkeys(&state.store.get());
    let failures = match state.hotkeys.lock() {
        Ok(mut hk) => hk.register_initial(&mut PluginRegistrar(app), &hotkeys),
        Err(_) => return,
    };
    let lang = state.store.get().general.ui_language;
    for f in &failures {
        tracing::warn!(
            action = %f.action,
            accelerator = %f.accelerator,
            "{}: {}",
            ac_core::i18n::t(lang, ac_core::i18n::Key::HotkeyConflict),
            f.message
        );
    }
    if let Ok(mut g) = state.startup_hotkey_failures.lock() {
        *g = failures;
    }
}
