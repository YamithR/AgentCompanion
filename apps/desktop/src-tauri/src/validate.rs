//! Validación y normalización de la configuración recibida de la UI.

use ac_core::settings::{OnlineEngine, Settings};
use serde::Serialize;

use crate::hotkeys::{self, HotkeyAction};

/// Campo inválido. `code` lo traduce la UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldError {
    pub field: String,
    pub code: &'static str,
}

fn err(field: &str, code: &'static str) -> FieldError {
    FieldError {
        field: field.to_string(),
        code,
    }
}

/// Recorta espacios, convierte rutas vacías en `None` y canoniza los atajos válidos.
/// Los atajos inválidos se dejan tal cual para que el gestor de atajos informe el error.
pub fn normalize(s: &mut Settings) {
    if s.clipnotes
        .root
        .as_ref()
        .is_some_and(|p| p.as_os_str().to_string_lossy().trim().is_empty())
    {
        s.clipnotes.root = None;
    }
    if s.converter
        .output_dir
        .as_ref()
        .is_some_and(|p| p.as_os_str().to_string_lossy().trim().is_empty())
    {
        s.converter.output_dir = None;
    }
    s.translator.source_lang = s.translator.source_lang.trim().to_ascii_lowercase();
    s.translator.target_lang = s.translator.target_lang.trim().to_ascii_lowercase();
    s.translator.azure_region = s.translator.azure_region.trim().to_string();
    s.clipnotes.extensions = s
        .clipnotes
        .extensions
        .iter()
        .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .collect();
    for action in HotkeyAction::ALL {
        let slot = match action {
            HotkeyAction::ClipNotes => &mut s.hotkeys.clipnotes,
            HotkeyAction::TranslateSelection => &mut s.hotkeys.translate_selection,
            HotkeyAction::Translator => &mut s.hotkeys.translator,
            HotkeyAction::ScreenOcr => &mut s.hotkeys.screen_ocr,
        };
        if let Ok(c) = hotkeys::normalize(slot) {
            *slot = c.unwrap_or_default();
        }
    }
}

/// Valida todo salvo los atajos (los valida y registra [`crate::hotkeys::HotkeyManager`]).
pub fn validate(s: &Settings) -> Result<(), FieldError> {
    if let Some(root) = &s.clipnotes.root
        && !root.is_dir()
    {
        return Err(err("clipnotes.root", "folderNotFound"));
    }
    if !(300..=4000).contains(&s.clipnotes.window_width) {
        return Err(err("clipnotes.windowWidth", "outOfRange"));
    }
    if !(300..=4000).contains(&s.clipnotes.window_height) {
        return Err(err("clipnotes.windowHeight", "outOfRange"));
    }
    let t = &s.translator;
    if t.source_lang.is_empty() {
        return Err(err("translator.sourceLang", "required"));
    }
    if t.target_lang.is_empty() || t.target_lang == "auto" {
        return Err(err("translator.targetLang", "invalidLanguage"));
    }
    if t.source_lang == t.target_lang {
        return Err(err("translator.targetLang", "sameLanguages"));
    }
    if t.online_engine == OnlineEngine::Azure && t.azure_region.is_empty() {
        return Err(err("translator.azureRegion", "required"));
    }
    if t.history_size > 1000 {
        return Err(err("translator.historySize", "outOfRange"));
    }
    if let Some(out) = &s.converter.output_dir
        && !out.is_absolute()
    {
        return Err(err("converter.outputDir", "notAbsolute"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn defaults_are_valid() {
        assert_eq!(validate(&Settings::default()), Ok(()));
    }

    #[test]
    fn normalize_cleans_input() {
        let mut s = Settings::default();
        s.clipnotes.root = Some(PathBuf::from("  "));
        s.translator.target_lang = " ES ".into();
        s.hotkeys.clipnotes = "alt+ctrl+keym".into();
        s.hotkeys.screen_ocr = "N".into(); // inválido: se conserva
        s.clipnotes.extensions = vec![".MD".into(), " ".into(), "txt".into()];
        normalize(&mut s);
        assert_eq!(s.clipnotes.root, None);
        assert_eq!(s.translator.target_lang, "es");
        assert_eq!(s.hotkeys.clipnotes, "Ctrl+Alt+M");
        assert_eq!(s.hotkeys.screen_ocr, "N");
        assert_eq!(s.clipnotes.extensions, vec!["md", "txt"]);
    }

    #[test]
    fn rejects_bad_values() {
        let mut s = Settings::default();
        s.clipnotes.root = Some(PathBuf::from(r"Z:\no\existe\nunca"));
        assert_eq!(validate(&s).unwrap_err().code, "folderNotFound");

        let mut s = Settings::default();
        s.translator.source_lang = "en".into();
        s.translator.target_lang = "en".into();
        assert_eq!(validate(&s).unwrap_err().code, "sameLanguages");

        let mut s = Settings::default();
        s.translator.target_lang = "auto".into();
        assert_eq!(validate(&s).unwrap_err().code, "invalidLanguage");

        let mut s = Settings::default();
        s.translator.online_engine = OnlineEngine::Azure;
        assert_eq!(validate(&s).unwrap_err().field, "translator.azureRegion");

        let mut s = Settings::default();
        s.converter.output_dir = Some(PathBuf::from("relativa"));
        assert_eq!(validate(&s).unwrap_err().code, "notAbsolute");
    }

    #[test]
    fn existing_folder_is_accepted() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Settings::default();
        s.clipnotes.root = Some(d.path().to_path_buf());
        assert_eq!(validate(&s), Ok(()));
    }
}
