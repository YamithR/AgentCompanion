//! AgentCompanion — proceso de bandeja (Tauri 2).
//!
//! Este proceso **no** carga código ML nativo: OCR, conversión y traducción offline viven en el
//! worker `ac-worker` (sidecar). Aquí solo hay bandeja, ventanas, atajos y configuración.

pub mod commands;
pub mod hotkeys;
pub mod state;
pub mod system;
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
    match action {
        HotkeyAction::ClipNotes => windows::toggle_clipnotes(app),
        HotkeyAction::Translator => windows::show(app, WindowKind::Translator),
        // Captura de la selección: fase 3. De momento abre el traductor.
        HotkeyAction::TranslateSelection => windows::show(app, WindowKind::Translator),
        HotkeyAction::ScreenOcr => tracing::info!("extractor de pantalla: disponible en una versión futura"),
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
            tracing::info!(file = ?file, "configuración de ClipNotes importada");
        }
    });
    if let Err(e) = result {
        tracing::error!(error = %format!("{e:#}"), "no se pudo guardar la importación de ClipNotes");
    }
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    tray::create(&handle)?;
    windows::precreate(&handle);
    commands::register_startup_hotkeys(&handle);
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
        .manage(AppState::new(store, paths))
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

    app.run(|_app, event| match event {
        // Cerrar la última ventana no termina la app: solo "Salir" en la bandeja (app.exit).
        RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
        RunEvent::Exit => {
            tracing::info!("AgentCompanion terminando");
            if let Ok(mut g) = LOG_GUARD.lock() {
                g.take();
            }
        }
        _ => {}
    });
}
