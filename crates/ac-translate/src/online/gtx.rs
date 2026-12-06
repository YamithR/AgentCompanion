//! Google Translate, endpoint web `translate_a/single` con `client=gtx` (el mismo que usaba NeoTraductor).
//!
//! Motor en línea **por defecto**: no necesita clave ni configuración.
//!
//! - Petición `POST` con los parámetros en el cuerpo (`application/x-www-form-urlencoded`), así los textos
//!   largos no chocan con el límite de longitud de URL: `client=gtx&dt=t&ie=UTF-8&oe=UTF-8&sl=…&tl=…&q=…`.
//! - `sl=auto` cuando el usuario eligió origen automático; el idioma detectado se devuelve si la respuesta
//!   lo trae.
//! - Los segmentos se envían en trozos de como mucho [`MAX_CHARS`] caracteres, unidos por `\n`; la respuesta
//!   se parte por `\n` y debe tener exactamente tantas líneas como trozos enviados (si no, `BadResponse`).
//!   Hasta [`PARALLEL`] peticiones van a la vez.
//! - Respuesta: `[[["traducido","original",…], …], …, "es"?]`. Cualquier otra forma, o una traducción vacía
//!   de un original con texto, es `BadResponse`.
//! - Timeout de cada petición de [`GTX_REQUEST_TIMEOUT`] (conexión + cabeceras + cuerpo). El presupuesto de
//!   la traducción entera es ese timeout por *ronda* de peticiones, acotado por [`GTX_MAX_BUDGET`]; la cadena
//!   usa el mismo cálculo ([`GtxEngine::request_count`]). Sin cookies, sin redirecciones, sin aceptar
//!   certificados inválidos, con un `User-Agent` genérico de la aplicación.
//! - 429 → `RateLimited`; 403 → `Blocked`; 5xx → `Unavailable`. Todo fallo cae al motor offline en la cadena.

use std::fmt::Write as _;
use std::future::Future;
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{build_client_with, classify, retry_after, validate_base_url};
use crate::engine::{SegmentBatch, TranslateEngine, Translation};
use crate::error::{EngineId, TranslateError};
use crate::lang::Lang;

/// Endpoint de producción.
pub const GTX_ENDPOINT: &str = "https://translate.googleapis.com/translate_a/single";
/// Timeout de cada petición (conexión + cabeceras + cuerpo).
pub const GTX_REQUEST_TIMEOUT: Duration = Duration::from_secs(6);
/// Tope del presupuesto total de una traducción (varias rondas de peticiones).
pub const GTX_MAX_BUDGET: Duration = Duration::from_secs(20);
/// Caracteres por petición (sin contar la codificación del formulario).
pub const MAX_CHARS: usize = 1500;
/// Peticiones simultáneas como máximo.
pub const PARALLEL: usize = 3;
/// Tamaño máximo aceptado de una respuesta.
pub const MAX_BODY_BYTES: usize = 1 << 20;

/// Motor gtx. Seguro para compartir entre tareas.
pub struct GtxEngine {
    client: reqwest::Client,
    endpoint: String,
    request_timeout: Duration,
}

impl std::fmt::Debug for GtxEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GtxEngine")
            .field("endpoint", &self.endpoint)
            .field("request_timeout", &self.request_timeout)
            .finish_non_exhaustive()
    }
}

/// Trozo de texto que se envía como una línea de la petición.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    /// Índice del segmento al que pertenece (un segmento largo puede ocupar varios trozos).
    seg: usize,
    text: String,
    /// Hay otro trozo del mismo segmento a continuación (hay que conservar el espacio de separación).
    more: bool,
}

/// Rondas de peticiones para `groups` peticiones con [`PARALLEL`] simultáneas.
fn rounds(groups: usize) -> usize {
    groups.div_ceil(PARALLEL).max(1)
}

impl GtxEngine {
    /// Motor con el endpoint de producción y el timeout por petición por defecto.
    pub fn new() -> Result<Self, TranslateError> {
        Self::with_endpoint(GTX_ENDPOINT, GTX_REQUEST_TIMEOUT)
    }

    /// Motor con un endpoint y un timeout por petición explícitos (pruebas con un servidor local, o la URL
    /// de depuración). `http://` solo hacia loopback, como en el resto de motores.
    pub fn with_endpoint(endpoint: impl Into<String>, request_timeout: Duration) -> Result<Self, TranslateError> {
        let endpoint = endpoint.into().trim().to_string();
        validate_base_url(&endpoint)?;
        Ok(Self {
            client: build_client_with(&endpoint, request_timeout)?,
            endpoint,
            request_timeout,
        })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Presupuesto total para `rounds` rondas: el timeout de petición por ronda, sin pasar de
    /// [`GTX_MAX_BUDGET`] (nunca menos que una petición).
    fn budget(&self, rounds: usize) -> Duration {
        let n = u32::try_from(rounds.max(1)).unwrap_or(u32::MAX);
        self.request_timeout
            .saturating_mul(n)
            .min(GTX_MAX_BUDGET.max(self.request_timeout))
    }

    /// Una petición HTTP con un trozo (líneas unidas por `\n`).
    async fn call(&self, q: &str, req: &SegmentBatch) -> Result<(String, Option<Lang>), TranslateError> {
        let sl = if req.auto_src { "auto" } else { req.src.code() };
        let body = form_encode(&[
            ("client", "gtx"),
            ("dt", "t"),
            ("ie", "UTF-8"),
            ("oe", "UTF-8"),
            ("sl", sl),
            ("tl", req.tgt.code()),
            ("q", q),
        ]);
        let resp = self
            .client
            .post(&self.endpoint)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded;charset=utf-8",
            )
            .header(reqwest::header::ACCEPT, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| classify(&e))?;
        let status = resp.status().as_u16();
        match status {
            200 => {
                let bytes = read_capped(resp).await?;
                parse_response(&bytes)
            }
            429 => Err(TranslateError::RateLimited {
                retry_after_s: retry_after(resp.headers()),
            }),
            403 => Err(TranslateError::Blocked),
            s if s >= 500 => Err(TranslateError::Unavailable(format!("Google HTTP {s}"))),
            s => Err(TranslateError::BadResponse(format!("Google HTTP {s}"))),
        }
    }

    /// Envía los grupos en rondas de [`PARALLEL`] peticiones simultáneas y reparte las líneas de vuelta.
    async fn run(&self, req: &SegmentBatch, groups: &[Vec<Item>]) -> Result<Translation, TranslateError> {
        let mut texts = vec![String::new(); req.segments.len()];
        let mut detected = None;
        for round in groups.chunks(PARALLEL) {
            let calls: Vec<BoxFuture<'_, CallResult>> = round
                .iter()
                .map(|g| {
                    let q = g.iter().map(|i| i.text.as_str()).collect::<Vec<_>>().join("\n");
                    Box::pin(async move { self.call(&q, req).await }) as BoxFuture<'_, _>
                })
                .collect();
            let outs = join_ordered(calls).await;
            for (g, out) in round.iter().zip(outs) {
                let (out, det) = out?;
                let lines: Vec<&str> = out.split('\n').collect();
                if lines.len() != g.len() {
                    return Err(TranslateError::BadResponse(format!(
                        "Google devolvió {} líneas para {}",
                        lines.len(),
                        g.len()
                    )));
                }
                for (item, line) in g.iter().zip(lines) {
                    if !item.text.trim().is_empty() && line.trim().is_empty() {
                        return Err(TranslateError::BadResponse(
                            "respuesta de Google: traducción vacía".into(),
                        ));
                    }
                    let out_seg = &mut texts[item.seg];
                    out_seg.push_str(line);
                    // Google puede recortar el espacio final de un trozo que no es el último de su segmento;
                    // sin él, dos palabras quedarían pegadas al unir los trozos.
                    if item.more && item.text.ends_with(char::is_whitespace) && !line.ends_with(char::is_whitespace) {
                        out_seg.push(' ');
                    }
                }
                detected = detected.or(det);
            }
        }
        Ok(Translation { texts, detected })
    }
}

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Resultado de una petición: texto unido y idioma detectado.
type CallResult = Result<(String, Option<Lang>), TranslateError>;

/// Espera a todas las futuras a la vez (sin dependencias extra) y devuelve sus resultados en orden.
async fn join_ordered<T>(futs: Vec<BoxFuture<'_, T>>) -> Vec<T> {
    let mut slots: Vec<Option<BoxFuture<'_, T>>> = futs.into_iter().map(Some).collect();
    let mut out: Vec<Option<T>> = slots.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (slot, result) in slots.iter_mut().zip(out.iter_mut()) {
            if let Some(f) = slot.as_mut() {
                match f.as_mut().poll(cx) {
                    Poll::Ready(v) => {
                        *result = Some(v);
                        *slot = None;
                    }
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending { Poll::Pending } else { Poll::Ready(()) }
    })
    .await;
    out.into_iter().flatten().collect()
}

/// Lee el cuerpo con tope de [`MAX_BODY_BYTES`] (cabecera `Content-Length` y, si falta, durante la lectura).
async fn read_capped(mut resp: reqwest::Response) -> Result<Vec<u8>, TranslateError> {
    let too_big = || TranslateError::BadResponse("respuesta de Google demasiado grande".into());
    if resp.content_length().is_some_and(|n| n > MAX_BODY_BYTES as u64) {
        return Err(too_big());
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| classify(&e))? {
        if buf.len() + chunk.len() > MAX_BODY_BYTES {
            return Err(too_big());
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

#[async_trait]
impl TranslateEngine for GtxEngine {
    fn id(&self) -> EngineId {
        EngineId::Gtx
    }

    fn request_count(&self, req: &SegmentBatch) -> usize {
        rounds(group(plan(&req.segments)).len())
    }

    async fn translate(&self, req: &SegmentBatch, cancel: CancellationToken) -> Result<Vec<String>, TranslateError> {
        self.translate_detailed(req, cancel).await.map(|t| t.texts)
    }

    async fn translate_detailed(
        &self,
        req: &SegmentBatch,
        cancel: CancellationToken,
    ) -> Result<Translation, TranslateError> {
        let groups = group(plan(&req.segments));
        let budget = self.budget(rounds(groups.len()));
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(TranslateError::Cancelled),
            r = tokio::time::timeout(budget, self.run(req, &groups)) => match r {
                Ok(r) => r,
                Err(_) => Err(TranslateError::Timeout),
            },
        }
    }
}

/// Codifica pares como `application/x-www-form-urlencoded` (todo lo que no sea alfanumérico ASCII o `-._~`
/// se codifica como `%XX`; espacios incluidos).
fn form_encode(pairs: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        push_encoded(&mut out, k);
        out.push('=');
        push_encoded(&mut out, v);
    }
    out
}

fn push_encoded(out: &mut String, s: &str) {
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
}

/// Un trozo por segmento; los segmentos más largos que [`MAX_CHARS`] se parten en palabras.
fn plan(segments: &[String]) -> Vec<Item> {
    let mut items = Vec::new();
    for (seg, body) in segments.iter().enumerate() {
        // Los cuerpos son una línea cada uno; por seguridad, ningún salto puede romper el reparto por `\n`.
        let flat = body.replace(['\r', '\n'], " ");
        let pieces = split_long(&flat, MAX_CHARS);
        let last = pieces.len().saturating_sub(1);
        for (i, text) in pieces.into_iter().enumerate() {
            items.push(Item {
                seg,
                text,
                more: i < last,
            });
        }
    }
    items
}

/// Parte `text` en trozos de como mucho `max` caracteres, cortando después de espacios (cada trozo conserva
/// su espacio final). Una palabra sin espacios más larga que `max` se corta por caracteres.
fn split_long(text: &str, max: usize) -> Vec<String> {
    if text.chars().count() <= max {
        return vec![text.to_string()];
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut n = 0usize;
    for word in text.split_inclusive(char::is_whitespace) {
        let w = word.chars().count();
        if w > max {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
                n = 0;
            }
            let chars: Vec<char> = word.chars().collect();
            for part in chars.chunks(max) {
                out.push(part.iter().collect());
            }
            continue;
        }
        if n > 0 && n + w > max {
            out.push(std::mem::take(&mut cur));
            n = 0;
        }
        cur.push_str(word);
        n += w;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Agrupa los trozos en peticiones de como mucho [`MAX_CHARS`] caracteres (contando los `\n` de unión).
fn group(items: Vec<Item>) -> Vec<Vec<Item>> {
    let mut groups: Vec<Vec<Item>> = Vec::new();
    let mut cur: Vec<Item> = Vec::new();
    let mut cur_len = 0usize;
    for item in items {
        let n = item.text.chars().count();
        let add = if cur.is_empty() { n } else { n + 1 };
        if !cur.is_empty() && cur_len + add > MAX_CHARS {
            groups.push(std::mem::take(&mut cur));
            cur_len = 0;
            cur.push(item);
            cur_len += n;
        } else {
            cur.push(item);
            cur_len += add;
        }
    }
    if !cur.is_empty() {
        groups.push(cur);
    }
    groups
}

/// Lee la respuesta de `translate_a/single` de forma estricta. Devuelve el texto traducido (concatenación de
/// los trozos `[0]`) y el idioma detectado si viene como cadena en `[2]`.
pub(crate) fn parse_response(bytes: &[u8]) -> Result<(String, Option<Lang>), TranslateError> {
    let bad = |m: &str| TranslateError::BadResponse(format!("respuesta de Google: {m}"));
    let v: Value = serde_json::from_slice(bytes).map_err(|_| bad("JSON no válido"))?;
    let top = v.as_array().ok_or_else(|| bad("forma inesperada"))?;
    let sentences = top
        .first()
        .and_then(Value::as_array)
        .ok_or_else(|| bad("forma inesperada"))?;
    if sentences.is_empty() {
        return Err(bad("sin frases"));
    }
    let mut out = String::new();
    for s in sentences {
        let parts = s.as_array().ok_or_else(|| bad("forma inesperada"))?;
        let translated = parts
            .first()
            .and_then(Value::as_str)
            .ok_or_else(|| bad("trozo sin traducción"))?;
        let original = parts
            .get(1)
            .and_then(Value::as_str)
            .ok_or_else(|| bad("trozo sin texto original"))?;
        // Un original con texto nunca puede volver vacío: sería texto desaparecido sin aviso.
        if !original.trim().is_empty() && translated.trim().is_empty() {
            return Err(bad("traducción vacía"));
        }
        out.push_str(translated);
    }
    let detected = top.get(2).and_then(Value::as_str).and_then(Lang::parse);
    Ok((out, detected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn form_encoding_is_strict_ascii() {
        assert_eq!(form_encode(&[("q", "a b\n&=ñ")]), "q=a%20b%0A%26%3D%C3%B1");
        assert_eq!(form_encode(&[("client", "gtx"), ("dt", "t")]), "client=gtx&dt=t");
    }

    #[test]
    fn parses_nested_array() {
        let body = json!([
            [["Hello ", "Hola ", null, null, 1], ["world", "mundo", null, null, 1]],
            null,
            "es"
        ]);
        let (text, det) = parse_response(body.to_string().as_bytes()).unwrap();
        assert_eq!(text, "Hello world");
        assert_eq!(det, Some(Lang::Es));
    }

    #[test]
    fn detected_language_is_optional() {
        let body = json!([[["Hi", "Hola", null, null, 1]], null, null]);
        assert_eq!(
            parse_response(body.to_string().as_bytes()).unwrap(),
            ("Hi".into(), None)
        );
    }

    #[test]
    fn malformed_shapes_are_bad_responses() {
        for raw in [
            "",
            "{}",
            "[]",
            "null",
            "[\"x\"]",
            "[[\"x\"]]",
            "[[[\"x\"]]]",
            "[[[1, \"o\"]]]",
            "[[[\"x\", null]]]",
            "[[\"x\", \"y\"]]",
            "{\"error\": 1}",
            "[[[\"a\", \"b\"",
            "[[],null,\"es\"]",
            "[[[\"\",\"x\"]]]",
            "[[[\"  \",\"x\"]]]",
        ] {
            assert!(
                matches!(parse_response(raw.as_bytes()), Err(TranslateError::BadResponse(_))),
                "debe rechazarse: {raw:?}"
            );
        }
    }

    #[test]
    fn plan_keeps_one_item_per_short_segment() {
        let segs = vec!["Hola.".to_string(), "Adiós.".to_string()];
        let items = plan(&segs);
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].seg, items[1].seg), (0, 1));
    }

    #[test]
    fn long_segments_are_split_at_words() {
        let long = "palabra ".repeat(400); // 3200 caracteres
        let parts = split_long(&long, MAX_CHARS);
        assert!(parts.len() >= 3);
        assert!(parts.iter().all(|p| p.chars().count() <= MAX_CHARS));
        assert_eq!(parts.concat(), long, "los trozos reconstruyen el texto exacto");
        let no_spaces = "x".repeat(2500);
        let parts = split_long(&no_spaces, MAX_CHARS);
        assert_eq!(
            parts.iter().map(|p| p.chars().count()).collect::<Vec<_>>(),
            vec![1500, 1000]
        );
    }

    #[test]
    fn grouping_respects_limit_and_order() {
        let segs: Vec<String> = (0..10).map(|_| "a".repeat(400)).collect();
        let groups = group(plan(&segs));
        // 400 + 1 + 400 + 1 + 400 = 1202 ≤ 1500; cuarto: 1603 > 1500 → 3 por grupo.
        assert_eq!(groups.iter().map(Vec::len).collect::<Vec<_>>(), vec![3, 3, 3, 1]);
        let flat: Vec<usize> = groups.iter().flatten().map(|i| i.seg).collect();
        assert_eq!(flat, (0..10).collect::<Vec<_>>());
    }

    #[test]
    fn engine_identity_and_request_count() {
        let e = GtxEngine::new().unwrap();
        assert_eq!(e.id(), EngineId::Gtx);
        assert_eq!(e.endpoint(), GTX_ENDPOINT);
        let b = SegmentBatch {
            src: Lang::Es,
            tgt: Lang::En,
            segments: vec!["Hola.".into()],
            auto_src: false,
        };
        assert_eq!(e.request_count(&b), 1);
        assert!(GtxEngine::with_endpoint("http://evil.example/x", GTX_REQUEST_TIMEOUT).is_err());
    }

    #[test]
    fn budget_scales_by_rounds_and_is_capped() {
        let e = GtxEngine::with_endpoint(GTX_ENDPOINT, GTX_REQUEST_TIMEOUT).unwrap();
        assert_eq!(e.budget(1), GTX_REQUEST_TIMEOUT);
        assert_eq!(e.budget(2), GTX_REQUEST_TIMEOUT * 2);
        assert_eq!(e.budget(1000), GTX_MAX_BUDGET);
        // 14 peticiones (un texto de 20 000 caracteres) = 5 rondas de hasta 3 peticiones.
        assert_eq!(rounds(14), 5);
        assert_eq!(rounds(3), 1);
        assert_eq!(rounds(0), 1);
    }

    #[test]
    fn trailing_space_is_marked_between_pieces_of_one_segment() {
        let long = "palabra ".repeat(300);
        let items = plan(std::slice::from_ref(&long));
        assert!(items.len() >= 2);
        assert!(items[..items.len() - 1].iter().all(|i| i.more));
        assert!(!items.last().unwrap().more);
        assert!(!plan(&["Hola.".to_string()])[0].more);
    }

    #[test]
    fn empty_translation_of_real_text_is_rejected() {
        assert!(matches!(
            parse_response(b"[[],null,\"en\"]"),
            Err(TranslateError::BadResponse(_))
        ));
        assert!(matches!(
            parse_response(b"[[[\"\",\"x\",null,null,1]],null,\"en\"]"),
            Err(TranslateError::BadResponse(_))
        ));
        // Un original solo con espacios puede volver vacío.
        assert_eq!(
            parse_response(b"[[[\"\",\"   \",null,null,1]]]").unwrap(),
            (String::new(), None)
        );
    }
}
