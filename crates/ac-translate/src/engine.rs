//! Trait de motor de traducción y motor simulado para pruebas.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::error::{EngineId, TranslateError};
use crate::lang::Lang;

/// Lote de segmentos (ya enmascarados) a traducir en una sola llamada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentBatch {
    pub src: Lang,
    pub tgt: Lang,
    pub segments: Vec<String>,
    /// El usuario eligió origen `auto`: los motores que detectan el idioma (gtx) lo hacen ellos mismos
    /// (`sl=auto`) en lugar de recibir el origen ya resuelto por la detección local.
    pub auto_src: bool,
}

/// Resultado de un motor: una traducción por segmento y, si la respuesta la trae, el idioma detectado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Translation {
    pub texts: Vec<String>,
    pub detected: Option<Lang>,
}

/// Motor de traducción. Debe devolver exactamente una traducción por segmento, en el mismo orden.
///
/// El motor **offline** lo implementa la app de escritorio sobre el gestor de workers (`ac-worker --role mt`);
/// los online ([`crate::online::DeepLEngine`], [`crate::online::AzureEngine`]) viven en este crate.
/// Las implementaciones deben terminar pronto cuando `cancel` se dispara (la cadena además descarta el
/// futuro al expirar el timeout o al llegar una generación más nueva).
///
/// Si el motor usa un recurso **compartido** entre generaciones (el worker `mt` es un proceso serie), al
/// dispararse `cancel` no debe abortar el trabajo de otras peticiones: use la cancelación acotada
/// `WorkerHandle::request_until` (solo mata el proceso si la petición cancelada es la única en curso), no
/// `cancel_all`. `TranslateError::Cancelled` se reserva para cuando `cancel` se disparó; un aborto ajeno
/// debe devolverse como `Unavailable` (la cadena, de todos modos, reintenta una vez y nunca entrega
/// `Cancelled` a una generación vigente).
#[async_trait]
pub trait TranslateEngine: Send + Sync {
    fn id(&self) -> EngineId;

    /// Peticiones (secuenciales) que necesitará `req`. La cadena escala con esto el timeout total del motor
    /// online (un texto largo son varios lotes de DeepL/Azure, cada uno con su latencia).
    fn request_count(&self, _req: &SegmentBatch) -> usize {
        1
    }

    async fn translate(&self, req: &SegmentBatch, cancel: CancellationToken) -> Result<Vec<String>, TranslateError>;

    /// Como [`Self::translate`], con el idioma detectado si el motor lo informa. Por defecto, sin detección.
    async fn translate_detailed(
        &self,
        req: &SegmentBatch,
        cancel: CancellationToken,
    ) -> Result<Translation, TranslateError> {
        let texts = self.translate(req, cancel).await?;
        Ok(Translation { texts, detected: None })
    }
}

type MockFn = dyn Fn(&SegmentBatch) -> Result<Vec<String>, TranslateError> + Send + Sync;

/// Motor simulado: aplica una función a cada lote tras un retardo opcional (cancelable).
#[derive(Clone)]
pub struct MockEngine {
    id: EngineId,
    delay: Duration,
    /// Peticiones simuladas por lote ([`TranslateEngine::request_count`]); el retardo se aplica a cada una.
    requests: usize,
    f: Arc<MockFn>,
    calls: Arc<AtomicUsize>,
}

impl std::fmt::Debug for MockEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockEngine")
            .field("id", &self.id)
            .field("delay", &self.delay)
            .finish_non_exhaustive()
    }
}

impl MockEngine {
    /// Traduce cada segmento como `"[<tgt>] <segmento>"` (conserva los marcadores).
    pub fn tagging(id: EngineId) -> Self {
        Self::with_fn(id, |b| {
            Ok(b.segments.iter().map(|s| format!("[{}] {s}", b.tgt.code())).collect())
        })
    }

    /// Siempre falla con `err`.
    pub fn failing(id: EngineId, err: TranslateError) -> Self {
        Self::with_fn(id, move |_| Err(err.clone()))
    }

    pub fn with_fn<F>(id: EngineId, f: F) -> Self
    where
        F: Fn(&SegmentBatch) -> Result<Vec<String>, TranslateError> + Send + Sync + 'static,
    {
        Self {
            id,
            delay: Duration::ZERO,
            requests: 1,
            f: Arc::new(f),
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn delayed(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Simula un motor que parte cada lote en `n` peticiones secuenciales (cada una con el retardo).
    pub fn with_requests(mut self, n: usize) -> Self {
        self.requests = n.max(1);
        self
    }

    /// Número de llamadas a `translate` (incluidas las canceladas).
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl TranslateEngine for MockEngine {
    fn id(&self) -> EngineId {
        self.id
    }

    fn request_count(&self, _req: &SegmentBatch) -> usize {
        self.requests
    }

    async fn translate(&self, req: &SegmentBatch, cancel: CancellationToken) -> Result<Vec<String>, TranslateError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if !self.delay.is_zero() {
            for _ in 0..self.requests {
                tokio::select! {
                    _ = cancel.cancelled() => return Err(TranslateError::Cancelled),
                    _ = tokio::time::sleep(self.delay) => {}
                }
            }
        }
        (self.f)(req)
    }
}
