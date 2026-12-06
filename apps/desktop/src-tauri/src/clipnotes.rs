//! ClipNotes en la bandeja: estado de la biblioteca (`ac_clipnotes::Library`), comandos para la UI
//! y la memoria del tamaño de la ventana.
//!
//! - La biblioteca se construye a partir de `settings.clipnotes` (raíz, extensiones, ocultar
//!   extensiones) y se reconstruye cuando cambia la configuración.
//! - Las operaciones de disco se ejecutan en `spawn_blocking`: nunca en el hilo principal. Eso
//!   incluye abrir la biblioteca (`Library::open` puede tardar decenas de segundos con una unidad
//!   de red desconectada): se abre sin sostener el cerrojo del estado y con reintento espaciado.
//! - Cada cambio de raíz incrementa la *generación* de la biblioteca; las operaciones que modifican
//!   archivos llevan la generación que vio la UI y se rechazan si la raíz cambió entretanto.
//! - Búsqueda con *generation id*: cada búsqueda nueva cancela la anterior (bandera compartida) y
//!   una petición más antigua que la última recibida se descarta sin buscar.
//! - El tamaño de la ventana se guarda **solo al ocultar/cerrar**, solo si cambió y con debounce
//!   (CN-5: nunca en cada evento de resize).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use ac_clipnotes::{ClipError, Entry, Library, LibraryOptions, Listing, NoteDoc, SearchLimits, SearchResult};
use ac_core::settings::ClipNotesSettings;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, PhysicalSize, State, WebviewWindow};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::state::AppState;
use crate::windows::{self, WindowKind};

/// Evento emitido a la ventana de ClipNotes cada vez que se muestra (atajo, bandeja, menú).
pub const CLIPNOTES_SHOWN: &str = "clipnotes-shown";
/// Tras copiar, la ventana se oculta pasado este tiempo (deja ver el aviso «Copiado»).
const COPY_HIDE_DELAY: Duration = Duration::from_millis(450);
/// Debounce de la escritura del tamaño de la ventana tras ocultarla.
const SIZE_PERSIST_DEBOUNCE: Duration = Duration::from_millis(600);
/// Límites de tamaño aceptados por `validate::validate` (`clipnotes.windowWidth/Height`).
const MIN_SIZE: u32 = 300;
const MAX_SIZE: u32 = 4000;
/// Máximo de caracteres de una vista previa pedida por la UI.
const MAX_PREVIEW_CHARS: usize = 2000;
/// Con la raíz ausente no se vuelve a sondear antes de este tiempo (salvo «Reintentar»).
const ROOT_RETRY_BACKOFF: Duration = Duration::from_secs(15);

// ---------------------------------------------------------------------------------------------
// Lógica pura (con pruebas)
// ---------------------------------------------------------------------------------------------

/// Ajusta un tamaño lógico a los límites válidos de la configuración.
pub fn clamp_size(width: f64, height: f64) -> (u32, u32) {
    let c = |v: f64| {
        if v.is_finite() {
            (v.round() as i64).clamp(MIN_SIZE as i64, MAX_SIZE as i64) as u32
        } else {
            MIN_SIZE
        }
    };
    (c(width), c(height))
}

/// Memoria del tamaño de la ventana de ClipNotes.
///
/// El tamaño solo se observa al ocultar/cerrar (nunca en cada resize). `schedule` decide si hay
/// que escribir y devuelve un número de generación; `commit` solo acepta la última generación, así
/// varias ocultaciones seguidas producen **una** escritura (debounce).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizeMemory {
    persisted: (u32, u32),
    current: Option<(u32, u32)>,
    generation: u64,
}

impl SizeMemory {
    pub fn new(persisted: (u32, u32)) -> Self {
        Self {
            persisted,
            current: None,
            generation: 0,
        }
    }

    /// Registra el tamaño actual (al ocultar o cerrar).
    pub fn observe(&mut self, size: (u32, u32)) {
        self.current = Some(size);
    }

    /// Tamaño a aplicar al volver a mostrar: el último observado, aunque aún no esté en disco.
    pub fn effective(&self) -> (u32, u32) {
        self.current.unwrap_or(self.persisted)
    }

    /// `Some(generación)` si el tamaño observado difiere del guardado y hay que programar una
    /// escritura; `None` si no cambió.
    pub fn schedule(&mut self) -> Option<u64> {
        match self.current {
            Some(c) if c != self.persisted => {
                self.generation += 1;
                Some(self.generation)
            }
            _ => None,
        }
    }

    /// Al vencer el debounce: devuelve el tamaño a escribir si `generation` sigue siendo la última
    /// y el tamaño sigue difiriendo de lo guardado. Lo marca como guardado.
    pub fn commit(&mut self, generation: u64) -> Option<(u32, u32)> {
        if generation != self.generation {
            return None;
        }
        let c = self.current.filter(|c| *c != self.persisted)?;
        self.persisted = c;
        Some(c)
    }

    /// La configuración cambió por otra vía (p. ej. ventana de Configuración).
    pub fn sync_persisted(&mut self, persisted: (u32, u32)) {
        self.persisted = persisted;
    }
}

/// Búsqueda en curso: generación y bandera de cancelación.
#[derive(Debug, Default)]
pub struct SearchSlot {
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
}

impl SearchSlot {
    /// Empieza la búsqueda `generation`: cancela la anterior y devuelve la bandera nueva.
    /// `None` si llega una generación más antigua que la última vista (petición obsoleta).
    pub fn begin(&mut self, generation: u64) -> Option<Arc<AtomicBool>> {
        if generation < self.generation {
            return None;
        }
        if let Some(prev) = self.cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        self.generation = generation;
        let flag = Arc::new(AtomicBool::new(false));
        self.cancel = Some(flag.clone());
        Some(flag)
    }

    /// `true` si `generation` es la última búsqueda empezada.
    pub fn is_current(&self, generation: u64) -> bool {
        generation == self.generation
    }

    /// Termina la búsqueda `generation` (suelta la bandera si sigue siendo la actual).
    pub fn finish(&mut self, generation: u64) {
        if self.is_current(generation) {
            self.cancel = None;
        }
    }
}

/// Clave de configuración que obliga a reconstruir la biblioteca.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LibraryKey {
    root: Option<PathBuf>,
    extensions: Vec<String>,
    strip_extensions: bool,
}

impl LibraryKey {
    fn from_settings(s: &ClipNotesSettings) -> Self {
        Self {
            root: s.root.clone(),
            extensions: s.extensions.clone(),
            strip_extensions: s.strip_extensions,
        }
    }
}

/// Estado de la biblioteca para la UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LibraryStatus {
    /// Lista para usar.
    Ready,
    /// Sin carpeta configurada: la UI muestra la bienvenida con «Elegir carpeta».
    NoRoot,
    /// La carpeta configurada no existe o no es accesible.
    RootMissing,
}

#[derive(Debug)]
struct LibrarySlot {
    key: Option<LibraryKey>,
    library: Option<Library>,
    status: LibraryStatus,
    /// Se incrementa cada vez que cambia la raíz configurada.
    generation: u64,
    /// Último intento de abrir la raíz (para espaciar los reintentos con la raíz ausente).
    last_probe: Option<Instant>,
}

/// `true` si hay que (re)abrir la biblioteca para `key`.
fn needs_open(slot: &LibrarySlot, key: &LibraryKey, force_retry: bool, now: Instant) -> bool {
    if slot.key.as_ref() != Some(key) {
        return true;
    }
    if slot.status != LibraryStatus::RootMissing {
        return false;
    }
    force_retry
        || slot
            .last_probe
            .is_none_or(|t| now.duration_since(t) >= ROOT_RETRY_BACKOFF)
}

/// Estado de ClipNotes (gestionado por Tauri junto a [`AppState`]).
pub struct ClipNotesState {
    slot: RwLock<LibrarySlot>,
    /// Serializa las aperturas de la biblioteca (se sostiene durante `Library::open`, que puede
    /// bloquear; el cerrojo `slot` no).
    open_lock: Mutex<()>,
    /// Última carpeta listada (solo en memoria).
    last_rel: Mutex<String>,
    search: Mutex<SearchSlot>,
    /// Hay un diálogo/editor abierto en la UI: no ocultar al perder el foco.
    modal: AtomicBool,
    size: Mutex<SizeMemory>,
}

impl ClipNotesState {
    /// Crea el estado **sin** abrir la biblioteca (no toca el disco: se llama antes de que
    /// arranque el bucle de eventos). La apertura la hace [`apply_settings_in_background`] o la
    /// primera llamada a `clipnotes_state`.
    pub fn new(cfg: &ClipNotesSettings) -> Self {
        Self {
            slot: RwLock::new(LibrarySlot {
                key: None,
                library: None,
                status: LibraryStatus::NoRoot,
                generation: 0,
                last_probe: None,
            }),
            open_lock: Mutex::new(()),
            last_rel: Mutex::new(String::new()),
            search: Mutex::new(SearchSlot::default()),
            modal: AtomicBool::new(false),
            size: Mutex::new(SizeMemory::new((cfg.window_width, cfg.window_height))),
        }
    }

    /// Reconstruye la biblioteca si cambió la raíz, las extensiones u «ocultar extensiones», o si
    /// la raíz faltaba (puede haber aparecido; como mucho cada [`ROOT_RETRY_BACKOFF`]).
    /// Devuelve `true` si se reconstruyó. **Bloquea** (E/S de disco): no llamar desde el hilo
    /// principal.
    pub fn apply_settings(&self, cfg: &ClipNotesSettings) -> bool {
        self.apply_settings_with(cfg, false)
    }

    /// Como [`Self::apply_settings`]; `force_retry` ignora la espera entre reintentos.
    pub fn apply_settings_with(&self, cfg: &ClipNotesSettings, force_retry: bool) -> bool {
        if let Ok(mut size) = self.size.lock() {
            size.sync_persisted((cfg.window_width, cfg.window_height));
        }
        let key = LibraryKey::from_settings(cfg);
        let Ok(_opening) = self.open_lock.lock() else {
            return false;
        };
        let root_changed = {
            let Ok(slot) = self.slot.read() else { return false };
            if !needs_open(&slot, &key, force_retry, Instant::now()) {
                return false;
            }
            slot.key.as_ref().map(|k| &k.root) != Some(&key.root)
        };
        // Sin el cerrojo `slot`: las demás órdenes siguen funcionando mientras se abre.
        let (library, status) = match &key.root {
            None => (None, LibraryStatus::NoRoot),
            Some(root) => match Library::open(
                root,
                LibraryOptions {
                    extensions: key.extensions.clone(),
                    strip_extensions: key.strip_extensions,
                },
            ) {
                Ok(lib) => (Some(lib), LibraryStatus::Ready),
                Err(e) => {
                    tracing::warn!(root = %root.display(), error = %e, "carpeta de ClipNotes no disponible");
                    (None, LibraryStatus::RootMissing)
                }
            },
        };
        tracing::info!(?status, root = ?key.root, "biblioteca de ClipNotes preparada");
        let Ok(mut slot) = self.slot.write() else { return false };
        slot.library = library;
        slot.status = status;
        slot.key = Some(key);
        slot.last_probe = Some(Instant::now());
        if root_changed {
            slot.generation += 1;
        }
        drop(slot);
        if root_changed && let Ok(mut last) = self.last_rel.lock() {
            last.clear();
        }
        true
    }

    /// Si la biblioteca estaba lista pero su raíz ya no existe (unidad desconectada, carpeta
    /// renombrada o borrada), pasa a [`LibraryStatus::RootMissing`]. Bloquea (E/S).
    fn check_root_alive(&self) {
        let Some(root) = self
            .slot
            .read()
            .ok()
            .and_then(|s| s.library.as_ref().map(|l| l.root().to_path_buf()))
        else {
            return;
        };
        if root.is_dir() {
            return;
        }
        let Ok(_opening) = self.open_lock.lock() else { return };
        if let Ok(mut slot) = self.slot.write()
            && slot.library.as_ref().is_some_and(|l| l.root() == root)
        {
            tracing::warn!(root = %root.display(), "la carpeta de ClipNotes ya no está disponible");
            slot.library = None;
            slot.status = LibraryStatus::RootMissing;
            slot.last_probe = Some(Instant::now());
        }
    }

    fn library(&self) -> Result<Library, CmdError> {
        self.library_gen(None).map(|(l, _)| l)
    }

    /// Biblioteca actual y su generación. Con `expected = Some(g)` falla con
    /// [`OtherError::LibraryChanged`] si la raíz cambió desde que la UI vio la generación `g`.
    fn library_gen(&self, expected: Option<u64>) -> Result<(Library, u64), CmdError> {
        let slot = self
            .slot
            .read()
            .map_err(|_| CmdError::Other(OtherError::Internal("estado envenenado".into())))?;
        if let Some(g) = expected
            && g != slot.generation
        {
            return Err(CmdError::Other(OtherError::LibraryChanged));
        }
        let lib = slot.library.clone().ok_or(CmdError::Other(OtherError::NoLibrary))?;
        Ok((lib, slot.generation))
    }

    fn generation(&self) -> u64 {
        self.slot.read().map(|s| s.generation).unwrap_or(0)
    }

    pub fn is_modal(&self) -> bool {
        self.modal.load(Ordering::Relaxed)
    }

    /// Tamaño (lógico) con el que mostrar la ventana.
    pub fn effective_size(&self) -> Option<(u32, u32)> {
        self.size.lock().ok().map(|s| s.effective())
    }
}

// ---------------------------------------------------------------------------------------------
// Errores de los comandos
// ---------------------------------------------------------------------------------------------

/// Errores ajenos a `ClipError` (mismo formato `{kind, detail}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum OtherError {
    /// No hay biblioteca (sin carpeta o carpeta inexistente).
    NoLibrary,
    /// La carpeta raíz cambió desde que la UI cargó el elemento: la operación no se aplica.
    LibraryChanged,
    Clipboard(String),
    Internal(String),
}

/// Error devuelto a la UI: `ClipError` serializado tal cual u [`OtherError`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum CmdError {
    Clip(ClipError),
    Other(OtherError),
}

impl From<ClipError> for CmdError {
    fn from(e: ClipError) -> Self {
        CmdError::Clip(e)
    }
}

/// Ejecuta una operación de la biblioteca en un hilo de bloqueo.
async fn blocking<T, F>(state: &ClipNotesState, f: F) -> Result<T, CmdError>
where
    T: Send + 'static,
    F: FnOnce(Library) -> Result<T, ClipError> + Send + 'static,
{
    blocking_gen(state, None, f).await.map(|(v, _)| v)
}

/// Como [`blocking`], comprobando la generación de la biblioteca (`expected`) y devolviendo la
/// generación con la que se ejecutó.
async fn blocking_gen<T, F>(state: &ClipNotesState, expected: Option<u64>, f: F) -> Result<(T, u64), CmdError>
where
    T: Send + 'static,
    F: FnOnce(Library) -> Result<T, ClipError> + Send + 'static,
{
    let (lib, generation) = state.library_gen(expected)?;
    let out = run_blocking(move || f(lib)).await?.map_err(CmdError::from)?;
    Ok((out, generation))
}

async fn run_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, CmdError> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| CmdError::Other(OtherError::Internal(e.to_string())))
}

/// Aplica `settings.clipnotes` en un hilo de bloqueo (desde el hilo principal: arranque y
/// `save_settings`). `clipnotes_state` espera a esta apertura si sigue en curso.
pub fn apply_settings_in_background(app: &AppHandle, cfg: ClipNotesSettings) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<ClipNotesState>().apply_settings(&cfg);
    });
}

// ---------------------------------------------------------------------------------------------
// Comandos
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipNotesInfo {
    pub status: LibraryStatus,
    /// Raíz configurada (forma legible).
    pub root: Option<String>,
    pub last_rel: String,
    /// Generación de la biblioteca: la UI la devuelve en las operaciones que modifican archivos.
    pub generation: u64,
}

/// Estado para la UI. **Bloquea** (puede abrir la biblioteca): llamar en un hilo de bloqueo.
fn info(app: &AppHandle, state: &ClipNotesState, force_retry: bool) -> ClipNotesInfo {
    let cfg = app.state::<AppState>().store.get().clipnotes;
    // Si la carpeta faltaba, se reintenta (puede haberse vuelto a conectar).
    state.apply_settings_with(&cfg, force_retry);
    state.check_root_alive();
    let (status, root) = match state.slot.read() {
        Ok(s) => (
            s.status,
            s.library
                .as_ref()
                .map(|l| l.root_display())
                .or_else(|| cfg.root.clone())
                .map(|p| p.display().to_string()),
        ),
        Err(_) => (LibraryStatus::RootMissing, None),
    };
    ClipNotesInfo {
        status,
        root,
        last_rel: state.last_rel.lock().map(|g| g.clone()).unwrap_or_default(),
        generation: state.generation(),
    }
}

/// Estado de la biblioteca. Asíncrono: abrir la raíz puede tardar (unidad de red caída) y nunca
/// debe bloquear el hilo principal. `retry = true` («Reintentar») ignora la espera entre sondeos.
#[tauri::command]
pub async fn clipnotes_state(app: AppHandle, retry: Option<bool>) -> Result<ClipNotesInfo, CmdError> {
    let force = retry.unwrap_or(false);
    run_blocking(move || info(&app, &app.state::<ClipNotesState>(), force)).await
}

/// Selector de carpeta raíz (bienvenida). Guarda `settings.clipnotes.root` y avisa a las ventanas.
#[tauri::command]
pub async fn clipnotes_pick_root(
    app: AppHandle,
    window: WebviewWindow,
    title: Option<String>,
) -> Result<Option<ClipNotesInfo>, String> {
    let cn = app.state::<ClipNotesState>();
    // El diálogo nativo quita el foco a la ventana: no ocultarla mientras está abierto.
    let was_modal = cn.modal.swap(true, Ordering::Relaxed);
    let current = app.state::<AppState>().store.get().clipnotes.root;
    let mut dialog = window.dialog().file().set_parent(&window);
    if let Some(t) = title {
        dialog = dialog.set_title(t);
    }
    if let Some(p) = current.filter(|p| p.is_dir()) {
        dialog = dialog.set_directory(p);
    }
    let picked = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_folder())
        .await
        .map_err(|e| e.to_string());
    cn.modal.store(was_modal, Ordering::Relaxed);
    let _ = window.set_focus();
    let Some(fp) = picked? else { return Ok(None) };
    let path = fp.into_path().map_err(|e| e.to_string())?;
    if !path.is_dir() {
        return Err("folderNotFound".into());
    }
    let state = app.state::<AppState>();
    let saved = state
        .store
        .update(|s| s.clipnotes.root = Some(path.clone()))
        .map_err(|e| format!("{e:#}"))?;
    let app2 = app.clone();
    let cfg = saved.clipnotes.clone();
    let out = run_blocking(move || {
        let cn = app2.state::<ClipNotesState>();
        cn.apply_settings_with(&cfg, true);
        info(&app2, &cn, false)
    })
    .await
    .map_err(|e| format!("{e:?}"))?;
    if let Err(e) = app.emit(crate::commands::SETTINGS_CHANGED, &saved) {
        tracing::warn!(error = %e, "no se pudo emitir settings-changed");
    }
    tracing::info!(root = %path.display(), "carpeta de ClipNotes elegida");
    Ok(Some(out))
}

#[tauri::command]
pub async fn clipnotes_list(state: State<'_, ClipNotesState>, rel: String) -> Result<Listing, CmdError> {
    let (listing, generation) = blocking_gen(&state, None, move |lib| lib.list(&rel)).await?;
    // Solo si la raíz no cambió mientras se listaba (no mezclar rutas de otra raíz).
    if state.generation() == generation
        && let Ok(mut last) = state.last_rel.lock()
    {
        last.clone_from(&listing.rel);
    }
    Ok(listing)
}

/// Abre una nota en el editor: texto, versión (detección de conflictos) y si es de solo lectura
/// por tener bytes no decodificables.
#[tauri::command]
pub async fn clipnotes_open_note(
    state: State<'_, ClipNotesState>,
    rel: String,
    lib_gen: Option<u64>,
) -> Result<NoteDoc, CmdError> {
    blocking_gen(&state, lib_gen, move |lib| lib.open_note(&rel))
        .await
        .map(|(d, _)| d)
}

/// Lee una nota. `maxChars` recorta el resultado (vistas previas).
#[tauri::command]
pub async fn clipnotes_read(
    state: State<'_, ClipNotesState>,
    rel: String,
    max_chars: Option<usize>,
) -> Result<String, CmdError> {
    let text = blocking(&state, move |lib| lib.read(&rel)).await?;
    Ok(match max_chars {
        Some(n) => truncate_chars(&text, n.min(MAX_PREVIEW_CHARS)),
        None => text,
    })
}

/// Recorta a `n` caracteres (no bytes).
pub fn truncate_chars(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => s[..i].to_owned(),
        None => s.to_owned(),
    }
}

/// Copia la nota (con `trim`, como el ClipNotes original) y oculta la ventana tras un instante.
#[tauri::command]
pub async fn clipnotes_copy(
    app: AppHandle,
    state: State<'_, ClipNotesState>,
    rel: String,
    hide: Option<bool>,
) -> Result<(), CmdError> {
    let text = blocking(&state, move |lib| lib.read(&rel)).await?;
    app.clipboard()
        .write_text(text.trim().to_owned())
        .map_err(|e| CmdError::Other(OtherError::Clipboard(e.to_string())))?;
    if hide.unwrap_or(true) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio_sleep(COPY_HIDE_DELAY).await;
            if let Some(w) = app.get_webview_window(WindowKind::ClipNotes.label())
                && w.is_visible().unwrap_or(false)
                && !app.state::<ClipNotesState>().is_modal()
            {
                hide_webview(&app, &w);
            }
        });
    }
    Ok(())
}

async fn tokio_sleep(d: Duration) {
    // tauri::async_runtime es tokio; sin dependencia directa de tokio se duerme en un hilo de bloqueo.
    let _ = tauri::async_runtime::spawn_blocking(move || std::thread::sleep(d)).await;
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub generation: u64,
    /// La petición era más antigua que otra ya recibida: no se buscó.
    pub stale: bool,
    pub result: SearchResult,
}

fn empty_result() -> SearchResult {
    SearchResult {
        hits: Vec::new(),
        truncated: false,
        scanned_files: 0,
    }
}

/// Búsqueda por nombre y contenido. Una búsqueda nueva cancela la anterior; la UI descarta las
/// respuestas cuya `generation` no sea la última que envió.
#[tauri::command]
pub async fn clipnotes_search(
    state: State<'_, ClipNotesState>,
    query: String,
    generation: u64,
) -> Result<SearchResponse, CmdError> {
    let Some(cancel) = state.search.lock().ok().and_then(|mut s| s.begin(generation)) else {
        return Ok(SearchResponse {
            generation,
            stale: true,
            result: empty_result(),
        });
    };
    if query.trim().is_empty() {
        if let Ok(mut s) = state.search.lock() {
            s.finish(generation);
        }
        return Ok(SearchResponse {
            generation,
            stale: false,
            result: empty_result(),
        });
    }
    let out = blocking(&state, move |lib| lib.search(&query, &SearchLimits::default(), &cancel)).await;
    let stale = match state.search.lock() {
        Ok(mut s) => {
            let current = s.is_current(generation);
            s.finish(generation);
            !current
        }
        Err(_) => false,
    };
    Ok(SearchResponse {
        generation,
        stale,
        result: out?,
    })
}

#[tauri::command]
pub async fn clipnotes_create_note(
    state: State<'_, ClipNotesState>,
    dir: String,
    name: String,
    content: Option<String>,
    lib_gen: Option<u64>,
) -> Result<Entry, CmdError> {
    blocking_gen(&state, lib_gen, move |lib| {
        lib.create_note(&dir, &name, content.as_deref().unwrap_or(""))
    })
    .await
    .map(|(e, _)| e)
}

#[tauri::command]
pub async fn clipnotes_create_folder(
    state: State<'_, ClipNotesState>,
    dir: String,
    name: String,
    lib_gen: Option<u64>,
) -> Result<Entry, CmdError> {
    blocking_gen(&state, lib_gen, move |lib| lib.create_folder(&dir, &name))
        .await
        .map(|(e, _)| e)
}

/// Guarda una nota. `expected` es la versión devuelta por `clipnotes_open_note` (o por el último
/// guardado): si el archivo cambió en disco se rechaza con `conflict`. `None` = sobrescribir.
#[tauri::command]
pub async fn clipnotes_save(
    state: State<'_, ClipNotesState>,
    rel: String,
    content: String,
    expected: Option<String>,
    lib_gen: Option<u64>,
) -> Result<SavedNote, CmdError> {
    blocking_gen(&state, lib_gen, move |lib| {
        let entry = lib.write_checked(&rel, &content, expected.as_deref())?;
        let version = lib.open_note(&rel)?.version;
        Ok(SavedNote { entry, version })
    })
    .await
    .map(|(s, _)| s)
}

/// Resultado de guardar: la entrada actualizada y la nueva versión en disco.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedNote {
    pub entry: Entry,
    pub version: String,
}

#[tauri::command]
pub async fn clipnotes_rename(
    state: State<'_, ClipNotesState>,
    rel: String,
    new_name: String,
    lib_gen: Option<u64>,
    overwrite: Option<bool>,
) -> Result<Entry, CmdError> {
    // Sin `overwrite` (o con `false`) un destino existente devuelve alreadyExists con su ruta. Con `true`
    // solo se llega tras la confirmación de la UI, que lista el archivo que se reemplazará.
    let overwrite = overwrite.unwrap_or(false);
    blocking_gen(&state, lib_gen, move |lib| {
        if overwrite {
            lib.rename_overwrite(&rel, &new_name)
        } else {
            lib.rename(&rel, &new_name)
        }
    })
    .await
    .map(|(e, _)| e)
}

/// Envía a la Papelera. La UI pide confirmación antes.
#[tauri::command]
pub async fn clipnotes_delete(
    state: State<'_, ClipNotesState>,
    rel: String,
    lib_gen: Option<u64>,
) -> Result<(), CmdError> {
    blocking_gen(&state, lib_gen, move |lib| lib.delete(&rel))
        .await
        .map(|(v, _)| v)
}

/// Separa `a/b/c` en (`a/b`, `c`).
pub fn split_parent(rel: &str) -> (&str, &str) {
    match rel.rsplit_once('/') {
        Some((p, n)) => (p, n),
        None => ("", rel),
    }
}

/// Muestra el elemento seleccionado en el Explorador (la raíz se abre directamente).
#[tauri::command]
pub async fn clipnotes_open_in_explorer(
    app: AppHandle,
    state: State<'_, ClipNotesState>,
    rel: String,
) -> Result<(), CmdError> {
    let rel = rel.replace('\\', "/").trim_matches('/').to_owned();
    let lib = state.library()?;
    let root = lib.root_display();
    if rel.is_empty() {
        return app
            .opener()
            .open_path(root.display().to_string(), None::<&str>)
            .map_err(|e| CmdError::Other(OtherError::Internal(e.to_string())));
    }
    // Confinamiento: el elemento debe aparecer en el listado (canónico) de su carpeta padre.
    let target = rel.clone();
    let entry_name = blocking(&state, move |lib| {
        let (parent, _) = split_parent(&target);
        lib.list(parent)?
            .entries
            .into_iter()
            .find(|e| e.rel == target)
            .map(|e| e.name)
            .ok_or(ClipError::NotFound)
    })
    .await?;
    let (parent, _) = split_parent(&rel);
    let mut path: PathBuf = root;
    for part in parent.split('/').filter(|p| !p.is_empty()) {
        path.push(part);
    }
    path.push(entry_name);
    reveal(&app, &path)
}

fn reveal(app: &AppHandle, path: &Path) -> Result<(), CmdError> {
    app.opener()
        .reveal_item_in_dir(path)
        .map_err(|e| CmdError::Other(OtherError::Internal(e.to_string())))?;
    // El Explorador pasa al frente: ClipNotes se oculta al perder el foco.
    Ok(())
}

/// Suspende (`open = true`) o restablece el ocultado al perder el foco mientras la UI tiene un
/// diálogo de confirmación, renombrado o el editor abierto.
#[tauri::command]
pub fn clipnotes_set_modal(state: State<'_, ClipNotesState>, open: bool) {
    state.modal.store(open, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------------------------
// Ventana: ocultar y tamaño
// ---------------------------------------------------------------------------------------------

fn logical_size(size: PhysicalSize<u32>, scale: f64) -> (u32, u32) {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    clamp_size(size.width as f64 / scale, size.height as f64 / scale)
}

/// Registra el tamaño actual y programa su guardado con debounce si cambió.
pub fn remember_size(app: &AppHandle, inner: PhysicalSize<u32>, scale: f64) {
    if inner.width == 0 || inner.height == 0 {
        return; // minimizada u oculta: tamaño no significativo
    }
    let state = app.state::<ClipNotesState>();
    let generation = {
        let Ok(mut mem) = state.size.lock() else { return };
        mem.observe(logical_size(inner, scale));
        mem.schedule()
    };
    let Some(generation) = generation else { return };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio_sleep(SIZE_PERSIST_DEBOUNCE).await;
        persist_size(&app, generation);
    });
}

fn persist_size(app: &AppHandle, generation: u64) {
    let state = app.state::<ClipNotesState>();
    let Some((w, h)) = state.size.lock().ok().and_then(|mut m| m.commit(generation)) else {
        return;
    };
    let store = &app.state::<AppState>().store;
    match store.update(|s| {
        s.clipnotes.window_width = w;
        s.clipnotes.window_height = h;
    }) {
        Ok(saved) => {
            tracing::debug!(w, h, "tamaño de ClipNotes guardado");
            let _ = app.emit(crate::commands::SETTINGS_CHANGED, &saved);
        }
        Err(e) => tracing::warn!(error = %format!("{e:#}"), "no se pudo guardar el tamaño de ClipNotes"),
    }
}

/// Guarda ya el tamaño pendiente (al salir de la app).
pub fn flush_size(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(WindowKind::ClipNotes.label())
        && w.is_visible().unwrap_or(false)
        && let (Ok(inner), Ok(scale)) = (w.inner_size(), w.scale_factor())
    {
        let state = app.state::<ClipNotesState>();
        if let Ok(mut mem) = state.size.lock() {
            mem.observe(logical_size(inner, scale));
        }
    }
    let generation = app
        .state::<ClipNotesState>()
        .size
        .lock()
        .ok()
        .and_then(|mut m| m.schedule());
    if let Some(generation) = generation {
        persist_size(app, generation);
    }
}

/// Oculta la ventana de ClipNotes guardando antes su tamaño.
pub fn hide_webview(app: &AppHandle, w: &WebviewWindow) {
    if let (Ok(inner), Ok(scale)) = (w.inner_size(), w.scale_factor()) {
        remember_size(app, inner, scale);
    }
    let _ = w.hide();
}

/// Avisa a la UI de que la ventana se mostró (foco en la búsqueda, refrescar).
pub fn notify_shown(app: &AppHandle) {
    if let Err(e) = app.emit_to(WindowKind::ClipNotes.label(), CLIPNOTES_SHOWN, ()) {
        tracing::debug!(error = %e, "no se pudo emitir clipnotes-shown");
    }
}

/// Abre Configuración en la pestaña de ClipNotes. Asíncrono: crear una ventana desde un comando
/// síncrono bloquea la app en Windows.
#[tauri::command]
pub async fn clipnotes_open_settings(app: AppHandle) {
    windows::show_settings_tab(&app, "clipnotes");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_size_limits_and_rounds() {
        assert_eq!(clamp_size(360.4, 449.6), (360, 450));
        assert_eq!(clamp_size(10.0, 99999.0), (300, 4000));
        assert_eq!(clamp_size(f64::NAN, f64::INFINITY), (300, 300));
    }

    #[test]
    fn logical_size_divides_by_scale() {
        assert_eq!(logical_size(PhysicalSize::new(720, 900), 2.0), (360, 450));
        assert_eq!(logical_size(PhysicalSize::new(540, 675), 1.5), (360, 450));
        assert_eq!(logical_size(PhysicalSize::new(360, 450), 0.0), (360, 450));
    }

    #[test]
    fn size_unchanged_is_never_written() {
        let mut m = SizeMemory::new((360, 450));
        assert_eq!(m.schedule(), None, "nada observado");
        m.observe((360, 450));
        assert_eq!(m.schedule(), None, "mismo tamaño: no se escribe");
        assert_eq!(m.effective(), (360, 450));
    }

    #[test]
    fn size_change_is_written_once_after_debounce() {
        let mut m = SizeMemory::new((360, 450));
        m.observe((400, 500));
        let g1 = m.schedule().unwrap();
        m.observe((420, 520));
        let g2 = m.schedule().unwrap();
        assert_ne!(g1, g2);
        assert_eq!(m.effective(), (420, 520), "se reaplica aunque aún no esté en disco");
        assert_eq!(m.commit(g1), None, "generación superada: descartada");
        assert_eq!(m.commit(g2), Some((420, 520)));
        assert_eq!(m.commit(g2), None, "ya guardado");
        m.observe((420, 520));
        assert_eq!(m.schedule(), None);
    }

    #[test]
    fn size_back_to_persisted_before_commit_is_not_written() {
        let mut m = SizeMemory::new((360, 450));
        m.observe((400, 500));
        let _ = m.schedule().unwrap();
        m.observe((360, 450));
        assert_eq!(m.schedule(), None);
        // La generación pendiente sigue siendo la última, pero ya no hay cambio que escribir.
        assert_eq!(m.commit(1), None);
    }

    #[test]
    fn size_sync_from_settings() {
        let mut m = SizeMemory::new((360, 450));
        m.observe((500, 600));
        m.sync_persisted((500, 600));
        assert_eq!(m.schedule(), None);
    }

    #[test]
    fn search_slot_cancels_previous_and_drops_stale() {
        let mut s = SearchSlot::default();
        let a = s.begin(1).unwrap();
        let b = s.begin(2).unwrap();
        assert!(a.load(Ordering::Relaxed), "la búsqueda anterior queda cancelada");
        assert!(!b.load(Ordering::Relaxed));
        assert!(s.begin(1).is_none(), "una petición más antigua se descarta");
        assert!(!b.load(Ordering::Relaxed), "y no cancela la actual");
        assert!(s.is_current(2));
        assert!(!s.is_current(1));
        s.finish(1);
        assert!(s.is_current(2));
        let c = s.begin(3).unwrap();
        assert!(b.load(Ordering::Relaxed));
        s.finish(3);
        assert!(!c.load(Ordering::Relaxed), "terminar no cancela");
        assert!(s.begin(4).is_some());
    }

    #[test]
    fn split_parent_and_truncate() {
        assert_eq!(split_parent("a/b/c.txt"), ("a/b", "c.txt"));
        assert_eq!(split_parent("c.txt"), ("", "c.txt"));
        assert_eq!(truncate_chars("áéíóú", 3), "áéí");
        assert_eq!(truncate_chars("ab", 5), "ab");
    }

    #[test]
    fn errors_serialize_with_kind() {
        let j = |e: CmdError| serde_json::to_string(&e).unwrap();
        assert_eq!(j(ClipError::NotFound.into()), r#"{"kind":"notFound"}"#);
        assert_eq!(
            j(ClipError::InvalidName("reserved".into()).into()),
            r#"{"kind":"invalidName","detail":"reserved"}"#
        );
        assert_eq!(j(CmdError::Other(OtherError::NoLibrary)), r#"{"kind":"noLibrary"}"#);
        assert_eq!(
            j(CmdError::Other(OtherError::LibraryChanged)),
            r#"{"kind":"libraryChanged"}"#
        );
        assert_eq!(j(ClipError::Conflict.into()), r#"{"kind":"conflict"}"#);
        assert_eq!(j(ClipError::Lossy.into()), r#"{"kind":"lossy"}"#);
        assert_eq!(
            j(CmdError::Other(OtherError::Clipboard("x".into()))),
            r#"{"kind":"clipboard","detail":"x"}"#
        );
    }

    #[test]
    fn library_rebuilds_only_when_settings_change() {
        let d = tempfile::tempdir().unwrap();
        let mut cfg = ClipNotesSettings::default();
        let st = ClipNotesState::new(&cfg);
        assert_eq!(st.slot.read().unwrap().status, LibraryStatus::NoRoot);
        assert!(st.library().is_err());

        cfg.root = Some(d.path().to_path_buf());
        assert!(st.apply_settings(&cfg));
        assert_eq!(st.slot.read().unwrap().status, LibraryStatus::Ready);
        assert!(!st.apply_settings(&cfg), "misma configuración: no se reconstruye");

        *st.last_rel.lock().unwrap() = "sub".into();
        cfg.strip_extensions = !cfg.strip_extensions;
        assert!(st.apply_settings(&cfg));
        assert_eq!(
            *st.last_rel.lock().unwrap(),
            "sub",
            "misma raíz: se conserva la carpeta"
        );

        cfg.root = Some(d.path().join("no-existe"));
        assert!(st.apply_settings(&cfg));
        assert_eq!(st.slot.read().unwrap().status, LibraryStatus::RootMissing);
        assert_eq!(*st.last_rel.lock().unwrap(), "", "otra raíz: vuelve a la raíz");
        assert!(
            !st.apply_settings(&cfg),
            "raíz ausente: no se vuelve a sondear antes de la espera"
        );
        assert!(st.apply_settings_with(&cfg, true), "«Reintentar» fuerza el sondeo");
    }

    #[test]
    fn root_missing_backoff() {
        let key = LibraryKey::from_settings(&ClipNotesSettings::default());
        let now = Instant::now();
        let mut slot = LibrarySlot {
            key: Some(key.clone()),
            library: None,
            status: LibraryStatus::RootMissing,
            generation: 0,
            last_probe: Some(now),
        };
        assert!(!needs_open(&slot, &key, false, now));
        assert!(needs_open(&slot, &key, true, now));
        assert!(needs_open(&slot, &key, false, now + ROOT_RETRY_BACKOFF));
        slot.status = LibraryStatus::Ready;
        assert!(!needs_open(&slot, &key, true, now + ROOT_RETRY_BACKOFF));
        let mut other = key.clone();
        other.strip_extensions = !other.strip_extensions;
        assert!(needs_open(&slot, &other, false, now), "configuración distinta");
    }

    #[test]
    fn root_that_disappears_is_detected() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("notas");
        std::fs::create_dir(&root).unwrap();
        let cfg = ClipNotesSettings {
            root: Some(root.clone()),
            ..ClipNotesSettings::default()
        };
        let st = ClipNotesState::new(&cfg);
        assert!(st.apply_settings(&cfg));
        st.check_root_alive();
        assert_eq!(st.slot.read().unwrap().status, LibraryStatus::Ready);
        std::fs::remove_dir(&root).unwrap();
        st.check_root_alive();
        assert_eq!(st.slot.read().unwrap().status, LibraryStatus::RootMissing);
        assert!(st.library().is_err());
        // Vuelve a aparecer: «Reintentar» la recupera.
        std::fs::create_dir(&root).unwrap();
        assert!(st.apply_settings_with(&cfg, true));
        assert_eq!(st.slot.read().unwrap().status, LibraryStatus::Ready);
    }

    #[test]
    fn generation_guards_operations_after_root_change() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let mut cfg = ClipNotesSettings {
            root: Some(a.path().to_path_buf()),
            ..ClipNotesSettings::default()
        };
        let st = ClipNotesState::new(&cfg);
        st.apply_settings(&cfg);
        let g1 = st.generation();
        assert!(st.library_gen(Some(g1)).is_ok());
        cfg.strip_extensions = !cfg.strip_extensions;
        st.apply_settings(&cfg);
        assert_eq!(st.generation(), g1, "misma raíz: misma generación");
        cfg.root = Some(b.path().to_path_buf());
        st.apply_settings(&cfg);
        let g2 = st.generation();
        assert_ne!(g1, g2);
        assert_eq!(
            st.library_gen(Some(g1)).err(),
            Some(CmdError::Other(OtherError::LibraryChanged)),
            "una operación pensada para la raíz anterior se rechaza"
        );
        assert!(st.library_gen(Some(g2)).is_ok());
        assert!(st.library_gen(None).is_ok());
    }
}
