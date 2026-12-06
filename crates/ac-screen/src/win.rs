//! Parte Win32 de la captura: DPI por monitor v2, enumeración de monitores y BitBlt.
//! Todo el código `unsafe` del crate vive en este archivo; cada bloque lleva su comentario SAFETY.

use std::mem::size_of;

use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW, HBITMAP, HDC,
    HGDIOBJ, HMONITOR, MONITORINFO, MONITORINFOEXW, ROP_CODE, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::BOOL;

use crate::geometry::{bgra_to_rgba, scale_from_dpi};
use crate::{Capture, Monitor, PxRect, ScreenError};

/// Activa DPI por monitor v2 para el proceso, de forma que coordenadas y capturas van en píxeles
/// físicos. Si el DPI ya estaba fijado (manifiesto o llamada previa) Windows devuelve error; ese
/// caso es normal y se ignora a propósito.
pub fn enable_per_monitor_dpi() {
    // SAFETY: la función no recibe punteros; solo cambia el modo DPI del proceso. Un fallo
    // (modo ya fijado) no deja el proceso en mal estado, así que se descarta el resultado.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Lista los monitores conectados con su rectángulo completo, área de trabajo, escala y si
/// es el primario. Las coordenadas son de escritorio virtual en píxeles físicos.
pub fn monitors() -> Result<Vec<Monitor>, ScreenError> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: `handles` vive hasta que EnumDisplayMonitors retorna (la enumeración es síncrona)
    // y el callback lo recibe como LPARAM sin otros alias activos. El callback no lo retiene.
    let ok = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor),
            LPARAM(&mut handles as *mut Vec<HMONITOR> as isize),
        )
    };
    if ok.0 == 0 {
        return Err(ScreenError::Os("EnumDisplayMonitors falló".to_string()));
    }
    if handles.is_empty() {
        return Err(ScreenError::NoMonitors);
    }
    handles.into_iter().map(read_monitor).collect()
}

/// Callback de EnumDisplayMonitors: añade el manejador al Vec apuntado por `lparam`.
unsafe extern "system" fn collect_monitor(hmon: HMONITOR, _hdc: HDC, _rect: *mut RECT, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` es el puntero a `Vec<HMONITOR>` que pasó `monitors()`; sigue vivo durante
    // toda la enumeración y no hay otra referencia mutable activa mientras dura este callback.
    let handles = unsafe { &mut *(lparam.0 as *mut Vec<HMONITOR>) };
    handles.push(hmon);
    BOOL(1)
}

/// Lee la información de un monitor: nombre de dispositivo, rectángulos, DPI efectivo y flag
/// de primario. Si GetDpiForMonitor falla se usa 96 ppp (escala 1.0).
fn read_monitor(hmon: HMONITOR) -> Result<Monitor, ScreenError> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `info` es un MONITORINFOEXW válido con cbSize igual a su tamaño. Su primer campo es
    // MONITORINFO (repr C), así que el cast a `*mut MONITORINFO` es el patrón que documenta Win32.
    let ok = unsafe { GetMonitorInfoW(hmon, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) };
    if ok.0 == 0 {
        return Err(ScreenError::Os("GetMonitorInfoW falló".to_string()));
    }

    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    // SAFETY: `dpi_x` y `dpi_y` son variables locales u32 vivas durante la llamada.
    if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_err() {
        dpi_x = 96;
    }

    let mi = &info.monitorInfo;
    Ok(Monitor {
        id: device_name(&info.szDevice),
        rect: to_px(mi.rcMonitor),
        work: to_px(mi.rcWork),
        scale: scale_from_dpi(dpi_x),
        primary: mi.dwFlags & MONITORINFOF_PRIMARY != 0,
    })
}

/// Nombre de dispositivo UTF-16 terminado en nulo (p. ej. `\\.\DISPLAY1`).
fn device_name(raw: &[u16]) -> String {
    let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
    String::from_utf16_lossy(&raw[..end])
}

fn to_px(r: RECT) -> PxRect {
    PxRect {
        x: r.left,
        y: r.top,
        w: r.right.saturating_sub(r.left),
        h: r.bottom.saturating_sub(r.top),
    }
}

/// Recursos GDI de una captura. Libera en orden inverso aunque una llamada intermedia falle:
/// primero restaura el objeto previo del DC de memoria, luego borra el bitmap, el DC y el DC de pantalla.
struct Gdi {
    screen: HDC,
    mem: HDC,
    bitmap: HBITMAP,
    /// Objeto que estaba seleccionado en `mem` antes de seleccionar `bitmap`. `None` si el bitmap
    /// no está seleccionado (todavía o ya se deseleccionó para GetDIBits).
    previous: Option<HGDIOBJ>,
}

impl Drop for Gdi {
    fn drop(&mut self) {
        // SAFETY: cada manejador se libera solo si no es nulo, o sea, si su creación tuvo éxito.
        // El bitmap se deselecciona de `mem` antes de borrarse, como exige GDI. Los manejadores
        // no se reutilizan después de Drop.
        unsafe {
            if let Some(prev) = self.previous.take() {
                SelectObject(self.mem, prev);
            }
            if !self.bitmap.0.is_null() {
                // Los valores de retorno de Delete* no tienen forma de reportarse en Drop.
                let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            }
            if !self.mem.0.is_null() {
                let _ = DeleteDC(self.mem);
            }
            if !self.screen.0.is_null() {
                ReleaseDC(None, self.screen);
            }
        }
    }
}

/// Captura el rectángulo completo de `monitor` en píxeles físicos (BitBlt desde el DC de pantalla
/// con CAPTUREBLT) y devuelve RGBA opaco de arriba a abajo.
pub fn capture(monitor: &Monitor) -> Result<Capture, ScreenError> {
    let (w, h) = (monitor.rect.w, monitor.rect.h);
    if w <= 0 || h <= 0 {
        return Err(ScreenError::Invalid(
            "el monitor no tiene área para capturar".to_string(),
        ));
    }

    // SAFETY: GetDC(NULL) devuelve el DC de todo el escritorio virtual; se libera en Drop de Gdi.
    let screen = unsafe { GetDC(None) };
    if screen.0.is_null() {
        return Err(ScreenError::Os("GetDC(NULL) falló".to_string()));
    }
    let mut gdi = Gdi {
        screen,
        mem: HDC(std::ptr::null_mut()),
        bitmap: HBITMAP(std::ptr::null_mut()),
        previous: None,
    };

    // SAFETY: `screen` es un DC válido; CreateCompatibleDC acepta un DC existente.
    let mem = unsafe { CreateCompatibleDC(Some(screen)) };
    if mem.0.is_null() {
        return Err(ScreenError::Os("CreateCompatibleDC falló".to_string()));
    }
    gdi.mem = mem;

    // SAFETY: `screen` es válido y w, h son positivos (comprobado arriba).
    let bitmap = unsafe { CreateCompatibleBitmap(screen, w, h) };
    if bitmap.0.is_null() {
        return Err(ScreenError::Os("CreateCompatibleBitmap falló".to_string()));
    }
    gdi.bitmap = bitmap;

    // SAFETY: `mem` y `bitmap` son manejadores válidos y compatibles; el objeto previo se
    // restaura en Drop o antes de GetDIBits.
    let prev = unsafe { SelectObject(mem, HGDIOBJ(bitmap.0)) };
    if prev.0.is_null() {
        return Err(ScreenError::Os("SelectObject falló".to_string()));
    }
    gdi.previous = Some(prev);

    let rop = ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0);
    // SAFETY: origen y destino son DCs válidos; el rectángulo de origen está en coordenadas de
    // escritorio virtual (pueden ser negativas para monitores a la izquierda del primario).
    unsafe { BitBlt(mem, 0, 0, w, h, Some(screen), monitor.rect.x, monitor.rect.y, rop) }
        .map_err(|e| ScreenError::Os(format!("BitBlt falló: {e}")))?;

    // GDI exige que el bitmap no esté seleccionado en un DC al llamar a GetDIBits.
    if let Some(prev) = gdi.previous.take() {
        // SAFETY: `prev` es el objeto que devolvió SelectObject sobre el mismo DC.
        unsafe { SelectObject(mem, prev) };
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // Altura negativa: filas de arriba a abajo.
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; w as usize * h as usize * 4];
    // SAFETY: `pixels` tiene w * h * 4 bytes, justo lo que GetDIBits escribe para 32 bpp sin
    // compresión; `bmi` describe ese formato. El bitmap ya no está seleccionado.
    let lines = unsafe {
        GetDIBits(
            mem,
            bitmap,
            0,
            h as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines != h {
        return Err(ScreenError::Os(format!("GetDIBits copió {lines} de {h} filas")));
    }

    bgra_to_rgba(&mut pixels);
    Ok(Capture {
        width: w as u32,
        height: h as u32,
        rgba: pixels,
    })
}
