//! Herramientas habilitadas (`settings.tools`).
//!
//! Una herramienta desactivada no aparece en la bandeja, no registra su atajo y su ventana no se abre (si
//! estaba abierta, se oculta al guardar). El instalador MSI deja la selección hecha durante la instalación en
//! `HKLM\SOFTWARE\AgentCompanion\Tools` (un DWORD por herramienta, `1` si se eligió): al arrancar se adopta
//! esa selección solo si cambió desde la última vez, así lo que el usuario cambie en Configuración se respeta
//! hasta la próxima instalación o modificación.

use ac_core::settings::{Hotkeys, Settings, SettingsStore, ToolsSettings};
use tauri::{AppHandle, Manager};

use crate::hotkeys::HotkeyAction;
use crate::windows::WindowKind;

/// Clave del registro donde el MSI deja la selección de herramientas.
pub const INSTALLER_KEY: &str = r"SOFTWARE\AgentCompanion\Tools";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    ClipNotes,
    Translator,
    Converter,
    ScreenOcr,
    Heel,
    Etc,
}

impl Tool {
    pub const ALL: [Tool; 6] = [
        Tool::ClipNotes,
        Tool::Translator,
        Tool::Converter,
        Tool::ScreenOcr,
        Tool::Heel,
        Tool::Etc,
    ];

    /// Nombre estable (registro del instalador y `installerSnapshot`).
    pub fn key(self) -> &'static str {
        match self {
            Tool::ClipNotes => "clipnotes",
            Tool::Translator => "translator",
            Tool::Converter => "converter",
            Tool::ScreenOcr => "screenOcr",
            Tool::Heel => "heel",
            Tool::Etc => "etc",
        }
    }

    pub fn enabled(self, t: &ToolsSettings) -> bool {
        match self {
            Tool::ClipNotes => t.clipnotes,
            Tool::Translator => t.translator,
            Tool::Converter => t.converter,
            Tool::ScreenOcr => t.screen_ocr,
            Tool::Heel => t.heel,
            Tool::Etc => t.etc,
        }
    }

    fn set(self, t: &mut ToolsSettings, on: bool) {
        match self {
            Tool::ClipNotes => t.clipnotes = on,
            Tool::Translator => t.translator = on,
            Tool::Converter => t.converter = on,
            Tool::ScreenOcr => t.screen_ocr = on,
            Tool::Heel => t.heel = on,
            Tool::Etc => t.etc = on,
        }
    }

    /// Herramienta a la que pertenece una ventana (Configuración y Acerca de no se desactivan).
    pub fn for_window(kind: WindowKind) -> Option<Tool> {
        match kind {
            WindowKind::ClipNotes => Some(Tool::ClipNotes),
            WindowKind::Translator => Some(Tool::Translator),
            WindowKind::Converter => Some(Tool::Converter),
            WindowKind::Heel => Some(Tool::Heel),
            WindowKind::Etc => Some(Tool::Etc),
            WindowKind::Settings | WindowKind::About => None,
        }
    }

    /// Herramienta de un atajo (traducir la selección es parte del traductor).
    pub fn for_action(action: HotkeyAction) -> Tool {
        match action {
            HotkeyAction::ClipNotes => Tool::ClipNotes,
            HotkeyAction::Translator | HotkeyAction::TranslateSelection => Tool::Translator,
            HotkeyAction::ScreenOcr => Tool::ScreenOcr,
            HotkeyAction::Converter => Tool::Converter,
            HotkeyAction::Heel => Tool::Heel,
            HotkeyAction::Etc => Tool::Etc,
        }
    }
}

/// ¿Está habilitada la herramienta de esta ventana? (las ventanas sin herramienta, siempre).
pub fn window_enabled(app: &AppHandle, kind: WindowKind) -> bool {
    match Tool::for_window(kind) {
        Some(tool) => tool.enabled(&app.state::<crate::state::AppState>().store.get().tools),
        None => true,
    }
}

/// Atajos que se registran de verdad: los de herramientas desactivadas quedan vacíos.
pub fn effective_hotkeys(s: &Settings) -> Hotkeys {
    let mut h = s.hotkeys.clone();
    let on = |a: HotkeyAction| Tool::for_action(a).enabled(&s.tools);
    if !on(HotkeyAction::ClipNotes) {
        h.clipnotes.clear();
    }
    if !on(HotkeyAction::Translator) {
        h.translator.clear();
        h.translate_selection.clear();
    }
    if !on(HotkeyAction::ScreenOcr) {
        h.screen_ocr.clear();
    }
    if !on(HotkeyAction::Converter) {
        h.converter.clear();
    }
    if !on(HotkeyAction::Heel) {
        h.heel.clear();
    }
    if !on(HotkeyAction::Etc) {
        h.etc.clear();
    }
    h
}

/// Oculta las ventanas de las herramientas que se acaban de desactivar.
pub fn apply(app: &AppHandle, previous: &ToolsSettings, saved: &ToolsSettings) {
    for kind in [
        WindowKind::ClipNotes,
        WindowKind::Translator,
        WindowKind::Converter,
        WindowKind::Heel,
        WindowKind::Etc,
    ] {
        let Some(tool) = Tool::for_window(kind) else { continue };
        if tool.enabled(previous)
            && !tool.enabled(saved)
            && let Some(w) = app.get_webview_window(kind.label())
        {
            let _ = w.hide();
        }
    }
}

/// Selección del instalador como texto estable (`clipnotes=1;translator=0;…`), a partir de una consulta por
/// herramienta (`None` = valor ausente = no elegida).
pub fn snapshot_from(mut value: impl FnMut(&str) -> Option<u32>) -> String {
    Tool::ALL
        .iter()
        .map(|t| format!("{}={}", t.key(), u32::from(value(t.key()).unwrap_or(0) != 0)))
        .collect::<Vec<_>>()
        .join(";")
}

/// Adopta la selección del instalador si es distinta de la última aplicada. Devuelve `true` si cambió algo.
pub fn adopt_snapshot(tools: &mut ToolsSettings, snapshot: &str) -> bool {
    if tools.installer_snapshot.as_deref() == Some(snapshot) {
        return false;
    }
    for part in snapshot.split(';') {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        if let Some(tool) = Tool::ALL.iter().find(|t| t.key() == key) {
            tool.set(tools, value == "1");
        }
    }
    tools.installer_snapshot = Some(snapshot.to_string());
    true
}

/// Lee la selección del instalador (Windows; `None` si no se instaló con el MSI o no hay clave).
#[cfg(windows)]
pub fn installer_snapshot() -> Option<String> {
    use winreg::RegKey;
    use winreg::enums::HKEY_LOCAL_MACHINE;
    let key = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(INSTALLER_KEY).ok()?;
    Some(snapshot_from(|name| key.get_value::<u32, _>(name).ok()))
}

#[cfg(not(windows))]
pub fn installer_snapshot() -> Option<String> {
    None
}

/// Arranque: aplica la selección del instalador si cambió (antes de crear bandeja y atajos).
pub fn sync_installer(store: &SettingsStore) {
    let Some(snapshot) = installer_snapshot() else { return };
    let mut changed = false;
    let result = store.update(|s| changed = adopt_snapshot(&mut s.tools, &snapshot));
    match result {
        Ok(_) if changed => tracing::info!(%snapshot, "herramientas elegidas en el instalador aplicadas"),
        Ok(_) => {}
        Err(e) => tracing::error!(error = %e, "no se pudo guardar la selección del instalador"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_tools_have_no_hotkeys() {
        let mut s = Settings::default();
        s.tools.translator = false;
        s.tools.heel = false;
        let h = effective_hotkeys(&s);
        assert!(h.translator.is_empty() && h.translate_selection.is_empty() && h.heel.is_empty());
        assert_eq!(h.etc, s.hotkeys.etc);
        assert_eq!(h.clipnotes, s.hotkeys.clipnotes);
        assert_eq!(effective_hotkeys(&Settings::default()), Settings::default().hotkeys);
    }

    #[test]
    fn snapshot_text_is_stable_and_absent_means_off() {
        let snap = snapshot_from(|k| match k {
            "clipnotes" | "heel" => Some(1),
            "etc" => Some(0),
            _ => None,
        });
        assert_eq!(snap, "clipnotes=1;translator=0;converter=0;screenOcr=0;heel=1;etc=0");
    }

    #[test]
    fn installer_choice_applies_once() {
        let mut t = ToolsSettings::default();
        assert!(adopt_snapshot(
            &mut t,
            "clipnotes=1;translator=0;converter=1;screenOcr=1;heel=0;etc=1"
        ));
        assert!(!t.translator && !t.heel && t.etc && t.clipnotes);
        // El usuario reactiva el traductor en Configuración: la misma selección no lo pisa.
        t.translator = true;
        assert!(!adopt_snapshot(
            &mut t,
            "clipnotes=1;translator=0;converter=1;screenOcr=1;heel=0;etc=1"
        ));
        assert!(t.translator);
        // Una modificación del MSI (otra selección) sí se adopta.
        assert!(adopt_snapshot(
            &mut t,
            "clipnotes=1;translator=0;converter=1;screenOcr=1;heel=1;etc=1"
        ));
        assert!(!t.translator && t.heel);
    }

    #[test]
    fn every_action_and_window_maps_to_its_tool() {
        assert_eq!(Tool::for_action(HotkeyAction::TranslateSelection), Tool::Translator);
        assert_eq!(Tool::for_window(WindowKind::Etc), Some(Tool::Etc));
        assert_eq!(Tool::for_window(WindowKind::Settings), None);
    }
}
