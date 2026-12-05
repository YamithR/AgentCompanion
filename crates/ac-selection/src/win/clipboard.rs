//! Portapapeles: guardar, Ctrl+C, leer y restaurar, y quitar la copia del historial de Win+V.
//!
//! Límites conocidos (documentados en `docs/testing.md`): la copia que hace la app objetivo la escribe
//! *ella*, sin marcas de exclusión; se borra del historial de Win+V en cuanto aparece (mejor esfuerzo, con
//! la API WinRT `Clipboard.DeleteItemFromHistory`), pero un monitor de portapapeles de terceros o la
//! sincronización en la nube pueden verla durante ese instante. Quien no quiera ese riesgo puede
//! desactivar la caída a Ctrl+C (`CaptureOptions::allow_clipboard_fallback`).

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW, GetClipboardOwner,
    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
use windows::core::w;

use super::keys;
use crate::SelectionError;
use crate::logic::{self, CF_UNICODETEXT, Modifier, PendingRestore};

/// Cuánto se reintenta abrir el portapapeles si otro proceso lo tiene abierto.
const OPEN_RETRY_SNAPSHOT: Duration = Duration::from_millis(250);
const OPEN_RETRY_READ: Duration = Duration::from_millis(300);
const OPEN_RETRY_RESTORE: Duration = Duration::from_millis(1_000);
const OPEN_RETRY_INTERVAL: Duration = Duration::from_millis(10);
/// Plazo para guardar el portapapeles antes de Ctrl+C (ver `snapshot_with_deadline`).
const SNAPSHOT_DEADLINE: Duration = Duration::from_millis(800);
/// Tras la captura, cuánto se vigila una copia tardía de la app objetivo.
const LATE_COPY_WINDOW: Duration = Duration::from_millis(2_000);
/// Cuánto se reintenta en segundo plano una restauración fallida.
const RESTORE_RETRY_WINDOW: Duration = Duration::from_secs(6);
/// Momentos (desde la captura) en que se intenta quitar la copia del historial de Win+V.
const HISTORY_DELAYS: [Duration; 4] = [
    Duration::from_millis(150),
    Duration::from_millis(500),
    Duration::from_millis(1_200),
    Duration::from_millis(2_500),
];
/// Entradas recientes del historial que se examinan.
const HISTORY_SCAN: u32 = 5;
const GUARD_POLL: Duration = Duration::from_millis(20);

/// Portapapeles abierto; se cierra al salir del ámbito.
struct Open;

impl Open {
    fn with_retry(max_wait: Duration) -> Result<Self, SelectionError> {
        let start = Instant::now();
        loop {
            // SAFETY: OpenClipboard sin ventana propietaria; se empareja con CloseClipboard en Drop.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Open);
            }
            if start.elapsed() >= max_wait {
                return Err(SelectionError::ClipboardBusy);
            }
            std::thread::sleep(OPEN_RETRY_INTERVAL);
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: lo abrimos nosotros en este hilo.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Copia del contenido del portapapeles (solo formatos HGLOBAL de [`logic::select_formats`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) items: Vec<(u32, Vec<u8>)>,
}

fn format_name(format: u32) -> Option<String> {
    if format < 0xC000 {
        return None;
    }
    let mut buf = [0u16; 256];
    // SAFETY: buffer local válido.
    let n = unsafe { GetClipboardFormatNameW(format, &mut buf) };
    (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
}

/// Lee un formato HGLOBAL. Requiere el portapapeles abierto.
fn read_hglobal(format: u32) -> Option<Vec<u8>> {
    // SAFETY: el portapapeles está abierto por el llamador; el bloque se bloquea mientras se copia y
    // no se libera (pertenece al sistema).
    unsafe {
        let handle = GetClipboardData(format).ok()?;
        let hglobal = HGLOBAL(handle.0);
        let size = GlobalSize(hglobal);
        if size == 0 {
            return None; // no es un bloque HGLOBAL (o está vacío)
        }
        let ptr = GlobalLock(hglobal) as *const u8;
        if ptr.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
        let _ = GlobalUnlock(hglobal);
        Some(bytes)
    }
}

/// Escribe un formato como bloque HGLOBAL. Requiere el portapapeles abierto y vaciado por nosotros.
fn write_hglobal(format: u32, bytes: &[u8]) -> windows::core::Result<()> {
    // SAFETY: bloque recién reservado de `max(len,1)` bytes; si SetClipboardData lo acepta pasa a ser
    // del sistema, si no lo liberamos.
    unsafe {
        let hglobal = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
        let ptr = GlobalLock(hglobal) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(Some(hglobal));
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        let _ = GlobalUnlock(hglobal);
        if let Err(e) = SetClipboardData(format, Some(HANDLE(hglobal.0))) {
            let _ = GlobalFree(Some(hglobal));
            return Err(e);
        }
        Ok(())
    }
}

/// Marca el contenido que se está escribiendo para que no entre en el historial de Win+V ni en el
/// portapapeles en la nube, y para que los monitores de portapapeles lo ignoren.
fn write_history_exclusion_markers() {
    // SAFETY: nombres de formato estáticos terminados en NUL.
    let formats = unsafe {
        [
            RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
            RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
            RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")),
        ]
    };
    for format in formats.into_iter().filter(|f| *f != 0) {
        // DWORD 0 = «no».
        if let Err(e) = write_hglobal(format, &0u32.to_le_bytes()) {
            tracing::debug!(format, error = %e, "selección: no se pudo escribir el marcador de historial");
        }
    }
}

impl Snapshot {
    /// Guarda el contenido actual del portapapeles.
    pub(crate) fn take() -> Result<Self, SelectionError> {
        let _open = Open::with_retry(OPEN_RETRY_SNAPSHOT)?;
        let mut available = Vec::new();
        let mut format = 0u32;
        loop {
            // SAFETY: portapapeles abierto.
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                break;
            }
            available.push((format, format_name(format)));
        }
        let items = logic::select_formats(&available)
            .into_iter()
            .filter_map(|f| read_hglobal(f).map(|bytes| (f, bytes)))
            .collect();
        Ok(Snapshot { items })
    }

    /// Restaura el contenido guardado (o deja el portapapeles vacío si lo estaba), marcado para que no
    /// entre en el historial de Win+V.
    pub(crate) fn restore(&self) -> Result<(), SelectionError> {
        let _open = Open::with_retry(OPEN_RETRY_RESTORE)?;
        self.write_open()
    }

    /// Reintento de una restauración pendiente: con el portapapeles **ya abierto** (nadie más puede
    /// escribir mientras tanto) comprueba quién escribió desde `expected_seq` y solo restaura si nadie lo
    /// hizo o si fue la propia app objetivo; si escribió otro proceso devuelve `Abandon` sin tocar nada.
    fn restore_if_unchanged(
        &self,
        expected_seq: u32,
        target_pid: Option<u32>,
    ) -> Result<PendingRestore, SelectionError> {
        let _open = Open::with_retry(OPEN_RETRY_RESTORE)?;
        let decision = logic::pending_restore_decision(sequence(), expected_seq, clipboard_owner_pid(), target_pid);
        if decision != PendingRestore::Abandon {
            self.write_open()?;
        }
        Ok(decision)
    }

    /// Vacía y escribe la instantánea. Requiere el portapapeles abierto por nosotros.
    fn write_open(&self) -> Result<(), SelectionError> {
        // SAFETY: portapapeles abierto por el llamador.
        unsafe { EmptyClipboard()? };
        for (format, bytes) in &self.items {
            if let Err(e) = write_hglobal(*format, bytes) {
                tracing::warn!(format, error = %e, "selección: no se pudo restaurar un formato del portapapeles");
            }
        }
        write_history_exclusion_markers();
        Ok(())
    }
}

#[cfg(test)]
fn clear() -> Result<(), SelectionError> {
    let _open = Open::with_retry(OPEN_RETRY_SNAPSHOT)?;
    // SAFETY: portapapeles abierto por nosotros.
    unsafe { EmptyClipboard()? };
    Ok(())
}

fn read_unicode_text() -> Result<Option<String>, SelectionError> {
    let _open = Open::with_retry(OPEN_RETRY_READ)?;
    Ok(read_hglobal(CF_UNICODETEXT).map(|b| logic::decode_utf16_block(&b)))
}

fn sequence() -> u32 {
    // SAFETY: llamada sin argumentos.
    unsafe { GetClipboardSequenceNumber() }
}

/// PID del propietario actual del portapapeles (`None` si no tiene ventana propietaria).
fn clipboard_owner_pid() -> Option<u32> {
    // SAFETY: llamadas sin punteros salvo `pid`, que es válido.
    unsafe {
        let hwnd = GetClipboardOwner().ok()?;
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        (pid != 0).then_some(pid)
    }
}

/// Guarda el portapapeles en un hilo aparte con plazo: si el propietario usa *delayed rendering*
/// (Excel siempre), cada `GetClipboardData` le pide que genere el formato y espera. Con un rango grande o
/// la app ocupada eso puede tardar segundos; pasado [`SNAPSHOT_DEADLINE`] se abandona la caída a Ctrl+C
/// con [`SelectionError::ClipboardBusy`] (el hilo termina por su cuenta y suelta el portapapeles).
fn snapshot_with_deadline() -> Result<Snapshot, SelectionError> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("ac-selection-snapshot".into())
        .spawn(move || {
            let _ = tx.send(Snapshot::take());
        })
        .map_err(|e| SelectionError::Internal(format!("hilo de portapapeles: {e}")))?;
    match rx.recv_timeout(SNAPSHOT_DEADLINE) {
        Ok(r) => r,
        Err(_) => {
            tracing::warn!(
                ms = SNAPSHOT_DEADLINE.as_millis() as u64,
                "selección: guardar el portapapeles tardó demasiado (delayed rendering); no se usa Ctrl+C"
            );
            Err(SelectionError::ClipboardBusy)
        }
    }
}

/// Instante actual en unidades de `Windows.Foundation.DateTime` (100 ns desde 1601-01-01 UTC).
fn now_winrt_ticks() -> i64 {
    const UNIX_EPOCH_AS_1601_TICKS: i64 = 116_444_736_000_000_000;
    let since_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    UNIX_EPOCH_AS_1601_TICKS + (since_unix.as_nanos() / 100).min(i64::MAX as u128) as i64
}

/// Quita del historial de Win+V la entrada que generó el Ctrl+C de la app objetivo (la escribe la app,
/// así que no podemos marcarla para excluirla). Solo mira las entradas más recientes, creadas después de
/// `since_ticks` y con exactamente `text`: nunca borra una copia anterior del usuario. Devuelve `true` si
/// borró algo o si el historial está desactivado (no hay nada que hacer). Mejor esfuerzo.
fn delete_from_history(text: &str, since_ticks: i64) -> bool {
    use windows::ApplicationModel::DataTransfer::{Clipboard, ClipboardHistoryItemsResultStatus};
    let attempt = || -> windows::core::Result<bool> {
        if !Clipboard::IsHistoryEnabled()? {
            return Ok(true);
        }
        let result = Clipboard::GetHistoryItemsAsync()?.join()?;
        if result.Status()? != ClipboardHistoryItemsResultStatus::Success {
            return Ok(false);
        }
        let items = result.Items()?;
        let n = items.Size()?.min(HISTORY_SCAN);
        for i in 0..n {
            let item = items.GetAt(i)?;
            // Tolerancia de 2 s por relojes: el historial sella con su propia hora.
            if item.Timestamp()?.UniversalTime < since_ticks - 20_000_000 {
                break; // más antiguas que la captura: son del usuario
            }
            let content = item.Content()?;
            let Ok(item_text) = content.GetTextAsync().and_then(|op| op.join()) else {
                continue;
            };
            if item_text.to_string_lossy() == text {
                return Clipboard::DeleteItemFromHistory(&item);
            }
        }
        Ok(false)
    };
    match attempt() {
        Ok(done) => done,
        Err(e) => {
            tracing::debug!(error = %e, "selección: no se pudo consultar el historial de Win+V");
            false
        }
    }
}

/// Qué tiene que vigilar el guardián tras la captura.
struct Guard {
    snapshot: Snapshot,
    /// PID de la app objetivo (a la que se envió Ctrl+C).
    target_pid: Option<u32>,
    /// Número de secuencia que dejamos nosotros (tras restaurar, o el original si no se tocó nada). Con
    /// `restore_pending`, la que dejó la última copia de la app objetivo (la que hay que deshacer).
    last_seq: u32,
    /// La restauración inmediata falló: hay que reintentarla.
    restore_pending: bool,
    /// Textos copiados por la app objetivo que hay que quitar del historial de Win+V.
    history_texts: Vec<String>,
    since_ticks: i64,
}

/// Hilo guardián (no bloquea al llamador):
/// - reintenta la restauración si falló (otro programa — gestor de portapapeles, `rdpclip` — tenía el
///   portapapeles abierto) durante [`RESTORE_RETRY_WINDOW`], pero solo mientras nadie más haya escrito:
///   si otro proceso (el usuario, la copia automática del traductor) escribió desde la copia de la app
///   objetivo, la restauración se cancela para no pisar ese contenido más nuevo;
/// - durante [`LATE_COPY_WINDOW`], si la app objetivo termina su Ctrl+C tarde (Word/Excel con selecciones
///   grandes, Electron cargado, RDP/VM) y sobrescribe el portapapeles, lo restaura otra vez. Si el cambio lo
///   hace **otro** proceso (el usuario copió algo nuevo), deja de vigilar para no pisarlo;
/// - quita del historial de Win+V las copias que hizo la app objetivo.
fn spawn_guardian(mut g: Guard) {
    let spawned = std::thread::Builder::new()
        .name("ac-selection-guard".into())
        .spawn(move || {
            let start = Instant::now();
            let mut watching = true;
            let mut history_tries = 0u32;
            loop {
                let elapsed = start.elapsed();
                if g.restore_pending {
                    match g.snapshot.restore_if_unchanged(g.last_seq, g.target_pid) {
                        Ok(PendingRestore::Abandon) => {
                            tracing::info!(
                                "selección: otro proceso escribió en el portapapeles; se cancela la restauración pendiente"
                            );
                            g.restore_pending = false;
                            watching = false;
                        }
                        Ok(decision) => {
                            g.restore_pending = false;
                            g.last_seq = sequence();
                            tracing::info!(?decision, "selección: portapapeles restaurado en un reintento");
                        }
                        Err(e) if elapsed >= RESTORE_RETRY_WINDOW => {
                            tracing::error!(error = %e, "selección: no se pudo restaurar el portapapeles del usuario");
                            g.restore_pending = false;
                        }
                        Err(_) => {}
                    }
                }
                if watching && !g.restore_pending {
                    let seq = sequence();
                    if seq != g.last_seq {
                        let owner = clipboard_owner_pid();
                        if owner.is_some() && owner == g.target_pid {
                            tracing::info!("selección: copia tardía de la app objetivo; se restaura de nuevo");
                            if let Ok(Some(t)) = read_unicode_text()
                                && !logic::is_blank(&t)
                            {
                                g.history_texts.push(t);
                            }
                            match g.snapshot.restore() {
                                Ok(()) => g.last_seq = sequence(),
                                Err(_) => {
                                    // El reintento solo deshará esta copia (secuencia `seq`), nada posterior.
                                    g.last_seq = seq;
                                    g.restore_pending = true;
                                }
                            }
                        } else {
                            // Otro proceso (o el usuario) cambió el portapapeles: no se toca más.
                            watching = false;
                        }
                    }
                    if elapsed >= LATE_COPY_WINDOW {
                        watching = false;
                    }
                }
                // El historial procesa la copia de forma asíncrona: varios intentos espaciados.
                if !g.history_texts.is_empty() && elapsed >= HISTORY_DELAYS[history_tries.min(3) as usize] {
                    let since = g.since_ticks;
                    g.history_texts.retain(|t| !delete_from_history(t, since));
                    history_tries += 1;
                    if history_tries as usize >= HISTORY_DELAYS.len() {
                        g.history_texts.clear();
                    }
                }
                if !watching && !g.restore_pending && g.history_texts.is_empty() {
                    break;
                }
                std::thread::sleep(GUARD_POLL);
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "selección: no se pudo lanzar el guardián del portapapeles");
    }
}

/// Copia la selección con Ctrl+C y devuelve su texto, restaurando el portapapeles original.
///
/// No se vacía el portapapeles antes de Ctrl+C: el cambio se detecta con
/// `GetClipboardSequenceNumber`. Así, si la app no copia nada (`NothingSelected`), el portapapeles del
/// usuario **no se toca**. Si copió, se restaura la instantánea (todos los formatos HGLOBAL, ver
/// [`logic::select_formats`]) y un hilo guardián cubre las copias tardías, los reintentos de restauración
/// y el historial de Win+V.
pub(super) fn copy_selection(
    timeout: Duration,
    stuck: &[Modifier],
    target_pid: Option<u32>,
) -> Result<String, SelectionError> {
    // Si no se puede guardar el portapapeles, no se toca: mejor fallar que perder datos del usuario.
    let snapshot = snapshot_with_deadline()?;
    let since_ticks = now_winrt_ticks();
    let baseline = sequence();
    keys::send_ctrl_c(stuck)?;
    let changed = logic::wait_sequence_change(sequence, baseline, timeout, logic::POLL_INTERVAL);
    let mut guard = Guard {
        snapshot,
        target_pid,
        last_seq: baseline,
        restore_pending: false,
        history_texts: Vec::new(),
        since_ticks,
    };
    if changed.is_none() {
        // Nada que restaurar; el guardián vigila por si el Ctrl+C llega tarde.
        spawn_guardian(guard);
        return Err(SelectionError::NothingSelected);
    }
    let text = read_unicode_text();
    match guard.snapshot.restore() {
        Ok(()) => guard.last_seq = sequence(),
        Err(e) => {
            tracing::warn!(error = %e, "selección: no se pudo restaurar el portapapeles; se reintenta en segundo plano");
            // El reintento solo deshará la copia de la app objetivo (esta secuencia), nada posterior.
            guard.last_seq = sequence();
            guard.restore_pending = true;
        }
    }
    let result = match text {
        Ok(Some(text)) if !logic::is_blank(&text) => {
            guard.history_texts.push(text.clone());
            Ok(text)
        }
        Ok(_) => Err(SelectionError::NothingSelected),
        Err(e) => Err(e),
    };
    spawn_guardian(guard);
    result
}

/// Restaura el portapapeles al salir del ámbito (también si algo falla o hace panic por el camino).
#[cfg(test)]
struct RestoreOnDrop(Snapshot);

#[cfg(test)]
impl Drop for RestoreOnDrop {
    fn drop(&mut self) {
        if let Err(e) = self.0.restore() {
            tracing::warn!(error = %e, "selección: no se pudo restaurar el portapapeles");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round trip real sobre el portapapeles del sistema: guarda el contenido del usuario, escribe
    /// texto + HTML, toma una instantánea, la restaura y comprueba; al final restaura lo del usuario.
    #[test]
    #[ignore = "usa el portapapeles real del sistema"]
    fn snapshot_restore_round_trip_on_real_clipboard() {
        let user = Snapshot::take().expect("guardar portapapeles del usuario");
        let _restore_user = RestoreOnDrop(user);

        // SAFETY: nombre estático.
        let html = unsafe { RegisterClipboardFormatW(w!("HTML Format")) };
        let text: Vec<u8> = "prueba ac-selection ñ\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let html_bytes = b"Version:0.9\r\nStartHTML:-1\r\n<b>x</b>\0".to_vec();
        {
            let _open = Open::with_retry(OPEN_RETRY_RESTORE).unwrap();
            unsafe { EmptyClipboard().unwrap() };
            write_hglobal(CF_UNICODETEXT, &text).unwrap();
            write_hglobal(html, &html_bytes).unwrap();
            write_history_exclusion_markers();
        }
        let snap = Snapshot::take().unwrap();
        assert!(
            snap.items
                .iter()
                .any(|(f, b)| *f == CF_UNICODETEXT && b.starts_with(&text))
        );
        assert!(snap.items.iter().any(|(f, b)| *f == html && b.starts_with(&html_bytes)));

        clear().unwrap();
        assert_eq!(read_unicode_text().unwrap(), None);
        let seq_before = unsafe { GetClipboardSequenceNumber() };
        snap.restore().unwrap();
        assert_ne!(unsafe { GetClipboardSequenceNumber() }, seq_before);
        assert_eq!(read_unicode_text().unwrap().as_deref(), Some("prueba ac-selection ñ"));
        let again = Snapshot::take().unwrap();
        assert_eq!(again.items, snap.items);
    }
}
