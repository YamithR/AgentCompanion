<script lang="ts">
  // Ventana del traductor (precreada oculta, sin marco).
  // - La generación de cada petición la asigna el backend; solo se muestra el resultado (o el error)
  //   cuya generación coincide con la última petición. Toda petición termina en éxito, error o
  //   cancelación, y un temporizador de seguridad apaga el indicador si la respuesta no llega nunca.
  // - Ctrl+Enter traduce; Esc cierra el historial o, si no está abierto, oculta la ventana.
  // - Al ocultarse la ventana (evento del backend) se cancela la petición en curso: un resultado tardío
  //   no se muestra ni se copia al portapapeles con la ventana oculta.
  // - Si una petición falla, se borra la salida anterior (no corresponde al texto actual).
  import { onMount, tick } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { writeText } from '@tauri-apps/plugin-clipboard-manager';
  import {
    api,
    isTranslateFailure,
    onSettingsChanged,
    onWorkerStatus,
    translator,
    TRANSLATOR_HIDDEN,
    TRANSLATOR_SELECTION_READY,
    TRANSLATOR_SHOWN,
    type EngineId,
    type HistoryEntry,
    type Lang,
    type SelectionPayload,
    type Settings,
    type SourceLang,
    type TranslateFailure,
    type TranslateResult,
    type WorkerInfo,
  } from '../../lib/api';
  import { selectionErrorText, t, translateFailureText, workerStatusText, type MessageKey } from '../../lib/i18n.svelte';

  const MAX_CHARS = 20000;
  const AUTO_TRANSLATE_MS = 800;
  /** Mayor que el timeout offline del backend (120 s): solo salta si la respuesta se pierde. */
  const WATCHDOG_MS = 150_000;
  const HISTORY_PAGE = 100;
  /** Igual que `ac_translate::history::MAX_CHARS`. */
  const HISTORY_MAX_CHARS = 2000;

  let settings = $state<Settings | null>(null);
  let src = $state<SourceLang>('auto');
  let tgt = $state<Lang>('en');
  let input = $state('');
  let output = $state('');
  let result = $state<TranslateResult | null>(null);
  let error = $state<TranslateFailure | null>(null);
  let notice = $state<string | null>(null);
  let pendingGen = $state<number | null>(null);
  let worker = $state<WorkerInfo | null>(null);
  let historyOpen = $state(false);
  let history = $state<HistoryEntry[]>([]);
  let toast = $state<string | null>(null);
  let resetting = $state(false);

  let inputEl = $state<HTMLTextAreaElement | null>(null);

  // No reactivos.
  let latestGen: number | null = null;
  /** La ventana está oculta (evento `translator-hidden`; se vuelve a `false` con `translator-shown`). */
  let hidden = false;
  let autoTimer: ReturnType<typeof setTimeout> | undefined;
  let watchdog: ReturnType<typeof setTimeout> | undefined;
  let toastTimer: ReturnType<typeof setTimeout> | undefined;

  const busy = $derived(pendingGen !== null);
  const charCount = $derived([...input].length);
  const tooLong = $derived(charCount > MAX_CHARS);
  const fallback = $derived(result?.fellBackFrom ?? null);
  const fallbackTitle = $derived.by(() => {
    if (!result || !fallback) return '';
    const i = result.warnings.findIndex((w) => w.startsWith('onlineFallback'));
    return i >= 0 ? result.warningTexts[i] : '';
  });
  /** Avisos visibles (el de caída al offline ya lo muestra la insignia). */
  const warningTexts = $derived(
    result ? result.warningTexts.filter((_, i) => !result!.warnings[i].startsWith('onlineFallback')) : [],
  );
  const workerLine = $derived(worker ? workerStatusText(worker) : '');
  const workerDisabled = $derived(worker?.status.state === 'disabled');
  /** Dirección efectiva con detección automática (puede invertirse si el texto ya está en el destino). */
  const detectedText = $derived.by(() => {
    if (src !== 'auto' || !result?.detected) return '';
    return result.tgt !== tgt
      ? t('translator.detectedDir', { from: langName(result.src), to: langName(result.tgt) })
      : t('translator.detected', { lang: langName(result.detected) });
  });
  const workerProblem = $derived(
    !!worker &&
      (worker.status.state === 'disabled' ||
        worker.status.state === 'crashed' ||
        !worker.exeFound ||
        !worker.models.esEn ||
        !worker.models.enEs),
  );

  function langName(l: Lang): string {
    return t(`lang.${l}` as MessageKey);
  }

  function engineLabel(e: EngineId): string {
    return t(`translator.engine.${e}` as MessageKey);
  }

  function other(l: Lang): Lang {
    return l === 'es' ? 'en' : 'es';
  }

  function showToast(text: string) {
    clearTimeout(toastTimer);
    toast = text;
    toastTimer = setTimeout(() => (toast = null), 1600);
  }

  function failure(gen: number, e: unknown): TranslateFailure {
    if (isTranslateFailure(e)) return e;
    return { generation: gen, kind: 'internal', code: 'internal', retryAfterS: null, detail: String(e) };
  }

  /** Cierra el aviso de cambio de motor (migración) y guarda la preferencia. */
  async function dismissOnlineNotice() {
    if (!settings) return;
    const next = $state.snapshot(settings) as Settings;
    next.translator.onlineNoticePending = false;
    try {
      const out = await api.saveSettings(next);
      settings = out.settings;
    } catch (e) {
      console.error('save_settings', e);
    }
  }

  function finish(gen: number) {
    if (pendingGen === gen) pendingGen = null;
    clearTimeout(watchdog);
  }

  async function runTranslate(retried = false) {
    clearTimeout(autoTimer);
    const text = input;
    if (!text.trim()) {
      stopPending();
      output = '';
      result = null;
      error = null;
      return;
    }
    if ([...text].length > MAX_CHARS) {
      error = { generation: 0, kind: 'tooLong', code: 'tooLong', retryAfterS: null, detail: null };
      return;
    }
    error = null;
    let gen: number;
    try {
      gen = await translator.nextGeneration();
    } catch (e) {
      error = failure(0, e);
      return;
    }
    latestGen = gen;
    pendingGen = gen;
    clearTimeout(watchdog);
    watchdog = setTimeout(() => {
      if (latestGen === gen && pendingGen === gen) {
        pendingGen = null;
        // Se descarta la petición: una respuesta tardía no puede mostrarse junto al aviso de tiempo agotado.
        latestGen = null;
        error = { generation: gen, kind: 'timeout', code: 'timeout', retryAfterS: null, detail: null };
      }
    }, WATCHDOG_MS);
    try {
      const r = await translator.translate(text, src, tgt, gen);
      if (latestGen !== gen || r.generation !== gen) return; // respuesta obsoleta
      finish(gen);
      result = r;
      output = r.text;
      if (settings?.translator.autoCopy && r.text.trim() && (await isShown())) {
        try {
          await writeText(r.text);
          showToast(t('translator.autoCopied'));
        } catch (e) {
          console.error('autoCopy', e);
        }
      }
      if (historyOpen) void loadHistory();
    } catch (e) {
      const f = failure(gen, e);
      if (latestGen !== gen || f.generation !== gen) return; // error de una petición obsoleta
      finish(gen);
      // La configuración del traductor cambió mientras tanto (cadena reconstruida): se repite una vez.
      if (f.kind === 'cancelled' && !retried) {
        void runTranslate(true);
        return;
      }
      // La salida anterior (y su insignia) corresponde a otro texto: no debe quedar visible ni copiable.
      output = '';
      result = null;
      error = f;
    }
  }

  /** `true` si la ventana sigue visible (no se copia nada al portapapeles con la ventana oculta). */
  async function isShown(): Promise<boolean> {
    if (hidden) return false;
    try {
      return await getCurrentWindow().isVisible();
    } catch {
      return !hidden;
    }
  }

  /** La ventana se ocultó: se cancela la traducción en curso y la traducción automática pendiente. */
  function onHidden() {
    hidden = true;
    clearTimeout(autoTimer);
    if (pendingGen !== null) void cancel();
  }

  /** «Reiniciar motor offline» (worker deshabilitado). Con `retry`, vuelve a traducir. */
  async function resetWorker(retry = false) {
    if (resetting) return;
    resetting = true;
    try {
      worker = await translator.resetWorker();
      if (retry && input.trim()) void runTranslate();
      else showToast(t('translator.worker.resetDone'));
    } catch (e) {
      showToast(String(e));
    } finally {
      resetting = false;
    }
  }

  function onRetry() {
    if (error?.kind === 'workerDisabled' || workerDisabled) void resetWorker(true);
    else void runTranslate();
  }

  /** Olvida la petición en curso (su respuesta se ignorará). */
  function stopPending() {
    latestGen = null;
    pendingGen = null;
    clearTimeout(watchdog);
  }

  async function cancel() {
    stopPending();
    try {
      await translator.cancel();
    } catch (e) {
      console.error('translate_cancel', e);
    }
  }

  function onInput() {
    notice = null;
    clearTimeout(autoTimer);
    if (settings?.translator.autoTranslate) {
      autoTimer = setTimeout(() => void runTranslate(), AUTO_TRANSLATE_MS);
    }
  }

  function onSrcChange() {
    if (src !== 'auto' && src === tgt) tgt = other(src);
    if (input.trim()) void runTranslate();
  }

  function onTgtChange() {
    if (src !== 'auto' && src === tgt) src = other(tgt);
    if (input.trim()) void runTranslate();
  }

  function swap() {
    const effSrc: Lang = src === 'auto' ? (result?.src ?? other(tgt)) : src;
    const effTgt: Lang = src === 'auto' && result ? result.tgt : tgt;
    src = effTgt;
    tgt = effSrc;
    if (output.trim()) {
      input = output;
      output = '';
      result = null;
    }
    if (input.trim()) void runTranslate();
    inputEl?.focus();
  }

  function clearAll() {
    stopPending();
    input = '';
    output = '';
    result = null;
    error = null;
    notice = null;
    inputEl?.focus();
  }

  async function copy() {
    if (!output) return;
    try {
      await writeText(output);
      showToast(t('translator.copied'));
    } catch (e) {
      showToast(String(e));
    }
  }

  async function loadHistory() {
    try {
      history = await translator.history(HISTORY_PAGE);
    } catch (e) {
      console.error('translator_history', e);
    }
  }

  async function toggleHistory() {
    historyOpen = !historyOpen;
    if (historyOpen) await loadHistory();
  }

  function restore(h: HistoryEntry) {
    stopPending();
    src = h.src;
    tgt = h.tgt;
    input = h.input;
    output = h.output;
    result = null;
    error = null;
    // El historial guarda como mucho 2000 caracteres: si se recortó, se avisa (el texto está incompleto).
    notice = h.truncated ? t('translator.history.truncatedNotice', { max: HISTORY_MAX_CHARS }) : null;
    historyOpen = false;
    inputEl?.focus();
  }

  async function clearHistory() {
    try {
      await translator.clearHistory();
      history = [];
    } catch (e) {
      showToast(String(e));
    }
  }

  function formatTime(ms: number): string {
    try {
      return new Date(ms).toLocaleString(document.documentElement.lang || undefined, {
        dateStyle: 'short',
        timeStyle: 'short',
      });
    } catch {
      return '';
    }
  }

  async function focusInput(select = false) {
    await tick();
    inputEl?.focus();
    if (select) inputEl?.select();
  }

  function applySelection(p: SelectionPayload | null) {
    if (!p) return;
    historyOpen = false;
    // 'captured' (selección del sistema) y 'text' (OCR de pantalla) traducen el texto recibido.
    if (p.kind !== 'failed') {
      stopPending();
      notice = null;
      // «Traducir la selección» usa siempre los idiomas por defecto de Configuración (detectar, por
      // defecto): la elección manual de la sesión anterior podría no corresponder al texto capturado.
      applyDefaultLangs();
      input = p.text;
      output = '';
      result = null;
      error = null;
      void runTranslate();
      void focusInput();
    } else {
      notice = selectionErrorText(p.error);
      void focusInput();
    }
  }

  async function takeSelection() {
    try {
      applySelection(await translator.takeSelection());
    } catch (e) {
      console.error('translator_take_selection', e);
    }
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.key === 'Enter' && e.ctrlKey) {
      e.preventDefault();
      void runTranslate();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      if (historyOpen) historyOpen = false;
      else void api.closeCurrentWindow();
    }
  }

  function applyDefaultLangs() {
    const tr = settings?.translator;
    if (!tr) return;
    src = (['auto', 'es', 'en'].includes(tr.sourceLang) ? tr.sourceLang : 'auto') as SourceLang;
    tgt = (tr.targetLang === 'es' ? 'es' : 'en') as Lang;
    if (src === tgt) src = 'auto';
  }

  onMount(() => {
    const unlisten: Array<() => void> = [];
    (async () => {
      try {
        settings = await api.getSettings();
        applyDefaultLangs();
      } catch (e) {
        console.error('get_settings', e);
      }
      translator
        .workerStatus()
        .then((w) => (worker = w))
        .catch(() => {});
      unlisten.push(await onSettingsChanged((s) => (settings = s)));
      unlisten.push(await onWorkerStatus((w) => (worker = w)));
      unlisten.push(
        await listen(TRANSLATOR_SHOWN, () => {
          hidden = false;
          void focusInput(true);
        }),
      );
      unlisten.push(await listen(TRANSLATOR_HIDDEN, onHidden));
      unlisten.push(await listen(TRANSLATOR_SELECTION_READY, () => void takeSelection()));
      // Una captura que llegó antes de que la página escuchara.
      await takeSelection();
    })();
    return () => {
      unlisten.forEach((u) => u());
      clearTimeout(autoTimer);
      clearTimeout(watchdog);
      clearTimeout(toastTimer);
    };
  });
</script>

<svelte:window onkeydown={onKeydown} />

<div class="win">
  <header class="bar" data-tauri-drag-region>
    <span class="title" data-tauri-drag-region>{t('module.translator')}</span>
    <button
      class="icon"
      class:active={historyOpen}
      title={t('translator.history')}
      aria-label={t('translator.history')}
      aria-pressed={historyOpen}
      onclick={toggleHistory}
    >
      <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.3">
        <path d="M2.5 8a5.5 5.5 0 1 0 1.6-3.9M2.5 2.5v2.6h2.6M8 5v3.2l2.2 1.4" />
      </svg>
    </button>
    <button
      class="icon"
      title={t('translator.settings')}
      aria-label={t('translator.settings')}
      onclick={() => api.showWindow('settings', 'translator')}
    >
      <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.2">
        <circle cx="8" cy="8" r="2.2" />
        <path
          d="M8 1.5v1.8M8 12.7v1.8M14.5 8h-1.8M3.3 8H1.5M12.6 3.4l-1.3 1.3M4.7 11.3l-1.3 1.3M12.6 12.6l-1.3-1.3M4.7 4.7 3.4 3.4"
        />
      </svg>
    </button>
    <button class="icon close" title={t('common.close')} aria-label={t('common.close')} onclick={() => api.closeCurrentWindow()}>
      <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
        <path d="M1 1 9 9M9 1 1 9" stroke="currentColor" stroke-width="1.2" />
      </svg>
    </button>
  </header>

  <div class="langs">
    <select bind:value={src} onchange={onSrcChange} aria-label={t('translator.from')} title={t('translator.from')}>
      <option value="auto">{t('translator.auto')}</option>
      <option value="es">{langName('es')}</option>
      <option value="en">{langName('en')}</option>
    </select>
    <button class="icon swap" title={t('translator.swap')} aria-label={t('translator.swap')} onclick={swap}>
      <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.3">
        <path d="M2 5h11M10 2l3 3-3 3M14 11H3M6 8l-3 3 3 3" />
      </svg>
    </button>
    <select bind:value={tgt} onchange={onTgtChange} aria-label={t('translator.to')} title={t('translator.to')}>
      <option value="es">{langName('es')}</option>
      <option value="en">{langName('en')}</option>
    </select>
    {#if detectedText && result}
      <span class="chip" class:inverted={result.tgt !== tgt} title={`${langName(result.src)} → ${langName(result.tgt)}`}>
        {detectedText}
      </span>
    {/if}
  </div>

  <div class="pane">
    <textarea
      bind:this={inputEl}
      bind:value={input}
      oninput={onInput}
      class="text"
      class:invalid={tooLong}
      placeholder={t('translator.placeholder')}
      aria-label={t('translator.from')}
      spellcheck="false"
    ></textarea>
    <div class="meta">
      <span class="faint" class:warn-text={tooLong}>{t('translator.chars', { n: charCount, max: MAX_CHARS })}</span>
      {#if input}
        <button class="link small" onclick={clearAll}>{t('translator.clear')}</button>
      {/if}
    </div>
  </div>

  <div class="actions">
    {#if busy}
      <span class="spinner" aria-hidden="true"></span>
      <span class="dim" role="status">{t('translator.translating')}</span>
      <button class="ghost" onclick={cancel}>{t('translator.cancel')}</button>
    {:else}
      <button class="primary" onclick={() => runTranslate()} disabled={!input.trim() || tooLong} title="Ctrl+Enter">
        {t('translator.translate')}
      </button>
    {/if}
    <span class="spacer"></span>
    {#if result && !busy}
      <span class="badge" class:online={result.engine !== 'offline'}>{engineLabel(result.engine)}</span>
      {#if fallback}
        <span class="badge fallback" title={fallbackTitle}>{t('translator.fallback')}</span>
      {/if}
      <span class="faint">{t('translator.elapsed', { ms: result.elapsedMs })}</span>
    {/if}
    <button onclick={copy} disabled={!output}>{t('translator.copy')}</button>
  </div>

  {#if settings?.translator.onlineNoticePending}
    <div class="banner warn msg online-notice" role="status">
      <span>{t('translator.onlineNotice')}</span>
      <button class="small" onclick={dismissOnlineNotice}>{t('translator.onlineNotice.dismiss')}</button>
    </div>
  {/if}
  {#if notice}
    <div class="banner warn msg" role="status">{notice}</div>
  {/if}
  {#if error}
    <div class="banner error msg err" role="alert">
      <span>{translateFailureText(error, MAX_CHARS)}</span>
      {#if error.kind === 'workerDisabled' || (workerDisabled && error.kind === 'offlineUnavailable')}
        <button class="small" disabled={resetting} onclick={onRetry}>{t('translator.worker.reset')}</button>
      {:else if error.kind !== 'tooLong'}
        <button class="small" onclick={onRetry}>{t('translator.retry')}</button>
      {/if}
    </div>
  {/if}
  {#each warningTexts as w, i (i)}
    <div class="banner warn msg" role="status">{w}</div>
  {/each}

  <div class="pane">
    <textarea
      class="text out"
      readonly
      value={output}
      placeholder={t('translator.outputPlaceholder')}
      aria-label={t('translator.to')}
      spellcheck="false"
    ></textarea>
  </div>

  {#if workerLine}
    <div class="status faint" class:warn-text={workerProblem} title={worker?.exe}>
      <span class="status-text">{workerLine}</span>
      {#if workerDisabled}
        <button class="link small" disabled={resetting} onclick={() => resetWorker()}>{t('translator.worker.reset')}</button>
      {/if}
    </div>
  {/if}

  {#if historyOpen}
    <aside class="drawer" aria-label={t('translator.history')}>
      <div class="drawer-head">
        <span>{t('translator.history')}</span>
        <button class="link small" onclick={clearHistory} disabled={history.length === 0}>{t('translator.history.clear')}</button>
      </div>
      {#if settings && settings.translator.historySize === 0}
        <p class="faint pad">{t('translator.history.disabled')}</p>
      {:else if history.length === 0}
        <p class="faint pad">{t('translator.history.empty')}</p>
      {/if}
      <ul>
        {#each history as h (h.tsMs + h.input)}
          <li>
            <button class="entry" title={t('translator.history.restore')} onclick={() => restore(h)}>
              <span class="entry-meta faint">
                {h.src.toUpperCase()} → {h.tgt.toUpperCase()} · {engineLabel(h.engine)} · {formatTime(h.tsMs)}
                {#if h.truncated}<span class="trunc">· {t('translator.history.truncated')}</span>{/if}
              </span>
              <span class="entry-in">{h.input}</span>
              <span class="entry-out dim">{h.output}</span>
            </button>
          </li>
        {/each}
      </ul>
    </aside>
  {/if}

  {#if toast}
    <div class="toast" role="status">{toast}</div>
  {/if}
</div>

<style>
  .win {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 6px;
    height: 100%;
    border: 1px solid var(--border-strong);
    background: #1e1e1e;
    padding-bottom: 6px;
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
    flex: none;
  }
  button.icon:hover:not(:disabled),
  button.icon.active {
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
  .langs {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 2px 10px 0;
    flex: none;
  }
  .langs select {
    min-width: 0;
    flex: 0 1 140px;
  }
  .chip {
    margin-left: auto;
    font-size: 12px;
    color: var(--accent);
    border: 1px solid #2c5a73;
    border-radius: 999px;
    padding: 1px 10px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .pane {
    flex: 1;
    min-height: 60px;
    display: flex;
    flex-direction: column;
    padding: 0 10px;
  }
  textarea.text {
    flex: 1;
    min-height: 0;
    resize: none;
    font: inherit;
    font-size: 14px;
    color: var(--text);
    background: var(--bg-elev);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 8px 10px;
    outline: none;
    user-select: text;
  }
  textarea.text:focus {
    border-color: var(--accent);
  }
  textarea.text.invalid {
    border-color: var(--warn);
  }
  textarea.out {
    background: #252525;
  }
  .meta {
    display: flex;
    justify-content: space-between;
    align-items: center;
    min-height: 18px;
    padding: 2px 2px 0;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 10px;
    flex: none;
    min-height: 32px;
  }
  .spacer {
    flex: 1;
  }
  .badge {
    font-size: 11px;
    font-weight: 600;
    padding: 1px 8px;
    border-radius: 999px;
    background: var(--bg-elev-2);
    color: var(--text-dim);
    border: 1px solid var(--border-strong);
    white-space: nowrap;
  }
  .badge.online {
    color: var(--accent);
    border-color: #2c5a73;
  }
  .badge.fallback {
    color: var(--warn);
    border-color: #6b5a12;
    cursor: help;
  }
  .msg {
    margin: 0 10px;
    flex: none;
    user-select: text;
  }
  .err {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .err span {
    flex: 1;
  }
  button.small {
    min-height: 24px;
    padding: 1px 10px;
    font-size: 12px;
  }
  button.link.small {
    min-height: 0;
    font-size: 12px;
  }
  .warn-text {
    color: var(--warn) !important;
  }
  .status {
    padding: 0 12px;
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .status-text {
    flex: 1;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .status button.link {
    flex: none;
  }
  .chip.inverted {
    color: var(--warn);
    border-color: #6b5a12;
  }
  .trunc {
    color: var(--warn);
  }
  .spinner {
    width: 16px;
    height: 16px;
    border-radius: 50%;
    border: 2px solid var(--border-strong);
    border-top-color: var(--accent);
    animation: spin 0.8s linear infinite;
    flex: none;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .drawer {
    position: absolute;
    top: 32px;
    right: 0;
    bottom: 0;
    width: min(340px, 85%);
    background: #181818;
    border-left: 1px solid var(--border-strong);
    box-shadow: -8px 0 24px rgba(0, 0, 0, 0.45);
    display: flex;
    flex-direction: column;
    z-index: 5;
  }
  .drawer-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 8px 12px;
    border-bottom: 1px solid var(--border);
    font-size: 12px;
    font-weight: 600;
    color: var(--text-dim);
  }
  .drawer ul {
    list-style: none;
    margin: 0;
    padding: 4px;
    overflow-y: auto;
    flex: 1;
  }
  .pad {
    padding: 8px 12px;
    margin: 0;
  }
  button.entry {
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 2px;
    width: 100%;
    text-align: left;
    border: none;
    background: transparent;
    border-radius: 4px;
    padding: 6px 8px;
    min-height: 0;
  }
  button.entry:hover {
    background: var(--bg-hover);
  }
  .entry-in,
  .entry-out {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    font-size: 12px;
    white-space: pre-wrap;
    word-break: break-word;
  }
  .entry-meta {
    font-size: 11px;
  }
  .toast {
    position: absolute;
    left: 50%;
    bottom: 14px;
    transform: translateX(-50%);
    background: var(--bg-elev-2);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    padding: 4px 12px;
    font-size: 12px;
    z-index: 10;
  }
</style>
