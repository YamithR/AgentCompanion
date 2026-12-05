// Utilidades puras de la ventana de ClipNotes (resaltado de coincidencias, rutas relativas).

export interface Segment {
  text: string;
  hit: boolean;
}

/** Pliega un carácter igual que `ac_clipnotes::text::fold`: sin diacríticos y en minúsculas. */
function foldChar(ch: string): string {
  return ch.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
}

export function fold(s: string): string {
  let out = '';
  for (const ch of s) out += foldChar(ch);
  return out;
}

/**
 * Divide `text` en tramos resaltando cada aparición de `query`, sin distinguir mayúsculas ni
 * diacríticos («cafe» resalta «Café»).
 */
export function highlight(text: string, query: string): Segment[] {
  const q = fold(query.trim());
  if (!q) return [{ text, hit: false }];
  const chars = [...text];
  let folded = '';
  // Para cada unidad UTF-16 de `folded`, índice del carácter original.
  const origin: number[] = [];
  chars.forEach((c, i) => {
    const f = foldChar(c);
    for (let k = 0; k < f.length; k++) origin.push(i);
    folded += f;
  });
  const marked = new Array<boolean>(chars.length).fill(false);
  let from = 0;
  for (;;) {
    const at = folded.indexOf(q, from);
    if (at < 0) break;
    const first = origin[at];
    const last = origin[at + q.length - 1];
    for (let i = first; i <= last; i++) marked[i] = true;
    from = at + q.length;
  }
  const out: Segment[] = [];
  chars.forEach((c, i) => {
    const prev = out[out.length - 1];
    if (prev && prev.hit === marked[i]) prev.text += c;
    else out.push({ text: c, hit: marked[i] });
  });
  return out.length ? out : [{ text, hit: false }];
}

/** Carpeta que contiene `rel` (`a/b/c.txt` → `a/b`; `c.txt` → ``). */
export function parentRel(rel: string): string {
  const i = rel.lastIndexOf('/');
  return i < 0 ? '' : rel.slice(0, i);
}
