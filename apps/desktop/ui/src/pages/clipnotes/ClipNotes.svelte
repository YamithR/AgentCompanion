<script lang="ts">
  // Ventana de ClipNotes: lista compacta de notas de una carpeta raíz.
  // - Clic en una nota = copiar (con trim) y ocultar; clic en carpeta = entrar.
  // - La navegación nunca sale de la raíz: en la raíz «Subir» está deshabilitado (CN-2).
  // - La lista llega del backend solo con metadatos (CN-1); el contenido se lee al copiar,
  //   previsualizar, buscar o editar.
  import { onMount, tick } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import ContextMenu, { type MenuItem } from './ContextMenu.svelte';
  import Dialog from './Dialog.svelte';
  import Editor from './Editor.svelte';
  import {
    api,
    clipnotes,
    CLIPNOTES_SHOWN,
    isClipError,
    onSettingsChanged,
    type ClipNotesInfo,
    type Entry,
    type Listing,
    type SearchResult,
    type Settings,
  } from '../../lib/api';
  import { highlight, parentRel } from '../../lib/clipnotes';
  import { clipErrorText, t } from '../../lib/i18n.svelte';

  const SEARCH_DEBOUNCE_MS = 120;
  const LOADING_DELAY_MS = 150;
  const PREVIEW_DELAY_MS = 450;
  const PREVIEW_CHARS = 300;

  // `gen`: generación de la biblioteca al abrir el diálogo; si la raíz cambia entretanto, el
  // backend rechaza la operación (`libraryChanged`) en vez de aplicarla a otra carpeta.
  type DialogState =
    | { type: 'newNote'; dir: string; value: string; error: string; busy: boolean; gen?: number }
    | { type: 'newFolder'; dir: string; value: string; error: string; busy: boolean; gen?: number }
    | { type: 'rename'; entry: Entry; value: string; error: string; busy: boolean; gen?: number }
    /** Confirmación antes de reemplazar `target` (ruta relativa del archivo existente) con `newName`. */
    | {
        type: 'overwrite';
        entry: Entry;
        newName: string;
        target: string;
        error: string;
        busy: boolean;
        gen?: number;
      }
    | { type: 'delete'; entry: Entry; error: string; busy: boolean; gen?: number };

  interface EditingState {
    entry: Entry;
    content: string;
    version: string | null;
    lossy: boolean;
    gen?: number;
  }

  let info = $state<ClipNotesInfo | null>(null);
  let listing = $state<Listing | null>(null);
  let listError = $state('');
  let query = $state('');
  let searchResult = $state<SearchResult | null>(null);
  let searching = $state(false);
  let sel = $state(0);
  let toast = $state<{ text: string; error: boolean } | null>(null);
  let pending = $state(0);
  let showLoading = $state(false);
  let menu = $state<{ x: number; y: number; entry: Entry | null } | null>(null);
  let plusMenu = $state<{ x: number; y: number } | null>(null);
  let dialog = $state<DialogState | null>(null);
  let editing = $state<EditingState | null>(null);
  let preview = $state<{ rel: string; text: string; top: number; left: number; width: number } | null>(null);

  let searchEl = $state<HTMLInputElement | null>(null);
  let listEl = $state<HTMLDivElement | null>(null);

  // No reactivos.
  // Generación de búsqueda: el backend descarta las menores que la última vista durante toda la
  // vida del proceso, así que tras recargar la página no puede volver a empezar en 0.
  let generation = Date.now() * 1000;
  let listSeq = 0;
  let hoverRel: string | null = null;
  let refreshAfterModal = false;
  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  let toastTimer: ReturnType<typeof setTimeout> | undefined;
  let loadingTimer: ReturnType<typeof setTimeout> | undefined;
  let previewTimer: ReturnType<typeof setTimeout> | undefined;
  let previewCache = new Map<string, string>();
  let lastClipSettings = '';

  const searchMode = $derived(query.trim() !== '');
  const items = $derived<Entry[]>(
    searchMode ? (searchResult?.hits.map((h) => h.entry) ?? []) : (listing?.entries ?? []),
  );
  const atRoot = $derived(!listing || listing.parent === null);
  const modalOpen = $derived(dialog !== null || editing !== null);
  const currentDir = $derived(listing?.rel ?? '');
  const crumbs = $derived.by(() => {
    const all = listing?.breadcrumbs ?? [];
    if (all.length <= 4) return all.map((c) => ({ ...c, ellipsis: false }));
    return [
      { ...all[0], ellipsis: false },
      { name: '…', rel: all[all.length - 3].rel, ellipsis: true },
      ...all.slice(-2).map((c) => ({ ...c, ellipsis: false })),
    ];
  });

  // El backend no oculta la ventana al perder el foco mientras hay un diálogo o el editor abierto.
  $effect(() => {
    clipnotes.setModal(modalOpen).catch((e) => console.error('clipnotes_set_modal', e));
  });

  // Mantiene visible el elemento seleccionado.
  $effect(() => {
    const i = sel;
    const row = listEl?.querySelector<HTMLElement>(`[data-index="${i}"]`);
    row?.scrollIntoView({ block: 'nearest' });
  });

  function showToast(text: string, error = false) {
    clearTimeout(toastTimer);
    toast = { text, error };
    toastTimer = setTimeout(() => (toast = null), error ? 3500 : 1600);
  }

  /** Ejecuta `fn` mostrando el indicador de carga solo si tarda más de 150 ms. */
  async function withLoading<T>(fn: () => Promise<T>): Promise<T> {
    pending++;
    if (pending === 1) {
      clearTimeout(loadingTimer);
      loadingTimer = setTimeout(() => (showLoading = pending > 0), LOADING_DELAY_MS);
    }
    try {
      return await fn();
    } finally {
      pending--;
      if (pending === 0) {
        clearTimeout(loadingTimer);
        showLoading = false;
      }
    }
  }

  function clipKey(s: Settings): string {
    const c = s.clipnotes;
    return JSON.stringify([c.root, c.extensions, c.stripExtensions]);
  }

  async function refreshState(rel?: string, retry = false) {
    try {
      info = await clipnotes.state(retry);
    } catch (e) {
      listError = clipErrorText(e);
      return;
    }
    if (info.status === 'ready') {
      await loadListing(rel ?? info.lastRel);
    } else {
      listing = null;
      searchResult = null;
    }
  }

  async function loadListing(rel: string, selectRel?: string) {
    // Las respuestas pueden llegar desordenadas (carpeta lenta): solo vale la última petición.
    const seq = ++listSeq;
    previewCache.clear();
    preview = null;
    try {
      const l = await withLoading(() => clipnotes.list(rel));
      if (seq !== listSeq) return;
      listing = l;
      listError = '';
      const idx = selectRel ? l.entries.findIndex((e) => e.rel === selectRel) : -1;
      sel = idx >= 0 ? idx : 0;
    } catch (e) {
      if (seq !== listSeq) return;
      if (isClipError(e) && (e.kind === 'notFound' || e.kind === 'outsideRoot') && rel !== '') {
        // La carpeta desapareció: volver a la raíz.
        await loadListing('');
        return;
      }
      if (isClipError(e) && (e.kind === 'noLibrary' || e.kind === 'notFound')) {
        await refreshStateOnly(e);
        return;
      }
      listError = clipErrorText(e);
    }
  }

  /** La raíz no se pudo listar: relee el estado (el backend detecta la raíz desaparecida). */
  async function refreshStateOnly(cause: unknown) {
    const seq = listSeq;
    try {
      info = await clipnotes.state();
    } catch (e) {
      listError = clipErrorText(e);
    }
    if (seq !== listSeq) return;
    if (info?.status !== 'ready') {
      listing = null;
    } else {
      // Sigue «lista» pero no se puede listar: nunca dejar el listado anterior sin aviso.
      listing = null;
      listError = clipErrorText(cause);
    }
  }

  // --- Búsqueda (debounce 120 ms + generation id) ---

  function onQueryInput() {
    clearTimeout(searchTimer);
    const q = query;
    if (!q.trim()) {
      generation++;
      searchResult = null;
      searching = false;
      sel = 0;
      // Cancela una búsqueda en curso en el backend.
      clipnotes.search('', generation).catch(() => {});
      return;
    }
    searchTimer = setTimeout(() => runSearch(q), SEARCH_DEBOUNCE_MS);
  }

  async function runSearch(q: string) {
    const gen = ++generation;
    searching = true;
    previewCache.clear();
    try {
      const resp = await withLoading(() => clipnotes.search(q, gen));
      if (resp.stale || resp.generation !== generation) return; // respuesta obsoleta
      searchResult = resp.result;
      sel = 0;
      preview = null;
    } catch (e) {
      if (gen === generation) showToast(clipErrorText(e), true);
    } finally {
      if (gen === generation) searching = false;
    }
  }

  function clearSearch() {
    query = '';
    onQueryInput();
  }

  async function rerunSearchOrList(selectRel?: string) {
    if (searchMode) await runSearch(query);
    else await loadListing(currentDir, selectRel);
  }

  // --- Acciones ---

  async function enterFolder(rel: string) {
    if (searchMode) clearSearch();
    await loadListing(rel);
    searchEl?.focus();
  }

  async function goUp() {
    if (searchMode || !listing || listing.parent === null) return;
    const from = listing.rel;
    await loadListing(listing.parent, from);
  }

  async function copy(entry: Entry) {
    try {
      await clipnotes.copy(entry.rel);
      showToast(t('clipnotes.copied'));
    } catch (e) {
      showToast(clipErrorText(e), true);
    }
  }

  function activate(entry: Entry | undefined) {
    if (!entry) return;
    if (entry.kind === 'folder') enterFolder(entry.rel);
    else copy(entry);
  }

  async function edit(entry: Entry | undefined) {
    if (!entry || entry.kind !== 'note') return;
    menu = null;
    preview = null;
    const gen = info?.generation;
    try {
      const doc = await withLoading(() => clipnotes.openNote(entry.rel, gen));
      editing = { entry, content: doc.text, version: doc.version, lossy: doc.lossy, gen };
    } catch (e) {
      showToast(clipErrorText(e), true);
    }
  }

  async function closeEditor(saved: Entry | null) {
    const rel = editing?.entry.rel;
    editing = null;
    if (rel) previewCache.delete(rel);
    if (!(await flushModalRefresh()) && saved) await rerunSearchOrList(rel);
    await tick();
    searchEl?.focus();
  }

  /** La configuración de ClipNotes cambió con el editor o un diálogo abierto: refrescar ahora. */
  async function flushModalRefresh(): Promise<boolean> {
    if (!refreshAfterModal || editing || dialog) return false;
    refreshAfterModal = false;
    if (query) {
      query = '';
      generation++;
      searchResult = null;
      searching = false;
    }
    await refreshState('');
    return true;
  }

  function newNote() {
    menu = null;
    plusMenu = null;
    dialog = { type: 'newNote', dir: currentDir, value: '', error: '', busy: false, gen: info?.generation };
  }

  function newFolder() {
    menu = null;
    plusMenu = null;
    dialog = { type: 'newFolder', dir: currentDir, value: '', error: '', busy: false, gen: info?.generation };
  }

  function rename(entry: Entry | undefined) {
    if (!entry) return;
    menu = null;
    dialog = { type: 'rename', entry, value: entry.displayName, error: '', busy: false, gen: info?.generation };
  }

  function confirmDelete(entry: Entry | undefined) {
    if (!entry) return;
    menu = null;
    dialog = { type: 'delete', entry, error: '', busy: false, gen: info?.generation };
  }

  async function reveal(entry: Entry | null) {
    menu = null;
    try {
      await clipnotes.openInExplorer(entry?.rel ?? currentDir);
    } catch (e) {
      showToast(clipErrorText(e), true);
    }
  }

  async function submitDialog() {
    const d = dialog;
    if (!d || d.busy) return;
    d.busy = true;
    d.error = '';
    try {
      if (d.type === 'newNote') {
        const created = await clipnotes.createNote(d.dir, d.value.trim(), d.gen);
        dialog = null;
        if (searchMode) clearSearch();
        await loadListing(d.dir, created.rel);
        // Nota nueva: directamente al editor.
        const doc = await clipnotes.openNote(created.rel, d.gen);
        editing = { entry: created, content: doc.text, version: doc.version, lossy: doc.lossy, gen: d.gen };
      } else if (d.type === 'newFolder') {
        const created = await clipnotes.createFolder(d.dir, d.value.trim(), d.gen);
        dialog = null;
        if (searchMode) clearSearch();
        await loadListing(d.dir, created.rel);
        showToast(t('clipnotes.created'));
      } else if (d.type === 'rename' || d.type === 'overwrite') {
        const newName = d.type === 'overwrite' ? d.newName : d.value.trim();
        const renamed = await clipnotes.rename(d.entry.rel, newName, d.gen, d.type === 'overwrite');
        dialog = null;
        previewCache.delete(d.entry.rel);
        await rerunSearchOrList(renamed.rel);
        showToast(t('clipnotes.renamed'));
      } else {
        await clipnotes.remove(d.entry.rel, d.gen);
        dialog = null;
        previewCache.delete(d.entry.rel);
        const keep = Math.max(0, sel - 1);
        await rerunSearchOrList();
        sel = Math.min(keep, Math.max(0, items.length - 1));
        showToast(t('clipnotes.deleted'));
      }
    } catch (e) {
      // Destino ocupado al renombrar: antes de reemplazarlo se pide confirmación listando el archivo.
      if (d.type === 'rename' && dialog === d && isClipError(e) && e.kind === 'alreadyExists' && e.detail) {
        dialog = {
          type: 'overwrite',
          entry: d.entry,
          newName: d.value.trim(),
          target: e.detail,
          error: '',
          busy: false,
          gen: d.gen,
        };
        return;
      }
      if (dialog === d) {
        d.busy = false;
        d.error = clipErrorText(e);
      } else {
        showToast(clipErrorText(e), true);
      }
      return;
    }
    await flushModalRefresh();
    await tick();
    if (!editing) searchEl?.focus();
  }

  async function cancelDialog() {
    dialog = null;
    await flushModalRefresh();
    await tick();
    searchEl?.focus();
  }

  async function pickRoot() {
    try {
      const out = await clipnotes.pickRoot(t('clipnotes.pickTitle'));
      if (out) {
        info = out;
        await refreshState('');
      }
    } catch (e) {
      showToast(clipErrorText(e), true);
    }
  }

  // --- Menús ---

  function menuItems(entry: Entry | null): MenuItem[] {
    if (!entry) {
      return [
        { id: 'newNote', label: t('clipnotes.newNote') },
        { id: 'newFolder', label: t('clipnotes.newFolder') },
        { id: 'reveal', label: t('clipnotes.menu.reveal'), separator: true },
      ];
    }
    const note = entry.kind === 'note';
    return [
      note ? { id: 'copy', label: t('clipnotes.menu.copy') } : { id: 'open', label: t('clipnotes.menu.open') },
      ...(note ? [{ id: 'edit', label: t('clipnotes.menu.edit') }] : []),
      { id: 'rename', label: t('clipnotes.menu.rename') },
      { id: 'reveal', label: t('clipnotes.menu.reveal') },
      { id: 'delete', label: t('clipnotes.menu.delete'), danger: true, separator: true },
    ];
  }

  function onMenuPick(id: string) {
    const entry = menu?.entry ?? null;
    menu = null;
    switch (id) {
      case 'copy':
      case 'open':
        activate(entry ?? undefined);
        break;
      case 'edit':
        edit(entry ?? undefined);
        break;
      case 'rename':
        rename(entry ?? undefined);
        break;
      case 'reveal':
        reveal(entry);
        break;
      case 'delete':
        confirmDelete(entry ?? undefined);
        break;
      case 'newNote':
        newNote();
        break;
      case 'newFolder':
        newFolder();
        break;
    }
  }

  function onPlusPick(id: string) {
    plusMenu = null;
    if (id === 'newNote') newNote();
    else if (id === 'newFolder') newFolder();
  }

  function openRowMenu(e: MouseEvent, entry: Entry, index: number) {
    e.preventDefault();
    e.stopPropagation();
    sel = index;
    preview = null;
    menu = { x: e.clientX, y: e.clientY, entry };
  }

  function openBlankMenu(e: MouseEvent) {
    e.preventDefault();
    if (searchMode || info?.status !== 'ready') return;
    preview = null;
    menu = { x: e.clientX, y: e.clientY, entry: null };
  }

  function openPlus(e: MouseEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    plusMenu = { x: r.right - 190, y: r.bottom + 2 };
  }

  // --- Vista previa al pasar el ratón ---

  function onRowEnter(e: MouseEvent, entry: Entry) {
    clearTimeout(previewTimer);
    hoverRel = entry.rel;
    if (entry.kind !== 'note' || menu || dialog) return;
    const row = e.currentTarget as HTMLElement;
    previewTimer = setTimeout(async () => {
      let text = previewCache.get(entry.rel);
      if (text === undefined) {
        try {
          text = await clipnotes.read(entry.rel, PREVIEW_CHARS);
          text = text.trim() || t('clipnotes.preview.empty');
          if (text.length >= PREVIEW_CHARS) text += '…';
          previewCache.set(entry.rel, text);
        } catch (err) {
          // Los errores (a menudo transitorios) no se guardan en la caché.
          text = t('clipnotes.preview.error', { reason: clipErrorText(err) });
        }
      }
      // El ratón pudo salir de la fila mientras se leía (disco lento): no mostrar nada.
      if (hoverRel !== entry.rel || !row.isConnected || menu || dialog) return;
      const r = row.getBoundingClientRect();
      const below = r.bottom + 4;
      const fitsBelow = below + 140 < window.innerHeight;
      preview = {
        rel: entry.rel,
        text,
        left: 8,
        width: window.innerWidth - 16,
        top: fitsBelow ? below : Math.max(4, r.top - 144),
      };
    }, PREVIEW_DELAY_MS);
  }

  function onRowLeave() {
    clearTimeout(previewTimer);
    hoverRel = null;
    preview = null;
  }

  // --- Teclado ---

  function move(delta: number) {
    if (!items.length) return;
    sel = Math.max(0, Math.min(items.length - 1, sel + delta));
    preview = null;
  }

  function onkeydown(e: KeyboardEvent) {
    if (editing || dialog || menu || plusMenu) return; // cada uno gestiona su teclado
    if (info?.status !== 'ready') {
      if (e.key === 'Escape') api.closeCurrentWindow();
      return;
    }
    const inSearch = document.activeElement === searchEl;
    const searchEmpty = query === '';
    const ctrl = e.ctrlKey && !e.altKey;
    const key = e.key;
    const current = items[sel];

    if (key === 'ArrowDown') {
      e.preventDefault();
      move(1);
    } else if (key === 'ArrowUp') {
      e.preventDefault();
      move(-1);
    } else if (key === 'PageDown') {
      e.preventDefault();
      move(8);
    } else if (key === 'PageUp') {
      e.preventDefault();
      move(-8);
    } else if (key === 'Enter' && !e.isComposing) {
      e.preventDefault();
      activate(current);
    } else if (key === 'Escape') {
      e.preventDefault();
      if (query) clearSearch();
      else api.closeCurrentWindow();
    } else if (key === 'Backspace' && !e.altKey && !ctrl && (!inSearch || searchEmpty)) {
      e.preventDefault();
      goUp();
    } else if (key === 'ArrowLeft' && e.altKey) {
      e.preventDefault();
      goUp();
    } else if (key === 'F2') {
      e.preventDefault();
      rename(current);
    } else if (key === 'Delete' && (!inSearch || searchEmpty)) {
      e.preventDefault();
      confirmDelete(current);
    } else if (ctrl && key.toLowerCase() === 'e') {
      e.preventDefault();
      edit(current);
    } else if (ctrl && key.toLowerCase() === 'n') {
      e.preventDefault();
      if (e.shiftKey) newFolder();
      else newNote();
    } else if (ctrl && key.toLowerCase() === 'f') {
      e.preventDefault();
      searchEl?.focus();
      searchEl?.select();
    }
  }

  // --- Ciclo de vida ---

  async function onShown() {
    // Con el editor o un diálogo abiertos no se pierde el trabajo: solo se enfoca.
    if (editing || dialog) return;
    menu = null;
    plusMenu = null;
    preview = null;
    hoverRel = null;
    refreshAfterModal = false;
    if (query) {
      query = '';
      generation++;
      searchResult = null;
      searching = false;
    }
    await refreshState(); // vuelve a la última carpeta y refresca el listado
    await tick();
    searchEl?.focus();
  }

  onMount(() => {
    const unlisteners: Array<() => void> = [];
    let disposed = false;
    (async () => {
      try {
        lastClipSettings = clipKey(await api.getSettings());
      } catch (e) {
        console.error(e);
      }
      await refreshState();
      await tick();
      searchEl?.focus();
      const u1 = await listen(CLIPNOTES_SHOWN, () => onShown());
      const u2 = await onSettingsChanged((s) => {
        const k = clipKey(s);
        if (k === lastClipSettings) return; // p. ej. solo cambió el tamaño de la ventana
        lastClipSettings = k;
        // Con el editor o un diálogo abiertos se refresca al cerrarlos (sus operaciones llevan la
        // generación de la biblioteca y el backend las rechaza si la raíz cambió).
        if (editing || dialog) refreshAfterModal = true;
        else refreshState();
      });
      if (disposed) {
        u1();
        u2();
      } else {
        unlisteners.push(u1, u2);
      }
    })();
    return () => {
      disposed = true;
      unlisteners.forEach((u) => u());
      clearTimeout(searchTimer);
      clearTimeout(toastTimer);
      clearTimeout(loadingTimer);
      clearTimeout(previewTimer);
    };
  });

  function relDir(rel: string): string {
    const p = parentRel(rel);
    return p ? p : t('clipnotes.inRoot');
  }
</script>

<svelte:window {onkeydown} />

<div class="win">
  <header class="bar" data-tauri-drag-region>
    <span class="title" data-tauri-drag-region>ClipNotes</span>
    {#if info?.status === 'ready' && !editing}
      <button class="icon" title={t('clipnotes.new')} aria-label={t('clipnotes.new')} onclick={openPlus}>
        <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"
          ><path d="M6 1v10M1 6h10" stroke="currentColor" stroke-width="1.4" /></svg
        >
      </button>
    {/if}
    <button
      class="icon"
      title={t('clipnotes.openSettings')}
      aria-label={t('clipnotes.openSettings')}
      onclick={() => clipnotes.openSettings()}
    >
      <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true"
        ><path
          fill="currentColor"
          d="M12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7Zm0 1.5a2 2 0 1 1 0 4 2 2 0 0 1 0-4Zm-1.6-7.5h3.2l.5 2.6c.6.2 1.1.5 1.6.9l2.5-.9 1.6 2.8-2 1.7c.1.6.1 1.2 0 1.8l2 1.7-1.6 2.8-2.5-.9c-.5.4-1 .7-1.6.9l-.5 2.6h-3.2l-.5-2.6c-.6-.2-1.1-.5-1.6-.9l-2.5.9-1.6-2.8 2-1.7a5.6 5.6 0 0 1 0-1.8l-2-1.7 1.6-2.8 2.5.9c.5-.4 1-.7 1.6-.9l.5-2.6Zm1.2 1.5-.4 2.2-.8.3c-.5.2-1 .5-1.4.8l-.7.5-2.1-.8-.5.8 1.7 1.4-.1.8a4 4 0 0 0 0 1.6l.1.8-1.7 1.4.5.8 2.1-.8.7.5c.4.3.9.6 1.4.8l.8.3.4 2.2h.8l.4-2.2.8-.3c.5-.2 1-.5 1.4-.8l.7-.5 2.1.8.5-.8-1.7-1.4.1-.8a4 4 0 0 0 0-1.6l-.1-.8 1.7-1.4-.5-.8-2.1.8-.7-.5c-.4-.3-.9-.6-1.4-.8l-.8-.3-.4-2.2h-.8Z"
        /></svg
      >
    </button>
    <button
      class="icon close"
      title={t('common.close')}
      aria-label={t('common.close')}
      onclick={() => api.closeCurrentWindow()}
    >
      <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"
        ><path d="M1 1 9 9M9 1 1 9" stroke="currentColor" stroke-width="1.2" /></svg
      >
    </button>
  </header>

  {#if editing}
    <div class="body">
      {#key editing.entry.rel}
        <Editor
          entry={editing.entry}
          initial={editing.content}
          version={editing.version}
          lossy={editing.lossy}
          libGen={editing.gen}
          onclose={closeEditor}
        />
      {/key}
    </div>
  {:else if !info}
    <div class="center faint">{showLoading ? t('clipnotes.loading') : ''}</div>
  {:else if info.status !== 'ready'}
    <div class="center">
      <svg class="hero" width="44" height="44" viewBox="0 0 24 24" aria-hidden="true"
        ><path
          fill="currentColor"
          d="M3.5 5A1.5 1.5 0 0 1 5 3.5h4.4l2 2H19A1.5 1.5 0 0 1 20.5 7v11A1.5 1.5 0 0 1 19 19.5H5A1.5 1.5 0 0 1 3.5 18V5ZM5 5v13h14V7h-8.2l-2-2H5Z"
        /></svg
      >
      {#if info.status === 'noRoot'}
        <h3>{t('clipnotes.onboardTitle')}</h3>
        <p class="dim">{t('clipnotes.onboardDesc')}</p>
      {:else}
        <h3>{t('clipnotes.missingTitle')}</h3>
        <p class="dim path">{t('clipnotes.missingDesc', { path: info.root ?? '' })}</p>
      {/if}
      <button class="primary" onclick={pickRoot}>{t('clipnotes.pickFolder')}</button>
      {#if info.status === 'rootMissing'}
        <button class="ghost" onclick={() => refreshState('', true)}>{t('clipnotes.retry')}</button>
      {/if}
    </div>
  {:else}
    <div class="search">
      <svg class="glass" width="13" height="13" viewBox="0 0 16 16" aria-hidden="true"
        ><path
          fill="currentColor"
          d="M6.5 1a5.5 5.5 0 0 1 4.38 8.83l3.9 3.9-1.06 1.06-3.9-3.9A5.5 5.5 0 1 1 6.5 1Zm0 1.5a4 4 0 1 0 0 8 4 4 0 0 0 0-8Z"
        /></svg
      >
      <input
        bind:this={searchEl}
        bind:value={query}
        oninput={onQueryInput}
        type="text"
        placeholder={t('clipnotes.search')}
        spellcheck="false"
        autocomplete="off"
        aria-label={t('clipnotes.search')}
      />
      {#if query}
        <button class="icon clear" title={t('clipnotes.clearSearch')} aria-label={t('clipnotes.clearSearch')} onclick={clearSearch}>
          <svg width="9" height="9" viewBox="0 0 10 10" aria-hidden="true"
            ><path d="M1 1 9 9M9 1 1 9" stroke="currentColor" stroke-width="1.3" /></svg
          >
        </button>
      {/if}
    </div>

    <nav class="crumbs">
      {#if searchMode}
        <span class="faint status">
          {#if searching}
            {t('clipnotes.searching')}
          {:else if searchResult}
            {searchResult.hits.length === 1
              ? t('clipnotes.result1')
              : t('clipnotes.results', { count: searchResult.hits.length })}
          {/if}
        </span>
      {:else}
        <button class="icon up" title={t('clipnotes.up')} aria-label={t('clipnotes.up')} disabled={atRoot} onclick={goUp}>
          <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"
            ><path d="M7.5 2 3.5 6l4 4" fill="none" stroke="currentColor" stroke-width="1.4" /></svg
          >
        </button>
        <div class="trail">
          {#each crumbs as c, i (c.rel + i)}
            {#if i > 0}<span class="sep">›</span>{/if}
            {#if i === crumbs.length - 1}
              <span class="crumb current" title={c.name}>{c.name}</span>
            {:else}
              <button class="crumb" title={c.ellipsis ? c.rel : c.name} onclick={() => enterFolder(c.rel)}>{c.name}</button>
            {/if}
          {/each}
        </div>
      {/if}
    </nav>

    <div class="list" bind:this={listEl} role="listbox" tabindex="-1" oncontextmenu={openBlankMenu}>
      {#if listError}
        <div class="state">
          <div class="banner error">{listError}</div>
          <button onclick={() => refreshState(currentDir)}>{t('clipnotes.retry')}</button>
        </div>
      {:else if searchMode}
        {#if searchResult}
          {#each searchResult.hits as hit, i (hit.entry.rel)}
            <div
              class="item hit"
              class:selected={i === sel}
              data-index={i}
              role="option"
              aria-selected={i === sel}
              tabindex="-1"
              onclick={() => activate(hit.entry)}
              onkeydown={() => {}}
              oncontextmenu={(e) => openRowMenu(e, hit.entry, i)}
              onmouseenter={(e) => onRowEnter(e, hit.entry)}
              onmouseleave={onRowLeave}
            >
              {@render icon(hit.entry.kind)}
              <div class="hit-text">
                <div class="name">
                  {#each highlight(hit.entry.displayName, query) as seg, k (k)}{#if seg.hit}<mark>{seg.text}</mark
                      >{:else}{seg.text}{/if}{/each}
                </div>
                <div class="path faint">{relDir(hit.entry.rel)}</div>
                {#if hit.snippet}
                  <div class="snippet">
                    {#each highlight(hit.snippet, query) as seg, k (k)}{#if seg.hit}<mark>{seg.text}</mark
                        >{:else}{seg.text}{/if}{/each}
                  </div>
                {/if}
              </div>
            </div>
          {:else}
            {#if !searching}
              <div class="state faint">{t('clipnotes.noResults', { query: query.trim() })}</div>
            {/if}
          {/each}
          {#if searchResult.truncated}
            <div class="truncated faint">{t('clipnotes.truncated')}</div>
          {/if}
        {/if}
      {:else if listing}
        {#each listing.entries as entry, i (entry.rel)}
          <div
            class="item"
            class:folder={entry.kind === 'folder'}
            class:selected={i === sel}
            data-index={i}
            role="option"
            aria-selected={i === sel}
            tabindex="-1"
            title={entry.kind === 'folder' ? entry.name : undefined}
            onclick={() => activate(entry)}
            onkeydown={() => {}}
            oncontextmenu={(e) => openRowMenu(e, entry, i)}
            onmouseenter={(e) => onRowEnter(e, entry)}
            onmouseleave={onRowLeave}
          >
            {@render icon(entry.kind)}
            <span class="name">{entry.displayName}</span>
          </div>
        {:else}
          <div class="state">
            <p class="dim">{t('clipnotes.empty')}</p>
            <p class="faint">{t('clipnotes.emptyHint')}</p>
          </div>
        {/each}
      {/if}
    </div>
  {/if}

  {#if showLoading && info?.status === 'ready' && !editing}
    <div class="loading" aria-live="polite"><span class="spinner"></span></div>
  {/if}

  {#if preview}
    <div class="preview" style:top="{preview.top}px" style:left="{preview.left}px" style:width="{preview.width}px">
      {preview.text}
    </div>
  {/if}

  {#if toast}
    <div class="toast" class:error={toast.error} role="status">{toast.text}</div>
  {/if}
</div>

{#snippet icon(kind: 'folder' | 'note')}
  {#if kind === 'folder'}
    <svg class="ico folder-ico" width="16" height="16" viewBox="0 0 24 24" aria-hidden="true"
      ><path fill="currentColor" d="M3 6a2 2 0 0 1 2-2h4.6l2 2H19a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6Z" /></svg
    >
  {:else}
    <svg class="ico note-ico" width="16" height="16" viewBox="0 0 24 24" aria-hidden="true"
      ><path
        fill="currentColor"
        d="M6 2.5h8.2L19.5 7.8V20A1.5 1.5 0 0 1 18 21.5H6A1.5 1.5 0 0 1 4.5 20V4A1.5 1.5 0 0 1 6 2.5ZM6 4v16h12V8.5h-4.5V4H6Zm9 .6V7h2.4L15 4.6ZM8 11h8v1.4H8V11Zm0 3.3h8v1.4H8v-1.4Zm0 3.3h5.5V19H8v-1.4Z"
      /></svg
    >
  {/if}
{/snippet}

{#if menu}
  <ContextMenu x={menu.x} y={menu.y} items={menuItems(menu.entry)} onpick={onMenuPick} onclose={() => (menu = null)} />
{/if}

{#if plusMenu}
  <ContextMenu
    x={plusMenu.x}
    y={plusMenu.y}
    items={[
      { id: 'newNote', label: t('clipnotes.newNote') },
      { id: 'newFolder', label: t('clipnotes.newFolder') },
    ]}
    onpick={onPlusPick}
    onclose={() => (plusMenu = null)}
  />
{/if}

{#if dialog}
  {#if dialog.type === 'newNote' || dialog.type === 'newFolder'}
    <Dialog
      title={dialog.type === 'newNote' ? t('clipnotes.newNote') : t('clipnotes.newFolder')}
      prompt
      bind:value={dialog.value}
      okLabel={t('clipnotes.dialog.create')}
      error={dialog.error}
      busy={dialog.busy}
      onsubmit={submitDialog}
      oncancel={cancelDialog}
    />
  {:else if dialog.type === 'rename'}
    <Dialog
      title={t('clipnotes.dialog.rename', { name: dialog.entry.displayName })}
      prompt
      bind:value={dialog.value}
      okLabel={t('clipnotes.dialog.renameOk')}
      error={dialog.error}
      busy={dialog.busy}
      onsubmit={submitDialog}
      oncancel={cancelDialog}
    />
  {:else if dialog.type === 'overwrite'}
    <Dialog
      title={t('clipnotes.overwrite.title')}
      message={t('clipnotes.overwrite.message', { name: dialog.target })}
      okLabel={t('clipnotes.overwrite.ok')}
      danger
      error={dialog.error}
      busy={dialog.busy}
      onsubmit={submitDialog}
      oncancel={cancelDialog}
    />
  {:else}
    <Dialog
      title={t('clipnotes.dialog.deleteTitle')}
      message={dialog.entry.kind === 'folder'
        ? t('clipnotes.dialog.deleteFolder', { name: dialog.entry.displayName })
        : t('clipnotes.dialog.deleteNote', { name: dialog.entry.displayName })}
      okLabel={t('clipnotes.dialog.deleteOk')}
      danger
      error={dialog.error}
      busy={dialog.busy}
      onsubmit={submitDialog}
      oncancel={cancelDialog}
    />
  {/if}
{/if}

<style>
  .win {
    position: relative;
    display: flex;
    flex-direction: column;
    height: 100%;
    border: 1px solid var(--border-strong);
    background: #1e1e1e;
  }
  .bar {
    display: flex;
    align-items: center;
    height: 32px;
    padding-left: 12px;
    background: #141414;
    border-bottom: 1px solid var(--border);
    flex: none;
  }
  .bar .title {
    flex: 1;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-faint);
    pointer-events: none;
  }
  button.icon {
    min-height: 0;
    height: 28px;
    width: 32px;
    padding: 0;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-dim);
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  button.icon:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--text);
  }
  .bar button.icon {
    height: 32px;
    border-radius: 0;
  }
  .bar button.close:hover {
    background: #c42b1c;
    color: #fff;
  }
  .body {
    flex: 1;
    min-height: 0;
  }
  .center {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    padding: 20px;
    text-align: center;
  }
  .center p {
    margin: 0;
    font-size: 13px;
  }
  .center .path {
    word-break: break-all;
  }
  .hero {
    color: var(--accent);
    opacity: 0.85;
  }
  .search {
    position: relative;
    display: flex;
    align-items: center;
    padding: 8px 8px 4px;
    flex: none;
  }
  .search input {
    flex: 1;
    min-width: 0;
    padding-left: 28px;
    padding-right: 28px;
    user-select: text;
  }
  .glass {
    position: absolute;
    left: 18px;
    color: var(--text-faint);
    pointer-events: none;
  }
  .search .clear {
    position: absolute;
    right: 12px;
    width: 24px;
    height: 24px;
  }
  .crumbs {
    display: flex;
    align-items: center;
    gap: 2px;
    min-height: 30px;
    padding: 0 8px 4px;
    border-bottom: 1px solid var(--border);
    flex: none;
    overflow: hidden;
  }
  .crumbs .status {
    padding: 0 4px;
  }
  .crumbs button.up {
    width: 26px;
    height: 24px;
    flex: none;
  }
  .trail {
    display: flex;
    align-items: center;
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
  }
  .crumb {
    min-height: 0;
    height: 24px;
    padding: 0 6px;
    border: none;
    border-radius: 4px;
    background: transparent;
    font-size: 12px;
    color: var(--text-dim);
    max-width: 140px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex-shrink: 1;
    min-width: 24px;
  }
  button.crumb:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .crumb.current {
    display: inline-block;
    line-height: 24px;
    color: var(--text);
  }
  .sep {
    color: var(--text-faint);
    font-size: 12px;
    flex: none;
  }
  .list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 4px;
    outline: none;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border-radius: var(--radius);
    cursor: pointer;
    font-size: 13px;
    color: rgba(255, 255, 255, 0.72);
    transition: background-color 0.1s;
  }
  .item:hover {
    background: rgba(255, 255, 255, 0.06);
  }
  .item.selected {
    background: rgba(76, 194, 255, 0.14);
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .item:active {
    background: rgba(255, 255, 255, 0.1);
  }
  .item.folder {
    color: rgba(255, 255, 255, 0.88);
    font-weight: 500;
  }
  .item .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .item.hit {
    align-items: flex-start;
  }
  .hit-text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .hit-text .path,
  .hit-text .snippet {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .hit-text .path {
    font-size: 11px;
  }
  .hit-text .snippet {
    font-size: 12px;
    color: var(--text-dim);
  }
  mark {
    background: rgba(252, 225, 0, 0.28);
    color: inherit;
    border-radius: 2px;
  }
  .ico {
    flex: none;
  }
  .item.hit .ico {
    margin-top: 2px;
  }
  .folder-ico {
    color: #e8b84a;
  }
  .note-ico {
    color: var(--text-faint);
  }
  .state {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 24px 12px;
    text-align: center;
  }
  .state p {
    margin: 0;
  }
  .truncated {
    padding: 8px;
    text-align: center;
  }
  .loading {
    position: absolute;
    top: 40px;
    right: 14px;
    pointer-events: none;
  }
  .spinner {
    display: block;
    width: 14px;
    height: 14px;
    border: 2px solid var(--border-strong);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .preview {
    position: fixed;
    z-index: 30;
    max-height: 140px;
    overflow: hidden;
    padding: 8px 10px;
    background: var(--bg-elev-2);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    box-shadow: 0 6px 18px rgba(0, 0, 0, 0.45);
    font-family: var(--mono);
    font-size: 11.5px;
    line-height: 1.4;
    color: var(--text-dim);
    white-space: pre-wrap;
    word-break: break-word;
    pointer-events: none;
  }
  .toast {
    position: absolute;
    bottom: 14px;
    left: 50%;
    transform: translateX(-50%);
    z-index: 60;
    max-width: calc(100% - 24px);
    padding: 6px 14px;
    border-radius: 16px;
    background: #1f3a22;
    color: var(--ok);
    font-size: 12.5px;
    box-shadow: 0 4px 14px rgba(0, 0, 0, 0.4);
    pointer-events: none;
    text-align: center;
  }
  .toast.error {
    background: var(--danger-bg);
    color: var(--danger);
    border-radius: var(--radius);
  }
</style>
