// Convierte un KeyboardEvent en un acelerador legible (`Ctrl+Alt+N`). La validación definitiva la
// hace Rust (`validate_hotkey`), que además normaliza el orden y los nombres.

const MODIFIER_CODES = new Set([
  'ControlLeft', 'ControlRight', 'AltLeft', 'AltRight', 'ShiftLeft', 'ShiftRight', 'MetaLeft', 'MetaRight', 'OSLeft', 'OSRight',
]);

const NAMED: Record<string, string> = {
  Space: 'Space', Enter: 'Enter', Tab: 'Tab', Backspace: 'Backspace', Escape: 'Escape', Delete: 'Delete',
  Insert: 'Insert', Home: 'Home', End: 'End', PageUp: 'PageUp', PageDown: 'PageDown',
  ArrowUp: 'Up', ArrowDown: 'Down', ArrowLeft: 'Left', ArrowRight: 'Right',
  PrintScreen: 'PrintScreen', Pause: 'Pause', Minus: 'Minus', Equal: 'Equal', Comma: 'Comma', Period: 'Period',
  Slash: 'Slash', Backslash: 'Backslash', Semicolon: 'Semicolon', Quote: 'Quote', Backquote: 'Backquote',
  BracketLeft: 'BracketLeft', BracketRight: 'BracketRight', NumpadAdd: 'NumpadAdd', NumpadSubtract: 'NumpadSubtract',
  NumpadMultiply: 'NumpadMultiply', NumpadDivide: 'NumpadDivide', NumpadDecimal: 'NumpadDecimal', NumpadEnter: 'NumpadEnter',
};

export function isModifierOnly(e: KeyboardEvent): boolean {
  return MODIFIER_CODES.has(e.code);
}

function keyName(code: string): string | null {
  let m = /^Key([A-Z])$/.exec(code);
  if (m) return m[1];
  m = /^Digit([0-9])$/.exec(code);
  if (m) return m[1];
  m = /^(F[0-9]{1,2})$/.exec(code);
  if (m) return m[1];
  m = /^Numpad([0-9])$/.exec(code);
  if (m) return `Numpad${m[1]}`;
  return NAMED[code] ?? null;
}

/** Acelerador del evento, o `null` si solo se pulsaron modificadores o la tecla no se admite. */
export function acceleratorFromEvent(e: KeyboardEvent): string | null {
  if (isModifierOnly(e)) return null;
  const key = keyName(e.code);
  if (!key) return null;
  const parts: string[] = [];
  if (e.ctrlKey) parts.push('Ctrl');
  if (e.altKey) parts.push('Alt');
  if (e.shiftKey) parts.push('Shift');
  if (e.metaKey) parts.push('Super');
  parts.push(key);
  return parts.join('+');
}

/** Texto para mostrar: `Super` se presenta como `Win`. */
export function displayAccelerator(accel: string): string {
  return accel.split('+').map((p) => (p === 'Super' ? 'Win' : p)).join(' + ');
}
