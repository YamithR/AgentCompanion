//! Icono de bandeja con menú traducido (se reconstruye al cambiar el idioma).

use ac_core::i18n::{Key, t};
use ac_core::settings::UiLanguage;
use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::state::AppState;
use crate::windows::{self, WindowKind};

const TRAY_ID: &str = "main";

mod ids {
    pub const CLIPNOTES: &str = "clipnotes";
    pub const TRANSLATOR: &str = "translator";
    pub const CONVERTER: &str = "converter";
    pub const SCREEN_OCR: &str = "screen_ocr";
    pub const SETTINGS: &str = "settings";
    pub const ABOUT: &str = "about";
    pub const QUIT: &str = "quit";
}

fn build_menu(app: &AppHandle, lang: UiLanguage) -> tauri::Result<Menu<Wry>> {
    let item = |id: &str, key: Key, enabled: bool| MenuItem::with_id(app, id, t(lang, key), enabled, None::<&str>);
    Menu::with_items(
        app,
        &[
            &item(ids::CLIPNOTES, Key::TrayClipNotes, true)?,
            &item(ids::TRANSLATOR, Key::TrayTranslator, true)?,
            &item(ids::CONVERTER, Key::TrayConverter, true)?,
            // Extractor de pantalla: fase 6.
            &item(ids::SCREEN_OCR, Key::TrayScreenOcr, false)?,
            &PredefinedMenuItem::separator(app)?,
            &item(ids::SETTINGS, Key::TraySettings, true)?,
            &item(ids::ABOUT, Key::TrayAbout, true)?,
            &PredefinedMenuItem::separator(app)?,
            &item(ids::QUIT, Key::TrayQuit, true)?,
        ],
    )
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        ids::CLIPNOTES => windows::show(app, WindowKind::ClipNotes),
        ids::TRANSLATOR => windows::show(app, WindowKind::Translator),
        ids::CONVERTER => windows::show(app, WindowKind::Converter),
        ids::SCREEN_OCR => tracing::info!("extractor de pantalla: disponible en una versión futura"),
        ids::SETTINGS => windows::show(app, WindowKind::Settings),
        ids::ABOUT => windows::show(app, WindowKind::About),
        ids::QUIT => {
            tracing::info!("salida solicitada desde la bandeja");
            crate::clipnotes::flush_size(app);
            crate::translator::flush_size(app);
            app.exit(0);
        }
        other => tracing::debug!(id = other, "evento de menú desconocido"),
    }
}

fn on_tray_event(tray: &TrayIcon, event: TrayIconEvent) {
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    } = event
    {
        windows::toggle_clipnotes(tray.app_handle());
    }
}

/// Crea el icono de bandeja.
pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let lang = app.state::<AppState>().store.get().general.ui_language;
    let menu = build_menu(app, lang)?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(t(lang, Key::TrayTooltip))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(on_menu_event)
        .on_tray_icon_event(on_tray_event);
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// Reconstruye el menú con el idioma indicado.
pub fn rebuild(app: &AppHandle, lang: UiLanguage) -> tauri::Result<()> {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        tray.set_menu(Some(build_menu(app, lang)?))?;
        tray.set_tooltip(Some(t(lang, Key::TrayTooltip)))?;
    }
    Ok(())
}
