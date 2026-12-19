//! AgentCompanion — proceso de bandeja (Tauri 2).
//!
//! Este proceso **no** carga código ML nativo: OCR, conversión y traducción offline viven en el
//! worker `ac-worker` (sidecar). Aquí solo hay bandeja, ventanas, atajos y configuración.

pub mod clipnotes;
pub mod commands;
pub mod converter;
pub mod hotkeys;
pub mod marine;
pub mod markitdown;
pub mod markitdown_service;
pub mod offline;
pub mod popup;
pub mod screen_ocr;
pub mod state;
pub mod system;
pub mod tools;
pub mod translator;
pub mod tray;
pub mod validate;
pub mod windows;

use std::sync::Mutex;

use ac_core::paths::AppPaths;
use ac_core::{SettingsStore, legacy};
use tauri::{AppHandle, Manager, RunEvent};
use tauri_plugin_global_shortcut::{Shortcut, ShortcutEvent, ShortcutState};
use tracing_appender::non_blocking::WorkerGuard;

use crate::hotkeys::HotkeyAction;
use crate::state::AppState;
use crate::windows::WindowKind;

/// Guarda del logger no bloqueante: se suelta en `RunEvent::Exit` para vaciar el búfer.
static LOG_GUARD: Mutex<Option<WorkerGuard>> = Mutex::new(None);

fn on_hotkey(app: &AppHandle, shortcut: &Shortcut, event: ShortcutEvent) {
    if event.state != ShortcutState::Pressed {
        return;
    }
    let action = {
        let state = app.state::<AppState>();
        // try_lock: si el gestor está ocupado (registrando), ignorar la pulsación.
        let Ok(hk) = state.hotkeys.try_lock() else { return };
        hk.action_for(shortcut)
    };
    let Some(action) = action else { return };
    tracing::debug!(%action, "atajo pulsado");
    // Los atajos de herramientas desactivadas no se registran; esto cubre una carrera al guardar.
    if !tools::Tool::for_action(action).enabled(&app.state::<AppState>().store.get().tools) {
        return;
    }
    match action {
        HotkeyAction::ClipNotes => windows::toggle_clipnotes(app),
        HotkeyAction::Translator => translator::toggle(app),
        HotkeyAction::TranslateSelection => translator::translate_selection(app),
        HotkeyAction::ScreenOcr => screen_ocr::start(app),
        HotkeyAction::Converter => windows::show(app, WindowKind::Converter),
        HotkeyAction::Heel => popup::toggle(app, WindowKind::Heel),
        HotkeyAction::Etc => popup::toggle(app, WindowKind::Etc),
    }
}

/// Primer arranque: importa la configuración de ClipNotes (Electron) una sola vez.
fn import_legacy_once(store: &SettingsStore) {
    if store.get().legacy_imported {
        return;
    }
    let file = legacy::clipnotes_legacy_path();
    let result = store.update(|s| {
        let imported = file.as_deref().is_some_and(|f| legacy::import_clipnotes(s, f));
        s.legacy_imported = true;
        if imported {
            sanitize_imported_hotkey(&mut s.hotkeys);
            tracing::info!(file = ?file, "configuración de ClipNotes importada");
        }
    });
    if let Err(e) = result {
        tracing::error!(error = %format!("{e:#}"), "no se pudo guardar la importación de ClipNotes");
    }
}

/// El ClipNotes antiguo aceptaba atajos que el gestor actual rechaza (`F9` sin modificador,
/// `Shift+A`, `Ctrl+Shift+!`…). Uno inválido dejaría ClipNotes sin atajo y haría fallar cada
/// guardado de Configuración: se canoniza si es válido o se vuelve al predeterminado.
fn sanitize_imported_hotkey(h: &mut ac_core::settings::Hotkeys) {
    match hotkeys::normalize(&h.clipnotes) {
        Ok(Some(canonical)) => h.clipnotes = canonical,
        Ok(None) => {}
        Err(e) => {
            let fallback = ac_core::settings::Hotkeys::default().clipnotes;
            tracing::warn!(imported = %h.clipnotes, error = ?e, %fallback, "atajo de ClipNotes importado no válido; se usa el predeterminado");
            h.clipnotes = fallback;
        }
    }
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    // Antes de precrear ventanas: la del traductor lee su tamaño de este estado.
    translator::init(&handle);
    markitdown_service::init(
        handle
            .state::<AppState>()
            .paths
            .logs_dir()
            .join("markitdown-service.log"),
    );
    converter::init(&handle);
    screen_ocr::init(&handle);
    tray::create(&handle)?;
    windows::precreate(&handle);
    commands::register_startup_hotkeys(&handle);
    // La biblioteca de ClipNotes se abre fuera del hilo principal (la raíz puede ser una unidad
    // de red lenta o desconectada).
    clipnotes::apply_settings_in_background(&handle, handle.state::<AppState>().store.get().clipnotes);
    let autostart = handle.state::<AppState>().store.get().general.autostart;
    if let Err(e) = system::sync_autostart(&handle, autostart) {
        tracing::error!(error = %e, "no se pudo sincronizar el autoarranque");
    }
    let launched_by_autostart = std::env::args().any(|a| a == system::AUTOSTART_ARG);
    tracing::info!(launched_by_autostart, "bandeja lista");
    Ok(())
}

/// Punto de entrada de la app de escritorio.
pub fn run() {
    let paths = match AppPaths::resolve().and_then(|p| p.ensure().map(|_| p)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("AgentCompanion: no se pudieron preparar las carpetas de datos: {e:#}");
            std::process::exit(1);
        }
    };
    match ac_core::logging::init(&paths.logs_dir(), "desktop") {
        Ok(guard) => {
            if let Ok(mut g) = LOG_GUARD.lock() {
                *g = Some(guard);
            }
        }
        Err(e) => eprintln!("AgentCompanion: logging no disponible: {e:#}"),
    }
    tracing::info!(version = ac_core::VERSION, "AgentCompanion arrancando");

    let store = match SettingsStore::open(paths.settings_file()) {
        Ok((store, outcome)) => {
            tracing::info!(
                path = %store.path().display(),
                created = outcome.created,
                recovered = outcome.recovered_from_corruption,
                migrated_from = ?outcome.migrated_from,
                "configuración cargada"
            );
            store
        }
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "no se pudo abrir la configuración");
            std::process::exit(1);
        }
    };
    import_legacy_once(&store);
    // Selección de herramientas del instalador (antes de crear bandeja y atajos).
    tools::sync_installer(&store);

    let app = tauri::Builder::default()
        // single-instance SIEMPRE primero: una segunda instancia sale y enfoca la existente.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            tracing::info!(?args, "segunda instancia detectada: se abre Configuración");
            windows::show(app, WindowKind::Settings);
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().with_handler(on_hotkey).build())
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .app_name(ac_core::PRODUCT_NAME)
                .arg(system::AUTOSTART_ARG)
                .build(),
        )
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(clipnotes::ClipNotesState::new(&store.get().clipnotes))
        .manage(AppState::new(store, paths))
        .manage(popup::PopupState::default())
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::save_settings,
            commands::validate_hotkey,
            commands::set_hotkeys_suspended,
            commands::get_hotkey_status,
            commands::get_app_info,
            commands::copy_diagnostics,
            commands::open_logs_folder,
            commands::open_licenses_folder,
            commands::pick_folder,
            commands::show_window,
            commands::close_current_window,
            clipnotes::clipnotes_state,
            clipnotes::clipnotes_pick_root,
            clipnotes::clipnotes_list,
            clipnotes::clipnotes_read,
            clipnotes::clipnotes_open_note,
            clipnotes::clipnotes_copy,
            clipnotes::clipnotes_search,
            clipnotes::clipnotes_create_note,
            clipnotes::clipnotes_create_folder,
            clipnotes::clipnotes_save,
            clipnotes::clipnotes_rename,
            clipnotes::clipnotes_delete,
            clipnotes::clipnotes_open_in_explorer,
            clipnotes::clipnotes_set_modal,
            clipnotes::clipnotes_open_settings,
            translator::translator_next_generation,
            translator::translate,
            translator::translate_cancel,
            translator::translator_history,
            translator::translator_history_clear,
            translator::translator_test_engine,
            translator::translator_worker_status,
            translator::translator_worker_reset,
            translator::translator_take_selection,
            converter::converter_state,
            converter::converter_start,
            converter::converter_start_confirmed,
            converter::converter_discard_pending,
            converter::converter_cancel,
            converter::converter_retry,
            converter::converter_pick_files,
            converter::converter_read_output,
            converter::converter_open_output_dir,
            screen_ocr::screen_overlay_frame,
            screen_ocr::screen_ocr_run,
            screen_ocr::screen_overlay_cancel,
            screen_ocr::screen_overlay_touch,
            marine::marine_heel,
            marine::marine_etc,
            marine::marine_settings,
            marine::marine_save_etc,
            marine::marine_save_heel,
            markitdown::markitdown_probe,
            markitdown_service::markitdown_local_status,
            popup::popup_set_pinned,
            popup::popup_pinned,
        ])
        .setup(setup)
        .on_window_event(windows::on_window_event)
        .build(tauri::generate_context!());

    let app = match app {
        Ok(a) => a,
        Err(e) => {
            tracing::error!(error = %e, "no se pudo iniciar Tauri");
            std::process::exit(1);
        }
    };

    app.run(|app, event| match event {
        // Cerrar la última ventana no termina la app: solo "Salir" en la bandeja (app.exit).
        RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
        RunEvent::Exit => {
            tracing::info!("AgentCompanion terminando");
            translator::shutdown(app);
            converter::shutdown(app);
            markitdown_service::stop();
            screen_ocr::shutdown(app);
            if let Ok(mut g) = LOG_GUARD.lock() {
                g.take();
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac_core::settings::Hotkeys;

    #[test]
    fn imported_hotkey_is_validated() {
        let default = Hotkeys::default().clipnotes;
        for bad in ["F9", "Shift+A", "Ctrl+Shift+!", "Ctrl+ "] {
            let mut h = Hotkeys {
                clipnotes: bad.into(),
                ..Hotkeys::default()
            };
            sanitize_imported_hotkey(&mut h);
            assert_eq!(h.clipnotes, default, "{bad:?}");
        }
        let mut h = Hotkeys {
            clipnotes: "alt+ctrl+keym".into(),
            ..Hotkeys::default()
        };
        sanitize_imported_hotkey(&mut h);
        assert_eq!(h.clipnotes, "Ctrl+Alt+M");
    }
}
