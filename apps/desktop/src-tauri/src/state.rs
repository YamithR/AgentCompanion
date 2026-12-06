//! Estado compartido de la app y puente entre [`HotkeyManager`] y el plugin global-shortcut.

use std::sync::Mutex;
use std::time::Instant;

use ac_core::SettingsStore;
use ac_core::paths::AppPaths;
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

use crate::hotkeys::{HotkeyFailure, HotkeyManager, Registrar};

pub struct AppState {
    pub store: SettingsStore,
    pub paths: AppPaths,
    /// Solo se toca desde el hilo principal (comandos síncronos, setup y manejador de atajos).
    pub hotkeys: Mutex<HotkeyManager>,
    /// Atajos que no se pudieron registrar al arrancar (se muestran en Configuración).
    pub startup_hotkey_failures: Mutex<Vec<HotkeyFailure>>,
    /// Momento en que ClipNotes se ocultó por perder el foco (para que el clic en la bandeja
    /// que provocó esa pérdida de foco no la vuelva a mostrar).
    pub clipnotes_hidden_on_blur: Mutex<Option<Instant>>,
    /// Capturas en memoria del extractor de pantalla (fase 6), con caducidad por inactividad.
    pub screen_ocr: crate::screen_ocr::ScreenSessions,
}

impl AppState {
    pub fn new(store: SettingsStore, paths: AppPaths) -> Self {
        Self {
            store,
            paths,
            hotkeys: Mutex::new(HotkeyManager::new()),
            startup_hotkey_failures: Mutex::new(Vec::new()),
            clipnotes_hidden_on_blur: Mutex::new(None),
            screen_ocr: Default::default(),
        }
    }
}

/// [`Registrar`] real sobre el plugin global-shortcut.
pub struct PluginRegistrar<'a>(pub &'a AppHandle);

impl Registrar for PluginRegistrar<'_> {
    fn register(&mut self, shortcut: Shortcut) -> Result<(), String> {
        self.0.global_shortcut().register(shortcut).map_err(|e| e.to_string())
    }
    fn unregister(&mut self, shortcut: Shortcut) -> Result<(), String> {
        self.0.global_shortcut().unregister(shortcut).map_err(|e| e.to_string())
    }
}
