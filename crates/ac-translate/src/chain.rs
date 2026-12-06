//! Cadena de motores: online opcional con timeout de extremo a extremo → offline, con *generation id*.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::engine::{SegmentBatch, TranslateEngine, Translation};
use crate::error::{EngineId, TranslateError};
use crate::lang::{Lang, resolve};
use crate::protect::{MaskMap, TermProtector, only_placeholders};
use crate::segment::{reassemble, segment};
use crate::warnings;

/// Timeout por defecto del motor online **por petición** (conexión + cabeceras + cuerpo). El presupuesto
/// total de una traducción es este valor por el número de peticiones que necesita el lote
/// ([`TranslateEngine::request_count`]), acotado por [`DEFAULT_MAX_ONLINE_TIMEOUT`].
pub const DEFAULT_ONLINE_TIMEOUT: Duration = Duration::from_secs(4);
/// Tope por defecto del presupuesto total del motor online (textos largos: varios lotes secuenciales).
pub const DEFAULT_MAX_ONLINE_TIMEOUT: Duration = Duration::from_secs(20);
/// Salvaguarda por defecto para el motor offline (el gestor de workers tiene su propio timeout).
pub const DEFAULT_OFFLINE_TIMEOUT: Duration = Duration::from_secs(120);
/// Tras un 429 o un 403 del motor online, la cadena no vuelve a llamarlo durante este tiempo (cada
/// traducción automática llamaría de nuevo y pagaría la espera antes de caer al offline).
pub const PRIMARY_COOLDOWN: Duration = Duration::from_secs(60);

/// Petición de traducción.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateRequest {
    pub text: String,
    /// `auto` | `es` | `en`.
    pub src: String,
    /// `es` | `en`.
    pub tgt: String,
    /// Número creciente; una generación más nueva cancela las anteriores y una **menor** que la última
    /// vista se rechaza con `Cancelled` sin llamar a ningún motor.
    ///
    /// La marca de agua vive en la [`EngineChain`] (larga vida), no en el llamador: un contador de la UI
    /// que se reinicia (recarga del webview, ventana recreada) o dos ventanas con contadores propios se
    /// rechazarían. Pida el número a [`EngineChain::next_generation`] (monótono para toda la vida de la
    /// cadena) en lugar de llevar un contador propio.
    pub generation: u64,
}

/// Resultado de una traducción.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateOutcome {
    pub text: String,
    pub src: Lang,
    pub tgt: Lang,
    pub detected: Option<Lang>,
    /// Motor que produjo el texto.
    pub engine: EngineId,
    /// Motor online que falló antes de caer al offline, con su error.
    pub fell_back_from: Option<(EngineId, TranslateError)>,
    /// Códigos de aviso (ver [`crate::warnings`]).
    pub warnings: Vec<String>,
    pub generation: u64,
    pub elapsed_ms: u64,
}

struct InFlight {
    generation: u64,
    /// Último número entregado por [`EngineChain::next_generation`].
    issued: u64,
    token: CancellationToken,
    /// La cadena se retiró ([`EngineChain::retire`]): toda petición nueva devuelve `Cancelled`.
    retired: bool,
}

/// Cadena online → offline. Segura para compartir entre tareas (`Arc<EngineChain>`).
pub struct EngineChain {
    primary: Option<Arc<dyn TranslateEngine>>,
    offline: Arc<dyn TranslateEngine>,
    online_timeout: Duration,
    max_online_timeout: Duration,
    offline_timeout: Duration,
    protector: TermProtector,
    state: Mutex<InFlight>,
    /// Hasta cuándo se omite el motor online tras un 429/403 (ver [`PRIMARY_COOLDOWN`]).
    primary_cooldown_until: Mutex<Option<Instant>>,
}

impl std::fmt::Debug for EngineChain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineChain")
            .field("primary", &self.primary.as_ref().map(|p| p.id()))
            .field("offline", &self.offline.id())
            .field("online_timeout", &self.online_timeout)
            .finish_non_exhaustive()
    }
}

impl EngineChain {
    /// Solo offline (configuración por defecto).
    pub fn new(offline: Arc<dyn TranslateEngine>) -> Self {
        Self {
            primary: None,
            offline,
            online_timeout: DEFAULT_ONLINE_TIMEOUT,
            max_online_timeout: DEFAULT_MAX_ONLINE_TIMEOUT,
            offline_timeout: DEFAULT_OFFLINE_TIMEOUT,
            protector: TermProtector::default(),
            state: Mutex::new(InFlight {
                generation: 0,
                issued: 0,
                token: CancellationToken::new(),
                retired: false,
            }),
            primary_cooldown_until: Mutex::new(None),
        }
    }

    /// `true` mientras dura el enfriamiento del motor online tras un 429/403.
    fn primary_cooling_down(&self) -> bool {
        let until = self.primary_cooldown_until.lock().unwrap_or_else(|e| e.into_inner());
        until.is_some_and(|t| Instant::now() < t)
    }

    fn start_primary_cooldown(&self) {
        let mut until = self.primary_cooldown_until.lock().unwrap_or_else(|e| e.into_inner());
        *until = Some(Instant::now() + PRIMARY_COOLDOWN);
    }

    /// Motor online opcional (`None` = solo offline).
    pub fn with_primary(mut self, primary: Option<Arc<dyn TranslateEngine>>) -> Self {
        self.primary = primary;
        self
    }

    /// Timeout del motor online por petición (ver [`DEFAULT_ONLINE_TIMEOUT`]).
    pub fn with_online_timeout(mut self, d: Duration) -> Self {
        self.online_timeout = d;
        self
    }

    /// Tope del presupuesto total del motor online (ver [`DEFAULT_MAX_ONLINE_TIMEOUT`]).
    pub fn with_max_online_timeout(mut self, d: Duration) -> Self {
        self.max_online_timeout = d;
        self
    }

    /// Presupuesto total del motor online para `requests` peticiones secuenciales: `online_timeout` por
    /// petición, sin bajar de `online_timeout` ni pasar del tope. Siempre finito (NT-2).
    pub fn online_budget(&self, requests: usize) -> Duration {
        let n = u32::try_from(requests.max(1)).unwrap_or(u32::MAX);
        self.online_timeout
            .saturating_mul(n)
            .min(self.max_online_timeout.max(self.online_timeout))
    }

    pub fn with_offline_timeout(mut self, d: Duration) -> Self {
        self.offline_timeout = d;
        self
    }

    pub fn with_protector(mut self, protector: TermProtector) -> Self {
        self.protector = protector;
        self
    }

    pub fn primary_id(&self) -> Option<EngineId> {
        self.primary.as_ref().map(|p| p.id())
    }

    /// Reserva el siguiente número de generación: siempre mayor que cualquier generación ya vista o
    /// entregada por esta cadena, así que sirve aunque el llamador se reinicie o haya varios llamadores.
    /// Lo normal es que la UI lo pida (comando) justo antes de cada `translate`.
    pub fn next_generation(&self) -> u64 {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.issued = st.issued.max(st.generation).saturating_add(1);
        st.issued
    }

    /// Cancela la petición en vuelo (si la hay); su resultado nunca se entrega. Llámelo también sobre la
    /// cadena **vieja** cuando se reconstruya por un cambio de configuración, para que una respuesta
    /// tardía de la configuración anterior no se entregue.
    pub fn cancel_in_flight(&self) {
        if let Ok(st) = self.state.lock() {
            st.token.cancel();
        }
    }

    /// Retira la cadena (al sustituirla por otra con una configuración nueva): cancela la petición en vuelo
    /// y hace que **toda** petición posterior devuelva [`TranslateError::Cancelled`] sin llamar a ningún
    /// motor. Así, una petición que obtuvo esta cadena justo antes del cambio no llega al motor online
    /// después de que el usuario lo desactivara o borrara su clave; el llamador reintenta con la nueva.
    pub fn retire(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.retired = true;
        st.token.cancel();
    }

    /// `true` si se llamó a [`Self::retire`].
    pub fn is_retired(&self) -> bool {
        self.state.lock().map(|st| st.retired).unwrap_or(true)
    }

    /// Registra la generación: cancela la anterior o rechaza esta si ya es obsoleta.
    fn begin(&self, generation: u64) -> Result<CancellationToken, TranslateError> {
        let mut st = self
            .state
            .lock()
            .map_err(|_| TranslateError::Internal("estado de la cadena envenenado".into()))?;
        if st.retired || generation < st.generation {
            return Err(TranslateError::Cancelled);
        }
        st.token.cancel();
        st.generation = generation;
        st.token = CancellationToken::new();
        Ok(st.token.clone())
    }

    fn is_current(&self, generation: u64, token: &CancellationToken) -> bool {
        !token.is_cancelled() && self.state.lock().map(|st| st.generation == generation).unwrap_or(false)
    }

    /// Traduce `req`. Nunca hace panic: todo fallo se devuelve como [`TranslateError`].
    ///
    /// - Con motor online: se intenta con un timeout **total** (`online_timeout`); ante cualquier error
    ///   (sin red, timeout, 429, 403, 5xx, respuesta inválida…) se cae al offline. Tras un 429/403 el motor
    ///   online se omite durante [`PRIMARY_COOLDOWN`].
    /// - Si llega una generación más nueva (o se llama a [`Self::cancel_in_flight`]), esta devuelve
    ///   [`TranslateError::Cancelled`] y su resultado no se entrega nunca.
    pub async fn translate(&self, req: TranslateRequest) -> Result<TranslateOutcome, TranslateError> {
        let started = Instant::now();
        let token = self.begin(req.generation)?;
        let res = resolve(&req.src, &req.tgt, &req.text);

        let segments = segment(&req.text);
        // Enmascara cada segmento traducible; los que quedan solo con marcadores no se envían.
        let mut maps: Vec<MaskMap> = Vec::new();
        let mut to_send: Vec<String> = Vec::new();
        let mut send_index: Vec<Option<usize>> = Vec::new(); // por segmento traducible
        for s in segments.iter().filter(|s| s.translate) {
            let (masked, map) = self.protector.mask(&s.body);
            if only_placeholders(&masked) {
                send_index.push(None);
            } else {
                send_index.push(Some(to_send.len()));
                to_send.push(masked);
            }
            maps.push(map);
        }

        let mut warnings_out: Vec<String> = Vec::new();
        let mut fell_back_from = None;
        let mut engine = self.primary.as_ref().map(|p| p.id()).unwrap_or(self.offline.id());

        let mut engine_detected = None;
        let translated: Vec<String> = if to_send.is_empty() {
            Vec::new()
        } else {
            let batch = SegmentBatch {
                src: res.src,
                tgt: res.tgt,
                segments: to_send,
                auto_src: req.src == "auto",
            };
            let mut online_result = None;
            if let Some(primary) = &self.primary {
                if self.primary_cooling_down() {
                    // Tras un 429/403 reciente no se vuelve a llamar: se usa el offline directamente.
                    warnings_out.push(format!("{}:{}:rateLimited", warnings::ONLINE_FALLBACK, primary.id()));
                    fell_back_from = Some((primary.id(), TranslateError::RateLimited { retry_after_s: None }));
                } else {
                    let budget = self.online_budget(primary.request_count(&batch));
                    match self.run_detailed(primary.as_ref(), &batch, &token, budget).await {
                        Ok(v) => {
                            engine_detected = v.detected;
                            online_result = Some(v.texts);
                        }
                        Err(TranslateError::Cancelled) if token.is_cancelled() => {
                            return Err(TranslateError::Cancelled);
                        }
                        Err(e) => {
                            tracing::warn!(engine = %primary.id(), error = e.code(), "motor online falló; se usa el offline");
                            if matches!(e, TranslateError::RateLimited { .. } | TranslateError::Blocked) {
                                self.start_primary_cooldown();
                            }
                            warnings_out.push(format!("{}:{}:{}", warnings::ONLINE_FALLBACK, primary.id(), e.code()));
                            fell_back_from = Some((primary.id(), e));
                        }
                    }
                }
            }
            match online_result {
                Some(v) => v,
                None => {
                    engine = self.offline.id();
                    self.run_offline(&batch, &token).await?
                }
            }
        };

        if !self.is_current(req.generation, &token) {
            return Err(TranslateError::Cancelled);
        }

        // Restaura términos y reensambla.
        let mut lost = 0usize;
        let mut finals: Vec<String> = Vec::with_capacity(maps.len());
        let tr_segments: Vec<&crate::segment::Segment> = segments.iter().filter(|s| s.translate).collect();
        for ((seg, map), idx) in tr_segments.iter().zip(&maps).zip(&send_index) {
            match idx {
                None => finals.push(seg.body.clone()),
                Some(i) => {
                    let t = translated.get(*i).cloned().unwrap_or_else(|| seg.body.clone());
                    let u = map.unmask(&t);
                    lost += u.lost.len();
                    finals.push(u.text);
                }
            }
        }
        if lost > 0 {
            warnings_out.push(format!("{}:{lost}", warnings::PLACEHOLDER_LOST));
        }
        let text = reassemble(&segments, &finals);

        Ok(TranslateOutcome {
            text,
            src: res.src,
            tgt: res.tgt,
            detected: res.detected.or(engine_detected),
            engine,
            fell_back_from,
            warnings: warnings_out,
            generation: req.generation,
            elapsed_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        })
    }

    /// Motor offline. `Cancelled` solo se devuelve si **esta** generación se canceló: el worker `mt` es un
    /// proceso serie compartido y puede abortar una petición por motivos ajenos (otra generación que
    /// canceló la suya matando el proceso, el timeout de otra petición…). En ese caso se reintenta una vez
    /// y, si vuelve a pasar, se informa como `Unavailable` (reintentable) para que la UI no lo descarte
    /// como obsoleto y se quede «traduciendo» (NT-2/NT-3).
    async fn run_offline(
        &self,
        batch: &SegmentBatch,
        token: &CancellationToken,
    ) -> Result<Vec<String>, TranslateError> {
        let mut attempt = 0u8;
        loop {
            match self
                .run(self.offline.as_ref(), batch, token, self.offline_timeout)
                .await
            {
                Err(TranslateError::Cancelled) if token.is_cancelled() => return Err(TranslateError::Cancelled),
                Err(TranslateError::Cancelled) if attempt == 0 => {
                    tracing::info!("el motor offline abortó una petición vigente; se reintenta una vez");
                    attempt += 1;
                }
                Err(TranslateError::Cancelled) => {
                    return Err(TranslateError::Unavailable(
                        "el motor offline abortó la petición (no la canceló esta traducción)".into(),
                    ));
                }
                other => return other,
            }
        }
    }

    /// Ejecuta un motor con timeout total y cancelación; valida el número de traducciones.
    async fn run(
        &self,
        engine: &dyn TranslateEngine,
        batch: &SegmentBatch,
        token: &CancellationToken,
        timeout: Duration,
    ) -> Result<Vec<String>, TranslateError> {
        self.run_detailed(engine, batch, token, timeout).await.map(|t| t.texts)
    }

    /// Como [`Self::run`], conservando el idioma detectado por el motor.
    async fn run_detailed(
        &self,
        engine: &dyn TranslateEngine,
        batch: &SegmentBatch,
        token: &CancellationToken,
        timeout: Duration,
    ) -> Result<Translation, TranslateError> {
        let child = token.child_token();
        let fut = engine.translate_detailed(batch, child.clone());
        let r = tokio::select! {
            biased;
            _ = token.cancelled() => Err(TranslateError::Cancelled),
            r = tokio::time::timeout(timeout, fut) => match r {
                Ok(r) => r,
                Err(_) => Err(TranslateError::Timeout),
            },
        };
        // Avisa a motores que hayan lanzado trabajo propio (p. ej. el worker) de que ya no interesa.
        if r.is_err() {
            child.cancel();
        }
        let v = r?;
        if v.texts.len() != batch.segments.len() {
            return Err(TranslateError::BadResponse(format!(
                "{} traducciones para {} segmentos",
                v.texts.len(),
                batch.segments.len()
            )));
        }
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::MockEngine;

    fn req(text: &str, generation: u64) -> TranslateRequest {
        TranslateRequest {
            text: text.into(),
            src: "es".into(),
            tgt: "en".into(),
            generation,
        }
    }

    fn offline() -> Arc<MockEngine> {
        Arc::new(MockEngine::tagging(EngineId::Offline))
    }

    #[tokio::test]
    async fn offline_only_preserves_structure_and_terms() {
        let chain = EngineChain::new(offline());
        let out = chain
            .translate(req("  - Hola mundo.  Llega el MV NORDIC SEA.\n\n12:00\nCOCTG\n", 1))
            .await
            .unwrap();
        assert_eq!(
            out.text,
            "  - [en] Hola mundo.  [en] Llega el MV NORDIC SEA.\n\n12:00\nCOCTG\n"
        );
        assert_eq!(out.engine, EngineId::Offline);
        assert_eq!(out.fell_back_from, None);
        assert!(out.warnings.is_empty());
        assert_eq!((out.src, out.tgt), (Lang::Es, Lang::En));
    }

    #[tokio::test]
    async fn online_success_is_used() {
        let off = offline();
        let chain = EngineChain::new(off.clone()).with_primary(Some(Arc::new(MockEngine::tagging(EngineId::Deepl))));
        let out = chain.translate(req("Hola.", 1)).await.unwrap();
        assert_eq!(out.engine, EngineId::Deepl);
        assert_eq!(off.calls(), 0);
    }

    #[tokio::test]
    async fn online_timeout_falls_back() {
        let slow = MockEngine::tagging(EngineId::Deepl).delayed(Duration::from_secs(30));
        let chain = EngineChain::new(offline())
            .with_primary(Some(Arc::new(slow)))
            .with_online_timeout(Duration::from_millis(100));
        let t = Instant::now();
        let out = chain.translate(req("Hola.", 1)).await.unwrap();
        assert!(t.elapsed() < Duration::from_secs(2));
        assert_eq!(out.engine, EngineId::Offline);
        assert_eq!(out.fell_back_from, Some((EngineId::Deepl, TranslateError::Timeout)));
        assert_eq!(out.text, "[en] Hola.");
    }

    /// Un texto largo son varios lotes secuenciales: el presupuesto online escala con ellos (acotado), así
    /// que un servicio sano no cae al offline solo por la longitud.
    #[tokio::test]
    async fn online_budget_scales_with_request_count() {
        let chain = EngineChain::new(offline())
            .with_online_timeout(Duration::from_millis(100))
            .with_max_online_timeout(Duration::from_millis(500));
        assert_eq!(chain.online_budget(0), Duration::from_millis(100));
        assert_eq!(chain.online_budget(1), Duration::from_millis(100));
        assert_eq!(chain.online_budget(3), Duration::from_millis(300));
        assert_eq!(chain.online_budget(1000), Duration::from_millis(500));
        assert_eq!(
            EngineChain::new(offline()).online_budget(usize::MAX),
            DEFAULT_MAX_ONLINE_TIMEOUT
        );

        // 4 peticiones de 60 ms (240 ms) > 100 ms por petición, pero dentro de 4 × 100 ms: se usa el online.
        let multi = MockEngine::tagging(EngineId::Deepl)
            .delayed(Duration::from_millis(60))
            .with_requests(4);
        let chain = EngineChain::new(offline())
            .with_primary(Some(Arc::new(multi)))
            .with_online_timeout(Duration::from_millis(100))
            .with_max_online_timeout(Duration::from_secs(2));
        let out = chain.translate(req("Hola.", 1)).await.unwrap();
        assert_eq!(out.engine, EngineId::Deepl);
        assert_eq!(out.fell_back_from, None);

        // El tope sigue mandando: un servicio colgado cae al offline dentro del tope.
        let hung = MockEngine::tagging(EngineId::Deepl)
            .delayed(Duration::from_secs(30))
            .with_requests(50);
        let chain = EngineChain::new(offline())
            .with_primary(Some(Arc::new(hung)))
            .with_online_timeout(Duration::from_millis(100))
            .with_max_online_timeout(Duration::from_millis(300));
        let t = Instant::now();
        let out = chain.translate(req("Hola.", 1)).await.unwrap();
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert_eq!(out.fell_back_from, Some((EngineId::Deepl, TranslateError::Timeout)));
    }

    /// Una cadena retirada (sustituida por otra configuración) no deja pasar peticiones nuevas a ningún
    /// motor, aunque el llamador la obtuviera antes del cambio.
    #[tokio::test]
    async fn retired_chain_rejects_new_requests_without_calling_engines() {
        let off = offline();
        let online = Arc::new(MockEngine::tagging(EngineId::Deepl));
        let chain = EngineChain::new(off.clone()).with_primary(Some(online.clone()));
        let g = chain.next_generation();
        chain.retire();
        assert!(chain.is_retired());
        assert_eq!(
            chain.translate(req("Hola.", g)).await.unwrap_err(),
            TranslateError::Cancelled
        );
        let g2 = chain.next_generation();
        assert_eq!(
            chain.translate(req("Hola.", g2)).await.unwrap_err(),
            TranslateError::Cancelled
        );
        assert_eq!(online.calls(), 0, "el motor online no debe recibir el texto");
        assert_eq!(off.calls(), 0);

        // Y la petición que ya estaba en vuelo se cancela.
        let slow = Arc::new(MockEngine::tagging(EngineId::Deepl).delayed(Duration::from_secs(10)));
        let chain = Arc::new(EngineChain::new(offline()).with_primary(Some(slow)));
        let c1 = chain.clone();
        let h = tokio::spawn(async move { c1.translate(req("Hola.", 1)).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        chain.retire();
        let r = tokio::time::timeout(Duration::from_secs(2), h).await.unwrap().unwrap();
        assert_eq!(r.unwrap_err(), TranslateError::Cancelled);
    }

    /// Tras un 429 el motor online no se vuelve a llamar durante el enfriamiento; el offline responde al
    /// instante y la UI recibe el aviso. Un error ajeno (timeout) no enfría.
    #[tokio::test]
    async fn rate_limit_cools_down_the_primary_engine() {
        let limited = Arc::new(MockEngine::failing(
            EngineId::Gtx,
            TranslateError::RateLimited { retry_after_s: Some(5) },
        ));
        let chain = EngineChain::new(offline()).with_primary(Some(limited.clone()));
        let first = chain.translate(req("Hola.", 1)).await.unwrap();
        assert_eq!(first.engine, EngineId::Offline);
        assert_eq!(limited.calls(), 1);
        assert_eq!(first.warnings, vec!["onlineFallback:gtx:rateLimited".to_string()]);

        let second = chain.translate(req("Hola.", 2)).await.unwrap();
        assert_eq!(second.engine, EngineId::Offline);
        assert_eq!(limited.calls(), 1, "durante el enfriamiento no se llama a Google");
        assert_eq!(second.warnings, vec!["onlineFallback:gtx:rateLimited".to_string()]);
        assert!(matches!(
            second.fell_back_from,
            Some((EngineId::Gtx, TranslateError::RateLimited { .. }))
        ));
    }

    #[tokio::test]
    async fn auth_error_falls_back_without_key_warning() {
        let chain = EngineChain::new(offline()).with_primary(Some(Arc::new(MockEngine::failing(
            EngineId::Azure,
            TranslateError::Auth,
        ))));
        let out = chain.translate(req("Hola.", 1)).await.unwrap();
        assert_eq!(out.engine, EngineId::Offline);
        assert_eq!(out.warnings, vec!["onlineFallback:azure:auth".to_string()]);
        assert_eq!(out.fell_back_from, Some((EngineId::Azure, TranslateError::Auth)));
    }

    #[tokio::test]
    async fn wrong_count_is_bad_response_and_falls_back() {
        let bad = MockEngine::with_fn(EngineId::Deepl, |_| Ok(vec![]));
        let chain = EngineChain::new(offline()).with_primary(Some(Arc::new(bad)));
        let out = chain.translate(req("Hola.", 1)).await.unwrap();
        assert!(matches!(
            out.fell_back_from,
            Some((EngineId::Deepl, TranslateError::BadResponse(_)))
        ));
    }

    #[tokio::test]
    async fn offline_error_is_returned_typed() {
        let chain = EngineChain::new(Arc::new(MockEngine::failing(
            EngineId::Offline,
            TranslateError::Unavailable("worker ausente".into()),
        )));
        let e = chain.translate(req("Hola.", 1)).await.unwrap_err();
        assert_eq!(e, TranslateError::Unavailable("worker ausente".into()));
    }

    #[tokio::test]
    async fn next_generation_is_monotonic_across_restarted_callers() {
        let chain = EngineChain::new(offline());
        // Un llamador llegó a la generación 57 con su propio contador...
        chain.translate(req("Hola.", 57)).await.unwrap();
        // ...y tras recargar la ventana pide números a la cadena: nunca se rechazan.
        let g1 = chain.next_generation();
        assert!(g1 > 57);
        assert_eq!(chain.translate(req("Hola.", g1)).await.unwrap().generation, g1);
        // Dos llamadores que reservan antes de traducir reciben números distintos y crecientes.
        let a = chain.next_generation();
        let b = chain.next_generation();
        assert!(b > a && a > g1);
        assert_eq!(chain.translate(req("Hola.", b)).await.unwrap().generation, b);
        // El más viejo (a < b) ya es obsoleto: se rechaza, como cualquier generación superada.
        assert_eq!(
            chain.translate(req("Hola.", a)).await.unwrap_err(),
            TranslateError::Cancelled
        );
    }

    /// El worker `mt` es serie y compartido: cancelar la generación N puede abortar la petición de N+1
    /// (p. ej. matando el proceso). N+1 no debe recibir `Cancelled` (la UI lo descartaría como obsoleto
    /// y se quedaría «traduciendo»): se reintenta una vez y, si persiste, `Unavailable`.
    #[tokio::test]
    async fn foreign_offline_cancel_is_retried_not_reported_as_stale() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        let flaky = MockEngine::with_fn(EngineId::Offline, move |b| {
            if n2.fetch_add(1, Ordering::SeqCst) == 0 {
                Err(TranslateError::Cancelled)
            } else {
                Ok(b.segments.iter().map(|s| format!("[en] {s}")).collect())
            }
        });
        let chain = EngineChain::new(Arc::new(flaky));
        let out = chain.translate(req("Hola.", 1)).await.unwrap();
        assert_eq!(out.text, "[en] Hola.");
        assert_eq!(n.load(Ordering::SeqCst), 2);

        let always = MockEngine::failing(EngineId::Offline, TranslateError::Cancelled);
        let chain = EngineChain::new(Arc::new(always));
        let e = chain.translate(req("Hola.", 1)).await.unwrap_err();
        assert!(matches!(e, TranslateError::Unavailable(_)), "{e:?}");

        // Con motor online: un `Cancelled` ajeno del online cae al offline en vez de abortar.
        let chain = EngineChain::new(offline()).with_primary(Some(Arc::new(MockEngine::failing(
            EngineId::Deepl,
            TranslateError::Cancelled,
        ))));
        let out = chain.translate(req("Hola.", 1)).await.unwrap();
        assert_eq!(out.engine, EngineId::Offline);
    }

    #[tokio::test]
    async fn newer_generation_cancels_older() {
        let slow = Arc::new(MockEngine::tagging(EngineId::Offline).delayed(Duration::from_millis(300)));
        let chain = Arc::new(EngineChain::new(slow.clone()));
        let c1 = chain.clone();
        let old = tokio::spawn(async move { c1.translate(req("Primero.", 1)).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let new = chain.translate(req("Segundo.", 2)).await.unwrap();
        assert_eq!(new.generation, 2);
        assert_eq!(new.text, "[en] Segundo.");
        assert_eq!(old.await.unwrap().unwrap_err(), TranslateError::Cancelled);
        // Una generación obsoleta que llega tarde se rechaza sin llamar al motor.
        let calls = slow.calls();
        assert_eq!(
            chain.translate(req("Viejo.", 1)).await.unwrap_err(),
            TranslateError::Cancelled
        );
        assert_eq!(slow.calls(), calls);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stale_result_is_never_delivered_even_if_engine_ignores_cancel() {
        // Motor que ignora la cancelación: termina igualmente, pero la cadena descarta el resultado.
        struct Stubborn;
        #[async_trait::async_trait]
        impl TranslateEngine for Stubborn {
            fn id(&self) -> EngineId {
                EngineId::Offline
            }
            async fn translate(&self, b: &SegmentBatch, _c: CancellationToken) -> Result<Vec<String>, TranslateError> {
                std::thread::sleep(Duration::from_millis(150)); // bloquea sin mirar el token
                Ok(b.segments.clone())
            }
        }
        let chain = Arc::new(EngineChain::new(Arc::new(Stubborn)));
        let c1 = chain.clone();
        let old = tokio::spawn(async move { c1.translate(req("Primero.", 1)).await });
        tokio::time::sleep(Duration::from_millis(30)).await;
        chain.cancel_in_flight();
        assert_eq!(old.await.unwrap().unwrap_err(), TranslateError::Cancelled);
    }

    #[tokio::test]
    async fn cancel_in_flight() {
        let chain = Arc::new(EngineChain::new(Arc::new(
            MockEngine::tagging(EngineId::Offline).delayed(Duration::from_secs(10)),
        )));
        let c1 = chain.clone();
        let h = tokio::spawn(async move { c1.translate(req("Hola.", 5)).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        chain.cancel_in_flight();
        let r = tokio::time::timeout(Duration::from_secs(2), h).await.unwrap().unwrap();
        assert_eq!(r.unwrap_err(), TranslateError::Cancelled);
    }

    #[tokio::test]
    async fn lost_placeholder_warns() {
        // El motor "pierde" los marcadores.
        let eng = MockEngine::with_fn(EngineId::Offline, |b| {
            Ok(b.segments.iter().map(|s| s.replace("<0>", "")).collect())
        });
        let chain = EngineChain::new(Arc::new(eng));
        let out = chain.translate(req("Favor enviar el NOR firmado.", 1)).await.unwrap();
        assert!(out.text.contains("NOR"));
        assert_eq!(out.warnings, vec!["placeholderLost:1".to_string()]);
    }

    #[tokio::test]
    async fn auto_swap() {
        let chain = EngineChain::new(offline());
        let out = chain
            .translate(TranslateRequest {
                text: "The vessel arrived at the port this morning.".into(),
                src: "auto".into(),
                tgt: "en".into(),
                generation: 1,
            })
            .await
            .unwrap();
        assert_eq!((out.src, out.tgt, out.detected), (Lang::En, Lang::Es, Some(Lang::En)));
        assert!(out.text.starts_with("[es] "));
    }

    #[tokio::test]
    async fn nothing_to_translate_skips_engines() {
        let off = offline();
        let chain = EngineChain::new(off.clone());
        let out = chain
            .translate(req("12:00\n\nhttps://example.com\nCOCTG", 1))
            .await
            .unwrap();
        assert_eq!(out.text, "12:00\n\nhttps://example.com\nCOCTG");
        assert_eq!(off.calls(), 0);
    }
}
