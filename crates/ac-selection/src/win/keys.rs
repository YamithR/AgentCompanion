//! Estado de teclas (`GetAsyncKeyState`) y envío de Ctrl+C (`SendInput`).

use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY,
};

use crate::SelectionError;
use crate::logic::Modifier;

/// VK sin asignar (0xE8): se pulsa y suelta antes de soltar Alt/Win para que Windows no abra la barra
/// de menús de la app ni el menú Inicio.
const VK_UNASSIGNED: u16 = 0xE8;
const VK_C: u16 = 0x43;

/// Marca en `dwExtraInfo` para reconocer nuestras pulsaciones sintéticas ("ACSL").
const EXTRA_INFO_TAG: usize = 0x4143_534C;

pub(super) fn is_down(m: Modifier) -> bool {
    // SAFETY: llamada Win32 sin punteros.
    let state = unsafe { GetAsyncKeyState(i32::from(m.vk())) };
    // Bit alto = tecla pulsada ahora mismo.
    state < 0
}

fn key(vk: u16, up: bool) -> INPUT {
    // SAFETY: MapVirtualKeyW no recibe punteros.
    let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } as u16;
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if matches!(vk, 0x5B | 0x5C) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: EXTRA_INFO_TAG,
            },
        },
    }
}

/// Suelta los modificadores que sigan pulsados y envía Ctrl+C a la ventana con el foco.
pub(super) fn send_ctrl_c(stuck: &[Modifier]) -> Result<(), SelectionError> {
    let mut inputs = Vec::with_capacity(4 + 2 + stuck.len());
    if stuck.iter().any(|m| m.needs_menu_suppression()) {
        inputs.push(key(VK_UNASSIGNED, false));
        inputs.push(key(VK_UNASSIGNED, true));
    }
    for m in stuck {
        inputs.push(key(m.vk(), true));
    }
    inputs.push(key(Modifier::Ctrl.vk(), false));
    inputs.push(key(VK_C, false));
    inputs.push(key(VK_C, true));
    inputs.push(key(Modifier::Ctrl.vk(), true));
    // SAFETY: `inputs` es un slice válido de INPUT y cbsize es el tamaño de INPUT.
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        return Err(SelectionError::Internal(format!(
            "SendInput envió {sent} de {} eventos: {}",
            inputs.len(),
            windows::core::Error::from_thread().message()
        )));
    }
    Ok(())
}
