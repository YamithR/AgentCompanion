// Helpers compartidos por la escora y la calculadora ETC: formato de números y fechas en el idioma de la UI,
// y textos de los errores de `ac_marine::MarineError`. El cálculo no vive aquí: lo hace el backend.
import { i18n, t, type MessageKey } from './i18n.svelte';
import type { MarineError } from './api';

const LOCALE = { es: 'es-CO', en: 'en-US' } as const;
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** Número con `decimals` decimales fijos y sin separador de miles; el signo menos se muestra como «−». */
export function fixed(n: number, decimals: number): string {
  return n
    .toLocaleString(LOCALE[i18n.lang], {
      minimumFractionDigits: decimals,
      maximumFractionDigits: decimals,
      useGrouping: false,
    })
    .replace('-', '−');
}

/** Fecha y hora locales con el formato de la calculadora: `HH:MM / dd-Mon-yyyy` (mes en inglés). */
export function formatEpoch(seconds: number): string {
  const p = epochParts(seconds);
  return `${p.time} / ${p.date}-${p.year}`;
}

/** Hora (`HH:MM`), día-mes (`dd-Mon`) y año por separado, para la cronología de la ETC. */
export function epochParts(seconds: number): { time: string; date: string; year: number } {
  const d = new Date(seconds * 1000);
  const hh = String(d.getHours()).padStart(2, '0');
  const mi = String(d.getMinutes()).padStart(2, '0');
  const dd = String(d.getDate()).padStart(2, '0');
  return { time: `${hh}:${mi}`, date: `${dd}-${MONTHS[d.getMonth()]}`, year: d.getFullYear() };
}

/** Copia texto al portapapeles (la ventana tiene el foco porque el usuario pulsó el botón). */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** Mensaje para un error de cálculo. Los que tienen campo se muestran junto a ese campo (ver `fieldOf`). */
export function marineErrorText(e: MarineError | string | null | undefined): string {
  if (!e || typeof e === 'string') return t('marine.err.generic');
  switch (e.code) {
    case 'intermediatePassed':
      return t('marine.err.intermediatePassed', {
        cargo: fixed(e.cargoBeforeIntermediate, 2),
        loaded: fixed(e.loadedCargo, 2),
      });
    case 'invalidParam':
      return t('marine.err.invalidParam', { name: e.name });
    default:
      return t(`marine.err.${e.code}` as MessageKey);
  }
}

/** Campo al que pertenece un error de validación, si lo tiene (`null` = error general). Seguro con cualquier valor
 *  que llegue del IPC (cadenas, nulos…): solo los objetos con `field` lo tienen. */
export function fieldOf(e: unknown): string | null {
  return typeof e === 'object' && e !== null && 'field' in e ? String((e as { field: unknown }).field) : null;
}
