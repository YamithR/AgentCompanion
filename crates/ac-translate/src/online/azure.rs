//! Azure Translator v3 (`POST /translate?api-version=3.0`).
//!
//! Verificado con Microsoft Learn («Translator 3.0: Translate» y «response codes», 2026-12):
//! - `POST https://api.cognitive.microsofttranslator.com/translate?api-version=3.0&from=es&to=en`
//! - Cabeceras `Ocp-Apim-Subscription-Key`, `Ocp-Apim-Subscription-Region` (recursos regionales) y
//!   `Content-Type: application/json; charset=UTF-8`; cuerpo `[{"Text": ".."}]`; respuesta
//!   `[{"translations": [{"text", "to"}]}]` en el mismo orden.
//! - Estados: 401 autenticación; 403 no autorizado (403001 = cuota gratuita agotada); 429 límite de
//!   peticiones (429000/429001/429002); 408/500/503 temporales.
//! - Límites: 1000 elementos y 50 000 caracteres por petición (se trocea por debajo).

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{build_client, chunks, classify, read_body, retry_after};
use crate::engine::{SegmentBatch, TranslateEngine};
use crate::error::{EngineId, TranslateError};

pub const BASE_URL: &str = "https://api.cognitive.microsofttranslator.com";
const MAX_ITEMS: usize = 100;
const MAX_CHARS: usize = 40_000;

pub struct AzureEngine {
    client: reqwest::Client,
    base_url: String,
    key: String,
    region: String,
}

impl std::fmt::Debug for AzureEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AzureEngine")
            .field("base_url", &self.base_url)
            .field("region", &self.region)
            .field("key", &"<redactada>")
            .finish()
    }
}

#[derive(Serialize)]
struct Item<'a> {
    #[serde(rename = "Text")]
    text: &'a str,
}

#[derive(Deserialize)]
struct RespItem {
    translations: Vec<RespTr>,
}

#[derive(Deserialize)]
struct RespTr {
    text: String,
}

#[derive(Deserialize)]
struct ErrBody {
    error: ErrInner,
}

#[derive(Deserialize)]
struct ErrInner {
    code: Option<serde_json::Value>,
}

fn error_code(bytes: &[u8]) -> Option<u64> {
    let b: ErrBody = serde_json::from_slice(bytes).ok()?;
    match b.error.code? {
        serde_json::Value::Number(n) => n.as_u64(),
        serde_json::Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

impl AzureEngine {
    /// `region`: `settings.translator.azure_region` (vacío = recurso global, sin cabecera de región).
    pub fn new(key: impl Into<String>, region: impl Into<String>) -> Result<Self, TranslateError> {
        Self::with_base_url(key, region, BASE_URL)
    }

    pub fn with_base_url(
        key: impl Into<String>,
        region: impl Into<String>,
        base_url: impl Into<String>,
    ) -> Result<Self, TranslateError> {
        let key = key.into().trim().to_string();
        if key.is_empty() {
            return Err(TranslateError::Unavailable("sin clave de Azure Translator".into()));
        }
        let base_url = base_url.into().trim_end_matches('/').to_string();
        super::validate_base_url(&base_url)?;
        Ok(Self {
            client: build_client(&base_url)?,
            base_url,
            key,
            region: region.into().trim().to_string(),
        })
    }

    async fn call(&self, texts: &[String], from: &str, to: &str) -> Result<Vec<String>, TranslateError> {
        let body: Vec<Item<'_>> = texts.iter().map(|t| Item { text: t }).collect();
        let mut rb = self
            .client
            // `from`/`to` son códigos fijos (`es`/`en`): no hace falta codificar la consulta.
            .post(format!("{}/translate?api-version=3.0&from={from}&to={to}", self.base_url))
            .header("Ocp-Apim-Subscription-Key", &self.key)
            .header(reqwest::header::CONTENT_TYPE, "application/json; charset=UTF-8")
            .body(serde_json::to_vec(&body).map_err(|e| TranslateError::Internal(e.to_string()))?);
        if !self.region.is_empty() {
            rb = rb.header("Ocp-Apim-Subscription-Region", &self.region);
        }
        let resp = rb.send().await.map_err(|e| classify(&e))?;
        let status = resp.status().as_u16();
        let retry = retry_after(resp.headers());
        let bytes = read_body(resp).await?;
        match status {
            200 => {
                let items: Vec<RespItem> = serde_json::from_slice(&bytes)
                    .map_err(|e| TranslateError::BadResponse(format!("JSON de Azure: {e}")))?;
                items
                    .into_iter()
                    .map(|i| {
                        i.translations
                            .into_iter()
                            .next()
                            .map(|t| t.text)
                            .ok_or_else(|| TranslateError::BadResponse("Azure: elemento sin traducción".into()))
                    })
                    .collect()
            }
            401 => Err(TranslateError::Auth),
            403 => match error_code(&bytes) {
                Some(403001) => Err(TranslateError::Quota),
                _ => Err(TranslateError::Auth),
            },
            429 => Err(TranslateError::RateLimited { retry_after_s: retry }),
            408 => Err(TranslateError::Unavailable("Azure HTTP 408".into())),
            s if s >= 500 => Err(TranslateError::Unavailable(format!("Azure HTTP {s}"))),
            s => Err(TranslateError::BadResponse(format!("Azure HTTP {s}"))),
        }
    }
}

#[async_trait]
impl TranslateEngine for AzureEngine {
    fn id(&self) -> EngineId {
        EngineId::Azure
    }

    fn request_count(&self, req: &SegmentBatch) -> usize {
        chunks(&req.segments, MAX_ITEMS, MAX_CHARS).len().max(1)
    }

    async fn translate(&self, req: &SegmentBatch, cancel: CancellationToken) -> Result<Vec<String>, TranslateError> {
        let mut out = Vec::with_capacity(req.segments.len());
        for r in chunks(&req.segments, MAX_ITEMS, MAX_CHARS) {
            let part = tokio::select! {
                _ = cancel.cancelled() => return Err(TranslateError::Cancelled),
                p = self.call(&req.segments[r.clone()], req.src.code(), req.tgt.code()) => p?,
            };
            if part.len() != r.len() {
                return Err(TranslateError::BadResponse(format!(
                    "Azure devolvió {} textos para {}",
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
    fn parses_error_codes() {
        assert_eq!(error_code(br#"{"error":{"code":403001,"message":"x"}}"#), Some(403001));
        assert_eq!(error_code(br#"{"error":{"code":"429001"}}"#), Some(429001));
        assert_eq!(error_code(b"nope"), None);
        let e = AzureEngine::new("secret-key", "westeurope").unwrap();
        assert!(!format!("{e:?}").contains("secret-key"));
    }
}
