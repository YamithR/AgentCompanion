//! ClipNotes: biblioteca de notas de texto confinada a una carpeta raíz.
//!
//! Reglas que corrigen fallos de la versión Electron (ver `docs/legacy-bugs.md`):
//! - **CN-1**: [`Library::list`] lee **solo metadatos** de un nivel; un archivo que no se puede
//!   consultar se registra y se omite, nunca corta el listado. El contenido se lee solo en
//!   [`Library::read`] / [`Library::search`].
//! - **CN-2**: toda ruta relativa se valida y se resuelve con `canonicalize` contra la raíz
//!   (cubre `..`, rutas absolutas, UNC, ADS, junctions y enlaces simbólicos). En la raíz,
//!   [`Listing::parent`] es `None`: la navegación nunca sube por encima de la raíz.
//!
//! Las rutas relativas usan `/` como separador y `""` es la raíz.

mod path;
mod search;
mod text;

use std::fs::{self, Metadata};
use std::io::{self, Read, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub use path::{MAX_NAME_LEN, validate_name};
pub use search::{SearchHit, SearchLimits, SearchResult};

/// Tamaño máximo de una nota que se puede leer con [`Library::read`] (2 MiB).
pub const MAX_READ_BYTES: u64 = 2 * 1024 * 1024;
/// Extensión que se añade a las notas nuevas sin extensión permitida.
pub const DEFAULT_NOTE_EXTENSION: &str = "txt";

const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
const ERROR_SHARING_VIOLATION: i32 = 32;
const ERROR_LOCK_VIOLATION: i32 = 33;
const ERROR_ALREADY_EXISTS: i32 = 183;
/// `MOVEFILE_REPLACE_EXISTING`: el destino se reemplaza de forma atómica (mismo volumen).
const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;

/// Error de ClipNotes. Se serializa como `{"kind": "notFound"}` o
/// `{"kind": "invalidName", "detail": "reserved"}` para que la UI lo traduzca con i18n.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum ClipError {
    #[error("no encontrado")]
    NotFound,
    #[error("la ruta queda fuera de la carpeta raíz")]
    OutsideRoot,
    /// Ya existe un elemento con ese nombre. El detalle es la ruta relativa del elemento existente
    /// (la UI la lista antes de pedir confirmación para sobrescribirla).
    #[error("ya existe un elemento con ese nombre: {0}")]
    AlreadyExists(String),
    /// Nunca se reemplaza, ni tras confirmar: el destino es una carpeta, o el origen es una carpeta y el
    /// destino un archivo. El detalle es la ruta relativa del destino (la UI no ofrece sobrescribir).
    #[error("no se puede reemplazar el elemento existente: {0}")]
    CannotReplace(String),
    /// Motivo (código estable): `empty`, `dotName`, `tooLong`, `trailingDotOrSpace`,
    /// `forbiddenChar`, `reserved`, `hidden`, `nul`, `alternateDataStream`, `root`.
    #[error("nombre no válido: {0}")]
    InvalidName(String),
    #[error("el archivo es demasiado grande")]
    TooLarge,
    /// Violación de uso compartido: otro proceso tiene el archivo abierto en exclusiva.
    #[error("el archivo está bloqueado por otro proceso")]
    Locked,
    /// La nota cambió en disco desde que se abrió (otro programa o una sincronización).
    #[error("la nota cambió en disco desde que se abrió")]
    Conflict,
    /// La nota contiene bytes que no se pueden decodificar sin pérdida: guardarla los alteraría.
    #[error("la nota contiene bytes no decodificables; no se puede guardar sin alterarlos")]
    Lossy,
    #[error("error de E/S: {0}")]
    Io(String),
}

impl From<io::Error> for ClipError {
    fn from(e: io::Error) -> Self {
        if matches!(e.raw_os_error(), Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)) {
            return ClipError::Locked;
        }
        match e.kind() {
            io::ErrorKind::NotFound => ClipError::NotFound,
            io::ErrorKind::AlreadyExists => ClipError::AlreadyExists(String::new()),
            _ => ClipError::Io(e.to_string()),
        }
    }
}

/// Opciones de la biblioteca (vienen de `ac_core::settings::ClipNotesSettings`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryOptions {
    /// Extensiones consideradas notas, en minúsculas y sin punto. Vacía = todos los archivos.
    pub extensions: Vec<String>,
    /// Ocultar la extensión de las notas en `display_name`.
    pub strip_extensions: bool,
}

/// Tipo de entrada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EntryKind {
    Folder,
    Note,
}

/// Carpeta o nota de la biblioteca.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// Nombre real del archivo o carpeta.
    pub name: String,
    /// Nombre para mostrar (sin extensión si `strip_extensions` y es una nota).
    pub display_name: String,
    /// Ruta relativa a la raíz con `/`.
    pub rel: String,
    pub kind: EntryKind,
    pub size: u64,
    /// Última modificación en milisegundos desde la época Unix.
    pub modified_ms: Option<i64>,
}

/// Miga de pan de la ruta actual.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Crumb {
    pub name: String,
    pub rel: String,
}

/// Contenido de una carpeta (un solo nivel).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    /// Ruta relativa listada (`""` = raíz).
    pub rel: String,
    /// Carpeta padre; `None` en la raíz (la navegación nunca sale de la raíz).
    pub parent: Option<String>,
    /// Desde la raíz (primera miga, `rel = ""`, con el nombre de la carpeta raíz) hasta `rel`.
    pub breadcrumbs: Vec<Crumb>,
    /// Carpetas primero, luego notas; orden natural sin distinguir mayúsculas ni diacríticos.
    pub entries: Vec<Entry>,
}

/// Nota abierta para editar: texto, versión (para detectar conflictos al guardar) y si la
/// decodificación tuvo pérdidas (entonces la UI la abre en solo lectura).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteDoc {
    pub text: String,
    /// Huella del contenido en disco (hex). Se devuelve a [`Library::write_checked`].
    pub version: String,
    pub lossy: bool,
}

/// Huella (FNV-1a de 64 bits, hex) de los bytes de una nota.
fn content_version(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}-{}", bytes.len())
}

/// Mueve `src` a `dst` con `MoveFileExW`. Sin `replace` nunca reemplaza un destino existente: la
/// comprobación de existencia la hace el sistema de forma atómica y falla con `ERROR_ALREADY_EXISTS`.
/// Con `replace` reemplaza el destino en una sola operación (no hay ventana sin archivo ni copia
/// parcial). Un cambio solo de mayúsculas sobre el mismo archivo se permite en ambos modos.
fn move_file(src: &Path, dst: &Path, replace: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain(std::iter::once(0)).collect() };
    let (s, d) = (wide(src), wide(dst));
    let flags = if replace { MOVEFILE_REPLACE_EXISTING } else { 0 };
    // SAFETY: ambos punteros apuntan a cadenas UTF-16 terminadas en NUL que viven hasta el final
    // de la llamada; flags solo activa el reemplazo explícito (sin copia entre volúmenes).
    let ok = unsafe { MoveFileExW(s.as_ptr(), d.as_ptr(), flags) };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Biblioteca de notas confinada a una raíz canónica.
#[derive(Debug, Clone)]
pub struct Library {
    root: PathBuf,
    opts: LibraryOptions,
}

/// Extensión (sin punto) de un nombre, si tiene base y extensión no vacías.
fn extension_of(name: &str) -> Option<&str> {
    match name.rsplit_once('.') {
        Some((base, ext)) if !base.is_empty() && !ext.is_empty() => Some(ext),
        _ => None,
    }
}

/// Nombre excluido del listado por convención (ocultos estilo Unix, temporales de Office).
fn is_excluded_name(name: &str) -> bool {
    name.starts_with('.') || name.starts_with("~$")
}

fn is_hidden_or_system(meta: &Metadata) -> bool {
    meta.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
}

fn modified_ms(meta: &Metadata) -> Option<i64> {
    let t = meta.modified().ok()?;
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).ok(),
        Err(e) => i64::try_from(e.duration().as_millis()).ok().map(|v| -v),
    }
}

fn validate_new_name(name: &str) -> Result<(), ClipError> {
    validate_name(name)?;
    if is_excluded_name(name) {
        return Err(ClipError::InvalidName("hidden".to_owned()));
    }
    Ok(())
}

/// `AlreadyExists` con la ruta del elemento existente; cualquier otro error E/S se convierte normal.
fn exists_or(e: io::Error, target: impl FnOnce() -> String) -> ClipError {
    if e.kind() == io::ErrorKind::AlreadyExists {
        ClipError::AlreadyExists(target())
    } else {
        ClipError::from(e)
    }
}

fn anyhow_to_clip(e: anyhow::Error) -> ClipError {
    let io = e.chain().find_map(|c| c.downcast_ref::<io::Error>());
    match io {
        Some(io) if matches!(io.raw_os_error(), Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)) => {
            ClipError::Locked
        }
        Some(io) if io.kind() == io::ErrorKind::NotFound => ClipError::NotFound,
        _ => ClipError::Io(format!("{e:#}")),
    }
}

impl Library {
    /// Abre una biblioteca. `root` debe existir y ser una carpeta; se canonicaliza.
    pub fn open(root: &Path, opts: LibraryOptions) -> Result<Library, ClipError> {
        let root = fs::canonicalize(root)?;
        if !fs::metadata(&root)?.is_dir() {
            return Err(ClipError::NotFound);
        }
        let extensions = opts
            .extensions
            .iter()
            .map(|e| e.trim().trim_start_matches('.').to_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        Ok(Library {
            root,
            opts: LibraryOptions {
                extensions,
                strip_extensions: opts.strip_extensions,
            },
        })
    }

    /// Raíz canónica (con prefijo verbatim `\\?\`).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Raíz en forma legible (sin prefijo `\\?\`), para mostrar al usuario.
    pub fn root_display(&self) -> PathBuf {
        path::display_path(&self.root)
    }

    /// Opciones normalizadas en uso.
    pub fn options(&self) -> &LibraryOptions {
        &self.opts
    }

    /// `true` si un archivo con ese nombre es una nota según `extensions`.
    pub fn is_note_name(&self, name: &str) -> bool {
        if self.opts.extensions.is_empty() {
            return true;
        }
        match extension_of(name) {
            Some(ext) => self.opts.extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)),
            None => false,
        }
    }

    /// Nombre para mostrar de una nota (quita la última extensión si `strip_extensions`).
    pub fn display_name(&self, name: &str, kind: EntryKind) -> String {
        if kind == EntryKind::Note
            && self.opts.strip_extensions
            && let Some(ext) = extension_of(name)
        {
            return name[..name.len() - ext.len() - 1].to_owned();
        }
        name.to_owned()
    }

    fn make_entry(&self, rel: String, name: String, kind: EntryKind, meta: &Metadata) -> Entry {
        Entry {
            display_name: self.display_name(&name, kind),
            name,
            rel,
            kind,
            size: if kind == EntryKind::Note { meta.len() } else { 0 },
            modified_ms: modified_ms(meta),
        }
    }

    /// Exige que una ruta canónica esté dentro de la raíz.
    fn ensure_inside(&self, canonical: &Path) -> Result<(), ClipError> {
        if canonical.starts_with(&self.root) {
            Ok(())
        } else {
            Err(ClipError::OutsideRoot)
        }
    }

    /// Resuelve una ruta relativa existente a su ruta canónica dentro de la raíz.
    fn resolve_existing(&self, rel: &str) -> Result<(PathBuf, Vec<String>), ClipError> {
        let parts: Vec<String> = path::parse_rel(rel)?.into_iter().map(str::to_owned).collect();
        let mut joined = self.root.clone();
        joined.extend(&parts);
        let canonical = fs::canonicalize(&joined)?;
        self.ensure_inside(&canonical)?;
        Ok((canonical, parts))
    }

    /// Resuelve la carpeta existente `dir_rel` (canónica, dentro de la raíz).
    fn resolve_dir(&self, dir_rel: &str) -> Result<(PathBuf, String), ClipError> {
        let (dir, parts) = self.resolve_existing(dir_rel)?;
        if !fs::metadata(&dir)?.is_dir() {
            return Err(ClipError::NotFound);
        }
        Ok((dir, parts.join("/")))
    }

    /// Resuelve una ruta existente **sin seguir** el último componente (para renombrar o
    /// borrar la entrada en sí): canonicaliza el padre y exige que esté dentro de la raíz.
    fn resolve_entry(&self, rel: &str) -> Result<(PathBuf, String, String, Metadata), ClipError> {
        let parts = path::parse_rel(rel)?;
        let Some((last, parent_parts)) = parts.split_last() else {
            return Err(ClipError::InvalidName("root".to_owned()));
        };
        let (parent, parent_rel) = self.resolve_dir(&path::join_rel(parent_parts))?;
        let full = parent.join(last);
        let meta = fs::symlink_metadata(&full)?;
        if meta.file_type().is_symlink() {
            // El destino del enlace también debe quedar dentro de la raíz.
            let target = fs::canonicalize(&full)?;
            self.ensure_inside(&target)?;
        }
        Ok((full, parent_rel, (*last).to_owned(), meta))
    }

    /// Clasifica una entrada de directorio sin leer su contenido. `None` = se omite.
    /// Los enlaces/junctions se siguen solo si su destino queda dentro de la raíz.
    fn classify(&self, entry: &fs::DirEntry) -> Option<(String, EntryKind, Metadata)> {
        let name = match entry.file_name().into_string() {
            Ok(n) => n,
            Err(raw) => {
                tracing::warn!(name = ?raw, "ClipNotes: nombre no UTF-16 válido; se omite");
                return None;
            }
        };
        if is_excluded_name(&name) {
            return None;
        }
        // En Windows, DirEntry::metadata usa los datos de FindNextFile: no abre el archivo.
        let mut meta = match entry.metadata() {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!(name = %name, error = %e, "ClipNotes: no se pudo consultar; se omite");
                return None;
            }
        };
        if is_hidden_or_system(&meta) {
            return None;
        }
        if meta.file_type().is_symlink() {
            let p = entry.path();
            match fs::canonicalize(&p) {
                Ok(target) if target.starts_with(&self.root) => {}
                Ok(_) => {
                    tracing::info!(name = %name, "ClipNotes: enlace hacia fuera de la raíz; se omite");
                    return None;
                }
                Err(e) => {
                    tracing::warn!(name = %name, error = %e, "ClipNotes: enlace roto; se omite");
                    return None;
                }
            }
            meta = match fs::metadata(&p) {
                Ok(m) => m,
                Err(e) => {
                    tracing::warn!(name = %name, error = %e, "ClipNotes: no se pudo consultar; se omite");
                    return None;
                }
            };
        }
        if meta.is_dir() {
            Some((name, EntryKind::Folder, meta))
        } else if meta.is_file() && self.is_note_name(&name) {
            Some((name, EntryKind::Note, meta))
        } else {
            None
        }
    }

    /// Lee las entradas visibles de una carpeta canónica, ya ordenadas.
    fn read_entries(&self, dir: &Path, rel: &str) -> Result<Vec<(Entry, bool)>, ClipError> {
        let mut out = Vec::new();
        for item in fs::read_dir(dir)? {
            let entry = match item {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!(dir = %dir.display(), error = %e, "ClipNotes: entrada ilegible; se omite");
                    continue;
                }
            };
            let is_link = entry.file_type().map(|t| t.is_symlink()).unwrap_or(false);
            if let Some((name, kind, meta)) = self.classify(&entry) {
                let rel = path::child_rel(rel, &name);
                out.push((self.make_entry(rel, name, kind, &meta), is_link));
            }
        }
        out.sort_by(|(a, _), (b, _)| sort_entries(a, b));
        Ok(out)
    }

    /// Lista **un nivel** de `rel` usando solo metadatos (nunca lee contenidos).
    pub fn list(&self, rel: &str) -> Result<Listing, ClipError> {
        let (dir, rel) = self.resolve_dir(rel)?;
        let entries = self.read_entries(&dir, &rel)?.into_iter().map(|(e, _)| e).collect();
        let parts: Vec<&str> = if rel.is_empty() {
            Vec::new()
        } else {
            rel.split('/').collect()
        };
        let parent = parts.split_last().map(|(_, p)| path::join_rel(p));
        let display = self.root_display();
        let root_name = display
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| display.to_string_lossy().into_owned());
        let mut breadcrumbs = vec![Crumb {
            name: root_name,
            rel: String::new(),
        }];
        for i in 0..parts.len() {
            breadcrumbs.push(Crumb {
                name: parts[i].to_owned(),
                rel: path::join_rel(&parts[..=i]),
            });
        }
        Ok(Listing {
            rel,
            parent,
            breadcrumbs,
            entries,
        })
    }

    /// Lee una nota como texto: UTF-8 (sin BOM), UTF-16 LE/BE con BOM o Windows-1252 si el
    /// UTF-8 no es válido. Máximo [`MAX_READ_BYTES`] ([`ClipError::TooLarge`]).
    pub fn read(&self, rel: &str) -> Result<String, ClipError> {
        let (p, _) = self.resolve_existing(rel)?;
        let bytes = read_limited(&p, MAX_READ_BYTES)?;
        Ok(text::decode(&bytes).text)
    }

    /// Abre una nota para editarla: como [`Library::read`], más su versión y si la
    /// decodificación tuvo pérdidas.
    pub fn open_note(&self, rel: &str) -> Result<NoteDoc, ClipError> {
        let (p, _) = self.resolve_existing(rel)?;
        let bytes = read_limited(&p, MAX_READ_BYTES)?;
        let d = text::decode(&bytes);
        Ok(NoteDoc {
            text: d.text,
            version: content_version(&bytes),
            lossy: d.lossy,
        })
    }

    /// Crea una nota en `dir_rel`. Si `name` no tiene una extensión permitida se añade `.txt`.
    pub fn create_note(&self, dir_rel: &str, name: &str, content: &str) -> Result<Entry, ClipError> {
        let name = name.trim();
        validate_new_name(name)?;
        let (dir, dir_rel) = self.resolve_dir(dir_rel)?;
        let has_allowed_ext = if self.opts.extensions.is_empty() {
            extension_of(name).is_some()
        } else {
            self.is_note_name(name)
        };
        let final_name = if has_allowed_ext {
            name.to_owned()
        } else {
            format!("{name}.{DEFAULT_NOTE_EXTENSION}")
        };
        validate_new_name(&final_name)?;
        let p = dir.join(&final_name);
        {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&p)
                .map_err(|e| exists_or(e, || path::child_rel(&dir_rel, &final_name)))?;
            f.write_all(content.as_bytes())?;
            f.sync_all()?;
        }
        let meta = fs::metadata(&p)?;
        Ok(self.make_entry(
            path::child_rel(&dir_rel, &final_name),
            final_name,
            EntryKind::Note,
            &meta,
        ))
    }

    /// Crea una carpeta en `dir_rel`.
    pub fn create_folder(&self, dir_rel: &str, name: &str) -> Result<Entry, ClipError> {
        let name = name.trim();
        validate_new_name(name)?;
        let (dir, dir_rel) = self.resolve_dir(dir_rel)?;
        let p = dir.join(name);
        fs::create_dir(&p).map_err(|e| exists_or(e, || path::child_rel(&dir_rel, name)))?;
        let meta = fs::metadata(&p)?;
        Ok(self.make_entry(
            path::child_rel(&dir_rel, name),
            name.to_owned(),
            EntryKind::Folder,
            &meta,
        ))
    }

    /// Sobrescribe una nota existente de forma atómica, conservando su familia de
    /// codificación (UTF-8 con/sin BOM, UTF-16 con BOM, Windows-1252) y su final de línea
    /// dominante (CRLF / LF). Sin comprobación de conflictos: ver [`Library::write_checked`].
    pub fn write(&self, rel: &str, content: &str) -> Result<Entry, ClipError> {
        self.write_checked(rel, content, None)
    }

    /// Como [`Library::write`], pero si `expected` es `Some(version)` (de [`Library::open_note`])
    /// y el archivo cambió en disco desde entonces devuelve [`ClipError::Conflict`] sin tocarlo.
    /// Si el archivo actual no se puede decodificar sin pérdida devuelve [`ClipError::Lossy`]
    /// (volver a codificarlo alteraría bytes que el usuario no editó).
    pub fn write_checked(&self, rel: &str, content: &str, expected: Option<&str>) -> Result<Entry, ClipError> {
        let (p, parts) = self.resolve_existing(rel)?;
        if !fs::metadata(&p)?.is_file() {
            return Err(ClipError::NotFound);
        }
        let original = fs::read(&p)?;
        if let Some(v) = expected
            && v != content_version(&original)
        {
            return Err(ClipError::Conflict);
        }
        let decoded = text::decode(&original);
        if decoded.lossy {
            return Err(ClipError::Lossy);
        }
        let enc = decoded.enc;
        let le = text::detect_line_ending(&decoded.text);
        let new_text = text::apply_line_ending(content, le);
        ac_core::fsx::write_atomic(&p, &text::encode(&new_text, enc)).map_err(anyhow_to_clip)?;
        let meta = fs::metadata(&p)?;
        let name = parts.last().cloned().unwrap_or_default();
        Ok(self.make_entry(parts.join("/"), name, EntryKind::Note, &meta))
    }

    /// Renombra dentro de la misma carpeta. Nunca reemplaza otro elemento existente: si el destino
    /// existe devuelve [`ClipError::AlreadyExists`] con su ruta. Para reemplazarlo (tras confirmación
    /// del usuario) usar [`Library::rename_overwrite`].
    ///
    /// Con `strip_extensions` el usuario edita el nombre **sin** extensión, así que una nota
    /// conserva su extensión anterior salvo que `new_name` ya termine en una extensión de nota
    /// permitida (o, con la lista vacía, en la misma extensión). Así «Reunión v1.2» sigue siendo
    /// «Reunión v1.2.txt».
    pub fn rename(&self, rel: &str, new_name: &str) -> Result<Entry, ClipError> {
        self.rename_with(rel, new_name, false)
    }

    /// Como [`Library::rename`], pero reemplaza un **archivo** existente en el destino de forma
    /// atómica. Solo debe llamarse tras confirmar con el usuario (la UI lista el destino antes).
    /// Nunca reemplaza una carpeta: en ese caso devuelve [`ClipError::CannotReplace`].
    pub fn rename_overwrite(&self, rel: &str, new_name: &str) -> Result<Entry, ClipError> {
        self.rename_with(rel, new_name, true)
    }

    fn rename_with(&self, rel: &str, new_name: &str, overwrite: bool) -> Result<Entry, ClipError> {
        let new_name = new_name.trim();
        validate_new_name(new_name)?;
        let (src, parent_rel, old_name, meta) = self.resolve_entry(rel)?;
        let is_dir = fs::metadata(&src)?.is_dir();
        let final_name = match (is_dir, self.opts.strip_extensions, extension_of(&old_name)) {
            (false, true, Some(old_ext)) if !self.keeps_typed_extension(new_name, old_ext) => {
                format!("{new_name}.{old_ext}")
            }
            _ => new_name.to_owned(),
        };
        validate_new_name(&final_name)?;
        let dst = src.with_file_name(&final_name);
        let target_rel = path::child_rel(&parent_rel, &final_name);
        if final_name != old_name {
            // Carpetas: nunca se reemplazan, ni con confirmación; tampoco una carpeta sobre un archivo.
            // Un cambio solo de mayúsculas sobre la misma entrada no cuenta como destino ocupado.
            if let Ok(dst_meta) = fs::symlink_metadata(&dst) {
                let same_entry = fs::canonicalize(&src).ok() == fs::canonicalize(&dst).ok();
                if !same_entry && (is_dir || dst_meta.is_dir()) {
                    return Err(ClipError::CannotReplace(target_rel));
                }
            }
            move_file(&src, &dst, overwrite).map_err(|e| match e.raw_os_error() {
                Some(ERROR_ALREADY_EXISTS) => ClipError::AlreadyExists(target_rel.clone()),
                _ => ClipError::from(e),
            })?;
        }
        let meta = fs::metadata(&dst).unwrap_or(meta);
        let kind = if is_dir { EntryKind::Folder } else { EntryKind::Note };
        Ok(self.make_entry(target_rel, final_name, kind, &meta))
    }

    /// Con «ocultar extensiones»: `true` si `new_name` ya trae una extensión que se respeta.
    fn keeps_typed_extension(&self, new_name: &str, old_ext: &str) -> bool {
        match extension_of(new_name) {
            None => false,
            Some(ext) if self.opts.extensions.is_empty() => ext.eq_ignore_ascii_case(old_ext),
            Some(_) => self.is_note_name(new_name),
        }
    }

    /// Envía a la Papelera de reciclaje (nunca borra de forma permanente).
    pub fn delete(&self, rel: &str) -> Result<(), ClipError> {
        let (full, _, _, _) = self.resolve_entry(rel)?;
        trash::delete(path::display_path(&full)).map_err(|e| ClipError::Io(e.to_string()))
    }
}

/// Carpetas primero; luego orden natural sin mayúsculas ni diacríticos.
fn sort_entries(a: &Entry, b: &Entry) -> std::cmp::Ordering {
    let rank = |e: &Entry| if e.kind == EntryKind::Folder { 0 } else { 1 };
    rank(a).cmp(&rank(b)).then_with(|| text::natural_cmp(&a.name, &b.name))
}

/// Lee un archivo completo si no supera `max` bytes.
fn read_limited(p: &Path, max: u64) -> Result<Vec<u8>, ClipError> {
    if p.is_dir() {
        return Err(ClipError::NotFound);
    }
    let f = fs::File::open(p)?;
    let meta = f.metadata()?;
    if meta.len() > max {
        return Err(ClipError::TooLarge);
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    f.take(max + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        return Err(ClipError::TooLarge);
    }
    Ok(buf)
}

/// Valor por defecto del presupuesto de tiempo de búsqueda.
pub(crate) const DEFAULT_TIME_BUDGET: Duration = Duration::from_millis(1500);
