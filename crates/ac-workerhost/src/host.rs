//! Supervisión de un proceso worker: arranque perezoso, JSONL, caídas, timeout, inactividad.

use std::collections::{HashMap, VecDeque};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::{DisabledReason, Role, WorkerError, WorkerSpec, WorkerStatus};

/// Primer y último escalón del backoff de reinicio.
const BACKOFF_MIN: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(4);
/// Tras `{"cmd":"shutdown"}`, tiempo de gracia antes de matar.
const GRACEFUL_EXIT: Duration = Duration::from_secs(2);
/// Tope del `ping` de saludo (acotado además por `request_timeout`).
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
/// Un proceso que duró más que esto antes de caerse reinicia el backoff.
const STABLE_UPTIME: Duration = Duration::from_secs(30);
/// Tiempo para drenar stdout tras la salida del proceso.
const DRAIN_STDOUT: Duration = Duration::from_secs(1);
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

type Reply = Result<Value, WorkerError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopReason {
    /// `cancel_all`.
    Cancel,
    /// Timeout de una petición.
    Timeout,
    /// Cierre por inactividad.
    Idle,
    /// `shutdown()` o se soltó el último `WorkerHandle`.
    Shutdown,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Un pánico con el lock tomado no debe inutilizar el supervisor.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Un proceso worker vivo (o terminando).
struct Proc {
    generation: u64,
    pid: u32,
    started: Instant,
    in_job: bool,
    stdin_tx: mpsc::UnboundedSender<String>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Reply>>>,
    /// Peticiones en curso (se modifica con el lock de `State` tomado; ver `idle_task`).
    in_flight: AtomicUsize,
    handshake_ok: AtomicBool,
    stop_reason: Mutex<Option<StopReason>>,
    kill: Notify,
    exited: watch::Sender<bool>,
}

impl Proc {
    /// Marca el motivo de parada (el primero gana). Devuelve `true` si lo fijó esta llamada.
    fn set_stopping(&self, reason: StopReason) -> bool {
        let mut r = lock(&self.stop_reason);
        if r.is_none() {
            *r = Some(reason);
            true
        } else {
            false
        }
    }

    fn stopping(&self) -> bool {
        lock(&self.stop_reason).is_some()
    }

    fn kill(&self, reason: StopReason) {
        self.set_stopping(reason);
        self.kill.notify_one();
    }

    fn has_exited(&self) -> bool {
        *self.exited.borrow()
    }

    /// Error para las peticiones pendientes cuando el proceso termina.
    fn exit_error(&self) -> WorkerError {
        match *lock(&self.stop_reason) {
            None => WorkerError::Crashed,
            // Lo pidió un llamador (cancelación propia acotada, `cancel_all`, `shutdown`).
            Some(StopReason::Cancel | StopReason::Shutdown) => WorkerError::Cancelled,
            // Muerte por el timeout de otra petición (o cierre por inactividad): ajena a esta petición.
            Some(StopReason::Timeout | StopReason::Idle) => WorkerError::Aborted,
        }
    }

    async fn wait_exit(&self, max: Duration) -> bool {
        let mut rx = self.exited.subscribe();
        tokio::time::timeout(max, rx.wait_for(|e| *e)).await.is_ok()
    }
}

struct State {
    proc: Option<Arc<Proc>>,
    generation: u64,
    crashes: VecDeque<Instant>,
    consecutive: u32,
    restart_not_before: Option<Instant>,
    last_used: Instant,
}

struct Inner {
    spec: WorkerSpec,
    next_id: AtomicU64,
    state: Mutex<State>,
    /// Serializa los arranques (y el saludo).
    start_lock: tokio::sync::Mutex<()>,
    status: watch::Sender<WorkerStatus>,
}

/// Handle clonable a un worker supervisado. Soltar el último handle detiene el proceso.
#[derive(Clone)]
pub struct WorkerHandle {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for WorkerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkerHandle")
            .field("role", &self.inner.spec.role)
            .field("status", &self.status())
            .finish()
    }
}

impl WorkerHandle {
    /// No lanza nada: el proceso arranca en la primera petición.
    pub fn new(spec: WorkerSpec) -> Self {
        Self {
            inner: Arc::new(Inner {
                spec,
                next_id: AtomicU64::new(1),
                state: Mutex::new(State {
                    proc: None,
                    generation: 0,
                    crashes: VecDeque::new(),
                    consecutive: 0,
                    restart_not_before: None,
                    last_used: Instant::now(),
                }),
                start_lock: tokio::sync::Mutex::new(()),
                status: watch::Sender::new(WorkerStatus::Stopped),
            }),
        }
    }

    pub fn spec(&self) -> &WorkerSpec {
        &self.inner.spec
    }

    /// Envía `cmd` (`{"cmd": "...", ...}`, sin `id`) con el timeout por defecto y devuelve el cuerpo de la
    /// respuesta sin `id` ni `ok`.
    pub async fn request(&self, cmd: Value) -> Result<Value, WorkerError> {
        self.request_with_timeout(cmd, self.inner.spec.request_timeout).await
    }

    /// Como [`request`](Self::request) con un timeout propio (p. ej. OCR de un PDF grande).
    pub async fn request_with_timeout(&self, cmd: Value, timeout: Duration) -> Result<Value, WorkerError> {
        self.request_until(cmd, timeout, std::future::pending()).await
    }

    /// Como [`request_with_timeout`](Self::request_with_timeout), cancelable por el llamador: cuando
    /// `cancelled` se completa, la petición devuelve [`WorkerError::Cancelled`] y
    /// - si es la **única** en curso, se mata el proceso (no se gasta CPU en un resultado que nadie quiere;
    ///   la siguiente petición lanza otro);
    /// - si hay otras en curso (p. ej. la generación siguiente del traductor ya envió la suya), **no** se
    ///   mata: se abandona la respuesta para no abortar trabajo ajeno. Las demás esperan a que el worker
    ///   (serie) termine el lote abandonado, dentro de su propio timeout.
    ///
    /// A diferencia de [`cancel_all`](Self::cancel_all), nunca hace fallar a otra petición.
    pub async fn request_until(
        &self,
        cmd: Value,
        timeout: Duration,
        cancelled: impl std::future::Future<Output = ()>,
    ) -> Result<Value, WorkerError> {
        let body = request_body(cmd)?;
        let mut cancelled = std::pin::pin!(cancelled);
        // Si el proceso elegido empezó a cerrarse (inactividad/cancelación) antes de registrar la petición,
        // se reintenta una vez con un proceso nuevo.
        for _ in 0..2 {
            let proc = tokio::select! {
                biased;
                _ = &mut cancelled => return Err(WorkerError::Cancelled),
                p = self.inner.ensure_running() => p?,
            };
            match self.inner.send(&proc, body.clone(), timeout, cancelled.as_mut()).await {
                Err(SendError::Stale) => continue,
                Err(SendError::Failed(e)) => return Err(e),
                Ok(v) => return Ok(v),
            }
        }
        Err(WorkerError::Aborted)
    }

    /// `{"cmd":"ping"}` → `{pong, version, role, mt_available, mt_models, ...}`.
    pub async fn ping(&self) -> Result<Value, WorkerError> {
        self.request(json!({"cmd": "ping"})).await
    }

    /// Cancelar = matar el proceso; las peticiones pendientes fallan con [`WorkerError::Cancelled`] y la
    /// siguiente petición lanza un proceso nuevo.
    pub fn cancel_all(&self) {
        let proc = lock(&self.inner.state).proc.clone();
        if let Some(p) = proc {
            tracing::info!(
                role = self.inner.spec.role.as_str(),
                pid = p.pid,
                "cancelar: se mata el worker"
            );
            p.kill(StopReason::Cancel);
        }
    }

    pub fn status(&self) -> WorkerStatus {
        self.inner.status.borrow().clone()
    }

    /// Recibe los cambios de estado (para la UI).
    pub fn subscribe(&self) -> watch::Receiver<WorkerStatus> {
        self.inner.status.subscribe()
    }

    /// Rearma el circuit breaker (y vuelve a comprobar el exe en la próxima petición).
    pub fn reset(&self) {
        let mut st = lock(&self.inner.state);
        st.crashes.clear();
        st.consecutive = 0;
        st.restart_not_before = None;
        let alive = st.proc.as_ref().is_some_and(|p| !p.has_exited());
        drop(st);
        if !alive {
            self.inner.status.send_replace(WorkerStatus::Stopped);
        }
    }

    /// Cierre ordenado: `{"cmd":"shutdown"}`, y si no sale en 2 s, se mata. Una petición posterior
    /// vuelve a lanzar el proceso.
    pub async fn shutdown(&self) {
        let proc = lock(&self.inner.state).proc.clone();
        if let Some(p) = proc {
            graceful_stop(&p, StopReason::Shutdown).await;
            p.wait_exit(GRACEFUL_EXIT).await;
        }
    }

    /// PID del proceso actual, si hay uno vivo.
    pub fn pid(&self) -> Option<u32> {
        self.inner.live_proc().map(|p| p.pid)
    }

    /// `Some(true)` si el proceso actual está dentro del Job Object del anfitrión.
    pub fn in_job_object(&self) -> Option<bool> {
        self.inner.live_proc().map(|p| p.in_job)
    }
}

enum SendError {
    /// El proceso empezó a cerrarse antes de escribir la petición: reintentar con otro.
    Stale,
    Failed(WorkerError),
}

/// Valida `{"cmd": "<texto>", ...}` y quita un `id` del llamador (los ids los pone el host).
fn request_body(cmd: Value) -> Result<Map<String, Value>, WorkerError> {
    let Value::Object(mut m) = cmd else {
        return Err(WorkerError::Protocol("la petición debe ser un objeto JSON".into()));
    };
    if !m.get("cmd").is_some_and(Value::is_string) {
        return Err(WorkerError::Protocol("falta el campo de texto 'cmd'".into()));
    }
    m.remove("id");
    Ok(m)
}

/// `{"id", "ok": true, ...}` → `Ok(resto)`; `{"ok": false, "error": {code|kind, message}}` → `Remote`.
fn parse_reply(mut m: Map<String, Value>) -> Reply {
    m.remove("id");
    match m.remove("ok") {
        Some(Value::Bool(true)) => Ok(Value::Object(m)),
        Some(Value::Bool(false)) => {
            let err = m.get("error");
            let field = |k: &str| err.and_then(|e| e.get(k)).and_then(Value::as_str);
            Err(WorkerError::Remote {
                code: field("code").or_else(|| field("kind")).unwrap_or("unknown").to_string(),
                message: field("message").unwrap_or_default().to_string(),
            })
        }
        _ => Err(WorkerError::Protocol("respuesta sin 'ok' booleano".into())),
    }
}

fn backoff(consecutive: u32) -> Duration {
    let shift = consecutive.saturating_sub(1).min(16);
    (BACKOFF_MIN * (1u32 << shift)).min(BACKOFF_MAX)
}

/// Recorta una línea para el log.
fn preview(s: &str) -> String {
    const MAX: usize = 160;
    if s.chars().count() <= MAX {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(MAX).collect::<String>())
    }
}

impl Inner {
    fn role(&self) -> &'static str {
        self.spec.role.as_str()
    }

    fn set_status(&self, s: WorkerStatus) {
        self.status.send_if_modified(|cur| {
            if *cur == s {
                false
            } else {
                tracing::debug!(role = self.spec.role.as_str(), from = ?cur, to = ?s, "estado del worker");
                *cur = s;
                true
            }
        });
    }

    /// Proceso actual si está vivo y no se está cerrando.
    fn live_proc(&self) -> Option<Arc<Proc>> {
        lock(&self.state)
            .proc
            .clone()
            .filter(|p| !p.has_exited() && !p.stopping())
    }

    async fn ensure_running(self: &Arc<Self>) -> Result<Arc<Proc>, WorkerError> {
        if let Some(p) = self.live_proc() {
            return Ok(p);
        }
        let _start = self.start_lock.lock().await;
        if let Some(p) = self.live_proc() {
            return Ok(p);
        }
        if let WorkerStatus::Disabled(reason) = &*self.status.borrow() {
            return Err(WorkerError::Unavailable(reason.to_string()));
        }
        if !self.spec.exe.is_file() {
            let reason = DisabledReason::ExeMissing {
                path: self.spec.exe.display().to_string(),
            };
            tracing::error!(role = self.role(), "{reason}");
            let text = reason.to_string();
            self.set_status(WorkerStatus::Disabled(reason));
            return Err(WorkerError::Unavailable(text));
        }
        let not_before = lock(&self.state).restart_not_before;
        if let Some(t) = not_before {
            let now = Instant::now();
            if t > now {
                tracing::debug!(
                    role = self.role(),
                    ms = (t - now).as_millis() as u64,
                    "backoff antes de relanzar"
                );
                tokio::time::sleep_until(t.into()).await;
            }
        }
        let proc = self.spawn()?;
        let hs_timeout = self.spec.request_timeout.min(HANDSHAKE_TIMEOUT);
        let mut ping = Map::new();
        ping.insert("cmd".into(), json!("ping"));
        match self
            .send(&proc, ping, hs_timeout, std::pin::pin!(std::future::pending()))
            .await
        {
            Ok(info) => {
                proc.handshake_ok.store(true, Ordering::SeqCst);
                let role = info.get("role").and_then(Value::as_str).unwrap_or("?");
                if role != self.role() {
                    tracing::warn!(expected = self.role(), got = role, "el worker respondió con otro rol");
                }
                let version = info.get("version").and_then(|v| v.as_str()).unwrap_or("?");
                tracing::info!(
                    role = self.role(),
                    pid = proc.pid,
                    version,
                    in_job = proc.in_job,
                    "worker listo"
                );
                let st = lock(&self.state);
                let current = st.proc.as_ref().is_some_and(|p| p.generation == proc.generation);
                if current && !proc.has_exited() && !proc.stopping() {
                    self.set_status(WorkerStatus::Ready);
                }
                Ok(proc)
            }
            Err(e) => {
                let e = match e {
                    SendError::Stale => WorkerError::Aborted,
                    SendError::Failed(WorkerError::Remote { code, message }) => {
                        WorkerError::Protocol(format!("saludo rechazado: {code}: {message}"))
                    }
                    SendError::Failed(e) => e,
                };
                tracing::warn!(role = self.role(), pid = proc.pid, "falló el saludo del worker: {e}");
                // Un saludo fallido cuenta como caída (ver `on_exit`); si sigue vivo, se mata.
                proc.kill.notify_one();
                Err(e)
            }
        }
    }

    fn spawn(self: &Arc<Self>) -> Result<Arc<Proc>, WorkerError> {
        let spec = &self.spec;
        let mut cmd = Command::new(&spec.exe);
        cmd.arg("--role")
            .arg(spec.role.as_str())
            .arg("--resources")
            .arg(&spec.resources_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(dir) = spec.exe.parent() {
            cmd.current_dir(dir);
        }
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let msg = format!("no se pudo lanzar {}: {e}", spec.exe.display());
                tracing::error!(role = self.role(), "{msg}");
                self.record_crash(None, true);
                return Err(WorkerError::Io(msg));
            }
        };
        #[cfg(windows)]
        let in_job = child
            .raw_handle()
            .is_some_and(|h| crate::job::assign(h) && crate::job::contains(h));
        #[cfg(not(windows))]
        let in_job = false;

        let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.start_kill();
            return Err(WorkerError::Io("sin tuberías stdio".into()));
        };
        let pid = child.id().unwrap_or(0);
        let (stdin_tx, stdin_rx) = mpsc::unbounded_channel();
        let proc = {
            let mut st = lock(&self.state);
            st.generation += 1;
            st.last_used = Instant::now();
            let p = Arc::new(Proc {
                generation: st.generation,
                pid,
                started: Instant::now(),
                in_job,
                stdin_tx,
                pending: Mutex::new(HashMap::new()),
                in_flight: AtomicUsize::new(0),
                handshake_ok: AtomicBool::new(false),
                stop_reason: Mutex::new(None),
                kill: Notify::new(),
                exited: watch::Sender::new(false),
            });
            st.proc = Some(p.clone());
            p
        };
        self.set_status(WorkerStatus::Starting);
        tracing::info!(role = self.role(), pid, in_job, exe = %spec.exe.display(), "worker lanzado");
        if !in_job {
            tracing::warn!(role = self.role(), pid, "el worker no quedó dentro del Job Object");
        }

        let role = spec.role;
        tokio::spawn(writer_task(stdin, stdin_rx));
        let reader = tokio::spawn(reader_task(stdout, proc.clone(), role));
        tokio::spawn(stderr_task(stderr, role, pid));
        tokio::spawn(exit_task(child, proc.clone(), reader, Arc::downgrade(self)));
        tokio::spawn(idle_task(
            Arc::downgrade(&proc),
            Arc::downgrade(self),
            spec.idle_timeout,
        ));
        Ok(proc)
    }

    async fn send(
        self: &Arc<Self>,
        proc: &Arc<Proc>,
        mut body: Map<String, Value>,
        timeout: Duration,
        cancelled: std::pin::Pin<&mut impl std::future::Future<Output = ()>>,
    ) -> Result<Value, SendError> {
        let guard = InFlight::enter(self, proc).ok_or(SendError::Stale)?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        body.insert("id".into(), json!(id));
        let line = serde_json::to_string(&Value::Object(body))
            .map_err(|e| SendError::Failed(WorkerError::Protocol(e.to_string())))?;
        let (tx, rx) = oneshot::channel();
        lock(&proc.pending).insert(id, tx);
        let _pending = PendingGuard { proc, id };
        // `on_exit` marca `exited` antes de vaciar `pending`: si ya salió, nadie responderá.
        if proc.has_exited() || proc.stdin_tx.send(line).is_err() {
            return Err(SendError::Failed(proc.exit_error()));
        }
        let res = tokio::select! {
            biased;
            r = tokio::time::timeout(timeout, rx) => match r {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err(proc.exit_error()),
            Err(_) => {
                tracing::warn!(
                    role = self.role(),
                    pid = proc.pid,
                    ms = timeout.as_millis() as u64,
                    "timeout de petición: se mata el worker"
                );
                proc.kill(StopReason::Timeout);
                Err(WorkerError::Timeout)
            }
            },
            _ = cancelled => {
                self.cancel_scoped(proc);
                Err(WorkerError::Cancelled)
            }
        };
        drop(guard);
        res.map_err(SendError::Failed)
    }

    /// Cancelación propia de una petición en curso: mata el proceso solo si es la única en curso. Con el
    /// lock de `State` (como `InFlight::enter`): una petición que entre después ve el proceso «cerrándose»
    /// y se reenvía a uno nuevo, así nunca la alcanza esta muerte.
    fn cancel_scoped(&self, proc: &Proc) {
        let st = lock(&self.state);
        let alone = proc.in_flight.load(Ordering::SeqCst) <= 1;
        let killed = alone && proc.set_stopping(StopReason::Cancel);
        drop(st);
        if killed {
            tracing::info!(
                role = self.role(),
                pid = proc.pid,
                "petición cancelada: se mata el worker (única en curso)"
            );
            proc.kill.notify_one();
        } else {
            tracing::debug!(
                role = self.role(),
                pid = proc.pid,
                "petición cancelada: hay otras en curso; se abandona la respuesta sin matar el worker"
            );
        }
    }

    /// Contabiliza una caída: ventana del circuit breaker y backoff del próximo arranque.
    fn record_crash(&self, proc: Option<&Proc>, set_status: bool) {
        let mut st = lock(&self.state);
        let now = Instant::now();
        let (max, window) = self.spec.max_restarts_window;
        st.crashes.push_back(now);
        while st.crashes.front().is_some_and(|t| now.duration_since(*t) > window) {
            st.crashes.pop_front();
        }
        let stable = proc.is_some_and(|p| now.duration_since(p.started) > STABLE_UPTIME);
        st.consecutive = if stable { 1 } else { st.consecutive.saturating_add(1) };
        let delay = backoff(st.consecutive);
        st.restart_not_before = Some(now + delay);
        let count = st.crashes.len() as u32;
        drop(st);
        if count > max {
            let reason = DisabledReason::TooManyCrashes {
                count,
                window_s: window.as_secs(),
            };
            tracing::error!(role = self.role(), "{reason}");
            self.set_status(WorkerStatus::Disabled(reason));
        } else if set_status {
            tracing::warn!(
                role = self.role(),
                count,
                backoff_ms = delay.as_millis() as u64,
                "worker caído"
            );
            self.set_status(WorkerStatus::Crashed { count });
        }
    }

    /// Llamado por `exit_task` cuando el proceso termina.
    fn on_exit(&self, proc: &Proc, status: std::io::Result<ExitStatus>) {
        let reason = *lock(&proc.stop_reason);
        let current = {
            let mut st = lock(&self.state);
            let current = st.proc.as_ref().is_some_and(|p| p.generation == proc.generation);
            if current {
                st.proc = None;
            }
            current
        };
        // Muertes provocadas por nosotros no son caídas, salvo un saludo que no llegó a completarse.
        let crashed = match reason {
            None => true,
            Some(StopReason::Timeout) => !proc.handshake_ok.load(Ordering::SeqCst),
            Some(_) => false,
        };
        tracing::info!(role = self.role(), pid = proc.pid, ?reason, status = ?status, crashed, "worker terminado");
        let disabled = matches!(*self.status.borrow(), WorkerStatus::Disabled(_));
        if crashed {
            self.record_crash(Some(proc), current && !disabled);
        } else if current && !disabled {
            self.set_status(WorkerStatus::Stopped);
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(p) = lock(&self.state).proc.take() {
            p.kill(StopReason::Shutdown);
        }
    }
}

/// Cuenta la petición como "en curso" (bloquea el cierre por inactividad) y renueva `last_used`.
struct InFlight<'a> {
    inner: &'a Inner,
    proc: &'a Proc,
}

impl<'a> InFlight<'a> {
    fn enter(inner: &'a Inner, proc: &'a Proc) -> Option<Self> {
        let mut st = lock(&inner.state);
        // Con el lock de `State`: o `idle_task` ve la petición, o la petición ve que el proceso se cierra.
        if proc.stopping() || proc.has_exited() {
            return None;
        }
        proc.in_flight.fetch_add(1, Ordering::SeqCst);
        st.last_used = Instant::now();
        Some(Self { inner, proc })
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        let mut st = lock(&self.inner.state);
        self.proc.in_flight.fetch_sub(1, Ordering::SeqCst);
        st.last_used = Instant::now();
    }
}

/// Quita la petición de `pending` si el futuro se suelta (timeout o el llamador la abandona).
struct PendingGuard<'a> {
    proc: &'a Proc,
    id: u64,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        lock(&self.proc.pending).remove(&self.id);
    }
}

async fn writer_task(mut stdin: ChildStdin, mut rx: mpsc::UnboundedReceiver<String>) {
    while let Some(mut line) = rx.recv().await {
        line.push('\n');
        if let Err(e) = stdin.write_all(line.as_bytes()).await {
            tracing::debug!("stdin del worker: {e}");
            break;
        }
        if let Err(e) = stdin.flush().await {
            tracing::debug!("stdin del worker: {e}");
            break;
        }
    }
}

/// Tope de una línea de respuesta del worker. Una respuesta mayor no se materializa: el lector se detiene
/// (el worker se considera incorrecto) en vez de acumular memoria sin límite.
const MAX_LINE_BYTES: usize = 512 * 1024 * 1024;

async fn read_lines(r: impl AsyncRead + Unpin, mut on_line: impl FnMut(&str)) {
    let mut r = BufReader::new(r);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match read_line_bounded(&mut r, &mut buf, MAX_LINE_BYTES).await {
            Ok(0) => break,
            Ok(_) => {
                let s = String::from_utf8_lossy(&buf);
                let s = s.trim();
                if !s.is_empty() {
                    on_line(s);
                }
            }
            Err(e) => {
                tracing::debug!("lectura del worker: {e}");
                break;
            }
        }
    }
}

/// Como `read_until(b'\n')`, pero falla con `InvalidData` en cuanto la línea supera `max` bytes.
async fn read_line_bounded<R: tokio::io::AsyncBufRead + Unpin>(
    r: &mut R,
    buf: &mut Vec<u8>,
    max: usize,
) -> std::io::Result<usize> {
    let mut total = 0usize;
    loop {
        let (done, used) = {
            let available = r.fill_buf().await?;
            if available.is_empty() {
                return Ok(total);
            }
            match available.iter().position(|&b| b == b'\n') {
                Some(i) => {
                    buf.extend_from_slice(&available[..=i]);
                    (true, i + 1)
                }
                None => {
                    buf.extend_from_slice(available);
                    (false, available.len())
                }
            }
        };
        r.consume(used);
        total += used;
        if buf.len() > max {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "línea del worker demasiado grande",
            ));
        }
        if done {
            return Ok(total);
        }
    }
}

#[cfg(test)]
mod line_tests {
    use super::*;

    #[tokio::test]
    async fn bounded_reader_splits_lines_and_caps_size() {
        let data = b"uno\ndos\n".to_vec();
        let mut r = BufReader::new(&data[..]);
        let mut buf = Vec::new();
        assert_eq!(read_line_bounded(&mut r, &mut buf, 64).await.unwrap(), 4);
        assert_eq!(buf, b"uno\n");
        buf.clear();
        assert_eq!(read_line_bounded(&mut r, &mut buf, 64).await.unwrap(), 4);
        assert_eq!(read_line_bounded(&mut r, &mut buf, 64).await.unwrap(), 0);

        let big = vec![b'x'; 10_000];
        let mut r = BufReader::new(&big[..]);
        let mut buf = Vec::new();
        let err = read_line_bounded(&mut r, &mut buf, 1_000).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(buf.len() < 10_000, "no se acumula la línea entera");
    }
}

async fn reader_task(stdout: tokio::process::ChildStdout, proc: Arc<Proc>, role: Role) {
    read_lines(stdout, |line| {
        let Ok(Value::Object(m)) = serde_json::from_str::<Value>(line) else {
            tracing::warn!(role = role.as_str(), line = %preview(line), "línea de stdout no JSON ignorada");
            return;
        };
        let Some(id) = m.get("id").and_then(Value::as_u64) else {
            tracing::warn!(role = role.as_str(), line = %preview(line), "respuesta sin id numérico ignorada");
            return;
        };
        let tx = lock(&proc.pending).remove(&id);
        match tx {
            Some(tx) => {
                let _ = tx.send(parse_reply(m));
            }
            None => tracing::debug!(role = role.as_str(), id, "respuesta sin petición pendiente"),
        }
    })
    .await;
}

async fn stderr_task(stderr: tokio::process::ChildStderr, role: Role, pid: u32) {
    read_lines(stderr, |line| {
        if line.contains("panicked") || line.contains("ERROR") {
            tracing::warn!(target: "ac_workerhost::stderr", role = role.as_str(), pid, "{line}");
        } else {
            tracing::debug!(target: "ac_workerhost::stderr", role = role.as_str(), pid, "{line}");
        }
    })
    .await;
}

async fn exit_task(mut child: Child, proc: Arc<Proc>, reader: JoinHandle<()>, inner: Weak<Inner>) {
    let status = tokio::select! {
        s = child.wait() => s,
        _ = proc.kill.notified() => {
            if let Err(e) = child.start_kill() {
                tracing::debug!(pid = proc.pid, "start_kill: {e}");
            }
            child.wait().await
        }
    };
    // Respuestas ya escritas antes de salir.
    let _ = tokio::time::timeout(DRAIN_STDOUT, reader).await;
    // Primero el estado (para que un arranque nuevo vea el backoff), luego `exited`, luego las pendientes.
    match inner.upgrade() {
        Some(inner) => inner.on_exit(&proc, status),
        None => tracing::debug!(pid = proc.pid, "worker terminado (host liberado)"),
    }
    proc.exited.send_replace(true);
    let err = proc.exit_error();
    let pending: Vec<_> = lock(&proc.pending).drain().collect();
    for (_, tx) in pending {
        let _ = tx.send(Err(err.clone()));
    }
}

async fn idle_task(proc: Weak<Proc>, inner: Weak<Inner>, idle: Duration) {
    loop {
        let Some(p) = proc.upgrade() else { return };
        if p.has_exited() {
            return;
        }
        let Some(host) = inner.upgrade() else {
            graceful_stop(&p, StopReason::Shutdown).await;
            return;
        };
        let wait = {
            let st = lock(&host.state);
            let busy = p.in_flight.load(Ordering::SeqCst) > 0;
            let deadline = st.last_used + idle;
            let now = Instant::now();
            if !busy && now >= deadline {
                // Con el lock de `State` tomado (ver `InFlight::enter`).
                p.set_stopping(StopReason::Idle);
                None
            } else if busy {
                Some(idle)
            } else {
                Some(deadline - now)
            }
        };
        let Some(wait) = wait else {
            tracing::info!(role = host.role(), pid = p.pid, "cierre por inactividad");
            drop(host);
            graceful_stop(&p, StopReason::Idle).await;
            return;
        };
        drop(host);
        let mut exited = p.exited.subscribe();
        drop(p);
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = exited.wait_for(|e| *e) => return,
        }
    }
}

/// `{"cmd":"shutdown"}` y, si no sale en [`GRACEFUL_EXIT`], se mata.
async fn graceful_stop(proc: &Proc, reason: StopReason) {
    if proc.has_exited() {
        return;
    }
    proc.set_stopping(reason);
    // id 0: los ids de petición empiezan en 1, así que la respuesta se ignora.
    let _ = proc.stdin_tx.send(json!({"id": 0, "cmd": "shutdown"}).to_string());
    if !proc.wait_exit(GRACEFUL_EXIT).await {
        tracing::warn!(pid = proc.pid, "el worker no salió tras 'shutdown': se mata");
        proc.kill.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(backoff(0), BACKOFF_MIN);
        assert_eq!(backoff(1), Duration::from_millis(250));
        assert_eq!(backoff(2), Duration::from_millis(500));
        assert_eq!(backoff(3), Duration::from_secs(1));
        assert_eq!(backoff(5), Duration::from_secs(4));
        assert_eq!(backoff(50), BACKOFF_MAX);
    }

    #[test]
    fn request_body_validation() {
        assert!(request_body(json!("ping")).is_err());
        assert!(request_body(json!({"x": 1})).is_err());
        assert!(request_body(json!({"cmd": 1})).is_err());
        let m = request_body(json!({"cmd": "ping", "id": 99})).unwrap();
        assert!(!m.contains_key("id"));
    }

    #[test]
    fn reply_parsing() {
        let obj = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(
            parse_reply(obj(json!({"id": 1, "ok": true, "pong": true}))).unwrap(),
            json!({"pong": true})
        );
        assert_eq!(
            parse_reply(obj(
                json!({"id": 1, "ok": false, "error": {"code": "c", "message": "m"}})
            ))
            .unwrap_err(),
            WorkerError::Remote {
                code: "c".into(),
                message: "m".into()
            }
        );
        assert_eq!(
            parse_reply(obj(json!({"id": 1, "ok": false, "error": {"kind": "k"}}))).unwrap_err(),
            WorkerError::Remote {
                code: "k".into(),
                message: String::new()
            }
        );
        assert!(matches!(
            parse_reply(obj(json!({"id": 1}))).unwrap_err(),
            WorkerError::Protocol(_)
        ));
    }

    #[test]
    fn preview_truncates_on_char_boundary() {
        let s = "ñ".repeat(500);
        let p = preview(&s);
        assert!(p.chars().count() == 161 && p.ends_with('…'));
        assert_eq!(preview("abc"), "abc");
    }
}
