//! Prueba de humo MANUAL contra Google (una sola petición real). Está marcada `#[ignore]`: `cargo test`
//! nunca la ejecuta. Para lanzarla a mano:
//! `cargo test -p ac-translate --test gtx_smoke -- --ignored --nocapture`

use ac_translate::online::GtxEngine;
use ac_translate::{Lang, SegmentBatch, TranslateEngine};
use tokio_util::sync::CancellationToken;

#[tokio::test]
#[ignore = "petición real a Google: solo manual"]
async fn one_real_short_sentence_es_to_en() {
    let eng = GtxEngine::new().expect("motor gtx");
    let batch = SegmentBatch {
        src: Lang::Es,
        tgt: Lang::En,
        segments: vec!["Buenos días, el buque llega mañana.".into()],
        auto_src: false,
    };
    let out = eng
        .translate_detailed(&batch, CancellationToken::new())
        .await
        .expect("respuesta de Google");
    println!("gtx ES->EN: {:?} (detectado: {:?})", out.texts, out.detected);
    assert_eq!(out.texts.len(), 1);
    assert!(!out.texts[0].trim().is_empty());
}
