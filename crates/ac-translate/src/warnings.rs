//! Códigos de aviso de [`crate::TranslateOutcome::warnings`] y textos para la UI (es/en).
//!
//! Formato: `código[:detalle[:detalle]]`, p. ej. `onlineFallback:gtx:timeout`, `placeholderLost:2`.
//! Los avisos nunca contienen texto del usuario ni claves.

use ac_core::settings::UiLanguage;

use crate::error::TranslateError;

/// El motor online falló y se usó el offline (`onlineFallback:<motor>:<código de error>`).
pub const ONLINE_FALLBACK: &str = "onlineFallback";
/// El motor perdió N términos protegidos, reinsertados por posición (`placeholderLost:<N>`).
pub const PLACEHOLDER_LOST: &str = "placeholderLost";

fn engine_name(id: &str) -> &str {
    match id {
        "gtx" => "Google",
        "offline" => "offline",
        other => other,
    }
}

/// Texto legible de un aviso en el idioma de la UI.
pub fn describe(warning: &str, ui: UiLanguage) -> String {
    let mut parts = warning.split(':');
    let code = parts.next().unwrap_or("");
    let a = parts.next().unwrap_or("");
    let b = parts.next().unwrap_or("");
    let es = ui == UiLanguage::Es;
    match code {
        ONLINE_FALLBACK => {
            let reason = error_code_text(b, ui);
            if es {
                format!(
                    "{} no respondió ({reason}); se usó el traductor sin conexión.",
                    engine_name(a)
                )
            } else {
                format!(
                    "{} did not respond ({reason}); the offline translator was used.",
                    engine_name(a)
                )
            }
        }
        PLACEHOLDER_LOST => {
            if es {
                format!("{a} término(s) protegido(s) se reinsertaron de forma aproximada; revise el resultado.")
            } else {
                format!("{a} protected term(s) were re-inserted approximately; please review the result.")
            }
        }
        _ => warning.to_string(),
    }
}

fn error_code_text(code: &str, ui: UiLanguage) -> &'static str {
    let es = ui == UiLanguage::Es;
    match (code, es) {
        ("offline", true) => "sin conexión",
        ("offline", false) => "no connection",
        ("timeout", true) => "tiempo agotado",
        ("timeout", false) => "timed out",
        ("rateLimited", true) => "demasiadas peticiones",
        ("rateLimited", false) => "too many requests",
        ("quota", true) => "cuota agotada",
        ("quota", false) => "quota exceeded",
        ("blocked", true) => "servicio bloqueado",
        ("blocked", false) => "service blocked",
        ("badResponse", true) => "respuesta inválida",
        ("badResponse", false) => "invalid response",
        ("unavailable", true) => "servicio no disponible",
        ("unavailable", false) => "service unavailable",
        ("cancelled", true) => "cancelado",
        ("cancelled", false) => "cancelled",
        (_, true) => "error interno",
        (_, false) => "internal error",
    }
}

/// Mensaje legible de un error de traducción en el idioma de la UI.
pub fn describe_error(e: &TranslateError, ui: UiLanguage) -> String {
    let es = ui == UiLanguage::Es;
    match e {
        TranslateError::RateLimited { retry_after_s: Some(s) } => {
            if es {
                format!("Demasiadas peticiones; reintente en {s} s.")
            } else {
                format!("Too many requests; retry in {s} s.")
            }
        }
        TranslateError::Unavailable(_) => {
            if es {
                "El traductor sin conexión no está disponible.".into()
            } else {
                "The offline translator is not available.".into()
            }
        }
        other => {
            let t = error_code_text(other.code(), ui);
            let mut s = t.to_string();
            if let Some(f) = s.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            s.push('.');
            s
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_in_both_languages() {
        assert!(describe("onlineFallback:gtx:rateLimited", UiLanguage::Es).contains("Google"));
        assert!(describe("onlineFallback:gtx:rateLimited", UiLanguage::En).contains("too many requests"));
        assert!(describe("onlineFallback:azure:timeout", UiLanguage::Es).contains("tiempo agotado"));
        assert!(describe("onlineFallback:azure:timeout", UiLanguage::En).contains("timed out"));
        assert!(describe("placeholderLost:2", UiLanguage::En).starts_with("2 protected"));
        assert_eq!(describe("otro", UiLanguage::Es), "otro");
        assert_eq!(
            describe_error(&TranslateError::Timeout, UiLanguage::Es),
            "Tiempo agotado."
        );
        assert_eq!(
            describe_error(&TranslateError::Quota, UiLanguage::En),
            "Quota exceeded."
        );
    }
}
