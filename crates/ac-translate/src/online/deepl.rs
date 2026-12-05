//! DeepL API (`POST /v2/translate`).
//!
//! Verificado con la referencia oficial (developers.deepl.com, «Translate text», 2026-12):
//! - Autenticación: cabecera `Authorization: DeepL-Auth-Key <clave>`; cuerpo JSON
//!   `{"text": [..], "source_lang": "ES", "target_lang": "EN-US"}`; respuesta
//!   `{"translations": [{"detected_source_language", "text"}]}` en el mismo orden.
//! - Servidor: `api-free.deepl.com` para claves Free (terminan en `:fx`), `api.deepl.com` para Pro.
//! - Límite de petición 128 KiB (se trocea por debajo).
//! - Estados: 403 autorización, 456 cuota agotada, 429 demasiadas peticiones (reintentar con backoff),
//!   5xx / 529 error o sobrecarga temporal.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{build_client, chunks, classify, read_body, retry_after};
use crate::engine::{SegmentBatch, TranslateEngine};
use crate::error::{EngineId, TranslateError};
use crate::lang::Lang;

pub const FREE_BASE_URL: &str = "https://api-free.deepl.com";
pub const PRO_BASE_URL: &str = "https://api.deepl.com";
/// Textos por petición y tamaño aproximado (caracteres) para quedar bajo 128 KiB.
const MAX_ITEMS: usize = 50;
const MAX_CHARS: usize = 30_000;

pub struct DeepLEngine {
    client: reqwest::Client,
    base_url: String,
    key: String,
}

impl std::fmt::Debug for DeepLEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeepLEngine")
            .field("base_url", &self.base_url)
            .field("key", &"<redactada>")
            .finish()
    }
}

#[derive(Serialize)]
struct Body<'a> {
    text: &'a [String],
    source_lang: &'static str,
    target_lang: &'static str,
    preserve_formatting: bool,
}

#[derive(Deserialize)]
struct Resp {
    translations: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    text: String,
}

/// Servidor según el tipo de clave (`:fx` = Free).
pub fn base_url_for_key(key: &str) -> &'static str {
    if key.trim().ends_with(":fx") {
        FREE_BASE_URL
    } else {
        PRO_BASE_URL
    }
}

fn source_code(l: Lang) -> &'static str {
    match l {
        Lang::Es => "ES",
        Lang::En => "EN",
    }
}

fn target_code(l: Lang) -> &'static str {
    match l {
        Lang::Es => "ES",
        // `EN` como destino está obsoleto en DeepL: hay que elegir variante.
        Lang::En => "EN-US",
    }
}

impl DeepLEngine {
    /// Motor con el servidor elegido por la clave.
    pub fn new(key: impl Into<String>) -> Result<Self, TranslateError> {
        let key = key.into();
        let base = base_url_for_key(&key).to_string();
        Self::with_base_url(key, base)
    }

    /// Motor con servidor explícito (pruebas con un servidor local).
    pub fn with_base_url(key: impl Into<String>, base_url: impl Into<String>) -> Result<Self, TranslateError> {
        let key = key.into().trim().to_string();
        if key.is_empty() {
            return Err(TranslateError::Unavailable("sin clave de DeepL".into()));
        }
        let base_url = base_url.into().trim_end_matches('/').to_string();
        super::validate_base_url(&base_url)?;
        Ok(Self {
            client: build_client(&base_url)?,
            base_url,
            key,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    async fn call(&self, texts: &[String], src: Lang, tgt: Lang) -> Result<Vec<String>, TranslateError> {
        let body = Body {
            text: texts,
            source_lang: source_code(src),
            target_lang: target_code(tgt),
            preserve_formatting: true,
        };
        let resp = self
            .client
            .post(format!("{}/v2/translate", self.base_url))
            .header(reqwest::header::AUTHORIZATION, format!("DeepL-Auth-Key {}", self.key))
            .json(&body)
            .send()
            .await
            .map_err(|e| classify(&e))?;
        let status = resp.status().as_u16();
        let retry = retry_after(resp.headers());
        let bytes = read_body(resp).await?;
        match status {
            200 => {
                let r: Resp = serde_json::from_slice(&bytes)
                    .map_err(|e| TranslateError::BadResponse(format!("JSON de DeepL: {e}")))?;
                Ok(r.translations.into_iter().map(|t| t.text).collect())
            }
            401 | 403 => Err(TranslateError::Auth),
            456 => Err(TranslateError::Quota),
            429 | 529 => Err(TranslateError::RateLimited { retry_after_s: retry }),
            s if s >= 500 => Err(TranslateError::Unavailable(format!("DeepL HTTP {s}"))),
            s => Err(TranslateError::BadResponse(format!("DeepL HTTP {s}"))),
        }
    }
}

#[async_trait]
impl TranslateEngine for DeepLEngine {
    fn id(&self) -> EngineId {
        EngineId::Deepl
    }

    fn request_count(&self, req: &SegmentBatch) -> usize {
        chunks(&req.segments, MAX_ITEMS, MAX_CHARS).len().max(1)
    }

    async fn translate(&self, req: &SegmentBatch, cancel: CancellationToken) -> Result<Vec<String>, TranslateError> {
        let mut out = Vec::with_capacity(req.segments.len());
        for r in chunks(&req.segments, MAX_ITEMS, MAX_CHARS) {
            let part = tokio::select! {
                _ = cancel.cancelled() => return Err(TranslateError::Cancelled),
                p = self.call(&req.segments[r.clone()], req.src, req.tgt) => p?,
            };
            if part.len() != r.len() {
                return Err(TranslateError::BadResponse(format!(
                    "DeepL devolvió {} textos para {}",
                    part.len(),
                    r.len()
                )));
            }
            out.extend(part);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_by_key_suffix() {
        assert_eq!(base_url_for_key("abc:fx"), FREE_BASE_URL);
        assert_eq!(base_url_for_key("abc"), PRO_BASE_URL);
        let e = DeepLEngine::new("k:fx").unwrap();
        assert_eq!(e.base_url(), FREE_BASE_URL);
        assert!(!format!("{e:?}").contains("k:fx"));
        assert!(matches!(DeepLEngine::new("  "), Err(TranslateError::Unavailable(_))));
    }
}
