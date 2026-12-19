//! Textos nativos (menú de bandeja, diálogos del sistema). La UI web tiene su propio catálogo.

use crate::settings::UiLanguage;

/// Claves de texto nativo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    TrayTooltip,
    TrayClipNotes,
    TrayTranslator,
    TrayConverter,
    TrayScreenOcr,
    TrayHeel,
    TrayEtc,
    TraySettings,
    TrayAbout,
    TrayQuit,
    HotkeyConflict,
    AlreadyRunning,
}

/// Devuelve el texto en el idioma indicado.
pub fn t(lang: UiLanguage, key: Key) -> &'static str {
    use Key::*;
    match (lang, key) {
        (_, TrayTooltip) => "AgentCompanion",
        (UiLanguage::Es, TrayClipNotes) => "ClipNotes",
        (UiLanguage::En, TrayClipNotes) => "ClipNotes",
        (UiLanguage::Es, TrayTranslator) => "Traductor",
        (UiLanguage::En, TrayTranslator) => "Translator",
        (UiLanguage::Es, TrayConverter) => "Convertidor a Markdown…",
        (UiLanguage::En, TrayConverter) => "Markdown converter…",
        (UiLanguage::Es, TrayScreenOcr) => "Extraer texto de pantalla",
        (UiLanguage::En, TrayScreenOcr) => "Extract text from screen",
        (UiLanguage::Es, TrayHeel) => "Escora por manómetro…",
        (UiLanguage::En, TrayHeel) => "Heel from manometer…",
        (UiLanguage::Es, TrayEtc) => "Calculadora ETC…",
        (UiLanguage::En, TrayEtc) => "ETC calculator…",
        (UiLanguage::Es, TraySettings) => "Configuración…",
        (UiLanguage::En, TraySettings) => "Settings…",
        (UiLanguage::Es, TrayAbout) => "Acerca de…",
        (UiLanguage::En, TrayAbout) => "About…",
        (UiLanguage::Es, TrayQuit) => "Salir",
        (UiLanguage::En, TrayQuit) => "Quit",
        (UiLanguage::Es, HotkeyConflict) => "No se pudo registrar el atajo (posiblemente lo usa otra aplicación)",
        (UiLanguage::En, HotkeyConflict) => "Could not register the shortcut (another app may be using it)",
        (UiLanguage::Es, AlreadyRunning) => "AgentCompanion ya está en ejecución",
        (UiLanguage::En, AlreadyRunning) => "AgentCompanion is already running",
    }
}
