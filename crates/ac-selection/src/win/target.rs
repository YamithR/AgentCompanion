//! Ventana en primer plano: proceso, elevación / nivel de integridad (UIPI) y rectángulo del caret.

use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_ELEVATION, TOKEN_INFORMATION_CLASS,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenElevation, TokenIntegrityLevel,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowRect, GetWindowThreadProcessId,
};
use windows::core::PWSTR;

use super::to_rect;
use crate::Rect;

/// Información de la ventana objetivo.
#[derive(Debug)]
pub(super) struct Target {
    pub pid: u32,
    pub exe: Option<String>,
    /// El proceso objetivo corre elevado (o se supone, si su token no se puede abrir).
    pub elevated: bool,
    /// Su nivel de integridad es mayor que el nuestro: UIPI bloquea UIA y SendInput.
    pub blocked_by_uipi: bool,
}

/// Cierra el `HANDLE` al salir del ámbito.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: el handle lo abrimos nosotros y se cierra una sola vez.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TokenInfo {
    elevated: bool,
    integrity: u32,
}

fn token_info(process: HANDLE) -> windows::core::Result<TokenInfo> {
    let mut token = HANDLE::default();
    // SAFETY: `token` es un puntero válido a HANDLE.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token)? };
    let token = OwnedHandle(token);

    let mut elevation = TOKEN_ELEVATION::default();
    let mut len = 0u32;
    // SAFETY: el buffer es un TOKEN_ELEVATION de tamaño `size_of`.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )?
    };

    let integrity = integrity_level(token.0, TokenIntegrityLevel)?;
    Ok(TokenInfo {
        elevated: elevation.TokenIsElevated != 0,
        integrity,
    })
}

/// RID del nivel de integridad (0x2000 medio, 0x3000 alto, 0x4000 sistema).
fn integrity_level(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> windows::core::Result<u32> {
    // TOKEN_MANDATORY_LABEL + SID: 64 bytes alineados a 8 sobran (SID de 1 subautoridad = 12 bytes).
    let mut buf = [0u64; 16];
    let mut len = 0u32;
    // SAFETY: buffer válido de `size_of_val(&buf)` bytes, alineado para TOKEN_MANDATORY_LABEL.
    unsafe {
        GetTokenInformation(
            token,
            class,
            Some(buf.as_mut_ptr() as *mut c_void),
            size_of_val(&buf) as u32,
            &mut len,
        )?;
        let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        let sid = label.Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        if count == 0 {
            return Ok(0);
        }
        Ok(*GetSidSubAuthority(sid, u32::from(count) - 1))
    }
}

fn exe_name(process: HANDLE) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` tiene `len` u16 de capacidad.
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).ok()? };
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    path.rsplit(['\\', '/']).next().map(str::to_string)
}

fn own_token() -> Option<TokenInfo> {
    // SAFETY: pseudo-handle del proceso actual; no hay que cerrarlo.
    token_info(unsafe { GetCurrentProcess() }).ok()
}

pub(super) fn foreground() -> Option<Target> {
    // SAFETY: llamadas Win32 sin punteros salvo `pid`, que es válido.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    let own = own_token();

    // SAFETY: OpenProcess con un pid; el handle se cierra con OwnedHandle.
    let process = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(h) => OwnedHandle(h),
        Err(e) => {
            // Procesos protegidos o de otro usuario: no se sabe; se intenta capturar igualmente.
            tracing::debug!(pid, error = %e, "selección: no se pudo abrir el proceso objetivo");
            return Some(Target {
                pid,
                exe: None,
                elevated: false,
                blocked_by_uipi: false,
            });
        }
    };
    let exe = exe_name(process.0);
    match token_info(process.0) {
        Ok(t) => {
            let own_integrity = own.map_or(0x2000, |o| o.integrity);
            Some(Target {
                pid,
                exe,
                elevated: t.elevated,
                blocked_by_uipi: t.integrity > own_integrity,
            })
        }
        // Un proceso de nuestra sesión cuyo token no podemos leer tiene un nivel de integridad mayor
        // (admin o SYSTEM): UIPI bloqueará UIA y SendInput, salvo que nosotros estemos elevados.
        Err(e) if e.code() == E_ACCESSDENIED => {
            let own_elevated = own.is_some_and(|o| o.elevated);
            Some(Target {
                pid,
                exe,
                elevated: true,
                blocked_by_uipi: !own_elevated,
            })
        }
        Err(e) => {
            tracing::debug!(pid, error = %e, "selección: no se pudo leer el token del proceso objetivo");
            Some(Target {
                pid,
                exe,
                elevated: false,
                blocked_by_uipi: false,
            })
        }
    }
}

pub(crate) fn foreground_window_rect() -> Option<Rect> {
    // SAFETY: todas las llamadas reciben punteros a variables locales válidas.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let thread = GetWindowThreadProcessId(hwnd, None);
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if thread != 0
            && GetGUIThreadInfo(thread, &mut info).is_ok()
            && !info.hwndCaret.is_invalid()
            && info.rcCaret.bottom > info.rcCaret.top
            && let Some(r) = client_rect_to_screen(info.hwndCaret, info.rcCaret)
        {
            return Some(to_rect(r, true));
        }
        let mut r = RECT::default();
        GetWindowRect(hwnd, &mut r).ok()?;
        Some(to_rect(r, false))
    }
}

/// # Safety
/// `hwnd` debe ser una ventana (puede haber dejado de existir: entonces devuelve `None`).
unsafe fn client_rect_to_screen(hwnd: HWND, r: RECT) -> Option<RECT> {
    let mut tl = POINT { x: r.left, y: r.top };
    let mut br = POINT {
        x: r.right,
        y: r.bottom,
    };
    // SAFETY: punteros a POINT locales.
    unsafe {
        if !ClientToScreen(hwnd, &mut tl).as_bool() || !ClientToScreen(hwnd, &mut br).as_bool() {
            return None;
        }
    }
    Some(RECT {
        left: tl.x,
        top: tl.y,
        right: br.x,
        bottom: br.y,
    })
}
