//! Motor gtx contra un servidor HTTP simulado en 127.0.0.1. Nunca se contacta Google: el endpoint de
//! todas las pruebas es loopback (`GtxEngine::with_endpoint` rechaza cualquier otro `http://`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ac_translate::online::GtxEngine;
use ac_translate::{
    EngineChain, EngineId, Lang, MockEngine, SegmentBatch, TranslateEngine, TranslateError, TranslateRequest,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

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
    fn form(&self) -> HashMap<String, String> {
        parse_form(&self.body)
    }
}

/// Decodifica `application/x-www-form-urlencoded` (sin dependencias extra).
fn parse_form(body: &[u8]) -> HashMap<String, String> {
    fn dec(s: &[u8]) -> String {
        let mut out = Vec::new();
        let mut i = 0;
        while i < s.len() {
            match s[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < s.len() => {
                    let h = std::str::from_utf8(&s[i + 1..i + 3]).unwrap();
                    out.push(u8::from_str_radix(h, 16).unwrap());
                    i += 2;
                }
                b => out.push(b),
            }
            i += 1;
        }
        String::from_utf8(out).unwrap()
    }
    body.split(|b| *b == b'&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let at = p.iter().position(|b| *b == b'=').unwrap_or(p.len());
            let v = if at < p.len() { &p[at + 1..] } else { &[][..] };
            (dec(&p[..at]), dec(v))
        })
        .collect()
}

#[derive(Clone)]
enum Reply {
    /// Estado, cabeceras extra y cuerpo.
    Respond(u16, Vec<(&'static str, String)>, String),
    /// `200` con cabeceras y un trozo del cuerpo; después no envía nada más (NT-1/NT-2).
    StallAfterHeaders,
    /// Responde igual que el interior, pero tras esperar (latencia simulada).
    Slow(Duration, Box<Reply>),
}

type Handler = Arc<dyn Fn(&Recorded) -> Reply + Send + Sync>;

struct MockServer {
    endpoint: String,
    requests: Arc<std::sync::Mutex<Vec<Recorded>>>,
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
        400 => "Bad Request",
        403 => "Forbidden",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

async fn start(handler: Handler) -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let reqs = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let handler = handler.clone();
            let reqs = reqs.clone();
            tokio::spawn(async move {
                let Some(rec) = read_request(&mut sock).await else {
                    return;
                };
                let mut reply = handler(&rec);
                let mut delay = Duration::ZERO;
                if let Reply::Slow(d, inner) = reply {
                    delay = d;
                    reply = *inner;
                }
                reqs.lock().unwrap().push(rec);
                tokio::time::sleep(delay).await;
                match reply {
                    Reply::Slow(..) => {}
                    Reply::Respond(status, extra, body) => {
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
                    Reply::StallAfterHeaders => {
                        let head =
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1000\r\n\r\n[[[\"";
                        let _ = sock.write_all(head.as_bytes()).await;
                        let _ = sock.flush().await;
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
            });
        }
    });
    MockServer {
        endpoint: format!("http://{addr}/translate_a/single"),
        requests,
    }
}

/// Respuesta correcta: una oración por línea de `q`, traducida como `<en>` + línea.
fn echo_reply(rec: &Recorded, detected: Option<&str>) -> Reply {
    let q = rec.form().get("q").cloned().unwrap_or_default();
    let lines: Vec<&str> = q.split('\n').collect();
    let mut items = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let nl = if i + 1 < lines.len() { "\n" } else { "" };
        items.push(serde_json::json!([format!("<en>{line}{nl}"), line, null, null, 1]));
    }
    let mut top = vec![serde_json::Value::Array(items), serde_json::Value::Null];
    if let Some(d) = detected {
        top.push(serde_json::Value::from(d));
    }
    Reply::Respond(200, vec![], serde_json::Value::Array(top).to_string())
}

/// Como [`echo_reply`], pero Google recorta el espacio final de cada traducción (el original sí lo conserva).
fn trimming_reply(rec: &Recorded) -> Reply {
    let q = rec.form().get("q").cloned().unwrap_or_default();
    let items: Vec<serde_json::Value> = q
        .split('\n')
        .map(|line| serde_json::json!([format!("<en>{}", line.trim_end()), line, null, null, 1]))
        .collect();
    Reply::Respond(200, vec![], serde_json::json!([items, null]).to_string())
}

fn batch(src: Lang, tgt: Lang, auto: bool, segs: &[String]) -> SegmentBatch {
    SegmentBatch {
        src,
        tgt,
        segments: segs.to_vec(),
        auto_src: auto,
    }
}

fn engine_for(endpoint: &str, total: Duration) -> GtxEngine {
    GtxEngine::with_endpoint(endpoint, total).expect("endpoint loopback")
}

#[tokio::test]
async fn request_is_a_post_form_without_keys_or_cookies() {
    let srv = start(Arc::new(|r: &Recorded| echo_reply(r, None))).await;
    let eng = engine_for(&srv.endpoint, Duration::from_secs(5));
    let out = eng
        .translate(
            &batch(
                Lang::Es,
                Lang::En,
                false,
                &["Buenos días, el buque llega mañana.".into()],
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out, vec!["<en>Buenos días, el buque llega mañana.".to_string()]);

    let reqs = srv.requests.lock().unwrap().clone();
    assert_eq!(reqs.len(), 1);
    let r = &reqs[0];
    assert!(
        r.request_line.starts_with("POST /translate_a/single "),
        "{}",
        r.request_line
    );
    assert!(
        !r.request_line.contains('?'),
        "los parámetros van en el cuerpo, no en la URL"
    );
    assert_eq!(
        r.header("content-type"),
        Some("application/x-www-form-urlencoded;charset=utf-8")
    );
    for banned in ["authorization", "cookie", "x-api-key", "ocp-apim-subscription-key"] {
        assert!(r.header(banned).is_none(), "no debe enviar {banned}");
    }
    let ua = r.header("user-agent").unwrap_or_default();
    assert!(ua.starts_with("AgentCompanion/"), "User-Agent genérico de la app: {ua}");
    let f = r.form();
    assert_eq!(f.get("client").map(String::as_str), Some("gtx"));
    assert_eq!(f.get("dt").map(String::as_str), Some("t"));
    assert_eq!(f.get("ie").map(String::as_str), Some("UTF-8"));
    assert_eq!(f.get("oe").map(String::as_str), Some("UTF-8"));
    assert_eq!(f.get("sl").map(String::as_str), Some("es"));
    assert_eq!(f.get("tl").map(String::as_str), Some("en"));
    assert_eq!(
        f.get("q").map(String::as_str),
        Some("Buenos días, el buque llega mañana.")
    );
    assert!(!f.keys().any(|k| k.contains("key")), "ningún campo de clave");
}

#[tokio::test]
async fn auto_source_sends_sl_auto_and_reports_detected_language() {
    let srv = start(Arc::new(|r: &Recorded| echo_reply(r, Some("es")))).await;
    let eng = engine_for(&srv.endpoint, Duration::from_secs(5));
    let t = eng
        .translate_detailed(
            &batch(Lang::Es, Lang::En, true, &["Hola.".into()]),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(t.texts, vec!["<en>Hola.".to_string()]);
    assert_eq!(t.detected, Some(Lang::Es));
    let reqs = srv.requests.lock().unwrap().clone();
    assert_eq!(reqs[0].form().get("sl").map(String::as_str), Some("auto"));
}

#[tokio::test]
async fn long_texts_are_chunked_and_reassembled_line_by_line() {
    let srv = start(Arc::new(|r: &Recorded| echo_reply(r, None))).await;
    let eng = engine_for(&srv.endpoint, Duration::from_secs(5));
    // 40 oraciones de ~110 caracteres: ~4400 caracteres en total, varios trozos de como mucho 1500.
    let segs: Vec<String> = (0..40)
        .map(|i| format!("Oración número {i}: {}", "texto de prueba ".repeat(6)))
        .collect();
    let out = eng
        .translate(&batch(Lang::Es, Lang::En, false, &segs), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(out.len(), segs.len());
    for (o, s) in out.iter().zip(&segs) {
        assert_eq!(o, &format!("<en>{s}"));
    }
    let reqs = srv.requests.lock().unwrap().clone();
    assert!(reqs.len() >= 3, "debe partirse en varias peticiones: {}", reqs.len());
    for r in &reqs {
        let q = r.form().get("q").cloned().unwrap_or_default();
        assert!(
            q.chars().count() <= 1500,
            "trozo demasiado grande: {}",
            q.chars().count()
        );
    }
}

#[tokio::test]
async fn oversized_segment_is_split_and_joined_back() {
    let srv = start(Arc::new(|r: &Recorded| echo_reply(r, None))).await;
    let eng = engine_for(&srv.endpoint, Duration::from_secs(5));
    let long = "palabra larga ".repeat(300); // 4200 caracteres en un solo segmento
    let out = eng
        .translate(
            &batch(Lang::Es, Lang::En, false, std::slice::from_ref(&long)),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(out.len(), 1);
    // Cada trozo lleva su prefijo `<en>` y los trozos conservan el texto original en orden.
    let stripped = out[0].replace("<en>", "");
    assert_eq!(stripped, long);
    assert!(srv.requests.lock().unwrap().len() >= 3);
}

#[tokio::test]
async fn malformed_json_is_a_bad_response() {
    for body in [
        "no es json",
        "{\"error\":\"x\"}",
        "[\"solo texto\"]",
        "[[[\"t\"]]]",
        "[[[\"t\", null]]]",
    ] {
        let srv = start(Arc::new(move |_: &Recorded| {
            Reply::Respond(200, vec![], body.to_string())
        }))
        .await;
        let eng = engine_for(&srv.endpoint, Duration::from_secs(5));
        let r = eng
            .translate(
                &batch(Lang::Es, Lang::En, false, &["Hola.".into()]),
                CancellationToken::new(),
            )
            .await;
        assert!(matches!(r, Err(TranslateError::BadResponse(_))), "{body}: {r:?}");
    }
}

#[tokio::test]
async fn wrong_line_count_is_a_bad_response() {
    // Google devuelve una sola línea para dos segmentos: no se puede repartir → BadResponse.
    let srv = start(Arc::new(|_: &Recorded| {
        Reply::Respond(200, vec![], "[[[\"uno dos\",\"uno\\n dos\",null,null,1]]]".into())
    }))
    .await;
    let eng = engine_for(&srv.endpoint, Duration::from_secs(5));
    let r = eng
        .translate(
            &batch(Lang::Es, Lang::En, false, &["Uno.".into(), "Dos.".into()]),
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(r, Err(TranslateError::BadResponse(_))), "{r:?}");
}

#[tokio::test]
async fn http_status_mapping() {
    type Extra = Vec<(&'static str, String)>;
    type Check = fn(&TranslateError) -> bool;
    let cases: Vec<(u16, Extra, Check)> = vec![
        (429, vec![("Retry-After", "7".into())], |e| {
            *e == TranslateError::RateLimited { retry_after_s: Some(7) }
        }),
        (403, vec![], |e| *e == TranslateError::Blocked),
        (503, vec![], |e| matches!(e, TranslateError::Unavailable(_))),
        (500, vec![], |e| matches!(e, TranslateError::Unavailable(_))),
        (400, vec![], |e| matches!(e, TranslateError::BadResponse(_))),
    ];
    for (status, extra, ok) in cases {
        let srv = start(Arc::new(move |_: &Recorded| {
            Reply::Respond(status, extra.clone(), "{}".into())
        }))
        .await;
        let eng = engine_for(&srv.endpoint, Duration::from_secs(5));
        let r = eng
            .translate(
                &batch(Lang::Es, Lang::En, false, &["Hola.".into()]),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(ok(&r), "HTTP {status} → {r:?}");
    }
}

#[tokio::test]
async fn stalled_body_times_out_within_the_total_budget() {
    let srv = start(Arc::new(|_: &Recorded| Reply::StallAfterHeaders)).await;
    let eng = engine_for(&srv.endpoint, Duration::from_millis(300));
    let t = Instant::now();
    let r = eng
        .translate(
            &batch(Lang::Es, Lang::En, false, &["Hola.".into()]),
            CancellationToken::new(),
        )
        .await;
    assert_eq!(r.unwrap_err(), TranslateError::Timeout);
    assert!(
        t.elapsed() < Duration::from_secs(2),
        "NT-2: el cuerpo colgado no puede esperar indefinidamente"
    );
}

#[tokio::test]
async fn cancellation_stops_a_stalled_request() {
    let srv = start(Arc::new(|_: &Recorded| Reply::StallAfterHeaders)).await;
    let eng = Arc::new(engine_for(&srv.endpoint, Duration::from_secs(30)));
    let token = CancellationToken::new();
    let b = batch(Lang::Es, Lang::En, false, &["Hola.".into()]);
    let (eng2, tok2) = (eng.clone(), token.clone());
    let task = tokio::spawn(async move { eng2.translate(&b, tok2).await });
    tokio::time::sleep(Duration::from_millis(150)).await;
    token.cancel();
    let r = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("la cancelación debe terminar pronto")
        .unwrap();
    assert_eq!(r.unwrap_err(), TranslateError::Cancelled);
}

#[tokio::test]
async fn chain_falls_back_to_offline_when_gtx_stalls() {
    let srv = start(Arc::new(|_: &Recorded| Reply::StallAfterHeaders)).await;
    let gtx = engine_for(&srv.endpoint, Duration::from_millis(300));
    let offline = Arc::new(MockEngine::tagging(EngineId::Offline));
    let chain = EngineChain::new(offline)
        .with_primary(Some(Arc::new(gtx)))
        .with_online_timeout(Duration::from_millis(300))
        .with_max_online_timeout(Duration::from_millis(300));
    let t = Instant::now();
    let out = chain
        .translate(TranslateRequest {
            text: "Hola.".into(),
            src: "es".into(),
            tgt: "en".into(),
            generation: chain.next_generation(),
        })
        .await
        .unwrap();
    assert!(t.elapsed() < Duration::from_secs(2));
    assert_eq!(out.engine, EngineId::Offline);
    assert_eq!(out.fell_back_from, Some((EngineId::Gtx, TranslateError::Timeout)));
    assert!(
        out.warnings.iter().any(|w| w == "onlineFallback:gtx:timeout"),
        "{:?}",
        out.warnings
    );
    assert_eq!(out.text, "[en] Hola.");
}

#[tokio::test]
async fn chain_falls_back_when_the_port_is_dead() {
    // Puerto cerrado: se reserva y se suelta el listener.
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    };
    let gtx = engine_for(
        &format!("http://127.0.0.1:{port}/translate_a/single"),
        Duration::from_secs(2),
    );
    let chain = EngineChain::new(Arc::new(MockEngine::tagging(EngineId::Offline))).with_primary(Some(Arc::new(gtx)));
    let out = chain
        .translate(TranslateRequest {
            text: "Hola.".into(),
            src: "es".into(),
            tgt: "en".into(),
            generation: chain.next_generation(),
        })
        .await
        .unwrap();
    assert_eq!(out.engine, EngineId::Offline);
    assert!(
        matches!(out.fell_back_from, Some((EngineId::Gtx, _))),
        "{:?}",
        out.fell_back_from
    );
}

#[tokio::test]
async fn chain_uses_gtx_on_success() {
    let srv = start(Arc::new(|r: &Recorded| echo_reply(r, Some("es")))).await;
    let gtx = engine_for(&srv.endpoint, Duration::from_secs(5));
    let offline = Arc::new(MockEngine::tagging(EngineId::Offline));
    let chain = EngineChain::new(offline.clone()).with_primary(Some(Arc::new(gtx)));
    let out = chain
        .translate(TranslateRequest {
            text: "Hola.".into(),
            src: "auto".into(),
            tgt: "en".into(),
            generation: chain.next_generation(),
        })
        .await
        .unwrap();
    assert_eq!(out.engine, EngineId::Gtx);
    assert_eq!(out.text, "<en>Hola.");
    assert_eq!(out.fell_back_from, None);
    assert_eq!(offline.calls(), 0);
    assert_eq!(out.detected, Some(Lang::Es));
    assert_eq!(
        srv.requests.lock().unwrap()[0].form().get("sl").map(String::as_str),
        Some("auto")
    );
}

#[tokio::test]
async fn trimmed_translations_do_not_glue_pieces_of_one_segment() {
    // Un segmento de 4200 caracteres: se parte en trozos con espacio final y Google devuelve cada trozo sin
    // ese espacio. Las palabras no deben quedar pegadas al reensamblar.
    let srv = start(Arc::new(|r: &Recorded| trimming_reply(r))).await;
    let eng = engine_for(&srv.endpoint, Duration::from_secs(5));
    let long = "palabra larga ".repeat(300);
    let out = eng
        .translate(
            &batch(Lang::Es, Lang::En, false, std::slice::from_ref(&long)),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let stripped = out[0].replace("<en>", "");
    assert_eq!(stripped.split_whitespace().count(), 600, "{stripped:?}");
    assert!(
        stripped.split_whitespace().all(|w| w == "palabra" || w == "larga"),
        "palabras pegadas: {:?}",
        stripped.split_whitespace().find(|w| *w != "palabra" && *w != "larga")
    );
    assert!(srv.requests.lock().unwrap().len() >= 3);
}

#[tokio::test]
async fn empty_translation_of_real_text_falls_back_through_the_chain() {
    for body in ["[[],null,\"es\"]", "[[[\"\",\"Hola.\"]],null,\"es\"]"] {
        let srv = start(Arc::new(move |_: &Recorded| {
            Reply::Respond(200, vec![], body.to_string())
        }))
        .await;
        let gtx = engine_for(&srv.endpoint, Duration::from_secs(5));
        let chain =
            EngineChain::new(Arc::new(MockEngine::tagging(EngineId::Offline))).with_primary(Some(Arc::new(gtx)));
        let out = chain
            .translate(TranslateRequest {
                text: "Hola.".into(),
                src: "es".into(),
                tgt: "en".into(),
                generation: chain.next_generation(),
            })
            .await
            .unwrap();
        assert_eq!(out.engine, EngineId::Offline, "{body}");
        assert_eq!(out.text, "[en] Hola.", "{body}");
        assert!(
            matches!(
                out.fell_back_from,
                Some((EngineId::Gtx, TranslateError::BadResponse(_)))
            ),
            "{body}: {:?}",
            out.fell_back_from
        );
    }
}

#[tokio::test]
async fn parallel_groups_fit_in_the_round_budget() {
    // 4 grupos de 1 segmento, 200 ms de latencia por petición y 300 ms por petición: el presupuesto es
    // 2 rondas × 300 ms = 600 ms. En secuencia (4 × 200 ms = 800 ms) no cabrían.
    let srv = start(Arc::new(|r: &Recorded| {
        Reply::Slow(Duration::from_millis(200), Box::new(echo_reply(r, None)))
    }))
    .await;
    let eng = engine_for(&srv.endpoint, Duration::from_millis(300));
    let segs: Vec<String> = (0..4).map(|i| format!("Frase {i}: {}", "a".repeat(1400))).collect();
    let b = batch(Lang::Es, Lang::En, false, &segs);
    assert_eq!(eng.request_count(&b), 2);
    let t = Instant::now();
    let out = eng.translate(&b, CancellationToken::new()).await.unwrap();
    assert_eq!(out.len(), 4);
    for (o, s) in out.iter().zip(&segs) {
        assert_eq!(o, &format!("<en>{s}"));
    }
    assert_eq!(srv.requests.lock().unwrap().len(), 4);
    assert!(t.elapsed() < Duration::from_millis(790), "{:?}", t.elapsed());
}

#[tokio::test]
async fn oversized_body_is_a_bad_response() {
    let big = format!("[[[\"{}\",\"x\"]]]", "a".repeat(2 * 1024 * 1024));
    let srv = start(Arc::new(move |_: &Recorded| Reply::Respond(200, vec![], big.clone()))).await;
    let eng = engine_for(&srv.endpoint, Duration::from_secs(5));
    let r = eng
        .translate(
            &batch(Lang::Es, Lang::En, false, &["Hola.".into()]),
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(r, Err(TranslateError::BadResponse(_))), "{r:?}");
}
