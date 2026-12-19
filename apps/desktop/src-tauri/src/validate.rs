//! Validación y normalización de la configuración recibida de la UI.

use ac_core::settings::Settings;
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
    // Términos protegidos: sin espacios sobrantes, sin vacíos y sin duplicados (sin distinguir mayúsculas,
    // como los aplica `TermProtector`); se conserva la primera grafía.
    let mut seen = std::collections::HashSet::new();
    s.translator.protected_terms = s
        .translator
        .protected_terms
        .iter()
        .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|t| !t.is_empty() && seen.insert(t.to_lowercase()))
        .collect();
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
            HotkeyAction::Converter => &mut s.hotkeys.converter,
            HotkeyAction::Heel => &mut s.hotkeys.heel,
            HotkeyAction::Etc => &mut s.hotkeys.etc,
        };
        if let Ok(c) = hotkeys::normalize(slot) {
            *slot = c.unwrap_or_default();
        }
    }
}

/// Valida todo salvo los atajos (los valida y registra [`crate::hotkeys::HotkeyManager`]).
/// Máximo de términos protegidos y de caracteres por término.
pub const MAX_PROTECTED_TERMS: usize = 500;
pub const MAX_PROTECTED_TERM_CHARS: usize = 100;

pub fn validate(s: &Settings) -> Result<(), FieldError> {
    if let Some(root) = &s.clipnotes.root
        && !root.is_dir()
    {
        return Err(err("clipnotes.root", "folderNotFound"));
    }
    validate_rest(s)
}

/// Como [`validate`], pero la carpeta de ClipNotes solo se comprueba si cambió respecto a
/// `previous`: una carpeta ya guardada que ahora no está disponible (USB, red) no impide guardar
/// otros ajustes; ClipNotes la muestra como «carpeta no disponible».
pub fn validate_change(s: &Settings, previous: &Settings) -> Result<(), FieldError> {
    if s.clipnotes.root == previous.clipnotes.root {
        validate_rest(s)
    } else {
        validate(s)
    }
}

fn validate_rest(s: &Settings) -> Result<(), FieldError> {
    if s.clipnotes.extensions.iter().any(|e| !is_valid_extension(e)) {
        return Err(err("clipnotes.extensions", "invalidExtension"));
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
    if !(300..=4000).contains(&t.window_width) {
        return Err(err("translator.windowWidth", "outOfRange"));
    }
    if !(300..=4000).contains(&t.window_height) {
        return Err(err("translator.windowHeight", "outOfRange"));
    }
    if t.history_size > 1000 {
        return Err(err("translator.historySize", "outOfRange"));
    }
    if t.protected_terms.len() > MAX_PROTECTED_TERMS
        || t.protected_terms
            .iter()
            .any(|x| x.chars().count() > MAX_PROTECTED_TERM_CHARS)
    {
        return Err(err("translator.protectedTerms", "outOfRange"));
    }
    if let Some(out) = &s.converter.output_dir
        && !out.is_absolute()
    {
        return Err(err("converter.outputDir", "notAbsolute"));
    }
    if ac_markitdown::normalize_endpoint(&s.converter.markitdown.endpoint).is_err() {
        return Err(err("converter.markitdown.endpoint", "invalidUrl"));
    }
    validate_marine(s)
}

/// Parámetros de las herramientas marinas. Las mismas reglas que aplica el cálculo ([`ac_marine`]), para que
/// un valor no válido se rechace al guardar y no al calcular.
fn validate_marine(s: &Settings) -> Result<(), FieldError> {
    if ac_marine::validate_etc_params(&s.marine.etc).is_err() {
        return Err(err("marine.etc", "outOfRange"));
    }
    let d = s.marine.heel.default_distance_cm;
    if !d.is_finite() || d <= 0.0 || d > 100_000.0 {
        return Err(err("marine.heel.defaultDistanceCm", "outOfRange"));
    }
    Ok(())
}

/// Extensión de nota válida (ya normalizada: minúsculas, sin punto): `[a-z0-9_+-]{1,16}`.
pub fn is_valid_extension(e: &str) -> bool {
    (1..=16).contains(&e.len())
        && e.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'+' | b'-'))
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
        s.hotkeys.converter = "control+alt+keyc".into();
        s.clipnotes.extensions = vec![".MD".into(), " ".into(), "txt".into()];
        normalize(&mut s);
        assert_eq!(s.clipnotes.root, None);
        assert_eq!(s.translator.target_lang, "es");
        assert_eq!(s.hotkeys.clipnotes, "Ctrl+Alt+M");
        assert_eq!(s.hotkeys.screen_ocr, "N");
        assert_eq!(s.hotkeys.converter, "Ctrl+Alt+C");
        assert_eq!(s.clipnotes.extensions, vec!["md", "txt"]);
    }

    #[test]
    fn protected_terms_are_normalized_and_bounded() {
        let mut s = Settings::default();
        s.translator.protected_terms = vec![
            "  MV  Nordic   Sea ".into(),
            "".into(),
            "   ".into(),
            "mv nordic sea".into(),
            "COCTG".into(),
        ];
        normalize(&mut s);
        assert_eq!(
            s.translator.protected_terms,
            vec!["MV Nordic Sea".to_string(), "COCTG".into()]
        );
        assert!(validate(&s).is_ok());
        s.translator.protected_terms = vec!["x".repeat(MAX_PROTECTED_TERM_CHARS + 1)];
        assert_eq!(validate(&s).unwrap_err().field, "translator.protectedTerms");
        s.translator.protected_terms = (0..=MAX_PROTECTED_TERMS).map(|i| format!("t{i}")).collect();
        assert_eq!(validate(&s).unwrap_err().code, "outOfRange");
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
        s.clipnotes.extensions = vec!["txt".into(), "m d".into()];
        assert_eq!(validate(&s).unwrap_err().code, "invalidExtension");

        let mut s = Settings::default();
        s.translator.window_width = 100;
        assert_eq!(validate(&s).unwrap_err().field, "translator.windowWidth");

        let mut s = Settings::default();
        s.translator.window_height = 9000;
        assert_eq!(validate(&s).unwrap_err().field, "translator.windowHeight");

        let mut s = Settings::default();
        s.converter.output_dir = Some(PathBuf::from("relativa"));
        assert_eq!(validate(&s).unwrap_err().code, "notAbsolute");
    }

    #[test]
    fn extension_rules() {
        for ok in ["txt", "c", "c++", "tar-gz", "my_ext", "ps1"] {
            assert!(is_valid_extension(ok), "{ok}");
        }
        for bad in ["", "TXT", ".txt", "a b", "a/b", "ñ", "abcdefghijklmnopq"] {
            assert!(!is_valid_extension(bad), "{bad}");
        }
        let mut s = Settings::default();
        s.clipnotes.extensions = Vec::new();
        assert_eq!(validate(&s), Ok(()), "lista vacía = todos los archivos");
    }

    #[test]
    fn unchanged_missing_root_does_not_block_other_settings() {
        let mut previous = Settings::default();
        previous.clipnotes.root = Some(PathBuf::from(r"Z:\no\existe\nunca"));
        let mut s = previous.clone();
        s.general.ui_language = ac_core::settings::UiLanguage::En;
        assert_eq!(validate_change(&s, &previous), Ok(()));
        // Una carpeta nueva inexistente sí se rechaza.
        let mut s2 = Settings::default();
        s2.clipnotes.root = Some(PathBuf::from(r"Z:\otra\nunca"));
        assert_eq!(validate_change(&s2, &previous).unwrap_err().code, "folderNotFound");
        // Y el resto de reglas se siguen aplicando.
        let mut s3 = previous.clone();
        s3.translator.target_lang = "auto".into();
        assert_eq!(validate_change(&s3, &previous).unwrap_err().code, "invalidLanguage");
    }

    #[test]
    fn existing_folder_is_accepted() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Settings::default();
        s.clipnotes.root = Some(d.path().to_path_buf());
        assert_eq!(validate(&s), Ok(()));
    }
}
