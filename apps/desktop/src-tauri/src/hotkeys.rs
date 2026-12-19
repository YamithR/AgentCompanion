//! Atajos globales: análisis/validación de aceleradores y gestor de registro con rollback.
//!
//! - [`normalize`] convierte una cadena libre (`ctrl + alt + n`, `Control+Option+KeyN`) en la forma
//!   canónica `Ctrl+Alt+N` y rechaza combinaciones peligrosas (sin modificador, solo Shift + tecla
//!   imprimible, combinaciones reservadas por Windows).
//! - [`HotkeyManager`] registra el atajo nuevo **antes** de soltar el anterior y revierte todo si
//!   algo falla. Es genérico sobre [`Registrar`] para poder probarlo sin el sistema.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::str::FromStr;

use ac_core::settings::Hotkeys;
use serde::Serialize;
use tauri_plugin_global_shortcut::Shortcut;

/// Acción asociada a un atajo. Los nombres serializados coinciden con los campos de [`Hotkeys`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, PartialOrd, Ord)]
pub enum HotkeyAction {
    #[serde(rename = "clipnotes")]
    ClipNotes,
    #[serde(rename = "translateSelection")]
    TranslateSelection,
    #[serde(rename = "translator")]
    Translator,
    #[serde(rename = "screenOcr")]
    ScreenOcr,
    #[serde(rename = "converter")]
    Converter,
    #[serde(rename = "heel")]
    Heel,
    #[serde(rename = "etc")]
    Etc,
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 7] = [
        HotkeyAction::ClipNotes,
        HotkeyAction::TranslateSelection,
        HotkeyAction::Translator,
        HotkeyAction::ScreenOcr,
        HotkeyAction::Converter,
        HotkeyAction::Heel,
        HotkeyAction::Etc,
    ];

    pub fn get(self, h: &Hotkeys) -> &str {
        match self {
            HotkeyAction::ClipNotes => &h.clipnotes,
            HotkeyAction::TranslateSelection => &h.translate_selection,
            HotkeyAction::Translator => &h.translator,
            HotkeyAction::ScreenOcr => &h.screen_ocr,
            HotkeyAction::Converter => &h.converter,
            HotkeyAction::Heel => &h.heel,
            HotkeyAction::Etc => &h.etc,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            HotkeyAction::ClipNotes => "clipnotes",
            HotkeyAction::TranslateSelection => "translateSelection",
            HotkeyAction::Translator => "translator",
            HotkeyAction::ScreenOcr => "screenOcr",
            HotkeyAction::Converter => "converter",
            HotkeyAction::Heel => "heel",
            HotkeyAction::Etc => "etc",
        }
    }
}

impl fmt::Display for HotkeyAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error de validación de un acelerador. Se serializa con un `code` que la UI traduce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "code", rename_all = "camelCase")]
pub enum AcceleratorError {
    #[error("el atajo contiene un elemento vacío")]
    EmptyToken,
    #[error("tecla desconocida: {token}")]
    UnknownKey { token: String },
    #[error("falta la tecla principal")]
    MissingKey,
    #[error("solo se admite una tecla principal ({first} y {second})")]
    MultipleKeys { first: String, second: String },
    #[error("el atajo necesita al menos un modificador (Ctrl, Alt o Win)")]
    MissingModifier,
    #[error("Shift solo no basta: impediría escribir esa tecla")]
    ShiftOnly,
    #[error("combinación reservada por Windows")]
    Reserved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyClass {
    /// Letras, dígitos, puntuación y teclas de edición: producen texto o lo modifican.
    Typing,
    /// F1–F24, navegación, numpad, etc.
    Other,
}

/// Devuelve el nombre canónico de la tecla principal y su clase.
fn canonical_key(token: &str) -> Option<(String, KeyClass)> {
    let up = token.to_ascii_uppercase();
    let up = up.as_str();
    // Letras: `N` o `KEYN`.
    let letter = match up.len() {
        1 => Some(up),
        4 if up.starts_with("KEY") => Some(&up[3..]),
        _ => None,
    };
    if let Some(l) = letter
        && l.chars().all(|c| c.is_ascii_uppercase())
    {
        return Some((l.to_string(), KeyClass::Typing));
    }
    // Dígitos: `5` o `DIGIT5`.
    let digit = match up.len() {
        1 => Some(up),
        6 if up.starts_with("DIGIT") => Some(&up[5..]),
        _ => None,
    };
    if let Some(d) = digit
        && d.chars().all(|c| c.is_ascii_digit())
    {
        return Some((d.to_string(), KeyClass::Typing));
    }
    // F1–F24.
    if let Some(n) = up.strip_prefix('F').and_then(|n| n.parse::<u8>().ok())
        && (1..=24).contains(&n)
    {
        return Some((format!("F{n}"), KeyClass::Other));
    }
    // Numpad 0–9.
    for prefix in ["NUMPAD", "NUM"] {
        if let Some(n) = up.strip_prefix(prefix)
            && n.len() == 1
            && n.chars().all(|c| c.is_ascii_digit())
        {
            return Some((format!("Numpad{n}"), KeyClass::Other));
        }
    }
    use KeyClass::*;
    let (name, class) = match up {
        "SPACE" | "SPACEBAR" => ("Space", Typing),
        "ENTER" | "RETURN" => ("Enter", Typing),
        "TAB" => ("Tab", Typing),
        "BACKSPACE" => ("Backspace", Typing),
        "ESC" | "ESCAPE" => ("Escape", Other),
        "DELETE" | "DEL" => ("Delete", Other),
        "INSERT" | "INS" => ("Insert", Other),
        "HOME" => ("Home", Other),
        "END" => ("End", Other),
        "PAGEUP" | "PGUP" => ("PageUp", Other),
        "PAGEDOWN" | "PGDN" => ("PageDown", Other),
        "UP" | "ARROWUP" => ("Up", Other),
        "DOWN" | "ARROWDOWN" => ("Down", Other),
        "LEFT" | "ARROWLEFT" => ("Left", Other),
        "RIGHT" | "ARROWRIGHT" => ("Right", Other),
        "PRINTSCREEN" | "PRTSC" | "PRINT" => ("PrintScreen", Other),
        "PAUSE" | "PAUSEBREAK" => ("Pause", Other),
        "MINUS" | "-" => ("Minus", Typing),
        "EQUAL" | "=" => ("Equal", Typing),
        "COMMA" | "," => ("Comma", Typing),
        "PERIOD" | "." => ("Period", Typing),
        "SLASH" | "/" => ("Slash", Typing),
        "BACKSLASH" | "\\" => ("Backslash", Typing),
        "SEMICOLON" | ";" => ("Semicolon", Typing),
        "QUOTE" | "'" => ("Quote", Typing),
        "BACKQUOTE" | "`" => ("Backquote", Typing),
        "BRACKETLEFT" | "[" => ("BracketLeft", Typing),
        "BRACKETRIGHT" | "]" => ("BracketRight", Typing),
        "NUMPADADD" | "NUMADD" => ("NumpadAdd", Other),
        "NUMPADSUBTRACT" | "NUMSUBTRACT" => ("NumpadSubtract", Other),
        "NUMPADMULTIPLY" | "NUMMULTIPLY" => ("NumpadMultiply", Other),
        "NUMPADDIVIDE" | "NUMDIVIDE" => ("NumpadDivide", Other),
        "NUMPADDECIMAL" | "NUMDECIMAL" => ("NumpadDecimal", Other),
        "NUMPADENTER" | "NUMENTER" => ("NumpadEnter", Other),
        _ => return None,
    };
    Some((name.to_string(), class))
}

#[derive(Debug, Default, Clone, Copy)]
struct Mods {
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
}

fn modifier(token_upper: &str, m: &mut Mods) -> bool {
    match token_upper {
        "CTRL" | "CONTROL" | "CMDORCTRL" | "CMDORCONTROL" | "COMMANDORCONTROL" | "COMMANDORCTRL" => m.ctrl = true,
        "ALT" | "OPTION" | "ALTGR" => m.alt = true,
        "SHIFT" => m.shift = true,
        "WIN" | "WINDOWS" | "SUPER" | "META" | "CMD" | "COMMAND" => m.win = true,
        _ => return false,
    }
    true
}

/// Normaliza y valida un acelerador.
///
/// - `Ok(None)`: cadena vacía (atajo desactivado).
/// - `Ok(Some(c))`: forma canónica `Ctrl+Alt+Shift+Win+Tecla`.
pub fn normalize(input: &str) -> Result<Option<String>, AcceleratorError> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(None);
    }
    let mut mods = Mods::default();
    let mut key: Option<(String, KeyClass)> = None;
    for raw in input.split('+') {
        let token = raw.trim();
        if token.is_empty() {
            return Err(AcceleratorError::EmptyToken);
        }
        if modifier(&token.to_ascii_uppercase(), &mut mods) {
            continue;
        }
        let Some(k) = canonical_key(token) else {
            return Err(AcceleratorError::UnknownKey {
                token: token.to_string(),
            });
        };
        if let Some((first, _)) = &key {
            return Err(AcceleratorError::MultipleKeys {
                first: first.clone(),
                second: k.0,
            });
        }
        key = Some(k);
    }
    let Some((key, class)) = key else {
        return Err(AcceleratorError::MissingKey);
    };
    if !(mods.ctrl || mods.alt || mods.shift || mods.win) {
        return Err(AcceleratorError::MissingModifier);
    }
    if mods.shift && !(mods.ctrl || mods.alt || mods.win) && class == KeyClass::Typing {
        return Err(AcceleratorError::ShiftOnly);
    }
    if (mods.ctrl && mods.alt && !mods.win && key == "Delete") || (mods.win && !mods.ctrl && !mods.alt && key == "L") {
        return Err(AcceleratorError::Reserved);
    }
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if mods.ctrl {
        parts.push("Ctrl");
    }
    if mods.alt {
        parts.push("Alt");
    }
    if mods.shift {
        parts.push("Shift");
    }
    if mods.win {
        parts.push("Super");
    }
    parts.push(&key);
    Ok(Some(parts.join("+")))
}

/// Convierte una forma canónica en [`Shortcut`] del plugin.
pub fn to_shortcut(canonical: &str) -> Result<Shortcut, AcceleratorError> {
    Shortcut::from_str(canonical).map_err(|_| AcceleratorError::UnknownKey {
        token: canonical.to_string(),
    })
}

/// Normaliza y convierte en un paso.
pub fn parse(input: &str) -> Result<Option<(String, Shortcut)>, AcceleratorError> {
    match normalize(input)? {
        None => Ok(None),
        Some(c) => {
            let s = to_shortcut(&c)?;
            Ok(Some((c, s)))
        }
    }
}

/// Error de aplicación de atajos devuelto a la UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HotkeyError {
    #[error("atajo inválido para {action} ({accelerator}): {error}")]
    Invalid {
        action: HotkeyAction,
        accelerator: String,
        error: AcceleratorError,
    },
    #[error("{action} y {other} usan el mismo atajo {accelerator}")]
    Duplicate {
        action: HotkeyAction,
        other: HotkeyAction,
        accelerator: String,
    },
    #[error("no se pudo registrar {accelerator} para {action}: {message}")]
    Conflict {
        action: HotkeyAction,
        accelerator: String,
        message: String,
    },
}

/// Fallo no fatal (arranque o atajo sin cambios que no se pudo volver a registrar).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyFailure {
    pub action: HotkeyAction,
    pub accelerator: String,
    pub message: String,
}

/// Operaciones de registro en el sistema (plugin global-shortcut o un mock en pruebas).
pub trait Registrar {
    fn register(&mut self, shortcut: Shortcut) -> Result<(), String>;
    fn unregister(&mut self, shortcut: Shortcut) -> Result<(), String>;
}

#[derive(Debug, Clone)]
struct Binding {
    canonical: String,
    shortcut: Shortcut,
    registered: bool,
}

/// Estado de los atajos de la app.
#[derive(Debug, Default)]
pub struct HotkeyManager {
    bindings: HashMap<HotkeyAction, Binding>,
    suspended: bool,
}

type Desired = Vec<(HotkeyAction, String, Shortcut)>;

fn parse_all(desired: &Hotkeys) -> Result<Desired, HotkeyError> {
    let mut out: Desired = Vec::new();
    for action in HotkeyAction::ALL {
        let raw = action.get(desired);
        match parse(raw) {
            Ok(None) => {}
            Ok(Some((canonical, shortcut))) => {
                if let Some((other, _, _)) = out.iter().find(|(_, _, s)| s.id() == shortcut.id()) {
                    return Err(HotkeyError::Duplicate {
                        action,
                        other: *other,
                        accelerator: canonical,
                    });
                }
                out.push((action, canonical, shortcut));
            }
            Err(error) => {
                return Err(HotkeyError::Invalid {
                    action,
                    accelerator: raw.to_string(),
                    error,
                });
            }
        }
    }
    Ok(out)
}

impl HotkeyManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Acción asociada a un atajo pulsado.
    pub fn action_for(&self, shortcut: &Shortcut) -> Option<HotkeyAction> {
        self.bindings
            .iter()
            .find(|(_, b)| b.registered && b.shortcut.id() == shortcut.id())
            .map(|(a, _)| *a)
    }

    pub fn is_suspended(&self) -> bool {
        self.suspended
    }

    /// Estado actual por acción: `(acelerador canónico, registrado)`.
    pub fn status(&self) -> Vec<(HotkeyAction, String, bool)> {
        let mut v: Vec<_> = self
            .bindings
            .iter()
            .map(|(a, b)| (*a, b.canonical.clone(), b.registered))
            .collect();
        v.sort_by_key(|(a, _, _)| *a);
        v
    }

    /// Registro inicial (arranque): cada atajo por separado; los fallos se informan pero no abortan.
    pub fn register_initial(&mut self, reg: &mut dyn Registrar, desired: &Hotkeys) -> Vec<HotkeyFailure> {
        let mut failures = Vec::new();
        let mut seen: HashSet<u32> = HashSet::new();
        for action in HotkeyAction::ALL {
            let raw = action.get(desired);
            let (canonical, shortcut) = match parse(raw) {
                Ok(None) => continue,
                Ok(Some(p)) => p,
                Err(e) => {
                    failures.push(HotkeyFailure {
                        action,
                        accelerator: raw.to_string(),
                        message: e.to_string(),
                    });
                    continue;
                }
            };
            if !seen.insert(shortcut.id()) {
                failures.push(HotkeyFailure {
                    action,
                    accelerator: canonical,
                    message: "atajo duplicado".into(),
                });
                continue;
            }
            let registered = match reg.register(shortcut) {
                Ok(()) => true,
                Err(message) => {
                    failures.push(HotkeyFailure {
                        action,
                        accelerator: canonical.clone(),
                        message,
                    });
                    false
                }
            };
            self.bindings.insert(
                action,
                Binding {
                    canonical,
                    shortcut,
                    registered,
                },
            );
        }
        failures
    }

    /// Aplica un conjunto nuevo de atajos.
    ///
    /// - Las acciones cuyo acelerador cambió respecto a `previous` son **estrictas**: si su registro
    ///   falla se deshace todo lo registrado en esta llamada y se devuelve [`HotkeyError::Conflict`].
    /// - Las acciones sin cambios que no estaban registradas (p. ej. fallaron al arrancar) se
    ///   reintentan; si vuelven a fallar se devuelven como avisos.
    /// - El atajo nuevo se registra antes de soltar el anterior.
    pub fn apply(
        &mut self,
        reg: &mut dyn Registrar,
        desired: &Hotkeys,
        previous: &Hotkeys,
    ) -> Result<Vec<HotkeyFailure>, HotkeyError> {
        let parsed = parse_all(desired)?;
        if self.suspended {
            // Se registrarán al reanudar.
            self.bindings = parsed
                .into_iter()
                .map(|(a, canonical, shortcut)| {
                    (
                        a,
                        Binding {
                            canonical,
                            shortcut,
                            registered: false,
                        },
                    )
                })
                .collect();
            return Ok(Vec::new());
        }
        let registered_now: HashSet<u32> = self
            .bindings
            .values()
            .filter(|b| b.registered)
            .map(|b| b.shortcut.id())
            .collect();

        let mut added: Vec<Shortcut> = Vec::new();
        let mut warnings = Vec::new();
        let mut new_bindings = HashMap::new();
        for (action, canonical, shortcut) in parsed {
            let mut registered = true;
            if !registered_now.contains(&shortcut.id()) {
                if let Err(message) = reg.register(shortcut) {
                    let strict = normalize(action.get(previous)).ok().flatten().as_deref() != Some(canonical.as_str());
                    if strict {
                        for s in added.drain(..).rev() {
                            if let Err(e) = reg.unregister(s) {
                                tracing::warn!(error = %e, "rollback: no se pudo liberar un atajo");
                            }
                        }
                        return Err(HotkeyError::Conflict {
                            action,
                            accelerator: canonical,
                            message,
                        });
                    }
                    warnings.push(HotkeyFailure {
                        action,
                        accelerator: canonical.clone(),
                        message,
                    });
                    registered = false;
                } else {
                    added.push(shortcut);
                }
            }
            new_bindings.insert(
                action,
                Binding {
                    canonical,
                    shortcut,
                    registered,
                },
            );
        }
        let keep: HashSet<u32> = new_bindings
            .values()
            .filter(|b| b.registered)
            .map(|b| b.shortcut.id())
            .collect();
        for b in self
            .bindings
            .values()
            .filter(|b| b.registered && !keep.contains(&b.shortcut.id()))
        {
            if let Err(e) = reg.unregister(b.shortcut) {
                tracing::warn!(accelerator = %b.canonical, error = %e, "no se pudo liberar el atajo anterior");
            }
        }
        self.bindings = new_bindings;
        Ok(warnings)
    }

    /// Libera todos los atajos (mientras la UI captura una combinación nueva).
    pub fn suspend(&mut self, reg: &mut dyn Registrar) {
        if self.suspended {
            return;
        }
        for b in self.bindings.values_mut().filter(|b| b.registered) {
            if let Err(e) = reg.unregister(b.shortcut) {
                tracing::warn!(accelerator = %b.canonical, error = %e, "no se pudo suspender el atajo");
            }
            b.registered = false;
        }
        self.suspended = true;
    }

    /// Vuelve a registrar los atajos tras [`suspend`](Self::suspend).
    pub fn resume(&mut self, reg: &mut dyn Registrar) -> Vec<HotkeyFailure> {
        if !self.suspended {
            return Vec::new();
        }
        self.suspended = false;
        let mut failures = Vec::new();
        let mut actions: Vec<_> = self.bindings.keys().copied().collect();
        actions.sort();
        for action in actions {
            let b = self.bindings.get_mut(&action).expect("acción existente");
            match reg.register(b.shortcut) {
                Ok(()) => b.registered = true,
                Err(message) => failures.push(HotkeyFailure {
                    action,
                    accelerator: b.canonical.clone(),
                    message,
                }),
            }
        }
        failures
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> Result<Option<String>, AcceleratorError> {
        normalize(s)
    }

    #[test]
    fn normalizes_names_and_order() {
        assert_eq!(n("ctrl+alt+n").unwrap().as_deref(), Some("Ctrl+Alt+N"));
        assert_eq!(n(" Alt + Control + KeyN ").unwrap().as_deref(), Some("Ctrl+Alt+N"));
        assert_eq!(n("Shift+Alt+Ctrl+t").unwrap().as_deref(), Some("Ctrl+Alt+Shift+T"));
        assert_eq!(n("CmdOrCtrl+Option+Digit5").unwrap().as_deref(), Some("Ctrl+Alt+5"));
        assert_eq!(n("win+shift+s").unwrap().as_deref(), Some("Shift+Super+S"));
        assert_eq!(n("ctrl+alt+arrowup").unwrap().as_deref(), Some("Ctrl+Alt+Up"));
        assert_eq!(n("ctrl+ctrl+alt+esc").unwrap().as_deref(), Some("Ctrl+Alt+Escape"));
        assert_eq!(n("alt+num7").unwrap().as_deref(), Some("Alt+Numpad7"));
        assert_eq!(n("ctrl+F24").unwrap().as_deref(), Some("Ctrl+F24"));
        assert_eq!(n("control+alt+keyc").unwrap().as_deref(), Some("Ctrl+Alt+C"));
    }

    #[test]
    fn empty_means_disabled() {
        assert_eq!(n("").unwrap(), None);
        assert_eq!(n("   ").unwrap(), None);
    }

    #[test]
    fn rejects_invalid_combos() {
        assert_eq!(n("N"), Err(AcceleratorError::MissingModifier));
        assert_eq!(n("F5"), Err(AcceleratorError::MissingModifier));
        assert_eq!(n("Shift+A"), Err(AcceleratorError::ShiftOnly));
        assert_eq!(n("Ctrl+Alt"), Err(AcceleratorError::MissingKey));
        assert_eq!(n("Ctrl++N"), Err(AcceleratorError::EmptyToken));
        assert_eq!(
            n("Ctrl+Alt+N+M"),
            Err(AcceleratorError::MultipleKeys {
                first: "N".into(),
                second: "M".into()
            })
        );
        assert_eq!(
            n("Ctrl+Hyper"),
            Err(AcceleratorError::UnknownKey { token: "Hyper".into() })
        );
        assert_eq!(n("Ctrl+F25"), Err(AcceleratorError::UnknownKey { token: "F25".into() }));
        assert_eq!(n("Ctrl+Alt+Del"), Err(AcceleratorError::Reserved));
        assert_eq!(n("Win+L"), Err(AcceleratorError::Reserved));
    }

    #[test]
    fn shift_with_non_typing_key_is_allowed() {
        assert_eq!(n("Shift+F3").unwrap().as_deref(), Some("Shift+F3"));
    }

    #[test]
    fn canonical_forms_parse_into_shortcuts() {
        for s in [
            "Ctrl+Alt+N",
            "Ctrl+Alt+Shift+T",
            "Shift+Super+S",
            "Ctrl+Alt+Up",
            "Alt+Numpad7",
            "Ctrl+Alt+Space",
            "Ctrl+Alt+Escape",
        ] {
            let c = n(s).unwrap().unwrap();
            to_shortcut(&c).unwrap_or_else(|_| panic!("{c} debe convertirse en Shortcut"));
        }
        // Las variantes equivalentes producen el mismo id.
        let a = parse("ctrl+alt+n").unwrap().unwrap().1;
        let b = parse("Alt+Control+KeyN").unwrap().unwrap().1;
        assert_eq!(a.id(), b.id());
    }

    #[test]
    fn default_hotkeys_are_valid() {
        let h = Hotkeys::default();
        for a in HotkeyAction::ALL {
            assert!(parse(a.get(&h)).unwrap().is_some(), "{a}");
        }
    }

    /// Registrador simulado: falla con los atajos de `busy` (otra app los tiene).
    #[derive(Default)]
    struct Mock {
        busy: HashSet<u32>,
        active: HashSet<u32>,
        log: Vec<String>,
    }

    impl Mock {
        fn busy(accels: &[&str]) -> Self {
            Self {
                busy: accels.iter().map(|a| parse(a).unwrap().unwrap().1.id()).collect(),
                ..Default::default()
            }
        }
        fn has(&self, accel: &str) -> bool {
            self.active.contains(&parse(accel).unwrap().unwrap().1.id())
        }
    }

    impl Registrar for Mock {
        fn register(&mut self, s: Shortcut) -> Result<(), String> {
            if self.busy.contains(&s.id()) || !self.active.insert(s.id()) {
                self.log.push(format!("register-fail {}", s.id()));
                return Err("en uso".into());
            }
            self.log.push(format!("register {}", s.id()));
            Ok(())
        }
        fn unregister(&mut self, s: Shortcut) -> Result<(), String> {
            self.log.push(format!("unregister {}", s.id()));
            if self.active.remove(&s.id()) {
                Ok(())
            } else {
                Err("no registrado".into())
            }
        }
    }

    fn hk(c: &str, ts: &str, t: &str, o: &str) -> Hotkeys {
        Hotkeys {
            clipnotes: c.into(),
            translate_selection: ts.into(),
            translator: t.into(),
            screen_ocr: o.into(),
            converter: Hotkeys::default().converter,
            heel: Hotkeys::default().heel,
            etc: Hotkeys::default().etc,
        }
    }

    #[test]
    fn converter_default_is_ctrl_alt_c_and_is_registered() {
        assert_eq!(Hotkeys::default().converter, "Ctrl+Alt+C");
        let mut reg = Mock::default();
        let mut m = HotkeyManager::new();
        m.register_initial(&mut reg, &Hotkeys::default());
        assert!(reg.has("Ctrl+Alt+C"));
        assert_eq!(
            m.action_for(&parse("ctrl+alt+c").unwrap().unwrap().1),
            Some(HotkeyAction::Converter)
        );
        assert_eq!(
            reg.active.len(),
            7,
            "cinco de siempre más escora (Ctrl+Alt+H) y ETC (Ctrl+Alt+E)"
        );
    }

    #[test]
    fn converter_conflict_rolls_back_a_change_made_in_the_same_save() {
        let mut reg = Mock::busy(&["Ctrl+Alt+K"]);
        let mut m = HotkeyManager::new();
        let old = Hotkeys::default();
        m.register_initial(&mut reg, &old);
        // ClipNotes pasa a M (ok) y el convertidor a K (ocupado por otra app) → todo se revierte.
        let mut new = old.clone();
        new.clipnotes = "Ctrl+Alt+M".into();
        new.converter = "Ctrl+Alt+K".into();
        let err = m.apply(&mut reg, &new, &old).unwrap_err();
        assert_eq!(
            err,
            HotkeyError::Conflict {
                action: HotkeyAction::Converter,
                accelerator: "Ctrl+Alt+K".into(),
                message: "en uso".into()
            }
        );
        assert!(!reg.has("Ctrl+Alt+M"));
        assert!(reg.has("Ctrl+Alt+N") && reg.has("Ctrl+Alt+C"));
        assert_eq!(
            m.action_for(&parse("Ctrl+Alt+C").unwrap().unwrap().1),
            Some(HotkeyAction::Converter)
        );
    }

    #[test]
    fn busy_converter_shortcut_is_reported_at_startup_only() {
        let mut reg = Mock::busy(&["Ctrl+Alt+C"]);
        let mut m = HotkeyManager::new();
        let fails = m.register_initial(&mut reg, &Hotkeys::default());
        assert_eq!(fails.len(), 1);
        assert_eq!(fails[0].action, HotkeyAction::Converter);
        assert_eq!(fails[0].accelerator, "Ctrl+Alt+C");
        assert!(reg.has("Ctrl+Alt+N"));
    }

    #[test]
    fn converter_duplicate_of_another_action_is_rejected() {
        let mut reg = Mock::default();
        let mut m = HotkeyManager::new();
        let old = Hotkeys::default();
        m.register_initial(&mut reg, &old);
        let mut new = old.clone();
        new.converter = "ctrl+alt+n".into();
        assert_eq!(
            m.apply(&mut reg, &new, &old),
            Err(HotkeyError::Duplicate {
                action: HotkeyAction::Converter,
                other: HotkeyAction::ClipNotes,
                accelerator: "Ctrl+Alt+N".into(),
            })
        );
    }

    #[test]
    fn initial_registration_reports_failures_without_aborting() {
        let mut reg = Mock::busy(&["Ctrl+Alt+T"]);
        let mut m = HotkeyManager::new();
        let fails = m.register_initial(&mut reg, &Hotkeys::default());
        assert_eq!(fails.len(), 1);
        assert_eq!(fails[0].action, HotkeyAction::TranslateSelection);
        assert!(reg.has("Ctrl+Alt+N") && reg.has("Ctrl+Alt+Shift+T") && reg.has("Ctrl+Alt+O"));
        assert_eq!(
            m.action_for(&parse("ctrl+alt+n").unwrap().unwrap().1),
            Some(HotkeyAction::ClipNotes)
        );
        assert_eq!(m.action_for(&parse("ctrl+alt+t").unwrap().unwrap().1), None);
    }

    #[test]
    fn change_registers_new_before_releasing_old() {
        let mut reg = Mock::default();
        let mut m = HotkeyManager::new();
        let old = Hotkeys::default();
        m.register_initial(&mut reg, &old);
        reg.log.clear();
        let new = hk("Ctrl+Alt+M", &old.translate_selection, &old.translator, &old.screen_ocr);
        assert!(m.apply(&mut reg, &new, &old).unwrap().is_empty());
        let id_new = parse("Ctrl+Alt+M").unwrap().unwrap().1.id();
        let id_old = parse("Ctrl+Alt+N").unwrap().unwrap().1.id();
        assert_eq!(
            reg.log,
            vec![format!("register {id_new}"), format!("unregister {id_old}")]
        );
        assert!(reg.has("Ctrl+Alt+M") && !reg.has("Ctrl+Alt+N"));
    }

    #[test]
    fn conflict_rolls_back_everything() {
        let mut reg = Mock::busy(&["Ctrl+Alt+P"]);
        let mut m = HotkeyManager::new();
        let old = Hotkeys::default();
        m.register_initial(&mut reg, &old);
        // ClipNotes cambia a M (ok), ScreenOcr a P (ocupado) → todo se revierte.
        let new = hk("Ctrl+Alt+M", &old.translate_selection, &old.translator, "Ctrl+Alt+P");
        let err = m.apply(&mut reg, &new, &old).unwrap_err();
        assert_eq!(
            err,
            HotkeyError::Conflict {
                action: HotkeyAction::ScreenOcr,
                accelerator: "Ctrl+Alt+P".into(),
                message: "en uso".into()
            }
        );
        assert!(!reg.has("Ctrl+Alt+M"), "el registro nuevo se deshizo");
        assert!(
            reg.has("Ctrl+Alt+N") && reg.has("Ctrl+Alt+O"),
            "los anteriores siguen activos"
        );
        assert_eq!(
            m.action_for(&parse("Ctrl+Alt+N").unwrap().unwrap().1),
            Some(HotkeyAction::ClipNotes)
        );
    }

    #[test]
    fn invalid_and_duplicate_are_rejected_before_touching_the_system() {
        let mut reg = Mock::default();
        let mut m = HotkeyManager::new();
        let old = Hotkeys::default();
        m.register_initial(&mut reg, &old);
        reg.log.clear();
        let dup = hk("Ctrl+Alt+O", &old.translate_selection, &old.translator, &old.screen_ocr);
        assert!(matches!(
            m.apply(&mut reg, &dup, &old),
            Err(HotkeyError::Duplicate { .. })
        ));
        let bad = hk("N", &old.translate_selection, &old.translator, &old.screen_ocr);
        assert!(matches!(
            m.apply(&mut reg, &bad, &old),
            Err(HotkeyError::Invalid {
                action: HotkeyAction::ClipNotes,
                error: AcceleratorError::MissingModifier,
                ..
            })
        ));
        assert!(reg.log.is_empty());
    }

    #[test]
    fn swapping_two_actions_keeps_both_registered() {
        let mut reg = Mock::default();
        let mut m = HotkeyManager::new();
        let old = Hotkeys::default();
        m.register_initial(&mut reg, &old);
        let new = hk(
            &old.screen_ocr,
            &old.translate_selection,
            &old.translator,
            &old.clipnotes,
        );
        m.apply(&mut reg, &new, &old).unwrap();
        assert!(reg.has("Ctrl+Alt+N") && reg.has("Ctrl+Alt+O"));
        assert_eq!(
            m.action_for(&parse("Ctrl+Alt+O").unwrap().unwrap().1),
            Some(HotkeyAction::ClipNotes)
        );
    }

    #[test]
    fn unchanged_but_unavailable_hotkey_is_only_a_warning() {
        let mut reg = Mock::busy(&["Ctrl+Alt+T"]);
        let mut m = HotkeyManager::new();
        let old = Hotkeys::default();
        m.register_initial(&mut reg, &old);
        // Se guarda otra cosa (mismos atajos): no debe bloquear el guardado.
        let warnings = m.apply(&mut reg, &old, &old).unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].action, HotkeyAction::TranslateSelection);
    }

    #[test]
    fn disabling_releases_the_shortcut() {
        let mut reg = Mock::default();
        let mut m = HotkeyManager::new();
        let old = Hotkeys::default();
        m.register_initial(&mut reg, &old);
        let new = hk("", &old.translate_selection, &old.translator, &old.screen_ocr);
        m.apply(&mut reg, &new, &old).unwrap();
        assert!(!reg.has("Ctrl+Alt+N"));
    }

    #[test]
    fn suspend_and_resume() {
        let mut reg = Mock::default();
        let mut m = HotkeyManager::new();
        let old = Hotkeys::default();
        m.register_initial(&mut reg, &old);
        m.suspend(&mut reg);
        assert!(reg.active.is_empty());
        // Guardar durante la suspensión no toca el sistema.
        let new = hk("Ctrl+Alt+M", &old.translate_selection, &old.translator, &old.screen_ocr);
        m.apply(&mut reg, &new, &old).unwrap();
        assert!(reg.active.is_empty());
        assert!(m.resume(&mut reg).is_empty());
        assert!(reg.has("Ctrl+Alt+M") && !reg.has("Ctrl+Alt+N"));
        assert_eq!(reg.active.len(), 7);
    }
}
