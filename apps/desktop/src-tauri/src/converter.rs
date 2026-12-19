//! Convertidor a Markdown en la bandeja: cola de archivos, escritura atómica, fuente de texto de PDF y OCR
//! a través del worker `ocr` (`pdf_text`, `pdf_ocr_page`, `image_info`, `ocr_image`).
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
//! - **PDF**: [`WorkerPdfSource`] pide el texto y la geometría de todas las páginas una vez (`pdf_text`) y lo
//!   cachea para el trabajo. Si el worker no está disponible, ese archivo falla con `Io("pdf-worker: …")`.
//!   Las páginas sin texto nativo se reconocen con `pdf_ocr_page` (dpi 300).
//! - **OCR**: [`WorkerOcr`] implementa `ac_convert::OcrSource` para imágenes sueltas y embebidas. Cada imagen
//!   se escribe en un temporal bajo `%LOCALAPPDATA%\AgentCompanion\tmp` que se borra siempre. Activo si
//!   `converter.ocrEnabled` y el worker existe; las embebidas siguen `converter.ocrEmbeddedImages`.
//! - **Vista previa**: solo se leen archivos de salida producidos por esta sesión, con tope de tamaño.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ac_convert::{
    ConvertError, ConvertOptions, ConvertedFile, FileReport, Limits, OcrSource, PageGeometry, PdfTextSource,
    convert_file, output_name,
};
use ac_core::fsx::{write_atomic, write_new};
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
/// Tamaño a partir del cual un archivo entra en la lista de riesgo: antes de empezar, la UI pide
/// confirmar («Continuar con todos») o quitar esos archivos. Única fuente de este umbral.
pub const RISK_FILE_BYTES: u64 = 70 * 1024 * 1024;
/// Inicios pendientes de confirmación que se guardan a la vez. Un aviso cerrado sin descartar (ventana
/// cerrada, recarga) deja su entrada; al superar el tope se expulsa la más antigua.
const MAX_PENDING_STARTS: usize = 16;
/// Rutas aceptadas por petición.
const MAX_PATHS_PER_START: usize = 10_000;
const MAX_PATH_CHARS: usize = 4_096;
/// Espera máxima de la extracción de texto de un PDF en el worker.
const PDF_TIMEOUT: Duration = Duration::from_secs(120);
/// Espera máxima del OCR de una página PDF (rasterizado a [`OCR_DPI`] + reconocimiento). Contrato C2.
const OCR_PAGE_TIMEOUT: Duration = Duration::from_secs(120);
/// Espera máxima de `image_info` y de `ocr_image` para una imagen. Contrato C2.
const OCR_IMAGE_TIMEOUT: Duration = Duration::from_secs(60);
/// Resolución del rasterizado de páginas escaneadas para OCR.
const OCR_DPI: u32 = 300;
/// Modelo de detección que debe existir en `resources\models\ocr` para que el OCR esté disponible.
const OCR_DET_MODEL: &str = "pp-ocrv6_small_det.onnx";
/// Tope de la vista previa de un Markdown (bytes).
const MAX_PREVIEW_BYTES: u64 = 256 * 1024;
/// Máximos de salidas que recuerda la sesión (vista previa y «abrir carpeta»).
const MAX_REMEMBERED_OUTPUTS: usize = 10_000;
/// Bytes de imagen que se escriben en temporales por documento (suma de escrituras, sin contar aciertos
/// de caché). Por encima se devuelve `Limit("ocrBytes")`.
const MAX_OCR_BYTES_PER_DOC: u64 = 512 * 1024 * 1024;
/// Detalle fijo (no traducido) de `Corrupt` cuando el worker rechaza una imagen.
const DETAIL_IMAGE_UNSUPPORTED: &str = "imagen no admitida por OCR";
/// Detalle fijo (no traducido) de `Corrupt` cuando el worker no puede leer un PDF.
const DETAIL_PDF_UNREADABLE: &str = "pdf no admitido por el lector de texto";

/// Opciones de un trabajo tal como llegan de la UI (camelCase).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StartOptions {
    pub recursive: bool,
    pub overwrite: bool,
    pub output_dir: Option<String>,
    pub naming: Option<OutputNaming>,
    /// OCR de este trabajo (interruptor de la ventana). `None` usa `converter.ocrEnabled`.
    pub ocr_enabled: Option<bool>,
    /// OCR de imágenes embebidas de este trabajo. `None` usa `converter.ocrEmbeddedImages`.
    pub ocr_embedded_images: Option<bool>,
    /// MarkItDown de este trabajo (interruptor de la ventana). `None` usa `converter.markitdown.enabled`.
    pub markitdown: Option<bool>,
}

/// Opciones ya resueltas contra la configuración guardada.
#[derive(Debug, Clone)]
pub struct Plan {
    pub out_dir: Option<PathBuf>,
    pub naming: OutputNaming,
    pub overwrite: bool,
    pub recursive: bool,
    /// OCR activo para el trabajo (la comprobación del worker se hace al arrancar).
    pub ocr: bool,
    /// Imágenes embebidas con OCR para el trabajo.
    pub ocr_embedded: bool,
    /// MarkItDown activo para el trabajo: interruptor encendido y endpoint configurado. La disponibilidad
    /// (conexión) se comprueba al arrancar la cola.
    pub markitdown: bool,
    /// Endpoint del servicio MarkItDown (vacío = no configurado).
    pub markitdown_endpoint: String,
}

/// Inicio pendiente de confirmación: la expansión ya hecha y el token que exige `converter_start_confirmed`.
struct PendingStart {
    expansion: Expansion,
    plan: Plan,
    token: String,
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
    /// Inicios que esperan confirmación por archivos de riesgo (clave: id pendiente).
    pending: Mutex<HashMap<u64, PendingStart>>,
}

impl ConverterState {
    fn new(worker: WorkerHandle) -> Self {
        Self {
            worker,
            next_job: AtomicU64::new(1),
            jobs: Mutex::new(HashMap::new()),
            outputs: Mutex::new(HashSet::new()),
            reserved: Arc::new(Mutex::new(HashSet::new())),
            pending: Mutex::new(HashMap::new()),
        }
    }
}

/// Crea el estado del convertidor (worker `ocr` perezoso: no arranca hasta el primer PDF).
pub fn init(app: &AppHandle) {
    let spec = offline::ocr_worker_spec(crate::system::resource_dir(app));
    tracing::info!(exe = %spec.exe.display(), "worker ocr (texto de PDF) configurado");
    // Temporales huérfanos de ejecuciones anteriores (otro pid): se borran al arrancar.
    let removed = sweep_stale_temps(&app.state::<AppState>().paths.temp_dir(), std::process::id());
    if removed > 0 {
        tracing::info!(removed, "temporales OCR huérfanos borrados");
    }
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
    /// Motor que produjo la salida cuando `state == "done"`: `markitdown` u `offline`.
    pub engine: Option<&'static str>,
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
            engine: None,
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
    // Endpoint ya validado al guardar; si llegara uno inválido, se trata como no configurado (offline).
    let endpoint = ac_markitdown::normalize_endpoint(&settings.markitdown.endpoint).unwrap_or_default();
    // Sin dirección propia se usa el servicio local que instala el MSI, si existe (en pruebas, nunca).
    let local = endpoint.is_empty() && !cfg!(test) && crate::markitdown_service::local_install().is_some();
    Ok(Plan {
        out_dir,
        naming: opts.naming.unwrap_or(settings.naming),
        overwrite: opts.overwrite,
        recursive: opts.recursive,
        ocr: opts.ocr_enabled.unwrap_or(settings.ocr_enabled),
        ocr_embedded: opts.ocr_embedded_images.unwrap_or(settings.ocr_embedded_images),
        markitdown: opts.markitdown.unwrap_or(settings.markitdown.enabled) && (!endpoint.is_empty() || local),
        markitdown_endpoint: endpoint,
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

/// Archivo de la lista de riesgo (supera [`RISK_FILE_BYTES`]) que se muestra antes de convertir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RiskFile {
    pub path: String,
    pub size: u64,
}

/// `true` si el formato no entra en el aviso de tamaño: las hojas de cálculo ODS y XLS se convierten
/// completas (sus hojas se vuelcan como tablas Markdown), así que no tienen lista de riesgo.
pub fn exempt_from_size_warning(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .is_some_and(|ext| matches!(ext.as_str(), "ods" | "xls"))
}

/// Archivos de la cola por encima de `threshold` (sin contar los exentos). Puro, para probarlo.
pub fn risk_files_over(entries: &[Entry], threshold: u64) -> Vec<RiskFile> {
    entries
        .iter()
        .filter_map(|e| match e {
            Entry::File(p) if !exempt_from_size_warning(p) => {
                let size = std::fs::metadata(p).ok()?.len();
                (size > threshold).then(|| RiskFile {
                    path: p.display().to_string(),
                    size,
                })
            }
            _ => None,
        })
        .collect()
}

/// Lista de riesgo con el umbral de producción ([`RISK_FILE_BYTES`]).
pub fn risk_files(entries: &[Entry]) -> Vec<RiskFile> {
    risk_files_over(entries, RISK_FILE_BYTES)
}

/// Respuesta de `converter_start`: arranca al instante o pide confirmación por archivos de riesgo.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum StartOutcome {
    Started {
        job: u64,
    },
    #[serde(rename_all = "camelCase")]
    NeedsConfirmation {
        /// Id del inicio pendiente (para `converter_start_confirmed` o `converter_discard_pending`).
        pending: u64,
        token: String,
        files: Vec<RiskFile>,
        threshold_bytes: u64,
        /// Salidas existentes que este inicio reemplazaría (`overwrite` activo). Vacío si no hay ninguna.
        overwrite_files: Vec<String>,
    },
}

/// Salidas que ya existen y que un trabajo con `overwrite` reemplazaría (nombre preferido de cada
/// archivo). Sin `overwrite` no hay ninguna: nunca se reemplaza nada. Puro salvo por la comprobación
/// de existencia.
pub fn overwrite_targets(entries: &[Entry], plan: &Plan) -> Vec<String> {
    if !plan.overwrite {
        return Vec::new();
    }
    entries
        .iter()
        .filter_map(|e| match e {
            Entry::File(p) => {
                let target = choose_output(plan, p, &HashSet::new())?;
                target.symlink_metadata().is_ok().then(|| target.display().to_string())
            }
            Entry::Skipped(..) => None,
        })
        .collect()
}

/// Token de confirmación: semilla aleatoria de la std mezclada con la hora y el id pendiente.
fn new_token(pending: u64) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(pending);
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    format!("{:016x}{:016x}", h.finish(), pending)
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
    pages: OnceLock<Result<Vec<PdfPage>, ConvertError>>,
}

/// Página de `pdf_text`: texto nativo y geometría (área de la página e imágenes embebidas, en pt²).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PdfPage {
    pub text: String,
    pub geometry: PageGeometry,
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

    fn pages(&self) -> Result<&Vec<PdfPage>, ConvertError> {
        self.pages.get_or_init(|| self.load()).as_ref().map_err(Clone::clone)
    }

    fn load(&self) -> Result<Vec<PdfPage>, ConvertError> {
        let cmd = json!({"cmd": "pdf_text", "path": self.path.display().to_string()});
        let cancelled = self.cancel.clone().cancelled_owned();
        let reply = tauri::async_runtime::block_on(self.worker.request_until(cmd, PDF_TIMEOUT, cancelled));
        match reply {
            Ok(v) => parse_pages(&v),
            Err(WorkerError::Cancelled) => Err(ConvertError::Cancelled),
            // Límites del worker por petición: el archivo falla con el mismo límite que ac-convert.
            Err(e) if e.remote_code() == Some("limit_pages") => Err(ConvertError::Limit("pdfPages".into())),
            Err(e) if e.remote_code() == Some("limit_lines") => Err(ConvertError::Limit("pdfLines".into())),
            Err(e) if e.remote_code() == Some("limit_bytes") => Err(ConvertError::Limit("pdfBytes".into())),
            // Sin mensaje crudo del worker: la UI solo recibe un detalle fijo.
            Err(e) if e.remote_code() == Some("bad_input") => Err(ConvertError::Corrupt(DETAIL_PDF_UNREADABLE.into())),
            Err(e) => Err(ConvertError::Io(format!("pdf-worker: {e}"))),
        }
    }
}

impl PdfTextSource for WorkerPdfSource {
    fn page_count(&self) -> Result<u32, ConvertError> {
        u32::try_from(self.pages()?.len()).map_err(|_| ConvertError::Limit("pdfPages".into()))
    }

    fn page_text(&self, index: u32) -> Result<String, ConvertError> {
        self.page(index).map(|p| p.text.clone())
    }

    fn page_geometry(&self, index: u32) -> Result<PageGeometry, ConvertError> {
        self.page(index).map(|p| p.geometry)
    }

    fn page_ocr_text(&self, index: u32) -> Result<String, ConvertError> {
        let cmd =
            json!({"cmd": "pdf_ocr_page", "path": self.path.display().to_string(), "page": index, "dpi": OCR_DPI});
        let cancelled = self.cancel.clone().cancelled_owned();
        let reply = tauri::async_runtime::block_on(self.worker.request_until(cmd, OCR_PAGE_TIMEOUT, cancelled));
        match reply {
            Ok(v) => parse_ocr_text(&v),
            Err(e) => Err(map_ocr_error(e)),
        }
    }
}

impl WorkerPdfSource {
    fn page(&self, index: u32) -> Result<&PdfPage, ConvertError> {
        self.pages()?
            .get(index as usize)
            .ok_or_else(|| ConvertError::Corrupt(format!("pdf: página {} inexistente", index + 1)))
    }
}

/// Número no negativo y finito de un campo opcional (ausente o inválido → 0, «desconocido»).
fn non_negative(v: &Value, key: &str) -> f32 {
    v.get(key)
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite() && *x >= 0.0)
        .map_or(0.0, |x| x as f32)
}

/// `{"pages": [{"index": n, "width_pt", "height_pt", "image_area_pt2", "text"}]}` → páginas indexadas desde 0.
/// Acota el texto total. Los campos de geometría son opcionales (0 si faltan).
pub fn parse_pages(v: &Value) -> Result<Vec<PdfPage>, ConvertError> {
    let arr = v
        .get("pages")
        .and_then(Value::as_array)
        .ok_or_else(|| ConvertError::Io("pdf-worker: respuesta sin 'pages'".into()))?;
    let max_bytes = Limits::default().max_uncompressed_bytes;
    let mut total = 0u64;
    let mut slots: Vec<Option<PdfPage>> = Vec::with_capacity(arr.len());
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
        let width = non_negative(page, "width_pt");
        let height = non_negative(page, "height_pt");
        slots[index] = Some(PdfPage {
            text: text.to_owned(),
            geometry: PageGeometry {
                area_pt2: width * height,
                image_area_pt2: non_negative(page, "image_area_pt2"),
            },
        });
    }
    Ok(slots.into_iter().map(Option::unwrap_or_default).collect())
}

/// `{"text": "…"}` de `pdf_ocr_page`. Acota el texto como el resto del worker.
pub fn parse_ocr_text(v: &Value) -> Result<String, ConvertError> {
    let text = v
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| ConvertError::Io("ocr-worker: respuesta sin 'text'".into()))?;
    if text.len() as u64 > Limits::default().max_uncompressed_bytes {
        return Err(ConvertError::Limit("uncompressedBytes".into()));
    }
    Ok(text.to_owned())
}

/// Traduce un error de una petición OCR al worker. `ocr_unavailable` es el único que la UI trata aparte.
pub fn map_ocr_error(e: WorkerError) -> ConvertError {
    match e {
        WorkerError::Cancelled => ConvertError::Cancelled,
        _ => match e.remote_code() {
            Some("ocr_unavailable") => ConvertError::OcrUnavailable,
            Some("limit_pages") => ConvertError::Limit("pdfPages".into()),
            Some("limit_lines") => ConvertError::Limit("ocrLines".into()),
            Some("limit_bytes") => ConvertError::Limit("ocrBytes".into()),
            Some("limit_pixels") => ConvertError::Limit("ocrPixels".into()),
            Some("frame_out_of_range") => ConvertError::Corrupt("ocr: fotograma fuera de rango".into()),
            // Sin mensaje crudo del worker: la UI solo recibe un detalle fijo.
            Some("bad_input") => ConvertError::Corrupt(DETAIL_IMAGE_UNSUPPORTED.into()),
            // Resto de códigos o fallos del proceso: el detalle crudo va al log, no a la UI.
            _ => {
                tracing::warn!(error = %e, "fallo del worker ocr");
                ConvertError::Io("ocr-worker".into())
            }
        },
    }
}

/// `{"frames": n, …}` de `image_info`.
pub fn parse_image_frames(v: &Value) -> Result<u32, ConvertError> {
    v.get("frames")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n >= 1)
        .ok_or_else(|| ConvertError::Io("ocr-worker: respuesta sin 'frames'".into()))
}

/// `{"skipped": bool, "text": …}` de `ocr_image`: `None` si la política de tamaño omitió la imagen.
pub fn parse_image_text(v: &Value) -> Result<Option<String>, ConvertError> {
    if v.get("skipped").and_then(Value::as_bool) == Some(true) {
        return Ok(None);
    }
    parse_ocr_text(v).map(Some)
}

/// Extensión de temporal según la firma del fichero (el worker decodifica por contenido; la extensión solo
/// ayuda a los lectores que la miran). Desconocida → `img`.
pub fn image_extension(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpg"
    } else if bytes.starts_with(b"BM") {
        "bmp"
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        "tif"
    } else if bytes.starts_with(b"GIF8") {
        "gif"
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        "webp"
    } else {
        "img"
    }
}

/// Temporal de una imagen: se escribe al crearlo y se borra al soltarlo (también si la petición falla).
struct TempImage(PathBuf);

impl TempImage {
    fn write(dir: &Path, bytes: &[u8]) -> Result<Self, ConvertError> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        std::fs::create_dir_all(dir)?;
        let name = format!(
            "ocr-{}-{}.{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
            image_extension(bytes)
        );
        // El guardián existe antes de escribir: si la escritura falla, el fichero parcial también se borra.
        let guard = Self(dir.join(name));
        std::fs::write(&guard.0, bytes)?;
        Ok(guard)
    }

    fn path_string(&self) -> String {
        self.0.display().to_string()
    }
}

impl Drop for TempImage {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Motor OCR del convertidor sobre el worker `ocr`: imágenes sueltas y embebidas (`ac_convert::OcrSource`).
/// Las llamadas son bloqueantes (se ejecutan en el hilo de bloqueo del trabajo).
///
/// Un documento = una instancia. Escribe la última imagen en un temporal y lo reutiliza si la misma imagen
/// vuelve a pedirse (`image_frames` + `image_text` por fotograma); el presupuesto de escritura es por
/// documento (`MAX_OCR_BYTES_PER_DOC`).
pub struct WorkerOcr {
    worker: WorkerHandle,
    tmp_dir: PathBuf,
    cancel: CancellationToken,
    /// Último temporal escrito: (longitud, hash FNV-1a, guardián). Se borra al reemplazarse o al soltar.
    cache: Mutex<Option<CachedImage>>,
    /// Bytes escritos en temporales por este documento.
    written: AtomicU64,
}

/// Entrada de caché de [`WorkerOcr`].
struct CachedImage {
    len: usize,
    hash: u64,
    tmp: TempImage,
}

/// FNV-1a de 64 bits: identifica la imagen para la caché (junto con su longitud).
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

impl WorkerOcr {
    pub fn new(worker: WorkerHandle, tmp_dir: PathBuf, cancel: CancellationToken) -> Self {
        Self {
            worker,
            tmp_dir,
            cancel,
            cache: Mutex::new(None),
            written: AtomicU64::new(0),
        }
    }

    /// Ruta del temporal con `image`. Reutiliza el último si es la misma imagen; si no, la escribe
    /// (contando el presupuesto por documento).
    fn temp_path(&self, image: &[u8]) -> Result<String, ConvertError> {
        let len = image.len();
        let hash = fnv1a(image);
        let mut cache = self.cache.lock().map_err(|_| ConvertError::Io("ocr-cache".into()))?;
        if let Some(c) = cache.as_ref()
            && c.len == len
            && c.hash == hash
        {
            return Ok(c.tmp.path_string());
        }
        let total = self.written.load(Ordering::Relaxed).saturating_add(len as u64);
        if total > MAX_OCR_BYTES_PER_DOC {
            return Err(ConvertError::Limit("ocrBytes".into()));
        }
        self.written.store(total, Ordering::Relaxed);
        // Se suelta el anterior antes de escribir el nuevo: solo vive un temporal de imagen a la vez.
        *cache = None;
        let tmp = TempImage::write(&self.tmp_dir, image)?;
        let path = tmp.path_string();
        *cache = Some(CachedImage { len, hash, tmp });
        Ok(path)
    }

    fn request(&self, cmd: Value, timeout: Duration) -> Result<Value, ConvertError> {
        let cancelled = self.cancel.clone().cancelled_owned();
        tauri::async_runtime::block_on(self.worker.request_until(cmd, timeout, cancelled)).map_err(map_ocr_error)
    }
}

impl OcrSource for WorkerOcr {
    fn image_frames(&self, image: &[u8]) -> Result<u32, ConvertError> {
        let path = self.temp_path(image)?;
        let v = self.request(json!({"cmd": "image_info", "path": path}), OCR_IMAGE_TIMEOUT)?;
        parse_image_frames(&v)
    }

    fn image_text(&self, image: &[u8], frame: u32, embedded: bool) -> Result<Option<String>, ConvertError> {
        let path = self.temp_path(image)?;
        let cmd = json!({
            "cmd": "ocr_image",
            "path": path,
            "frame": frame,
            // Con `embedded` se aplica la política de tamaño del worker; si no, siempre se reconoce.
            "force": !embedded,
        });
        let v = self.request(cmd, OCR_IMAGE_TIMEOUT)?;
        parse_image_text(&v)
    }
}

/// Borra los temporales `ocr-<pid>-<seq>.<ext>` de `dir` que no sean de este proceso (restos de ejecuciones
/// anteriores que no llegaron a borrarse). Errores ignorados: es limpieza best-effort.
fn sweep_stale_temps(dir: &Path, own_pid: u32) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !is_ocr_temp_name(&name) || ocr_temp_pid(&name) == Some(own_pid) {
            continue;
        }
        if entry.file_type().is_ok_and(|t| t.is_file()) && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// `ocr-*.*`: nombre de temporal de imagen del convertidor.
fn is_ocr_temp_name(name: &str) -> bool {
    name.starts_with("ocr-") && name.contains('.')
}

/// PID del nombre `ocr-<pid>-<seq>.<ext>`, si se puede leer.
fn ocr_temp_pid(name: &str) -> Option<u32> {
    name.strip_prefix("ocr-")?.split('-').next()?.parse().ok()
}

/// `true` si el ejecutable del worker `ocr` existe (sin él no hay OCR ni texto de PDF).
fn worker_exe_found(worker: &WorkerHandle) -> bool {
    worker.spec().exe.is_file()
}

/// `true` si el modelo de detección de OCR está instalado en los recursos de la aplicación.
fn ocr_models_found(worker: &WorkerHandle) -> bool {
    worker
        .spec()
        .resources_dir
        .join("models")
        .join("ocr")
        .join(OCR_DET_MODEL)
        .is_file()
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
            std::io::ErrorKind::AlreadyExists => "outputExists",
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
    /// OCR activo para este trabajo: `converter.ocrEnabled` y el worker existe.
    ocr: bool,
    /// Imágenes embebidas (DOCX, PPTX, XLSX, ODS) también pasan por OCR: `converter.ocrEmbeddedImages`.
    ocr_embedded: bool,
    /// Carpeta de temporales de las imágenes que se envían al worker.
    tmp_dir: PathBuf,
    /// Cliente MarkItDown listo (endpoint configurado y respondiendo). `None` = convertidor offline.
    /// Se rellena al arrancar la cola, en el hilo de bloqueo, no en la UI.
    markitdown: Option<ac_markitdown::Client>,
    /// Aviso que acompaña a los archivos convertidos offline cuando MarkItDown estaba configurado.
    markitdown_warning: Option<&'static str>,
}

/// Comprueba la conexión con MarkItDown al arrancar la cola. Sin conexión, el trabajo entero va offline y
/// los informes llevan el aviso `markitdownUnavailable`.
fn probe_markitdown(plan: &Plan) -> (Option<ac_markitdown::Client>, Option<&'static str>) {
    if !plan.markitdown {
        return (None, None);
    }
    // Endpoint vacío = servicio local del instalador: se arranca ahora si hace falta.
    let endpoint = if plan.markitdown_endpoint.is_empty() {
        match crate::markitdown_service::ensure_local(crate::markitdown_service::START_TIMEOUT) {
            Some(e) => e,
            None => return (None, Some("markitdownUnavailable")),
        }
    } else {
        plan.markitdown_endpoint.clone()
    };
    match ac_markitdown::Client::new(&endpoint).and_then(|c| c.probe().map(|()| c)) {
        Ok(client) => (Some(client), None),
        Err(e) => {
            tracing::info!(error = %e, "MarkItDown no disponible; el trabajo usa el convertidor offline");
            (None, Some("markitdownUnavailable"))
        }
    }
}

/// Convierte un archivo con MarkItDown (lectura completa del archivo y envío).
fn markitdown_file(client: &ac_markitdown::Client, path: &Path) -> Result<String, ac_markitdown::MarkItDownError> {
    use ac_markitdown::MarkItDownError;
    let meta = std::fs::metadata(path).map_err(|_| MarkItDownError::ReadFile)?;
    if meta.len() > ac_markitdown::MAX_UPLOAD_BYTES {
        return Err(MarkItDownError::UploadTooLarge);
    }
    let bytes = std::fs::read(path).map_err(|_| MarkItDownError::ReadFile)?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    client.convert(&bytes, ext)
}

/// Motor de conversión de un archivo. Con MarkItDown disponible se usa primero; si falla, o no hay
/// conexión, el archivo pasa al convertidor offline (que sigue siendo el de siempre, OCR incluido). El aviso
/// queda en el informe. Devuelve también el motor que produjo el Markdown.
fn convert_content(
    ctx: &JobCtx,
    path: &Path,
    opts: &ConvertOptions<'_>,
) -> Result<(ConvertedFile, &'static str), ConvertError> {
    let mut warning = ctx.markitdown_warning;
    if let Some(client) = ctx.markitdown.as_ref() {
        if ctx.cancel.load(Ordering::Relaxed) {
            return Err(ConvertError::Cancelled);
        }
        match markitdown_file(client, path) {
            Ok(markdown) => {
                let report = FileReport {
                    empty_output: markdown.trim().is_empty(),
                    ..FileReport::default()
                };
                return Ok((ConvertedFile { markdown, report }, "markitdown"));
            }
            Err(e) => {
                tracing::warn!(file = %path.display(), error = %e, "MarkItDown falló; se usa el convertidor offline");
                warning = Some("markitdownFailed");
            }
        }
    }
    let mut converted = convert_file(path, opts, &ctx.cancel)?;
    if let Some(w) = warning {
        converted.report.warnings.push(w.to_string());
    }
    Ok((converted, "offline"))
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
    let ocr_source = ctx
        .ocr
        .then(|| WorkerOcr::new(ctx.worker.clone(), ctx.tmp_dir.clone(), ctx.token.clone()));
    let opts = ConvertOptions {
        limits: Limits::default(),
        pdf: Some(&source),
        ocr: ocr_source.as_ref().map(|o| o as &dyn OcrSource),
        ocr_embedded: ctx.ocr_embedded,
    };
    let (converted, engine) = match convert_content(ctx, path, &opts) {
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
    // Sin sobrescritura la publicación no reemplaza nunca: un archivo que aparezca entre la comprobación
    // y la escritura (otro programa, una sincronización) produce «outputExists», no se pisa.
    let written = if ctx.plan.overwrite {
        write_atomic(&target, converted.markdown.as_bytes())
    } else {
        write_new(&target, converted.markdown.as_bytes())
    };
    if let Err(e) = written {
        release();
        return failed(job, index, path, ConvertError::Io(write_error_code(&e).into()));
    }
    remember_output(&ctx.app, &target);
    let mut ev = Progress::new(job, index, path, "done");
    ev.output = Some(target.display().to_string());
    ev.report = Some(converted.report);
    ev.engine = Some(engine);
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

/// Lanza un trabajo en segundo plano y devuelve su id. La cola ya viene expandida. Los archivos se
/// registran antes de emitir ninguna fila: así «Reintentar» solo llega con archivos ya conocidos.
fn spawn_job(app: &AppHandle, state: &ConverterState, expansion: Expansion, plan: Plan) -> u64 {
    let job = state.next_job.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    let token = CancellationToken::new();
    let files: Arc<Mutex<HashSet<PathBuf>>> = Arc::new(Mutex::new(HashSet::new()));
    let Expansion { entries, notices } = expansion;
    if let Ok(mut set) = files.lock() {
        set.extend(entries.iter().filter_map(|e| match e {
            Entry::File(p) => Some(p.clone()),
            Entry::Skipped(..) => None,
        }));
    }
    if let Ok(mut jobs) = state.jobs.lock() {
        jobs.insert(
            job,
            JobRecord {
                plan: plan.clone(),
                files,
                cancel: cancel.clone(),
                token: token.clone(),
            },
        );
    }
    let settings = app.state::<AppState>();
    let ocr = plan.ocr && worker_exe_found(&state.worker);
    let ocr_embedded = plan.ocr_embedded;
    let ctx = JobCtx {
        app: app.clone(),
        worker: state.worker.clone(),
        job,
        plan,
        cancel,
        token,
        reserved: state.reserved.clone(),
        ocr,
        ocr_embedded,
        tmp_dir: settings.paths.temp_dir(),
        markitdown: None,
        markitdown_warning: None,
    };
    tauri::async_runtime::spawn_blocking(move || {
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
        // La comprobación de conexión bloquea hasta PROBE_TIMEOUT: se hace aquí, fuera del hilo de la UI.
        let mut ctx = ctx;
        let (markitdown, markitdown_warning) = probe_markitdown(&ctx.plan);
        ctx.markitdown = markitdown;
        ctx.markitdown_warning = markitdown_warning;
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
    let exe_found = worker_exe_found(&state.worker);
    Ok(ConverterInfo {
        settings,
        extensions: ac_convert::supported_extensions().to_vec(),
        worker_status: state.worker.status(),
        worker_exe_found: exe_found,
        // OCR disponible: ejecutable del worker y modelo de detección instalados (contrato C3).
        ocr_available: exe_found && ocr_models_found(&state.worker),
    })
}

/// Valida las rutas de entrada y expande la cola. Si hay archivos de riesgo (más de
/// [`RISK_FILE_BYTES`], salvo ODS y XLS) no arranca: devuelve `needsConfirmation` con la lista y un
/// `pending` que hay que confirmar con `converter_start_confirmed` (o descartar). Con `overwrite` también se
/// pide confirmación si hay salidas existentes que se reemplazarían (`overwriteFiles`).
#[tauri::command]
pub async fn converter_start(
    app: AppHandle,
    state: State<'_, ConverterState>,
    paths: Vec<String>,
    options: StartOptions,
) -> Result<StartOutcome, String> {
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
    let recursive = plan.recursive;
    let expansion = tauri::async_runtime::spawn_blocking(move || expand(&inputs, recursive))
        .await
        .map_err(|_| "state".to_string())?;
    let files = risk_files(&expansion.entries);
    let overwrite_files = overwrite_targets(&expansion.entries, &plan);
    if files.is_empty() && overwrite_files.is_empty() {
        return Ok(StartOutcome::Started {
            job: spawn_job(&app, &state, expansion, plan),
        });
    }
    let pending = state.next_job.fetch_add(1, Ordering::Relaxed);
    let token = new_token(pending);
    if let Ok(mut map) = state.pending.lock() {
        // Un aviso cerrado sin descartar deja su entrada: se expulsa la más antigua antes de guardar otra.
        evict_pending(&mut map);
        map.insert(
            pending,
            PendingStart {
                expansion,
                plan,
                token: token.clone(),
            },
        );
    } else {
        return Err("state".into());
    }
    Ok(StartOutcome::NeedsConfirmation {
        pending,
        token,
        files,
        threshold_bytes: RISK_FILE_BYTES,
        overwrite_files,
    })
}

/// Confirma un inicio pendiente. `remove` lista las rutas de riesgo que el usuario quita de la cola
/// («Quitar»); con `remove` vacío se convierten todas («Continuar con todos»). Las quitadas quedan
/// como «Omitido» en la cola. Devuelve el id del trabajo.
#[tauri::command]
pub fn converter_start_confirmed(
    app: AppHandle,
    state: State<'_, ConverterState>,
    pending: u64,
    token: String,
    remove: Vec<String>,
) -> Result<u64, String> {
    let start = {
        let mut map = state.pending.lock().map_err(|_| "state".to_string())?;
        take_pending(&mut map, pending, &token)
    }
    .ok_or_else(|| "pendingNotFound".to_string())?;
    let PendingStart { expansion, plan, .. } = start;
    let expansion = apply_removals(expansion, &remove);
    Ok(spawn_job(&app, &state, expansion, plan))
}

/// Deja sitio para un inicio pendiente nuevo: expulsa los más antiguos (menor id) hasta quedar por debajo
/// de [`MAX_PENDING_STARTS`].
fn evict_pending(map: &mut HashMap<u64, PendingStart>) {
    while map.len() >= MAX_PENDING_STARTS {
        let Some(&oldest) = map.keys().min() else { break };
        map.remove(&oldest);
    }
}

/// Saca un inicio pendiente si el token coincide. Un token erróneo no consume el pendiente.
fn take_pending(map: &mut HashMap<u64, PendingStart>, pending: u64, token: &str) -> Option<PendingStart> {
    if map.get(&pending).is_some_and(|p| p.token == token) {
        map.remove(&pending)
    } else {
        None
    }
}

/// Marca como «quitado de la cola» las entradas cuyas rutas figuran en `remove` (las de riesgo).
fn apply_removals(mut expansion: Expansion, remove: &[String]) -> Expansion {
    if remove.is_empty() {
        return expansion;
    }
    let removed: HashSet<&str> = remove.iter().map(String::as_str).collect();
    expansion.entries = expansion
        .entries
        .into_iter()
        .map(|e| match e {
            Entry::File(p) if removed.contains(p.display().to_string().as_str()) => Entry::Skipped(p, "removedByUser"),
            other => other,
        })
        .collect();
    expansion
}

/// Descarta un inicio pendiente sin convertir nada (el usuario cerró el aviso).
#[tauri::command]
pub fn converter_discard_pending(state: State<'_, ConverterState>, pending: u64, token: String) -> Result<(), String> {
    let mut map = state.pending.lock().map_err(|_| "state".to_string())?;
    let _ = take_pending(&mut map, pending, &token);
    Ok(())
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
    let (plan, expansion) = {
        let jobs = state.jobs.lock().map_err(|_| "state".to_string())?;
        let rec = jobs.get(&job).ok_or_else(|| "jobNotFound".to_string())?;
        let known = rec.files.lock().map_err(|_| "state".to_string())?.contains(&path);
        if !known {
            return Err("fileNotInJob".into());
        }
        let expansion = Expansion {
            entries: vec![Entry::File(path)],
            notices: Notices::default(),
        };
        (rec.plan.clone(), expansion)
    };
    Ok(spawn_job(&app, &state, expansion, plan))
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
            ocr: false,
            ocr_embedded: false,
            markitdown: false,
            markitdown_endpoint: String::new(),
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
            ocr: false,
            ocr_embedded: false,
            markitdown: false,
            markitdown_endpoint: String::new(),
        };
        let out = choose_output(&plan, &dir.path().join("a.txt"), &HashSet::new()).unwrap();
        assert_eq!(out, dir.path().join("a.md"));
    }

    #[test]
    fn pages_are_placed_by_index_and_bounded() {
        let v = json!({"pages": [{"index": 1, "text": "dos"}, {"index": 0, "text": "uno"}]});
        let texts: Vec<String> = parse_pages(&v).unwrap().into_iter().map(|p| p.text).collect();
        assert_eq!(texts, vec!["uno", "dos"]);
        assert!(parse_pages(&json!({})).is_err());
        assert!(parse_pages(&json!({"pages": [{"index": 5, "text": "x"}]})).is_err());
    }

    /// Geometría de `pdf_text`: área = ancho × alto, imágenes acotadas por el worker; campos ausentes o
    /// negativos son «desconocidos» (cero), nunca error.
    #[test]
    fn pages_carry_geometry_and_tolerate_missing_fields() {
        let v = json!({"pages": [
            {"index": 0, "text": "a", "width_pt": 612.0, "height_pt": 792.0, "image_area_pt2": 1000.5},
            {"index": 1, "text": "", "width_pt": -3.0, "height_pt": 10.0},
        ]});
        let pages = parse_pages(&v).unwrap();
        assert!((pages[0].geometry.area_pt2 - 612.0 * 792.0).abs() < 1.0);
        assert!((pages[0].geometry.image_area_pt2 - 1000.5).abs() < 0.01);
        assert_eq!(pages[1].geometry, PageGeometry::default());
    }

    #[test]
    fn ocr_text_and_frames_are_parsed() {
        assert_eq!(parse_ocr_text(&json!({"text": "hola"})).unwrap(), "hola");
        assert!(parse_ocr_text(&json!({"lines": []})).is_err());
        assert_eq!(parse_image_frames(&json!({"frames": 3, "width": 1})).unwrap(), 3);
        assert!(parse_image_frames(&json!({"frames": 0})).is_err());
        assert!(parse_image_frames(&json!({})).is_err());
    }

    /// `skipped: true` → sin texto (la política de tamaño del worker omitió la imagen).
    #[test]
    fn skipped_image_yields_no_text() {
        assert_eq!(
            parse_image_text(&json!({"skipped": true, "skip_reason": "small", "text": ""})).unwrap(),
            None
        );
        assert_eq!(
            parse_image_text(&json!({"skipped": false, "text": "factura"})).unwrap(),
            Some("factura".to_owned())
        );
        assert!(parse_image_text(&json!({"skipped": false})).is_err());
    }

    #[test]
    fn ocr_remote_errors_map_to_convert_errors() {
        let remote = |code: &str| WorkerError::Remote {
            code: code.into(),
            message: "m".into(),
        };
        assert_eq!(map_ocr_error(remote("ocr_unavailable")), ConvertError::OcrUnavailable);
        assert_eq!(map_ocr_error(WorkerError::Cancelled), ConvertError::Cancelled);
        assert_eq!(
            map_ocr_error(remote("limit_pages")),
            ConvertError::Limit("pdfPages".into())
        );
        // `bad_input` y `limit_pixels`: detalle fijo, sin el mensaje crudo del worker ("m" aquí).
        assert_eq!(
            map_ocr_error(remote("bad_input")),
            ConvertError::Corrupt(DETAIL_IMAGE_UNSUPPORTED.into())
        );
        assert_eq!(
            map_ocr_error(remote("limit_pixels")),
            ConvertError::Limit("ocrPixels".into())
        );
        assert!(matches!(map_ocr_error(remote("internal")), ConvertError::Io(_)));
        assert!(matches!(map_ocr_error(WorkerError::Timeout), ConvertError::Io(_)));
        // El código que la UI recibe en JSON.
        let v = serde_json::to_value(ConvertError::OcrUnavailable).unwrap();
        assert_eq!(v["kind"], "ocrUnavailable");
    }

    #[test]
    fn image_extension_follows_the_file_signature() {
        assert_eq!(image_extension(b"\x89PNG\r\n\x1a\nxxxx"), "png");
        assert_eq!(image_extension(&[0xFF, 0xD8, 0xFF, 0xE0]), "jpg");
        assert_eq!(image_extension(b"BMxxxx"), "bmp");
        assert_eq!(image_extension(b"II*\0xxxx"), "tif");
        assert_eq!(image_extension(b"MM\0*xxxx"), "tif");
        assert_eq!(image_extension(b"GIF89a"), "gif");
        assert_eq!(image_extension(b"RIFF\0\0\0\0WEBPVP8 "), "webp");
        assert_eq!(image_extension(b"no es imagen"), "img");
        assert_eq!(image_extension(b""), "img");
    }

    /// El temporal existe mientras vive el guardián y desaparece al soltarlo.
    #[test]
    fn temp_image_is_removed_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let tmp_dir = dir.path().join("tmp");
        let path = {
            let tmp = TempImage::write(&tmp_dir, b"\x89PNG\r\n\x1a\nabc").unwrap();
            assert!(Path::new(&tmp.path_string()).is_file());
            assert!(tmp.path_string().ends_with(".png"));
            PathBuf::from(tmp.path_string())
        };
        assert!(!path.exists());
        assert!(std::fs::read_dir(&tmp_dir).unwrap().next().is_none());
    }

    /// `WorkerOcr` con un worker que nunca se llama: solo se prueban las escrituras de temporales.
    fn ocr_in(dir: &Path) -> WorkerOcr {
        let spec = ac_workerhost::WorkerSpec::new(
            std::env::temp_dir().join("no-existe-ac-worker.exe"),
            ac_workerhost::Role::Ocr,
            std::env::temp_dir(),
        );
        WorkerOcr::new(WorkerHandle::new(spec), dir.to_path_buf(), CancellationToken::new())
    }

    fn count_files(dir: &Path) -> usize {
        std::fs::read_dir(dir).map(|rd| rd.count()).unwrap_or(0)
    }

    /// La misma imagen reutiliza el temporal (una sola escritura); otra imagen lo reemplaza y borra el anterior.
    #[test]
    fn same_image_is_written_once_and_the_cache_keeps_one_temp() {
        let dir = tempfile::tempdir().unwrap();
        let tmp_dir = dir.path().join("tmp");
        let ocr = ocr_in(&tmp_dir);
        let a = b"\x89PNG\r\n\x1a\nimagen-a".to_vec();
        let p1 = ocr.temp_path(&a).unwrap();
        let p2 = ocr.temp_path(&a).unwrap();
        assert_eq!(p1, p2);
        assert_eq!(count_files(&tmp_dir), 1);
        assert_eq!(ocr.written.load(Ordering::Relaxed), a.len() as u64);
        let b = b"\xFF\xD8\xFFimagen-b".to_vec();
        let p3 = ocr.temp_path(&b).unwrap();
        assert_ne!(p1, p3);
        assert!(!Path::new(&p1).exists());
        assert!(Path::new(&p3).is_file());
        assert_eq!(count_files(&tmp_dir), 1);
        // Volver a la primera imagen la escribe de nuevo (solo se cachea la última).
        ocr.temp_path(&a).unwrap();
        assert_eq!(
            ocr.written.load(Ordering::Relaxed),
            (a.len() + b.len() + a.len()) as u64
        );
        drop(ocr);
        assert!(std::fs::read_dir(&tmp_dir).unwrap().next().is_none());
    }

    /// El presupuesto es por documento: lo que supera `MAX_OCR_BYTES_PER_DOC` se rechaza con `ocrBytes`,
    /// y un acierto de caché no consume presupuesto.
    #[test]
    fn ocr_bytes_budget_is_per_document() {
        let dir = tempfile::tempdir().unwrap();
        let tmp_dir = dir.path().join("tmp");
        let ocr = ocr_in(&tmp_dir);
        let small = b"abcd".to_vec();
        ocr.written.store(MAX_OCR_BYTES_PER_DOC - 4, Ordering::Relaxed);
        ocr.temp_path(&small).unwrap();
        assert_eq!(ocr.written.load(Ordering::Relaxed), MAX_OCR_BYTES_PER_DOC);
        // Acierto de caché: no suma bytes y no falla aunque el presupuesto esté agotado.
        ocr.temp_path(&small).unwrap();
        assert_eq!(ocr.written.load(Ordering::Relaxed), MAX_OCR_BYTES_PER_DOC);
        let other = b"efgh".to_vec();
        assert_eq!(
            ocr.temp_path(&other).unwrap_err(),
            ConvertError::Limit("ocrBytes".into())
        );
        // Otro documento (otra instancia) empieza con su propio presupuesto.
        let fresh = ocr_in(&tmp_dir);
        assert!(fresh.temp_path(&other).is_ok());
    }

    /// Al arrancar se borran los `ocr-*.*` de otros pids (incluidos los de nombre raro) y se conservan los
    /// del pid propio y los ajenos al patrón.
    #[test]
    fn sweep_removes_only_temps_from_other_processes() {
        let dir = tempfile::tempdir().unwrap();
        let own = std::process::id();
        let other = own.wrapping_add(1);
        let write = |name: String| std::fs::write(dir.path().join(name), b"x").unwrap();
        write(format!("ocr-{own}-0.png"));
        write(format!("ocr-{other}-0.png"));
        write(format!("ocr-{}-7.jpg", other.wrapping_add(1)));
        write("ocr-raro.png".to_owned());
        write("notas.txt".to_owned());
        assert_eq!(sweep_stale_temps(dir.path(), own), 3);
        assert!(dir.path().join(format!("ocr-{own}-0.png")).is_file());
        assert!(dir.path().join("notas.txt").is_file());
        assert_eq!(count_files(dir.path()), 2);
        // Directorio inexistente: no es un error.
        assert_eq!(sweep_stale_temps(&dir.path().join("no-existe"), own), 0);
    }

    /// Los archivos no soportados ocupan filas (acotadas) pero no el cupo de archivos convertibles.
    #[test]
    fn quota_counts_supported_files_only() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..3 {
            std::fs::write(dir.path().join(format!("a{i}.bin")), b"x").unwrap();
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

    fn file_of(dir: &Path, name: &str, bytes: usize) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, vec![b'x'; bytes]).unwrap();
        p
    }

    #[test]
    fn risk_threshold_is_one_constant_of_70_mib() {
        assert_eq!(RISK_FILE_BYTES, 70 * 1024 * 1024);
    }

    #[test]
    fn risk_list_flags_only_files_over_the_threshold() {
        let dir = tempfile::tempdir().unwrap();
        let big = file_of(dir.path(), "grande.pdf", 11);
        let small = file_of(dir.path(), "pequeno.pdf", 10);
        let entries = vec![
            Entry::File(big.clone()),
            Entry::File(small),
            Entry::Skipped(dir.path().join("x.bin"), "unsupportedExtension"),
        ];
        // Umbral de prueba (10 bytes): la comparación es estricta, «mayor que».
        let risk = risk_files_over(&entries, 10);
        assert_eq!(risk.len(), 1);
        assert_eq!(risk[0].path, big.display().to_string());
        assert_eq!(risk[0].size, 11);
        assert!(risk_files_over(&entries, 11).is_empty());
        // Con el umbral de producción, un archivo de unos bytes no entra.
        assert!(risk_files(&entries).is_empty());
    }

    #[test]
    fn ods_and_xls_have_no_size_warning() {
        let dir = tempfile::tempdir().unwrap();
        let entries: Vec<Entry> = ["hoja.ods", "vieja.XLS", "otra.xlsx", "doc.pdf"]
            .iter()
            .map(|n| Entry::File(file_of(dir.path(), n, 20)))
            .collect();
        let risk = risk_files_over(&entries, 10);
        let names: Vec<&str> = risk
            .iter()
            .map(|r| r.path.rsplit(['/', '\\']).next().unwrap())
            .collect();
        assert_eq!(names, vec!["otra.xlsx", "doc.pdf"]);
        assert!(exempt_from_size_warning(Path::new("a.ods")));
        assert!(exempt_from_size_warning(Path::new("a.XLS")));
        assert!(!exempt_from_size_warning(Path::new("a.xlsx")));
    }

    #[test]
    fn start_outcome_serializes_for_the_ui() {
        let v = serde_json::to_value(StartOutcome::Started { job: 3 }).unwrap();
        assert_eq!(v, json!({"status": "started", "job": 3}));
        let v = serde_json::to_value(StartOutcome::NeedsConfirmation {
            pending: 9,
            token: "t".into(),
            files: vec![RiskFile {
                path: "C:/a.pdf".into(),
                size: 80,
            }],
            threshold_bytes: RISK_FILE_BYTES,
            overwrite_files: vec!["C:/a.md".into()],
        })
        .unwrap();
        assert_eq!(v["status"], "needsConfirmation");
        assert_eq!(v["pending"], 9);
        assert_eq!(v["files"][0]["size"], 80);
        assert_eq!(v["overwriteFiles"][0], "C:/a.md");
        assert_eq!(v["thresholdBytes"], RISK_FILE_BYTES);
    }

    #[test]
    fn confirmation_tokens_differ_per_start() {
        assert_ne!(new_token(1), new_token(1));
        assert_ne!(new_token(1), new_token(2));
    }

    fn pending_with(token: &str) -> PendingStart {
        PendingStart {
            expansion: Expansion::default(),
            plan: Plan {
                out_dir: None,
                naming: OutputNaming::StemThenFullName,
                overwrite: false,
                recursive: false,
                ocr: false,
                ocr_embedded: false,
                markitdown: false,
                markitdown_endpoint: String::new(),
            },
            token: token.into(),
        }
    }

    #[test]
    fn pending_starts_are_bounded_and_the_oldest_is_evicted() {
        let mut map = HashMap::new();
        for id in 1..=(MAX_PENDING_STARTS as u64 * 3) {
            evict_pending(&mut map);
            map.insert(id, pending_with("t"));
            assert!(map.len() <= MAX_PENDING_STARTS);
        }
        assert_eq!(map.len(), MAX_PENDING_STARTS);
        let newest = MAX_PENDING_STARTS as u64 * 3;
        assert!(map.contains_key(&newest));
        assert!(!map.contains_key(&1));
    }

    #[test]
    fn overwrite_targets_list_only_existing_outputs_when_overwrite_is_on() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.md"), b"mio").unwrap();
        std::fs::write(dir.path().join("a.txt"), b"entrada").unwrap();
        std::fs::write(dir.path().join("b.txt"), b"entrada").unwrap();
        let entries = entries_of(&[dir.path().join("a.txt"), dir.path().join("b.txt")], false);
        let mut plan = Plan {
            out_dir: Some(dir.path().to_path_buf()),
            naming: OutputNaming::StemThenFullName,
            overwrite: false,
            recursive: false,
            ocr: false,
            ocr_embedded: false,
            markitdown: false,
            markitdown_endpoint: String::new(),
        };
        // Sin overwrite nunca hay salidas a reemplazar.
        assert!(overwrite_targets(&entries, &plan).is_empty());
        plan.overwrite = true;
        let listed = overwrite_targets(&entries, &plan);
        assert_eq!(listed, vec![dir.path().join("a.md").display().to_string()]);
    }

    #[test]
    fn pending_start_needs_its_token_and_is_consumed_once() {
        let mut map = HashMap::new();
        map.insert(4, pending_with("secreto"));
        // Un token erróneo no consume el pendiente.
        assert!(take_pending(&mut map, 4, "otro").is_none());
        assert!(take_pending(&mut map, 5, "secreto").is_none());
        assert!(take_pending(&mut map, 4, "secreto").is_some());
        // Ya consumido: una segunda confirmación no arranca nada.
        assert!(take_pending(&mut map, 4, "secreto").is_none());
    }

    #[test]
    fn removed_risk_files_become_skipped_and_the_rest_stays() {
        let a = PathBuf::from("C:/x/grande.pdf");
        let b = PathBuf::from("C:/x/normal.docx");
        let exp = Expansion {
            entries: vec![Entry::File(a.clone()), Entry::File(b.clone())],
            notices: Notices::default(),
        };
        let out = apply_removals(exp.clone(), &[a.display().to_string()]);
        assert_eq!(
            out.entries,
            vec![Entry::Skipped(a, "removedByUser"), Entry::File(b.clone())]
        );
        // Sin quitadas la cola no cambia.
        assert_eq!(apply_removals(exp.clone(), &[]).entries, exp.entries);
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

#[cfg(test)]
mod markitdown_plan_tests {
    use super::*;
    use ac_core::settings::{ConverterSettings, MarkItDownSettings};

    fn with_markitdown(enabled: bool, endpoint: &str) -> ConverterSettings {
        ConverterSettings {
            markitdown: MarkItDownSettings {
                enabled,
                endpoint: endpoint.into(),
            },
            ..ConverterSettings::default()
        }
    }

    #[test]
    fn markitdown_needs_switch_on_and_an_endpoint() {
        let none = resolve_plan(&with_markitdown(true, ""), &StartOptions::default()).unwrap();
        assert!(!none.markitdown, "sin endpoint no hay MarkItDown");

        let on = resolve_plan(
            &with_markitdown(true, "http://127.0.0.1:8765/"),
            &StartOptions::default(),
        )
        .unwrap();
        assert!(on.markitdown);
        assert_eq!(on.markitdown_endpoint, "http://127.0.0.1:8765");

        let off_setting = resolve_plan(
            &with_markitdown(false, "http://127.0.0.1:8765"),
            &StartOptions::default(),
        )
        .unwrap();
        assert!(!off_setting.markitdown, "interruptor guardado apagado");

        let off_job = resolve_plan(
            &with_markitdown(true, "http://127.0.0.1:8765"),
            &StartOptions {
                markitdown: Some(false),
                ..StartOptions::default()
            },
        )
        .unwrap();
        assert!(!off_job.markitdown, "interruptor de la ventana apagado");
    }

    #[test]
    fn unreachable_service_falls_back_with_a_warning() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let plan = resolve_plan(
            &with_markitdown(true, &format!("http://127.0.0.1:{port}")),
            &StartOptions::default(),
        )
        .unwrap();
        let (client, warning) = probe_markitdown(&plan);
        assert!(client.is_none());
        assert_eq!(warning, Some("markitdownUnavailable"));

        let off = resolve_plan(&with_markitdown(false, ""), &StartOptions::default()).unwrap();
        let (client, warning) = probe_markitdown(&off);
        assert!(client.is_none() && warning.is_none());
    }
}
