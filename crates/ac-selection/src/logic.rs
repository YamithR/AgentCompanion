//! Partes puras (sin Win32) de la captura, para poder probarlas con funciones falsas.

#![cfg_attr(not(windows), allow(dead_code))]

use std::thread;
use std::time::{Duration, Instant};

/// Intervalo de sondeo de teclas y del número de secuencia del portapapeles.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(5);

/// Tecla modificadora que puede seguir pulsada por el atajo global.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Modifier {
    Ctrl,
    Alt,
    Shift,
    LWin,
    RWin,
}

impl Modifier {
    pub(crate) const ALL: [Modifier; 5] = [
        Modifier::Ctrl,
        Modifier::Alt,
        Modifier::Shift,
        Modifier::LWin,
        Modifier::RWin,
    ];

    /// Código de tecla virtual (VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN).
    pub(crate) const fn vk(self) -> u16 {
        match self {
            Modifier::Ctrl => 0x11,
            Modifier::Alt => 0x12,
            Modifier::Shift => 0x10,
            Modifier::LWin => 0x5B,
            Modifier::RWin => 0x5C,
        }
    }

    /// Soltar Alt o Win sin otra tecla en medio activa la barra de menús o el menú Inicio.
    pub(crate) const fn needs_menu_suppression(self) -> bool {
        matches!(self, Modifier::Alt | Modifier::LWin | Modifier::RWin)
    }
}

/// Repite `done` cada `interval` hasta que devuelva `true` (→ `true`) o pase `timeout` (→ `false`).
/// `done` se evalúa siempre al menos una vez, y una última vez al agotarse el plazo.
pub(crate) fn wait_until(mut done: impl FnMut() -> bool, timeout: Duration, interval: Duration) -> bool {
    let start = Instant::now();
    loop {
        if done() {
            return true;
        }
        let elapsed = start.elapsed();
        if elapsed >= timeout {
            return false;
        }
        thread::sleep(interval.min(timeout - elapsed));
    }
}

/// Espera a que se suelten todas las teclas modificadoras. Devuelve las que siguen pulsadas al
/// agotarse `timeout` (vacío = todas sueltas).
pub(crate) fn wait_modifiers_released(
    mut is_down: impl FnMut(Modifier) -> bool,
    timeout: Duration,
    interval: Duration,
) -> Vec<Modifier> {
    let mut still_down = Vec::new();
    wait_until(
        || {
            still_down = Modifier::ALL.into_iter().filter(|m| is_down(*m)).collect();
            still_down.is_empty()
        },
        timeout,
        interval,
    );
    still_down
}

/// Espera a que el número de secuencia del portapapeles difiera de `baseline`. Devuelve el nuevo
/// número, o `None` si no cambió dentro de `timeout`.
pub(crate) fn wait_sequence_change(
    mut read: impl FnMut() -> u32,
    baseline: u32,
    timeout: Duration,
    interval: Duration,
) -> Option<u32> {
    let mut current = baseline;
    wait_until(
        || {
            current = read();
            current != baseline
        },
        timeout,
        interval,
    )
    .then_some(current)
}

/// Formatos estándar del portapapeles con trato especial.
pub(crate) const CF_TEXT: u32 = 1;
pub(crate) const CF_OEMTEXT: u32 = 7;
pub(crate) const CF_UNICODETEXT: u32 = 13;
#[cfg(test)]
pub(crate) const CF_HDROP: u32 = 15;
#[cfg(test)]
pub(crate) const CF_LOCALE: u32 = 16;
pub(crate) const CF_DIB: u32 = 8;
pub(crate) const CF_DIBV5: u32 = 17;

/// Formatos estándar cuyo dato **no** es un bloque HGLOBAL copiable byte a byte (handles GDI o
/// estructuras con handles dentro): `CF_BITMAP`, `CF_METAFILEPICT`, `CF_PALETTE`, `CF_ENHMETAFILE`,
/// `CF_OWNERDISPLAY`, `CF_DSPBITMAP`, `CF_DSPMETAFILEPICT`, `CF_DSPENHMETAFILE`.
const NON_HGLOBAL_STANDARD: [u32; 8] = [2, 3, 9, 14, 0x80, 0x82, 0x83, 0x8E];
/// `CF_PRIVATEFIRST..=CF_GDIOBJLAST`: datos privados o handles GDI que la app libera ella misma.
const PRIVATE_AND_GDI: std::ops::RangeInclusive<u32> = 0x200..=0x3FF;

/// Formatos registrados que no se restauran: los de OLE apuntan al `IDataObject` vivo de la app que copió
/// (restaurar sus bytes daría un pegado incoherente) y los marcadores de historial los escribe la
/// restauración por su cuenta.
pub(crate) const SKIPPED_NAMED_FORMATS: [&str; 6] = [
    "DataObject",
    "Ole Private Data",
    "OleClipboardPersistOnFlush",
    "ExcludeClipboardContentFromMonitorProcessing",
    "CanIncludeInClipboardHistory",
    "CanUploadToCloudClipboard",
];

/// Elige qué formatos disponibles guardar, en el orden de enumeración original (el orden indica la
/// preferencia de la app que copió). Se guarda **todo** lo que sea un bloque HGLOBAL, incluidos los
/// formatos propios de cada app (celdas de Excel `Biff12`/`XML Spreadsheet`, `Preferred DropEffect` del
/// Explorador para cortar/pegar, `FileGroupDescriptorW` de Outlook…), para que el usuario recupere su
/// portapapeles tal cual. Se omiten: los formatos con handles GDI (ver `NON_HGLOBAL_STANDARD`), los
/// privados/GDI de rango fijo, los sintetizados por Windows (`CF_TEXT`/`CF_OEMTEXT` si hay
/// `CF_UNICODETEXT`; `CF_DIB` si hay `CF_DIBV5`) y los de [`SKIPPED_NAMED_FORMATS`].
pub(crate) fn select_formats(available: &[(u32, Option<String>)]) -> Vec<u32> {
    let has = |f: u32| available.iter().any(|(a, _)| *a == f);
    let (has_unicode, has_dibv5) = (has(CF_UNICODETEXT), has(CF_DIBV5));
    let mut out = Vec::new();
    for (format, name) in available {
        let wanted = match *format {
            0 => false,
            CF_TEXT | CF_OEMTEXT => !has_unicode,
            CF_DIB => !has_dibv5,
            f if NON_HGLOBAL_STANDARD.contains(&f) || PRIVATE_AND_GDI.contains(&f) => false,
            f if f >= 0xC000 => !name.as_deref().is_some_and(|n| SKIPPED_NAMED_FORMATS.contains(&n)),
            _ => true,
        };
        if wanted && !out.contains(format) {
            out.push(*format);
        }
    }
    out
}

/// Decodifica un bloque `CF_UNICODETEXT` (UTF-16LE terminado en NUL; el tamaño del bloque puede ser
/// mayor que el texto).
pub(crate) fn decode_utf16_block(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|u| *u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// Convierte los `\r` sueltos (saltos de línea de RichEdit vía UI Automation) en `\r\n`, para que
/// ambos métodos devuelvan los mismos saltos de línea que el portapapeles.
pub(crate) fn normalize_newlines(text: String) -> String {
    if !text.contains('\r') {
        return text;
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '\r' && chars.peek() != Some(&'\n') {
            out.push('\n');
        }
    }
    out
}

/// Texto vacío o solo espacios: se trata como «nada seleccionado».
pub(crate) fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

/// Qué hacer con una restauración del portapapeles pendiente (la inmediata falló porque otro proceso lo
/// tenía abierto), según quién escribió desde la última copia de la app objetivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingRestore {
    /// Nadie escribió desde la copia de la app objetivo: restaurar.
    Restore,
    /// La app objetivo volvió a escribir (copia tardía): restaurar igualmente y vigilar esta secuencia.
    RestoreAfterTargetCopy,
    /// Escribió **otro** proceso (el usuario copió algo nuevo, la copia automática del traductor…):
    /// cancelar la restauración para no pisar ese contenido más nuevo.
    Abandon,
}

/// Decide una restauración pendiente. `expected_seq`: la secuencia que dejó la copia de la app objetivo;
/// `owner`/`target_pid`: propietario actual del portapapeles y PID de la app objetivo.
pub(crate) fn pending_restore_decision(
    current_seq: u32,
    expected_seq: u32,
    owner: Option<u32>,
    target_pid: Option<u32>,
) -> PendingRestore {
    if current_seq == expected_seq {
        PendingRestore::Restore
    } else if owner.is_some() && owner == target_pid {
        PendingRestore::RestoreAfterTargetCopy
    } else {
        PendingRestore::Abandon
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn pending_restore_never_overwrites_newer_foreign_content() {
        use PendingRestore::*;
        // Sin cambios desde la copia de la app objetivo.
        assert_eq!(pending_restore_decision(7, 7, Some(10), Some(10)), Restore);
        assert_eq!(pending_restore_decision(7, 7, None, Some(10)), Restore);
        // Copia tardía de la propia app objetivo.
        assert_eq!(
            pending_restore_decision(8, 7, Some(10), Some(10)),
            RestoreAfterTargetCopy
        );
        // Otro proceso (usuario, copia automática del traductor = nuestro propio PID) escribió: no se pisa.
        assert_eq!(pending_restore_decision(8, 7, Some(99), Some(10)), Abandon);
        assert_eq!(pending_restore_decision(8, 7, None, Some(10)), Abandon);
        assert_eq!(pending_restore_decision(8, 7, None, None), Abandon);
    }

    const FAST: Duration = Duration::from_millis(1);

    #[test]
    fn modifiers_released_after_some_polls() {
        let calls = Cell::new(0u32);
        // Ctrl y Alt pulsadas durante las primeras 3 rondas de sondeo; luego sueltas.
        let still = wait_modifiers_released(
            |m| {
                if m == Modifier::Ctrl {
                    calls.set(calls.get() + 1);
                }
                calls.get() <= 3 && matches!(m, Modifier::Ctrl | Modifier::Alt)
            },
            Duration::from_secs(5),
            FAST,
        );
        assert!(still.is_empty());
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn modifiers_none_down_returns_immediately() {
        let start = Instant::now();
        let still = wait_modifiers_released(|_| false, Duration::from_secs(5), Duration::from_millis(50));
        assert!(still.is_empty());
        assert!(start.elapsed() < Duration::from_millis(40));
    }

    #[test]
    fn modifiers_stuck_reports_which_after_timeout() {
        let start = Instant::now();
        let still = wait_modifiers_released(
            |m| matches!(m, Modifier::Shift | Modifier::LWin),
            Duration::from_millis(30),
            FAST,
        );
        let elapsed = start.elapsed();
        assert_eq!(still, vec![Modifier::Shift, Modifier::LWin]);
        assert!(elapsed >= Duration::from_millis(30), "{elapsed:?}");
        assert!(elapsed < Duration::from_millis(500), "{elapsed:?}");
    }

    #[test]
    fn modifier_vks_and_suppression() {
        assert_eq!(Modifier::Ctrl.vk(), 0x11);
        assert_eq!(Modifier::Alt.vk(), 0x12);
        assert!(Modifier::Alt.needs_menu_suppression());
        assert!(Modifier::LWin.needs_menu_suppression());
        assert!(!Modifier::Ctrl.needs_menu_suppression());
        assert!(!Modifier::Shift.needs_menu_suppression());
    }

    #[test]
    fn sequence_change_detected() {
        let n = Cell::new(0u32);
        let got = wait_sequence_change(
            || {
                n.set(n.get() + 1);
                if n.get() >= 5 { 101 } else { 100 }
            },
            100,
            Duration::from_secs(5),
            FAST,
        );
        assert_eq!(got, Some(101));
        assert_eq!(n.get(), 5);
    }

    #[test]
    fn sequence_unchanged_times_out() {
        let start = Instant::now();
        let got = wait_sequence_change(|| 7, 7, Duration::from_millis(25), FAST);
        assert_eq!(got, None);
        assert!(start.elapsed() >= Duration::from_millis(25));
    }

    #[test]
    fn wait_until_checks_once_more_at_deadline() {
        // Con timeout cero se evalúa exactamente una vez.
        let n = Cell::new(0);
        let ok = wait_until(
            || {
                n.set(n.get() + 1);
                false
            },
            Duration::ZERO,
            FAST,
        );
        assert!(!ok);
        assert_eq!(n.get(), 1);
    }

    #[test]
    fn select_formats_keeps_every_hglobal_format() {
        let avail = vec![
            (0xC0F0, Some("Ole Private Data".to_string())),
            (CF_UNICODETEXT, None),
            (0xC123, Some("HTML Format".to_string())),
            (CF_TEXT, None), // sintetizado a partir de CF_UNICODETEXT
            (CF_OEMTEXT, None),
            (0xC124, Some("Rich Text Format".to_string())),
            (CF_LOCALE, None),
            (CF_DIB, None),
            (CF_DIBV5, None),
            (2, None),     // CF_BITMAP (GDI)
            (14, None),    // CF_ENHMETAFILE (GDI)
            (3, None),     // CF_METAFILEPICT (lleva un HMETAFILE dentro)
            (0x250, None), // privado
            (0xC200, Some("PNG".to_string())),
            (0xC300, Some("Biff12".to_string())),
            (0xC301, Some("XML Spreadsheet".to_string())),
            (0xC302, Some("Preferred DropEffect".to_string())),
            (0xC303, Some("CanIncludeInClipboardHistory".to_string())),
            (0xC304, Some("DataObject".to_string())),
            (0xC305, None), // registrado sin nombre legible: se guarda igualmente
            (5, None),      // CF_DIF (HGLOBAL)
        ];
        assert_eq!(
            select_formats(&avail),
            vec![
                CF_UNICODETEXT,
                0xC123,
                0xC124,
                CF_LOCALE,
                CF_DIBV5,
                0xC200,
                0xC300,
                0xC301,
                0xC302,
                0xC305,
                5
            ]
        );
        // Sin DIBV5 se guarda CF_DIB; los archivos y su efecto (cortar) se conservan.
        let avail = vec![
            (CF_DIB, None),
            (CF_HDROP, None),
            (0xC302, Some("Preferred DropEffect".to_string())),
        ];
        assert_eq!(select_formats(&avail), vec![CF_DIB, CF_HDROP, 0xC302]);
        // Solo CF_TEXT (app antigua): se guarda.
        assert_eq!(select_formats(&[(CF_TEXT, None)]), vec![CF_TEXT]);
        assert!(select_formats(&[]).is_empty());
    }

    #[test]
    fn decode_utf16_stops_at_nul() {
        let mut bytes: Vec<u8> = "Hola ñ 漢字\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        bytes.extend_from_slice(&[0, 0, b'x', 0, 0]); // NUL + basura + byte impar
        assert_eq!(decode_utf16_block(&bytes), "Hola ñ 漢字\r\n");
        assert_eq!(decode_utf16_block(&[]), "");
    }

    #[test]
    fn newlines_normalized_to_crlf() {
        assert_eq!(normalize_newlines("a\rb\r\nc\nd\r".into()), "a\r\nb\r\nc\nd\r\n");
        assert_eq!(normalize_newlines("sin saltos".into()), "sin saltos");
    }

    #[test]
    fn blank_detection() {
        assert!(is_blank(""));
        assert!(is_blank(" \r\n\t"));
        assert!(!is_blank(" a "));
    }
}
