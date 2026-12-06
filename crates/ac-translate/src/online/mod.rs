//! Motores online oficiales (DeepL API, Azure Translator v3) sobre `reqwest` + rustls (ring) con el
//! verificador de certificados del sistema (almacén de Windows; respeta CA corporativas).
//!
//! La cadena ([`crate::EngineChain`]) impone el timeout total; aquí además se fija un timeout de cliente
//! (conexión + cabeceras + cuerpo) como segunda barrera. Todo fallo se clasifica en [`TranslateError`].
//! Las claves nunca se registran ni aparecen en `Debug`.

mod azure;
mod deepl;
mod gtx;

use std::sync::Arc;
use std::time::Duration;

pub use azure::AzureEngine;
pub use deepl::DeepLEngine;
pub use gtx::{GTX_ENDPOINT, GTX_MAX_BUDGET, GTX_REQUEST_TIMEOUT, GtxEngine};

use crate::error::TranslateError;

/// Timeout de cliente de DeepL/Azure (segunda barrera; la cadena usa 4 s).
pub const CLIENT_TIMEOUT: Duration = Duration::from_secs(15);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);

/// Construye el cliente HTTP con el timeout de DeepL/Azure.
pub(crate) fn build_client(base_url: &str) -> Result<reqwest::Client, TranslateError> {
    build_client_with(base_url, CLIENT_TIMEOUT)
}

/// Construye el cliente HTTP con un timeout total por petición (conexión + cabeceras + cuerpo).
/// Sin proxy para `localhost`/`127.0.0.1` (pruebas con servidores simulados). Sin cookies (no está activado
/// el almacén de cookies de `reqwest`) y sin redirecciones.
pub(crate) fn build_client_with(base_url: &str, timeout: Duration) -> Result<reqwest::Client, TranslateError> {
    // `ring` no ofrece intercambio de claves poscuántico (de ahí la marca `deprecated` en rustls 0.23.48),
    // pero evita la cadena de compilación C/CMake de aws-lc-rs. TLS 1.3 con X25519 sigue siendo seguro.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone())
        .map_err(|e| TranslateError::Internal(format!("verificador TLS: {e}")))?;
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| TranslateError::Internal(format!("TLS: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    let mut b = reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .timeout(timeout)
        .connect_timeout(CONNECT_TIMEOUT)
        // Ninguna API necesita redirecciones; seguirlas reenviaría la clave (`Ocp-Apim-Subscription-Key`
        // no es una cabecera que reqwest quite al cambiar de host) y el texto del usuario a otro servidor.
        // Un 3xx cae en el brazo por defecto de cada motor (`BadResponse`).
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("AgentCompanion/", env!("CARGO_PKG_VERSION")));
    if is_loopback(base_url) {
        b = b.no_proxy();
    } else {
        b = b.https_only(true);
    }
    b.build()
        .map_err(|e| TranslateError::Internal(format!("cliente HTTP: {e}")))
}

/// Valida una URL base de motor: `https://` siempre; `http://` solo hacia loopback (servidores
/// simulados en pruebas). Evita enviar la clave en claro a un host arbitrario.
pub(crate) fn validate_base_url(url: &str) -> Result<(), TranslateError> {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://") || (lower.starts_with("http://") && is_loopback(&lower)) {
        Ok(())
    } else {
        Err(TranslateError::Internal(
            "URL de motor no permitida (se exige https://, o http:// solo hacia localhost)".into(),
        ))
    }
}

fn is_loopback(url: &str) -> bool {
    let rest = url.split("://").nth(1).unwrap_or(url);
    // Con credenciales en la autoridad (`http://localhost:1@otro.host/`) el host real es el de detrás de `@`.
    if rest.split('/').next().unwrap_or("").contains('@') {
        return false;
    }
    let host = rest.split(['/', ':']).next().unwrap_or("");
    matches!(host, "localhost" | "127.0.0.1") || rest.starts_with("[::1]")
}

/// Clasifica un error de `reqwest` (conexión, timeout, cuerpo cortado…). Nunca incluye la URL con datos.
pub(crate) fn classify(e: &reqwest::Error) -> TranslateError {
    if e.is_timeout() {
        TranslateError::Timeout
    } else if e.is_connect() {
        TranslateError::Offline
    } else if e.is_decode() || e.is_body() {
        TranslateError::BadResponse("cuerpo incompleto o inválido".into())
    } else if e.is_builder() {
        TranslateError::Internal("petición mal formada".into())
    } else {
        TranslateError::Offline
    }
}

/// `Retry-After` en segundos (la forma de fecha HTTP se ignora).
pub(crate) fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

/// Lee el cuerpo completo; errores de red durante el cuerpo se clasifican (regla NT-1).
pub(crate) async fn read_body(resp: reqwest::Response) -> Result<Vec<u8>, TranslateError> {
    resp.bytes().await.map(|b| b.to_vec()).map_err(|e| classify(&e))
}

/// Divide `texts` en trozos de como mucho `max_items` elementos y `max_chars` caracteres.
pub(crate) fn chunks(texts: &[String], max_items: usize, max_chars: usize) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut chars = 0usize;
    for (i, t) in texts.iter().enumerate() {
        let n = t.chars().count();
        if i > start && (i - start >= max_items || chars + n > max_chars) {
            out.push(start..i);
            start = i;
            chars = 0;
        }
        chars += n;
    }
    if start < texts.len() {
        out.push(start..texts.len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_detection() {
        assert!(is_loopback("http://127.0.0.1:1234"));
        assert!(is_loopback("http://localhost/x"));
        assert!(is_loopback("http://[::1]:80"));
        assert!(!is_loopback("https://api.deepl.com"));
        // Un host que solo *empieza* por localhost no es loopback.
        assert!(!is_loopback("http://localhost.evil.example/x"));
        assert!(!is_loopback("http://localhost:80@evil.example/x"));
    }

    #[test]
    fn base_url_validation() {
        assert!(validate_base_url("https://api.deepl.com").is_ok());
        assert!(validate_base_url("HTTPS://api.cognitive.microsofttranslator.com").is_ok());
        assert!(validate_base_url("http://127.0.0.1:8080").is_ok());
        assert!(validate_base_url("http://localhost:1").is_ok());
        assert!(validate_base_url("http://[::1]:80").is_ok());
        assert!(validate_base_url("http://api.deepl.com").is_err());
        assert!(validate_base_url("http://10.0.0.5").is_err());
        assert!(validate_base_url("ftp://127.0.0.1").is_err());
        assert!(validate_base_url("api.deepl.com").is_err());
    }

    #[test]
    fn chunking() {
        let v: Vec<String> = (0..7).map(|i| "x".repeat(i + 1)).collect();
        assert_eq!(chunks(&v, 3, 1000), vec![0..3, 3..6, 6..7]);
        assert_eq!(chunks(&v, 100, 6), vec![0..3, 3..4, 4..5, 5..6, 6..7]);
        assert!(chunks(&[], 3, 10).is_empty());
    }

    #[test]
    fn builds_client() {
        build_client("https://api.deepl.com").unwrap();
    }
}
