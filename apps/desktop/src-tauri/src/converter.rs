//! Convertidor a Markdown en la bandeja: cola de archivos, escritura atómica y fuente de texto de PDF
//! a través del worker `ocr` (`pdf_text`, sin OCR en esta versión).
//!
//! - **Trabajo**: `converter_start` devuelve un id de trabajo al instante y ejecuta la cola en un hilo de
//!   bloqueo. Cada archivo emite `converter-progress` (`queued|running|done|failed|skipped`) y al final
//!   `converter-job-done`.
//! - **Entradas**: rutas absolutas validadas. Los enlaces simbólicos y los puntos de reanálisis (junctions)
//!   nunca se siguen; las subcarpetas solo se recorren con `recursive`; las extensiones no soportadas se
//!   saltan con un motivo. Hay límite de archivos por trabajo y de profundidad.
//! - **Salida**: `ac_core::fsx::write_atomic`. Sin `overwrite` nunca se reemplaza un archivo existente (ni
//!   un enlace roto); los nombres reservados en el lote cuentan como existentes. Por defecto junto al
//!   original, o la carpeta de `settings.converter.outputDir`, o la elegida en la ventana.
//! - **PDF**: [`WorkerPdfSource`] pide el texto de todas las páginas una vez (`pdf_text`) y lo cachea para
//!   el trabajo. Si el worker no está disponible, ese archivo falla con `Io("pdf-worker: …")`.
//! - **Vista previa**: solo se leen archivos de salida producidos por esta sesión, con tope de tamaño.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ac_convert::{ConvertError, ConvertOptions, FileReport, Limits, PdfTextSource, convert_file, output_name};
use ac_core::fsx::write_atomic;
use ac_core::settings::{ConverterSettings, OutputNaming};
use ac_workerhost::{WorkerError, WorkerHandle, WorkerStatus};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tokio_util::sync::CancellationToken;

use crate::offline;
use crate::state::AppState;

/// Progreso de un archivo (payload: [`Progress`]).
pub const PROGRESS: &str = "converter-progress";
/// Fin de un trabajo (payload: `{ job }`).
pub const JOB_DONE: &str = "converter-job-done";
/// Avisos de un trabajo: archivos o entradas que no entraron en la cola (payload: [`Notices`] + `job`).
pub const JOB_NOTICE: &str = "converter-job-notice";

/// Archivos soportados máximos por trabajo. Los que sobren no generan fila: se cuentan en los avisos.
const MAX_FILES_PER_JOB: usize = 5_000;
/// Filas de entradas saltadas (extensión, enlace, no encontrado) por trabajo. Lo demás solo se cuenta.
const MAX_SKIPPED_ROWS: usize = 2_000;
/// Entradas de directorio visitadas por trabajo (cota para carpetas enormes o hostiles).
const MAX_DIR_ENTRIES: usize = 100_000;
/// Profundidad máxima al recorrer subcarpetas con `recursive`.
const MAX_DIR_DEPTH: usize = 32;
/// Rutas aceptadas por petición.
const MAX_PATHS_PER_START: usize = 10_000;
const MAX_PATH_CHARS: usize = 4_096;
/// Espera máxima de la extracción de texto de un PDF en el worker.
const PDF_TIMEOUT: Duration = Duration::from_secs(120);
/// Tope de la vista previa de un Markdown (bytes).
const MAX_PREVIEW_BYTES: u64 = 256 * 1024;
/// Máximos de salidas que recuerda la sesión (vista previa y «abrir carpeta»).
const MAX_REMEMBERED_OUTPUTS: usize = 10_000;

/// Opciones de un trabajo tal como llegan de la UI (camelCase).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StartOptions {
    pub recursive: bool,
    pub overwrite: bool,
    pub output_dir: Option<String>,
    pub naming: Option<OutputNaming>,
}

/// Opciones ya resueltas contra la configuración guardada.
#[derive(Debug, Clone)]
pub struct Plan {
    pub out_dir: Option<PathBuf>,
    pub naming: OutputNaming,
    pub overwrite: bool,
    pub recursive: bool,
}

/// Un trabajo recordado (para reintentar archivos con las mismas opciones).
struct JobRecord {
    plan: Plan,
    /// Archivos válidos del trabajo (tras expandir carpetas); se rellena al empezar la cola.
    files: Arc<Mutex<HashSet<PathBuf>>>,
    /// Marca que comprueban las conversiones entre unidades de trabajo.
    cancel: Arc<AtomicBool>,
    /// Mismo cancelado como token asíncrono: interrumpe una petición de PDF en curso al worker.
    token: CancellationToken,
}

pub struct ConverterState {
    worker: WorkerHandle,
    next_job: AtomicU64,
    jobs: Mutex<HashMap<u64, JobRecord>>,
    /// Salidas escritas en esta sesión (vista previa y «abrir carpeta» solo para estas).
    outputs: Mutex<HashSet<PathBuf>>,
    /// Rutas de salida reservadas en esta sesión (en minúsculas). Toda la sesión comparte un único
    /// cerrojo: dos trabajos no pueden elegir el mismo nombre ni pisarse entre la comprobación y la escritura.
    reserved: Arc<Mutex<HashSet<String>>>,
}

impl ConverterState {
    fn new(worker: WorkerHandle) -> Self {
        Self {
            worker,
            next_job: AtomicU64::new(1),
            jobs: Mutex::new(HashMap::new()),
            outputs: Mutex::new(HashSet::new()),
            reserved: Arc::new(Mutex::new(HashSet::new())),
        }
    }
}

/// Crea el estado del convertidor (worker `ocr` perezoso: no arranca hasta el primer PDF).
pub fn init(app: &AppHandle) {
    let spec = offline::ocr_worker_spec(crate::system::resource_dir(app));
    tracing::info!(exe = %spec.exe.display(), "worker ocr (texto de PDF) configurado");
    app.manage(ConverterState::new(WorkerHandle::new(spec)));
}

/// Apaga el worker del convertidor al salir (acotado a 3 s).
pub fn shutdown(app: &AppHandle) {
    let Some(state) = app.try_state::<ConverterState>() else {
        return;
    };
    let worker = state.worker.clone();
    tauri::async_runtime::block_on(async move {
        if tokio::time::timeout(Duration::from_secs(3), worker.shutdown())
            .await
            .is_err()
        {
            tracing::warn!("el worker ocr no se cerró a tiempo");
        }
    });
}

/// Evento de progreso de un archivo.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub job: u64,
    /// Posición del archivo en el trabajo (clave estable para la UI).
    pub index: usize,
    /// Ruta de entrada tal como se validó.
    pub file: String,
    pub state: &'static str,
    /// Ruta de salida cuando `state == "done"`.
    pub output: Option<String>,
    pub report: Option<FileReport>,
    /// Error cuando `state == "failed"`.
    pub error: Option<ConvertError>,
    /// Motivo cuando `state == "skipped"` (`unsupportedExtension`, `link`, `cancelled`, …).
    pub reason: Option<&'static str>,
}

impl Progress {
    fn new(job: u64, index: usize, file: &Path, state: &'static str) -> Self {
        Self {
            job,
            index,
            file: file.display().to_string(),
            state,
            output: None,
            report: None,
            error: None,
            reason: None,
        }
    }
}

/// Entrada de la cola tras expandir las rutas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    File(PathBuf),
    Skipped(PathBuf, &'static str),
}

/// Resuelve las opciones de la UI contra la configuración guardada.
pub fn resolve_plan(settings: &ConverterSettings, opts: &StartOptions) -> Result<Plan, String> {
    let out_dir = match opts
        .output_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| settings.output_dir.clone())
    {
        Some(dir) => {
            if !dir.is_absolute() {
                return Err("outputNotAbsolute".into());
            }
            if dir.exists() && !dir.is_dir() {
                return Err("outputNotDirectory".into());
            }
            Some(dir)
        }
        None => None,
    };
    Ok(Plan {
        out_dir,
        naming: opts.naming.unwrap_or(settings.naming),
        overwrite: opts.overwrite,
        recursive: opts.recursive,
    })
}

/// `true` si la entrada es un enlace simbólico o un punto de reanálisis (junction, montaje).
pub fn is_link(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    false
}

fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .is_some_and(|ext| ac_convert::supported_extensions().contains(&ext.as_str()))
}

/// Avisos de un trabajo: lo que no entró en la cola. Se envían antes de convertir.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notices {
    /// Archivos soportados que sobran de `MAX_FILES_PER_JOB`.
    pub omitted_files: usize,
    /// Entradas saltadas que no tienen fila por `MAX_SKIPPED_ROWS`.
    pub omitted_skipped: usize,
    /// Se alcanzó `MAX_DIR_ENTRIES` y el recorrido de carpetas se detuvo.
    pub entries_truncated: bool,
}

impl Notices {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Resultado de expandir las rutas: filas de la cola y avisos.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Expansion {
    pub entries: Vec<Entry>,
    pub notices: Notices,
}

/// Acumulador de la expansión. Los límites se aplican antes de crear cada fila.
#[derive(Default)]
struct Collector {
    entries: Vec<Entry>,
    notices: Notices,
    files: usize,
    skipped_rows: usize,
    visited: usize,
}

impl Collector {
    fn file(&mut self, path: PathBuf) {
        if !supported(&path) {
            self.skip(path, "unsupportedExtension");
        } else if self.files >= MAX_FILES_PER_JOB {
            self.notices.omitted_files += 1;
        } else {
            self.files += 1;
            self.entries.push(Entry::File(path));
        }
    }

    fn skip(&mut self, path: PathBuf, reason: &'static str) {
        if self.skipped_rows < MAX_SKIPPED_ROWS {
            self.skipped_rows += 1;
            self.entries.push(Entry::Skipped(path, reason));
        } else {
            self.notices.omitted_skipped += 1;
        }
    }
}

/// Expande las rutas de entrada en una cola. Nunca sigue enlaces ni sale de la carpeta elegida.
/// Las extensiones no soportadas y los enlaces no consumen el cupo de archivos.
pub fn expand(paths: &[PathBuf], recursive: bool) -> Expansion {
    let mut col = Collector::default();
    for p in paths {
        if !p.is_absolute() {
            col.skip(p.clone(), "notAbsolute");
            continue;
        }
        let meta = match std::fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(_) => {
                col.skip(p.clone(), "notFound");
                continue;
            }
        };
        if is_link(&meta) {
            col.skip(p.clone(), "link");
        } else if meta.is_file() {
            col.file(p.clone());
        } else if meta.is_dir() {
            walk(p, recursive, 0, &mut col);
        } else {
            col.skip(p.clone(), "notFile");
        }
    }
    Expansion {
        entries: col.entries,
        notices: col.notices,
    }
}

fn walk(dir: &Path, recursive: bool, depth: usize, col: &mut Collector) {
    let Ok(read) = std::fs::read_dir(dir) else {
        col.skip(dir.to_path_buf(), "unreadable");
        return;
    };
    // Como mucho `remaining + 1` hijos: basta con saber si hay más para avisar. Así una carpeta con
    // millones de entradas no se materializa en memoria.
    let remaining = MAX_DIR_ENTRIES.saturating_sub(col.visited);
    let mut children: Vec<PathBuf> = read
        .take(remaining + 1)
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    if children.len() > remaining {
        col.notices.entries_truncated = true;
        children.truncate(remaining);
    }
    children.sort();
    for child in children {
        col.visited += 1;
        let Ok(meta) = std::fs::symlink_metadata(&child) else {
            continue;
        };
        if is_link(&meta) {
            col.skip(child, "link");
        } else if meta.is_dir() {
            if recursive && depth < MAX_DIR_DEPTH {
                walk(&child, recursive, depth + 1, col);
            }
        } else if meta.is_file() {
            col.file(child);
        }
    }
}

/// Comprueba que la carpeta de salida existe (o se crea) y admite escritura, con un archivo de
/// prueba que se borra al momento. Así un USB desconectado o una carpeta de solo lectura falla una vez,
/// al empezar, y no archivo por archivo.
pub fn check_output_dir(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        if !dir.is_dir() {
            return Err("outputNotDirectory".into());
        }
    } else {
        std::fs::create_dir_all(dir).map_err(|_| "outputNotWritable".to_string())?;
    }
    let probe = dir.join(format!(".ac-probe-{}.tmp", std::process::id()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|_| "outputNotWritable".to_string())?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// Fuente de texto de un PDF: pide `pdf_text` una vez (todas las páginas) y reutiliza el resultado.
/// La espera se interrumpe si el trabajo se cancela: `request_until` mata el worker en ese caso.
pub struct WorkerPdfSource {
    worker: WorkerHandle,
    path: PathBuf,
    cancel: CancellationToken,
    pages: OnceLock<Result<Vec<String>, ConvertError>>,
}

impl WorkerPdfSource {
    pub fn new(worker: WorkerHandle, path: PathBuf, cancel: CancellationToken) -> Self {
        Self {
            worker,
            path,
            cancel,
            pages: OnceLock::new(),
        }
    }

    fn pages(&self) -> Result<&Vec<String>, ConvertError> {
        self.pages.get_or_init(|| self.load()).as_ref().map_err(Clone::clone)
    }

    fn load(&self) -> Result<Vec<String>, ConvertError> {
        let cmd = json!({"cmd": "pdf_text", "path": self.path.display().to_string()});
        let cancelled = self.cancel.clone().cancelled_owned();
        let reply = tauri::async_runtime::block_on(self.worker.request_until(cmd, PDF_TIMEOUT, cancelled));
        match reply {
            Ok(v) => parse_pages(&v),
            Err(WorkerError::Cancelled) => Err(ConvertError::Cancelled),
            Err(e) if e.remote_code() == Some("bad_input") => Err(ConvertError::Corrupt(format!("pdf: {e}"))),
            Err(e) => Err(ConvertError::Io(format!("pdf-worker: {e}"))),
        }
    }
}

impl PdfTextSource for WorkerPdfSource {
    fn page_count(&self) -> Result<u32, ConvertError> {
        u32::try_from(self.pages()?.len()).map_err(|_| ConvertError::Limit("pdfPages".into()))
    }

    fn page_text(&self, index: u32) -> Result<String, ConvertError> {
        self.pages()?
            .get(index as usize)
            .cloned()
            .ok_or_else(|| ConvertError::Corrupt(format!("pdf: página {} inexistente", index + 1)))
    }
}

/// `{"pages": [{"index": n, "text": "…"}]}` → textos indexados desde 0. Acota el texto total.
pub fn parse_pages(v: &Value) -> Result<Vec<String>, ConvertError> {
    let arr = v
        .get("pages")
        .and_then(Value::as_array)
        .ok_or_else(|| ConvertError::Io("pdf-worker: respuesta sin 'pages'".into()))?;
    let max_bytes = Limits::default().max_uncompressed_bytes;
    let mut total = 0u64;
    let mut slots: Vec<Option<String>> = Vec::with_capacity(arr.len());
    for page in arr {
        let index = page
            .get("index")
            .and_then(Value::as_u64)
            .ok_or_else(|| ConvertError::Io("pdf-worker: página sin índice".into()))?;
        let text = page
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| ConvertError::Io("pdf-worker: página sin texto".into()))?;
        total = total.saturating_add(text.len() as u64);
        if total > max_bytes {
            return Err(ConvertError::Limit("uncompressedBytes".into()));
        }
        let index = usize::try_from(index).map_err(|_| ConvertError::Limit("pdfPages".into()))?;
        if index >= arr.len() {
            return Err(ConvertError::Io("pdf-worker: índice de página fuera de rango".into()));
        }
        if slots.len() <= index {
            slots.resize(index + 1, None);
        }
        slots[index] = Some(text.to_owned());
    }
    Ok(slots.into_iter().map(Option::unwrap_or_default).collect())
}

/// Clave de reserva de una ruta de salida: en minúsculas, porque Windows no distingue mayúsculas.
fn reservation_key(path: &Path) -> String {
    path.display().to_string().to_lowercase()
}

/// Nombre de salida y ruta. `reserved`: rutas (ver [`reservation_key`]) ya tomadas en la sesión.
fn choose_output(plan: &Plan, input: &Path, reserved: &HashSet<String>) -> Option<PathBuf> {
    let dir = plan.out_dir.clone().or_else(|| input.parent().map(Path::to_path_buf))?;
    let file_name = input.file_name()?.to_string_lossy().into_owned();
    let name = output_name(&file_name, plan.naming, |candidate| {
        let path = dir.join(candidate);
        reserved.contains(&reservation_key(&path)) || (!plan.overwrite && path.symlink_metadata().is_ok())
    });
    Some(dir.join(name))
}

/// Código de error de escritura para la UI (sin texto del sistema operativo).
fn write_error_code(e: &anyhow::Error) -> &'static str {
    e.chain()
        .find_map(|cause| cause.downcast_ref::<std::io::Error>())
        .map_or("writeFailed", |io| match io.kind() {
            std::io::ErrorKind::PermissionDenied => "accessDenied",
            std::io::ErrorKind::NotFound => "notFound",
            std::io::ErrorKind::StorageFull => "diskFull",
            _ => "writeFailed",
        })
}

/// Lo que comparten las conversiones de un trabajo.
struct JobCtx {
    app: AppHandle,
    worker: WorkerHandle,
    job: u64,
    plan: Plan,
    cancel: Arc<AtomicBool>,
    token: CancellationToken,
    reserved: Arc<Mutex<HashSet<String>>>,
}

/// Procesa la cola de un trabajo (hilo de bloqueo).
fn run_job(ctx: &JobCtx, entries: &[Entry]) {
    for (index, entry) in entries.iter().enumerate() {
        match entry {
            Entry::Skipped(path, reason) => {
                let mut ev = Progress::new(ctx.job, index, path, "skipped");
                ev.reason = Some(*reason);
                emit(&ctx.app, &ev);
            }
            Entry::File(path) => emit(&ctx.app, &Progress::new(ctx.job, index, path, "queued")),
        }
    }
    for (index, entry) in entries.iter().enumerate() {
        let Entry::File(path) = entry else { continue };
        if ctx.cancel.load(Ordering::Relaxed) {
            let mut ev = Progress::new(ctx.job, index, path, "skipped");
            ev.reason = Some("cancelled");
            emit(&ctx.app, &ev);
            continue;
        }
        emit(&ctx.app, &Progress::new(ctx.job, index, path, "running"));
        let ev = convert_one(ctx, index, path);
        emit(&ctx.app, &ev);
    }
    let _ = ctx.app.emit(JOB_DONE, json!({ "job": ctx.job }));
    tracing::info!(
        job = ctx.job,
        files = entries.len(),
        "trabajo del convertidor terminado"
    );
}

fn failed(job: u64, index: usize, path: &Path, error: ConvertError) -> Progress {
    let mut ev = Progress::new(job, index, path, "failed");
    ev.error = Some(error);
    ev
}

fn convert_one(ctx: &JobCtx, index: usize, path: &Path) -> Progress {
    let job = ctx.job;
    // La cola se expande antes; el archivo pudo cambiarse por un enlace o borrarse desde entonces.
    // Esto acota la ventana (no la elimina: la lectura de ac-convert sigue la ruta).
    match std::fs::symlink_metadata(path) {
        Ok(meta) if is_link(&meta) => {
            let mut ev = Progress::new(job, index, path, "skipped");
            ev.reason = Some("link");
            return ev;
        }
        Err(_) => {
            let mut ev = Progress::new(job, index, path, "skipped");
            ev.reason = Some("notFound");
            return ev;
        }
        Ok(_) => {}
    }
    let source = WorkerPdfSource::new(ctx.worker.clone(), path.to_path_buf(), ctx.token.clone());
    let opts = ConvertOptions {
        limits: Limits::default(),
        pdf: Some(&source),
    };
    let converted = match convert_file(path, &opts, &ctx.cancel) {
        Ok(c) => c,
        Err(ConvertError::Cancelled) => {
            let mut ev = Progress::new(job, index, path, "skipped");
            ev.reason = Some("cancelled");
            return ev;
        }
        Err(e) => return failed(job, index, path, e),
    };
    // Elegir y reservar la ruta bajo el mismo cerrojo: ningún otro trabajo puede tomarla entre medias.
    let target = {
        let Ok(mut reserved) = ctx.reserved.lock() else {
            return failed(job, index, path, ConvertError::Io("state".into()));
        };
        let Some(target) = choose_output(&ctx.plan, path, &reserved) else {
            return failed(job, index, path, ConvertError::Io("noOutputDir".into()));
        };
        reserved.insert(reservation_key(&target));
        target
    };
    let release = || {
        if let Ok(mut reserved) = ctx.reserved.lock() {
            reserved.remove(&reservation_key(&target));
        }
    };
    if !ctx.plan.overwrite && target.symlink_metadata().is_ok() {
        release();
        return failed(job, index, path, ConvertError::Io("outputExists".into()));
    }
    if let Err(e) = write_atomic(&target, converted.markdown.as_bytes()) {
        release();
        return failed(job, index, path, ConvertError::Io(write_error_code(&e).into()));
    }
    remember_output(&ctx.app, &target);
    let mut ev = Progress::new(job, index, path, "done");
    ev.output = Some(target.display().to_string());
    ev.report = Some(converted.report);
    ev
}

fn remember_output(app: &AppHandle, path: &Path) {
    if let Some(state) = app.try_state::<ConverterState>()
        && let Ok(mut outputs) = state.outputs.lock()
        && outputs.len() < MAX_REMEMBERED_OUTPUTS
    {
        outputs.insert(path.to_path_buf());
    }
}

fn emit(app: &AppHandle, ev: &Progress) {
    let _ = app.emit(PROGRESS, ev);
}

/// Lanza un trabajo en segundo plano y devuelve su id.
fn spawn_job(app: &AppHandle, state: &ConverterState, inputs: Vec<PathBuf>, plan: Plan) -> u64 {
    let job = state.next_job.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    let token = CancellationToken::new();
    let files = Arc::new(Mutex::new(HashSet::new()));
    let recursive = plan.recursive;
    if let Ok(mut jobs) = state.jobs.lock() {
        jobs.insert(
            job,
            JobRecord {
                plan: plan.clone(),
                files: files.clone(),
                cancel: cancel.clone(),
                token: token.clone(),
            },
        );
    }
    let ctx = JobCtx {
        app: app.clone(),
        worker: state.worker.clone(),
        job,
        plan,
        cancel,
        token,
        reserved: state.reserved.clone(),
    };
    tauri::async_runtime::spawn_blocking(move || {
        let Expansion { entries, notices } = expand(&inputs, recursive);
        // Antes de emitir ninguna fila: así «Reintentar» solo llega con archivos ya registrados.
        if let Ok(mut set) = files.lock() {
            set.extend(entries.iter().filter_map(|e| match e {
                Entry::File(p) => Some(p.clone()),
                Entry::Skipped(..) => None,
            }));
        }
        if !notices.is_empty() {
            let _ = ctx.app.emit(
                JOB_NOTICE,
                json!({
                    "job": ctx.job,
                    "omittedFiles": notices.omitted_files,
                    "omittedSkipped": notices.omitted_skipped,
                    "entriesTruncated": notices.entries_truncated,
                    "maxFiles": MAX_FILES_PER_JOB,
                    "maxEntries": MAX_DIR_ENTRIES,
                }),
            );
        }
        run_job(&ctx, &entries);
    });
    job
}

/// Estado para Convertidor: ajustes guardados, extensiones y worker OCR.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConverterInfo {
    pub settings: ConverterSettings,
    pub extensions: Vec<&'static str>,
    pub worker_status: WorkerStatus,
    pub worker_exe_found: bool,
    pub ocr_available: bool,
}

#[tauri::command]
pub async fn converter_state(app: AppHandle, state: State<'_, ConverterState>) -> Result<ConverterInfo, String> {
    let settings = app.state::<AppState>().store.get().converter;
    let exe = state.worker.spec().exe.clone();
    Ok(ConverterInfo {
        settings,
        extensions: ac_convert::supported_extensions().to_vec(),
        worker_status: state.worker.status(),
        worker_exe_found: exe.is_file(),
        // Sin OCR en esta versión: el worker solo aporta texto nativo de PDF.
        ocr_available: false,
    })
}

/// Valida las rutas de entrada (formato) y arranca el trabajo. Devuelve su id.
#[tauri::command]
pub async fn converter_start(
    app: AppHandle,
    state: State<'_, ConverterState>,
    paths: Vec<String>,
    options: StartOptions,
) -> Result<u64, String> {
    if paths.is_empty() {
        return Err("noInputs".into());
    }
    if paths.len() > MAX_PATHS_PER_START {
        return Err("tooManyInputs".into());
    }
    let mut inputs = Vec::with_capacity(paths.len());
    for p in &paths {
        if p.is_empty() || p.chars().count() > MAX_PATH_CHARS || p.contains('\0') {
            return Err("invalidPath".into());
        }
        inputs.push(PathBuf::from(p));
    }
    let settings = app.state::<AppState>().store.get().converter;
    let plan = resolve_plan(&settings, &options)?;
    if let Some(dir) = &plan.out_dir {
        // Una carpeta no escribible falla el trabajo entero aquí, no archivo por archivo.
        check_output_dir(dir)?;
    }
    Ok(spawn_job(&app, &state, inputs, plan))
}

#[tauri::command]
pub fn converter_cancel(state: State<'_, ConverterState>, job: u64) -> Result<(), String> {
    if let Ok(jobs) = state.jobs.lock()
        && let Some(rec) = jobs.get(&job)
    {
        rec.cancel.store(true, Ordering::Relaxed);
        rec.token.cancel();
    }
    Ok(())
}

/// Reintenta un archivo de un trabajo anterior con las mismas opciones. Devuelve el id del nuevo trabajo.
#[tauri::command]
pub fn converter_retry(
    app: AppHandle,
    state: State<'_, ConverterState>,
    job: u64,
    file: String,
) -> Result<u64, String> {
    let path = PathBuf::from(&file);
    let plan = {
        let jobs = state.jobs.lock().map_err(|_| "state".to_string())?;
        let rec = jobs.get(&job).ok_or_else(|| "jobNotFound".to_string())?;
        let known = rec.files.lock().map_err(|_| "state".to_string())?.contains(&path);
        if !known {
            return Err("fileNotInJob".into());
        }
        rec.plan.clone()
    };
    Ok(spawn_job(&app, &state, vec![path], plan))
}

/// Elegir archivos (diálogo nativo) con los formatos soportados. `None` si se cancela.
/// `filter_label` es el nombre del filtro en el idioma de la UI (`converter.filterName`).
#[tauri::command]
pub async fn converter_pick_files(
    window: WebviewWindow,
    title: Option<String>,
    filter_label: Option<String>,
) -> Result<Option<Vec<String>>, String> {
    let exts: Vec<&str> = ac_convert::supported_extensions().to_vec();
    let label = filter_label
        .filter(|l| !l.trim().is_empty() && l.chars().count() <= 100)
        .unwrap_or_else(|| "Documents".to_owned());
    let mut dialog = window.dialog().file().set_parent(&window).add_filter(label, &exts);
    if let Some(t) = title {
        dialog = dialog.set_title(t);
    }
    match dialog.blocking_pick_files() {
        None => Ok(None),
        Some(files) => files
            .into_iter()
            .map(|f| {
                f.into_path()
                    .map(|p| p.display().to_string())
                    .map_err(|e| e.to_string())
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
    }
}

/// Vista previa de un Markdown producido en esta sesión (tope de bytes).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputPreview {
    pub text: String,
    pub truncated: bool,
    pub size: u64,
}

#[tauri::command]
pub async fn converter_read_output(state: State<'_, ConverterState>, path: String) -> Result<OutputPreview, String> {
    let path = PathBuf::from(&path);
    let known = state.outputs.lock().map_err(|_| "state".to_string())?.contains(&path);
    if !known {
        return Err("notAnOutput".into());
    }
    tauri::async_runtime::spawn_blocking(move || -> Result<OutputPreview, String> {
        let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if is_link(&meta) || !meta.is_file() {
            return Err("notAFile".into());
        }
        let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        file.take(MAX_PREVIEW_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| e.to_string())?;
        let truncated = buf.len() as u64 > MAX_PREVIEW_BYTES;
        buf.truncate(MAX_PREVIEW_BYTES as usize);
        Ok(OutputPreview {
            text: String::from_utf8_lossy(&buf).into_owned(),
            truncated,
            size: meta.len(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Abre la carpeta que contiene un Markdown producido en esta sesión.
#[tauri::command]
pub fn converter_open_output_dir(app: AppHandle, state: State<'_, ConverterState>, path: String) -> Result<(), String> {
    let path = PathBuf::from(&path);
    let known = state.outputs.lock().map_err(|_| "state".to_string())?.contains(&path);
    if !known {
        return Err("notAnOutput".into());
    }
    let dir = path.parent().ok_or_else(|| "noParent".to_string())?;
    app.opener()
        .open_path(dir.display().to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Filas de la cola sin avisos (las pruebas de límites miran [] aparte).
    fn entries_of(paths: &[PathBuf], recursive: bool) -> Vec<Entry> {
        expand(paths, recursive).entries
    }

    fn settings(out: Option<&str>) -> ConverterSettings {
        ConverterSettings {
            output_dir: out.map(PathBuf::from),
            ..ConverterSettings::default()
        }
    }

    #[test]
    fn plan_uses_request_then_settings() {
        let dir = tempfile::tempdir().unwrap();
        let abs = dir.path().display().to_string();
        let opts = StartOptions {
            output_dir: Some(abs.clone()),
            ..StartOptions::default()
        };
        let plan = resolve_plan(&settings(None), &opts).unwrap();
        assert_eq!(plan.out_dir, Some(dir.path().to_path_buf()));
        let plan = resolve_plan(&settings(Some(&abs)), &StartOptions::default()).unwrap();
        assert_eq!(plan.out_dir, Some(dir.path().to_path_buf()));
        let plan = resolve_plan(&settings(None), &StartOptions::default()).unwrap();
        assert_eq!(plan.out_dir, None);
    }

    #[test]
    fn plan_rejects_relative_and_file_outputs() {
        let opts = StartOptions {
            output_dir: Some("relativa/carpeta".into()),
            ..StartOptions::default()
        };
        assert_eq!(resolve_plan(&settings(None), &opts).unwrap_err(), "outputNotAbsolute");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f.txt");
        std::fs::write(&file, b"x").unwrap();
        let opts = StartOptions {
            output_dir: Some(file.display().to_string()),
            ..StartOptions::default()
        };
        assert_eq!(resolve_plan(&settings(None), &opts).unwrap_err(), "outputNotDirectory");
    }

    #[test]
    fn expand_filters_extensions_and_recursion() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), b"a").unwrap();
        std::fs::write(root.join("b.exe"), b"b").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub").join("c.csv"), b"c").unwrap();

        let flat = entries_of(&[root.to_path_buf()], false);
        assert!(flat.contains(&Entry::File(root.join("a.txt"))));
        assert!(flat.contains(&Entry::Skipped(root.join("b.exe"), "unsupportedExtension")));
        assert!(!flat.iter().any(|e| matches!(e, Entry::File(p) if p.ends_with("c.csv"))));

        let deep = entries_of(&[root.to_path_buf()], true);
        assert!(deep.contains(&Entry::File(root.join("sub").join("c.csv"))));
    }

    #[test]
    fn expand_rejects_relative_and_missing_inputs() {
        let missing = tempfile::tempdir().unwrap().path().join("no-existe.txt");
        let out = entries_of(&[PathBuf::from("rel.txt"), missing], false);
        assert_eq!(out[0], Entry::Skipped(PathBuf::from("rel.txt"), "notAbsolute"));
        assert!(matches!(out[1], Entry::Skipped(_, "notFound")));
    }

    #[cfg(unix)]
    #[test]
    fn expand_never_follows_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secreto.txt"), b"s").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("enlace")).unwrap();
        let out = entries_of(&[dir.path().to_path_buf()], true);
        assert!(
            !out.iter()
                .any(|e| matches!(e, Entry::File(p) if p.ends_with("secreto.txt")))
        );
        assert!(out.contains(&Entry::Skipped(dir.path().join("enlace"), "link")));
    }

    /// Una unión de directorio (junction) no necesita privilegios en Windows: se prueba de verdad.
    #[cfg(windows)]
    #[test]
    fn expand_never_follows_junctions() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secreto.txt"), b"s").unwrap();
        let link = dir.path().join("union");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(outside.path())
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        assert!(made, "mklink /J no disponible en este equipo");
        let out = entries_of(&[dir.path().to_path_buf()], true);
        assert!(
            !out.iter()
                .any(|e| matches!(e, Entry::File(p) if p.ends_with("secreto.txt")))
        );
        assert!(out.contains(&Entry::Skipped(link, "link")));
    }

    #[test]
    fn output_never_overwrites_without_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("informe.md"), b"viejo").unwrap();
        std::fs::write(dir.path().join("informe.pdf.md"), b"viejo").unwrap();
        let plan = Plan {
            out_dir: Some(dir.path().to_path_buf()),
            naming: OutputNaming::StemThenFullName,
            overwrite: false,
            recursive: false,
        };
        let input = dir.path().join("informe.pdf");
        let mut reserved = HashSet::new();
        let first = choose_output(&plan, &input, &reserved).unwrap();
        assert_eq!(first.file_name().unwrap(), "informe.pdf-2.md");
        reserved.insert(reservation_key(&dir.path().join("informe.pdf-2.md")));
        let second = choose_output(&plan, &input, &reserved).unwrap();
        assert_eq!(second.file_name().unwrap(), "informe.pdf-3.md");
    }

    #[test]
    fn overwrite_reuses_the_preferred_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.md"), b"viejo").unwrap();
        let plan = Plan {
            out_dir: Some(dir.path().to_path_buf()),
            naming: OutputNaming::StemThenFullName,
            overwrite: true,
            recursive: false,
        };
        let out = choose_output(&plan, &dir.path().join("a.txt"), &HashSet::new()).unwrap();
        assert_eq!(out, dir.path().join("a.md"));
    }

    #[test]
    fn pages_are_placed_by_index_and_bounded() {
        let v = json!({"pages": [{"index": 1, "text": "dos"}, {"index": 0, "text": "uno"}]});
        assert_eq!(parse_pages(&v).unwrap(), vec!["uno", "dos"]);
        assert!(parse_pages(&json!({})).is_err());
        assert!(parse_pages(&json!({"pages": [{"index": 5, "text": "x"}]})).is_err());
    }

    /// Los archivos no soportados ocupan filas (acotadas) pero no el cupo de archivos convertibles.
    #[test]
    fn quota_counts_supported_files_only() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..3 {
            std::fs::write(dir.path().join(format!("a{i}.jpg")), b"x").unwrap();
        }
        for i in 0..=MAX_FILES_PER_JOB {
            std::fs::write(dir.path().join(format!("b{i:05}.txt")), b"x").unwrap();
        }
        let out = expand(&[dir.path().to_path_buf()], false);
        let files = out.entries.iter().filter(|e| matches!(e, Entry::File(_))).count();
        let skipped = out.entries.iter().filter(|e| matches!(e, Entry::Skipped(..))).count();
        assert_eq!(files, MAX_FILES_PER_JOB);
        assert_eq!(skipped, 3);
        assert_eq!(out.notices.omitted_files, 1);
        assert_eq!(out.notices.omitted_skipped, 0);
    }

    #[test]
    fn skipped_rows_are_capped_and_counted() {
        let dir = tempfile::tempdir().unwrap();
        let total = MAX_SKIPPED_ROWS + 500;
        for i in 0..total {
            std::fs::write(dir.path().join(format!("f{i:05}.bin")), b"x").unwrap();
        }
        let out = expand(&[dir.path().to_path_buf()], false);
        assert_eq!(out.entries.len(), MAX_SKIPPED_ROWS);
        assert_eq!(out.notices.omitted_skipped, 500);
        assert!(out.notices.omitted_files == 0 && !out.notices.entries_truncated);
    }

    #[test]
    fn output_dir_preflight_checks_existence_and_writes_nothing_left_behind() {
        let dir = tempfile::tempdir().unwrap();
        assert!(check_output_dir(dir.path()).is_ok());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let file = dir.path().join("f.txt");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(check_output_dir(&file).unwrap_err(), "outputNotDirectory");
        let nested = dir.path().join("nueva").join("carpeta");
        assert!(check_output_dir(&nested).is_ok());
        assert!(nested.is_dir());
    }

    #[test]
    fn progress_serializes_for_the_ui() {
        let mut ev = Progress::new(7, 2, Path::new("C:/x/a.txt"), "failed");
        ev.error = Some(ConvertError::TooLarge);
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["job"], 7);
        assert_eq!(v["index"], 2);
        assert_eq!(v["state"], "failed");
        assert_eq!(v["error"]["kind"], "tooLarge");
    }
}
