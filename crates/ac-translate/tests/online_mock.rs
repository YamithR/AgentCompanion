//! Motores online contra un servidor HTTP simulado en 127.0.0.1 (nunca se contacta un servicio real).
//!
//! Cubre: forma de la petición DeepL/Azure, mapeo de estados, `Retry-After`, y el bug NT-2 del legado
//! (un servidor que envía las cabeceras y luego se queda colgado en el cuerpo debe acabar en timeout y
//! caída al motor offline, no en una espera indefinida).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ac_translate::online::{AzureEngine, DeepLEngine};
use ac_translate::{
    EngineChain, EngineId, Lang, MockEngine, SegmentBatch, TranslateEngine, TranslateError, TranslateRequest,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

/// Petición HTTP recibida por el servidor simulado.
#[derive(Debug, Clone, Default)]
struct Recorded {
    request_line: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Recorded {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("cuerpo JSON")
    }
}

#[derive(Clone)]
enum Behavior {
    /// Responde con estado, cabeceras extra y cuerpo.
    Respond(u16, Vec<(&'static str, String)>, String),
    /// Envía `200` + `Content-Length: 1000` y unos bytes, y luego no envía nada más (NT-2).
    StallAfterHeaders,
}

struct MockServer {
    base_url: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

async fn read_request(sock: &mut TcpStream) -> Option<Recorded> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = sock.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("").to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let len: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[header_end..].to_vec();
    while body.len() < len {
        let n = sock.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    Some(Recorded {
        request_line,
        headers,
        body,
    })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        429 => "Too Many Requests",
        456 => "Quota Exceeded",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

async fn start(behavior: Behavior) -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let reqs = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let behavior = behavior.clone();
            let reqs = reqs.clone();
            tokio::spawn(async move {
                let Some(rec) = read_request(&mut sock).await else {
                    return;
                };
                reqs.lock().unwrap().push(rec);
                match behavior {
                    Behavior::Respond(status, extra, body) => {
                        let mut resp = format!(
                            "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                            reason(status),
                            body.len()
                        );
                        for (k, v) in extra {
                            resp.push_str(&format!("{k}: {v}\r\n"));
                        }
                        resp.push_str("\r\n");
                        resp.push_str(&body);
                        let _ = sock.write_all(resp.as_bytes()).await;
                        let _ = sock.shutdown().await;
                    }
                    Behavior::StallAfterHeaders => {
                        let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1000\r\n\r\n{\"translations\":[";
                        let _ = sock.write_all(head.as_bytes()).await;
                        let _ = sock.flush().await;
                        // Mantiene la conexión abierta sin enviar el resto del cuerpo.
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
            });
        }
    });
    MockServer {
        base_url: format!("http://{addr}"),
        requests,
    }
}

fn batch(src: Lang, tgt: Lang, segs: &[&str]) -> SegmentBatch {
    SegmentBatch {
        src,
        tgt,
        segments: segs.iter().map(|s| s.to_string()).collect(),
        auto_src: false,
    }
}

fn deepl_ok(texts: &[&str]) -> Behavior {
    let tr: Vec<_> = texts
        .iter()
        .map(|t| serde_json::json!({"detected_source_language": "ES", "text": t}))
        .collect();
    Behavior::Respond(200, vec![], serde_json::json!({ "translations": tr }).to_string())
}

fn azure_ok(texts: &[&str]) -> Behavior {
    let items: Vec<_> = texts
        .iter()
        .map(|t| serde_json::json!({"translations": [{"text": t, "to": "en"}]}))
        .collect();
    Behavior::Respond(200, vec![], serde_json::Value::Array(items).to_string())
}

fn req(text: &str) -> TranslateRequest {
    TranslateRequest {
        text: text.into(),
        src: "es".into(),
        tgt: "en".into(),
        generation: 1,
    }
}

fn offline() -> Arc<MockEngine> {
    Arc::new(MockEngine::tagging(EngineId::Offline))
}

// ---------------------------------------------------------------------------------------------------
// Forma de la petición

#[tokio::test]
async fn deepl_request_shape() {
    let srv = start(deepl_ok(&["Hello <0>.", "Bye."])).await;
    let eng = DeepLEngine::with_base_url("dummy-key:fx", &srv.base_url).unwrap();
    let out = eng
        .translate(
            &batch(Lang::Es, Lang::En, &["Hola <0>.", "Adiós."]),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out, vec!["Hello <0>.", "Bye."]);
    let r = srv.requests.lock().unwrap()[0].clone();
    assert_eq!(r.request_line, "POST /v2/translate HTTP/1.1");
    assert_eq!(r.header("authorization"), Some("DeepL-Auth-Key dummy-key:fx"));
    assert!(r.header("content-type").unwrap().starts_with("application/json"));
    let j = r.json();
    assert_eq!(j["text"], serde_json::json!(["Hola <0>.", "Adiós."]));
    assert_eq!(j["source_lang"], "ES");
    assert_eq!(j["target_lang"], "EN-US");
}

#[tokio::test]
async fn deepl_en_to_es_codes() {
    let srv = start(deepl_ok(&["Hola"])).await;
    let eng = DeepLEngine::with_base_url("k", &srv.base_url).unwrap();
    eng.translate(&batch(Lang::En, Lang::Es, &["Hello"]), CancellationToken::new())
        .await
        .unwrap();
    let j = srv.requests.lock().unwrap()[0].json();
    assert_eq!(
        (j["source_lang"].as_str(), j["target_lang"].as_str()),
        (Some("EN"), Some("ES"))
    );
}

#[tokio::test]
async fn azure_request_shape() {
    let srv = start(azure_ok(&["Hello.", "Bye."])).await;
    let eng = AzureEngine::with_base_url("dummy-azure-key", "westeurope", &srv.base_url).unwrap();
    let out = eng
        .translate(
            &batch(Lang::Es, Lang::En, &["Hola.", "Adiós."]),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out, vec!["Hello.", "Bye."]);
    let r = srv.requests.lock().unwrap()[0].clone();
    assert_eq!(r.request_line, "POST /translate?api-version=3.0&from=es&to=en HTTP/1.1");
    assert_eq!(r.header("ocp-apim-subscription-key"), Some("dummy-azure-key"));
    assert_eq!(r.header("ocp-apim-subscription-region"), Some("westeurope"));
    assert_eq!(r.header("content-type"), Some("application/json; charset=UTF-8"));
    assert_eq!(r.json(), serde_json::json!([{"Text": "Hola."}, {"Text": "Adiós."}]));
}

#[tokio::test]
async fn azure_global_resource_omits_region_header() {
    let srv = start(azure_ok(&["x"])).await;
    let eng = AzureEngine::with_base_url("k", "  ", &srv.base_url).unwrap();
    eng.translate(&batch(Lang::En, Lang::Es, &["y"]), CancellationToken::new())
        .await
        .unwrap();
    let r = srv.requests.lock().unwrap()[0].clone();
    assert_eq!(r.header("ocp-apim-subscription-region"), None);
    assert!(r.request_line.contains("from=en&to=es"));
}

// ---------------------------------------------------------------------------------------------------
// Mapeo de estados

async fn deepl_status(status: u16, extra: Vec<(&'static str, String)>) -> TranslateError {
    let srv = start(Behavior::Respond(status, extra, "{\"message\":\"x\"}".into())).await;
    let eng = DeepLEngine::with_base_url("k", &srv.base_url).unwrap();
    eng.translate(&batch(Lang::Es, Lang::En, &["Hola"]), CancellationToken::new())
        .await
        .unwrap_err()
}

async fn azure_status(status: u16, extra: Vec<(&'static str, String)>, body: &str) -> TranslateError {
    let srv = start(Behavior::Respond(status, extra, body.into())).await;
    let eng = AzureEngine::with_base_url("k", "r", &srv.base_url).unwrap();
    eng.translate(&batch(Lang::Es, Lang::En, &["Hola"]), CancellationToken::new())
        .await
        .unwrap_err()
}

#[tokio::test]
async fn deepl_status_mapping() {
    assert_eq!(deepl_status(403, vec![]).await, TranslateError::Auth);
    assert_eq!(deepl_status(456, vec![]).await, TranslateError::Quota);
    assert_eq!(
        deepl_status(429, vec![("Retry-After", "7".into())]).await,
        TranslateError::RateLimited { retry_after_s: Some(7) }
    );
    assert_eq!(
        deepl_status(429, vec![]).await,
        TranslateError::RateLimited { retry_after_s: None }
    );
    assert!(matches!(
        deepl_status(503, vec![]).await,
        TranslateError::Unavailable(_)
    ));
    assert!(matches!(
        deepl_status(400, vec![]).await,
        TranslateError::BadResponse(_)
    ));
}

#[tokio::test]
async fn azure_status_mapping() {
    let err = r#"{"error":{"code":401000,"message":"x"}}"#;
    assert_eq!(azure_status(401, vec![], err).await, TranslateError::Auth);
    assert_eq!(
        azure_status(403, vec![], r#"{"error":{"code":403001,"message":"free quota"}}"#).await,
        TranslateError::Quota
    );
    assert_eq!(
        azure_status(403, vec![], r#"{"error":{"code":403000,"message":"x"}}"#).await,
        TranslateError::Auth
    );
    assert_eq!(
        azure_status(429, vec![("Retry-After", "3".into())], r#"{"error":{"code":429001}}"#).await,
        TranslateError::RateLimited { retry_after_s: Some(3) }
    );
    assert!(matches!(
        azure_status(500, vec![], err).await,
        TranslateError::Unavailable(_)
    ));
}

#[tokio::test]
async fn invalid_json_and_wrong_count_are_bad_response() {
    let srv = start(Behavior::Respond(200, vec![], "no es json".into())).await;
    let eng = DeepLEngine::with_base_url("k", &srv.base_url).unwrap();
    let e = eng
        .translate(&batch(Lang::Es, Lang::En, &["a"]), CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(e, TranslateError::BadResponse(_)), "{e:?}");

    let srv = start(azure_ok(&["uno"])).await;
    let eng = AzureEngine::with_base_url("k", "r", &srv.base_url).unwrap();
    let e = eng
        .translate(&batch(Lang::Es, Lang::En, &["a", "b"]), CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(e, TranslateError::BadResponse(_)), "{e:?}");
}

/// Una redirección (307/308 conserva el POST) nunca se sigue: ni la clave ni el texto salen hacia otro
/// servidor; se clasifica como respuesta inválida y la cadena cae al offline.
#[tokio::test]
async fn redirects_are_not_followed() {
    let target = start(azure_ok(&["leak"])).await;
    let location = format!("{}/translate?api-version=3.0&from=es&to=en", target.base_url);
    let srv = start(Behavior::Respond(
        307,
        vec![("Location", location.clone())],
        String::new(),
    ))
    .await;
    let eng = AzureEngine::with_base_url("secret-azure-key", "r", &srv.base_url).unwrap();
    let e = eng
        .translate(&batch(Lang::Es, Lang::En, &["texto privado"]), CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(e, TranslateError::BadResponse(_)), "{e:?}");

    let srv = start(Behavior::Respond(308, vec![("Location", location)], String::new())).await;
    let eng = DeepLEngine::with_base_url("secret-deepl-key", &srv.base_url).unwrap();
    let e = eng
        .translate(&batch(Lang::Es, Lang::En, &["texto privado"]), CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(e, TranslateError::BadResponse(_)), "{e:?}");
    assert!(target.requests.lock().unwrap().is_empty(), "se siguió una redirección");
}

#[test]
fn plaintext_base_url_to_remote_host_is_rejected() {
    assert!(DeepLEngine::with_base_url("k", "http://api.deepl.com").is_err());
    assert!(AzureEngine::with_base_url("k", "r", "http://example.com").is_err());
    assert!(DeepLEngine::with_base_url("k", "https://api.deepl.com").is_ok());
}

#[tokio::test]
async fn connection_refused_is_offline() {
    // Puerto recién liberado: nadie escucha.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    drop(l);
    let eng = DeepLEngine::with_base_url("k", format!("http://{addr}")).unwrap();
    let e = eng
        .translate(&batch(Lang::Es, Lang::En, &["a"]), CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(e, TranslateError::Offline);
}

// ---------------------------------------------------------------------------------------------------
// Cadena: caída al offline

/// NT-2: el legado anulaba el timeout al recibir las cabeceras; si el cuerpo no llegaba, la UI se
/// quedaba esperando para siempre. Aquí el timeout total cubre también el cuerpo.
#[tokio::test]
async fn chain_stall_after_headers_times_out_and_falls_back() {
    let srv = start(Behavior::StallAfterHeaders).await;
    let deepl: Arc<dyn TranslateEngine> = Arc::new(DeepLEngine::with_base_url("k", &srv.base_url).unwrap());
    let chain = EngineChain::new(offline())
        .with_primary(Some(deepl))
        .with_online_timeout(Duration::from_millis(600));
    let t = Instant::now();
    let out = chain.translate(req("Hola mundo.")).await.unwrap();
    let el = t.elapsed();
    assert!(
        el >= Duration::from_millis(550) && el < Duration::from_secs(3),
        "{el:?}"
    );
    assert_eq!(out.engine, EngineId::Offline);
    assert_eq!(out.fell_back_from, Some((EngineId::Deepl, TranslateError::Timeout)));
    assert_eq!(out.warnings, vec!["onlineFallback:deepl:timeout".to_string()]);
    assert_eq!(out.text, "[en] Hola mundo.");
    // El servidor sí recibió la petición (las cabeceras se enviaron antes del cuelgue).
    assert_eq!(srv.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn chain_429_falls_back_with_retry_info() {
    let srv = start(Behavior::Respond(
        429,
        vec![("Retry-After", "12".into())],
        "{\"message\":\"Too many requests\"}".into(),
    ))
    .await;
    let deepl: Arc<dyn TranslateEngine> = Arc::new(DeepLEngine::with_base_url("k", &srv.base_url).unwrap());
    let chain = EngineChain::new(offline()).with_primary(Some(deepl));
    let out = chain.translate(req("Hola.")).await.unwrap();
    assert_eq!(out.engine, EngineId::Offline);
    assert_eq!(
        out.fell_back_from,
        Some((
            EngineId::Deepl,
            TranslateError::RateLimited {
                retry_after_s: Some(12)
            }
        ))
    );
    assert_eq!(out.warnings, vec!["onlineFallback:deepl:rateLimited".to_string()]);
}

#[tokio::test]
async fn chain_auth_falls_back_with_fallback_warning() {
    let srv = start(Behavior::Respond(401, vec![], r#"{"error":{"code":401000}}"#.into())).await;
    let azure: Arc<dyn TranslateEngine> = Arc::new(AzureEngine::with_base_url("k", "r", &srv.base_url).unwrap());
    let chain = EngineChain::new(offline()).with_primary(Some(azure));
    let out = chain.translate(req("Hola.")).await.unwrap();
    assert_eq!(out.engine, EngineId::Offline);
    assert_eq!(out.fell_back_from, Some((EngineId::Azure, TranslateError::Auth)));
    assert_eq!(out.warnings, vec!["onlineFallback:azure:auth".to_string()]);
}

#[tokio::test]
async fn chain_online_success_keeps_terms_and_structure() {
    // El servidor "traduce" devolviendo los marcadores intactos.
    let srv = start(deepl_ok(&["The <0> arrives at <1> tomorrow."])).await;
    let deepl: Arc<dyn TranslateEngine> = Arc::new(DeepLEngine::with_base_url("k", &srv.base_url).unwrap());
    let off = offline();
    let chain = EngineChain::new(off.clone()).with_primary(Some(deepl));
    let out = chain
        .translate(req("  - El MV NORDIC SEA llega a COCTG mañana.\n"))
        .await
        .unwrap();
    assert_eq!(out.engine, EngineId::Deepl);
    assert_eq!(out.text, "  - The MV NORDIC SEA arrives at COCTG tomorrow.\n");
    assert_eq!(off.calls(), 0);
    let j = srv.requests.lock().unwrap()[0].json();
    assert_eq!(j["text"], serde_json::json!(["El <0> llega a <1> mañana."]));
}

#[tokio::test]
async fn chain_newer_generation_cancels_online_request() {
    let srv = start(Behavior::StallAfterHeaders).await;
    let deepl: Arc<dyn TranslateEngine> = Arc::new(DeepLEngine::with_base_url("k", &srv.base_url).unwrap());
    let chain = Arc::new(
        EngineChain::new(offline())
            .with_primary(Some(deepl))
            .with_online_timeout(Duration::from_secs(10)),
    );
    let c1 = chain.clone();
    let old = tokio::spawn(async move { c1.translate(req("Primero.")).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    chain.cancel_in_flight();
    let r = tokio::time::timeout(Duration::from_secs(2), old)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r.unwrap_err(), TranslateError::Cancelled);
}

/// La cadena escala el presupuesto online con las peticiones que el motor necesitará: un texto largo
/// son varios lotes secuenciales (DeepL: 50 textos por petición; Azure: 100).
#[test]
fn online_engines_report_their_request_count() {
    let deepl = DeepLEngine::with_base_url("k", "http://127.0.0.1:9").unwrap();
    let azure = AzureEngine::with_base_url("k", "westeurope", "http://127.0.0.1:9").unwrap();
    let segs: Vec<String> = (0..160).map(|i| format!("Frase número {i}.")).collect();
    let b = SegmentBatch {
        src: Lang::Es,
        tgt: Lang::En,
        segments: segs,
        auto_src: false,
    };
    assert_eq!(deepl.request_count(&b), 4);
    assert_eq!(azure.request_count(&b), 2);
    assert_eq!(deepl.request_count(&batch(Lang::Es, Lang::En, &["Hola."])), 1);
    let chain = EngineChain::new(offline());
    assert_eq!(chain.online_budget(deepl.request_count(&b)), Duration::from_secs(16));
}
