//! Importación de la configuración de ClipNotes (versión Electron):
//! `%APPDATA%\clipnotes-windows\config.json` con claves `path`, `strip`, `always-on-top`,
//! `window-width`, `window-height`, `shortcut-key`.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::settings::Settings;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyClipNotes {
    path: Option<String>,
    strip: Option<bool>,
    #[serde(rename = "always-on-top")]
    always_on_top: Option<bool>,
    #[serde(rename = "window-width")]
    window_width: Option<u32>,
    #[serde(rename = "window-height")]
    window_height: Option<u32>,
    #[serde(rename = "shortcut-key")]
    shortcut_key: Option<String>,
}

/// Ruta estándar del config de ClipNotes Electron.
pub fn clipnotes_legacy_path() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.config_dir().join("clipnotes-windows").join("config.json"))
}

/// Aplica la configuración heredada sobre `settings`. Devuelve `true` si importó algo.
/// El atajo heredado (`Ctrl+Shift+N`) solo se importa si no es el valor por defecto antiguo,
/// porque choca con la ventana de incógnito de los navegadores.
pub fn import_clipnotes(settings: &mut Settings, legacy_file: &Path) -> bool {
    let Ok(bytes) = std::fs::read(legacy_file) else {
        return false;
    };
    let Ok(old) = serde_json::from_slice::<LegacyClipNotes>(&bytes) else {
        return false;
    };
    let mut changed = false;
    if let Some(p) = old.path.filter(|p| !p.trim().is_empty()) {
        settings.clipnotes.root = Some(PathBuf::from(p));
        changed = true;
    }
    if let Some(v) = old.strip {
        settings.clipnotes.strip_extensions = v;
        changed = true;
    }
    if let Some(v) = old.always_on_top {
        settings.clipnotes.always_on_top = v;
        changed = true;
    }
    if let Some(v) = old.window_width.filter(|v| *v >= 300) {
        settings.clipnotes.window_width = v;
        changed = true;
    }
    if let Some(v) = old.window_height.filter(|v| *v >= 300) {
        settings.clipnotes.window_height = v;
        changed = true;
    }
    if let Some(k) = old
        .shortcut_key
        .filter(|k| !k.is_empty() && !k.eq_ignore_ascii_case("Ctrl+Shift+N"))
    {
        settings.hotkeys.clipnotes = k;
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_fields() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("config.json");
        std::fs::write(
            &f,
            r#"{"path":"C:\\Notas","strip":false,"window-width":500,"shortcut-key":"Ctrl+Shift+N"}"#,
        )
        .unwrap();
        let mut s = Settings::default();
        assert!(import_clipnotes(&mut s, &f));
        assert_eq!(s.clipnotes.root.as_deref(), Some(Path::new("C:\\Notas")));
        assert!(!s.clipnotes.strip_extensions);
        assert_eq!(s.clipnotes.window_width, 500);
        assert_eq!(
            s.hotkeys.clipnotes, "Ctrl+Alt+N",
            "el atajo antiguo por defecto no se importa"
        );
    }

    #[test]
    fn missing_or_invalid_file_is_noop() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Settings::default();
        assert!(!import_clipnotes(&mut s, &d.path().join("nope.json")));
        let f = d.path().join("bad.json");
        std::fs::write(&f, "xx").unwrap();
        assert!(!import_clipnotes(&mut s, &f));
        assert_eq!(s, Settings::default());
    }
}
