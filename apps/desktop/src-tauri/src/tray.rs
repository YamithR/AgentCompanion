//! Icono de bandeja con menú traducido (se reconstruye al cambiar el idioma).

use ac_core::i18n::{Key, t};
use ac_core::settings::UiLanguage;
use tauri::image::Image;
use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::hotkeys::{self, HotkeyAction};
use crate::state::AppState;
use crate::windows::{self, WindowKind};

const TRAY_ID: &str = "main";

/// Iconos de bandeja dedicados (16 y 32 px). El icono de la app (`icon.ico`) no se toca.
const TRAY_ICON_16: &[u8] = include_bytes!("../icons/tray-16x16.png");
const TRAY_ICON_32: &[u8] = include_bytes!("../icons/tray-32x32.png");

/// Texto de acelerador para un ítem de menú, en el formato que acepta Tauri/muda (`Ctrl+Alt+N`).
///
/// Devuelve `None` si el atajo está vacío o no es válido: en ese caso el ítem se muestra sin
/// acelerador. Reutiliza la normalización de [`hotkeys::normalize`], cuya salida canónica ya es
/// el formato de muda (`Ctrl`, `Alt`, `Shift`, `Super`, tecla en mayúsculas o nombre de Code).
pub fn menu_accelerator(raw: &str) -> Option<String> {
    hotkeys::normalize(raw).ok().flatten()
}

/// Icono de bandeja según el DPI del monitor principal: 16 px hasta 125 %, 32 px por encima.
/// Si la carga falla devuelve `None` y se usa el icono por defecto de la ventana.
fn tray_icon(app: &AppHandle) -> Option<Image<'static>> {
    let scale = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| m.scale_factor())
        .unwrap_or(1.0);
    let bytes = if scale > 1.25 { TRAY_ICON_32 } else { TRAY_ICON_16 };
    match Image::from_bytes(bytes) {
        Ok(icon) => Some(icon),
        Err(e) => {
            tracing::warn!(error = %e, "no se pudo cargar el icono de bandeja; se usa el de la app");
            None
        }
    }
}

mod ids {
    pub const CLIPNOTES: &str = "clipnotes";
    pub const TRANSLATOR: &str = "translator";
    pub const CONVERTER: &str = "converter";
    pub const SCREEN_OCR: &str = "screen_ocr";
    pub const HEEL: &str = "heel";
    pub const ETC: &str = "etc";
    pub const SETTINGS: &str = "settings";
    pub const ABOUT: &str = "about";
    pub const QUIT: &str = "quit";
}

fn build_menu(app: &AppHandle, lang: UiLanguage) -> tauri::Result<Menu<Wry>> {
    // Atajos activos (los ajustes ya están guardados cuando se reconstruye el menú).
    let settings = app.state::<AppState>().store.get();
    let hk = crate::tools::effective_hotkeys(&settings);
    let item = |id: &str, key: Key, action: Option<HotkeyAction>| {
        let accelerator = action.and_then(|a| menu_accelerator(a.get(&hk)));
        MenuItem::with_id(app, id, t(lang, key), true, accelerator.as_deref())
    };
    let menu = Menu::new(app)?;
    // Solo las herramientas habilitadas (selección del instalador o de Configuración).
    let tools = [
        (ids::CLIPNOTES, Key::TrayClipNotes, HotkeyAction::ClipNotes),
        (ids::TRANSLATOR, Key::TrayTranslator, HotkeyAction::Translator),
        (ids::CONVERTER, Key::TrayConverter, HotkeyAction::Converter),
        (ids::SCREEN_OCR, Key::TrayScreenOcr, HotkeyAction::ScreenOcr),
        (ids::HEEL, Key::TrayHeel, HotkeyAction::Heel),
        (ids::ETC, Key::TrayEtc, HotkeyAction::Etc),
    ];
    let mut any = false;
    for (id, key, action) in tools {
        if crate::tools::Tool::for_action(action).enabled(&settings.tools) {
            menu.append(&item(id, key, Some(action))?)?;
            any = true;
        }
    }
    if any {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    menu.append(&item(ids::SETTINGS, Key::TraySettings, None)?)?;
    menu.append(&item(ids::ABOUT, Key::TrayAbout, None)?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&item(ids::QUIT, Key::TrayQuit, None)?)?;
    Ok(menu)
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        ids::CLIPNOTES => windows::show(app, WindowKind::ClipNotes),
        ids::TRANSLATOR => windows::show(app, WindowKind::Translator),
        ids::CONVERTER => windows::show(app, WindowKind::Converter),
        ids::SCREEN_OCR => crate::screen_ocr::start(app),
        ids::HEEL => windows::show(app, WindowKind::Heel),
        ids::ETC => windows::show(app, WindowKind::Etc),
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
        let app = tray.app_handle();
        // Sin ClipNotes, el clic izquierdo abre Configuración.
        if app.state::<AppState>().store.get().tools.clipnotes {
            windows::toggle_clipnotes(app);
        } else {
            windows::show(app, WindowKind::Settings);
        }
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
    if let Some(icon) = tray_icon(app) {
        builder = builder.icon(icon);
    } else if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// Reconstruye el menú con el idioma indicado y los atajos guardados en los ajustes.
///
/// Debe llamarse tras guardar un cambio de idioma o de atajos (ver `commands::save_settings`).
pub fn rebuild(app: &AppHandle, lang: UiLanguage) -> tauri::Result<()> {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        tray.set_menu(Some(build_menu(app, lang)?))?;
        tray.set_tooltip(Some(t(lang, Key::TrayTooltip)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::menu_accelerator;

    #[test]
    fn accelerator_keeps_canonical_tauri_format() {
        assert_eq!(menu_accelerator("Ctrl+Alt+N").as_deref(), Some("Ctrl+Alt+N"));
        assert_eq!(
            menu_accelerator("Ctrl+Alt+Shift+T").as_deref(),
            Some("Ctrl+Alt+Shift+T")
        );
        assert_eq!(menu_accelerator("Ctrl+Alt+Escape").as_deref(), Some("Ctrl+Alt+Escape"));
        assert_eq!(menu_accelerator("Alt+Numpad7").as_deref(), Some("Alt+Numpad7"));
        assert_eq!(menu_accelerator("Ctrl+F24").as_deref(), Some("Ctrl+F24"));
    }

    #[test]
    fn accelerator_is_normalized_from_free_text() {
        assert_eq!(
            menu_accelerator(" alt + control + keyc ").as_deref(),
            Some("Ctrl+Alt+C")
        );
        assert_eq!(
            menu_accelerator("Shift+Alt+Ctrl+t").as_deref(),
            Some("Ctrl+Alt+Shift+T")
        );
        assert_eq!(menu_accelerator("win+shift+s").as_deref(), Some("Shift+Super+S"));
        assert_eq!(menu_accelerator("ctrl+alt+arrowup").as_deref(), Some("Ctrl+Alt+Up"));
    }

    #[test]
    fn empty_or_invalid_shortcut_has_no_accelerator() {
        assert_eq!(menu_accelerator(""), None);
        assert_eq!(menu_accelerator("   "), None);
        // Sin modificador o solo Shift: no es un atajo válido.
        assert_eq!(menu_accelerator("F9"), None);
        assert_eq!(menu_accelerator("Shift+A"), None);
        // Token vacío o tecla desconocida.
        assert_eq!(menu_accelerator("Ctrl+"), None);
        assert_eq!(menu_accelerator("Ctrl+Alt+Banana"), None);
    }
}
