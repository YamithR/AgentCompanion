<script lang="ts">
  // Ventana del convertidor a Markdown (sin marco, persistente: Esc la oculta y conserva la cola).
  // - Las rutas llegan por arrastrar y soltar (Tauri), por los botones de elegir (diálogo nativo) o por
  //   la ventana de Configuración. El backend valida todo; aquí solo se muestra.
  // - Cada archivo tiene una fila que se actualiza con `converter-progress` (clave: trabajo + índice).
  // - El OCR está deshabilitado en esta versión: la casilla se muestra desactivada con la nota de versión.
  import { onMount } from 'svelte';
  import { getCurrentWebview } from '@tauri-apps/api/webview';
  import { type UnlistenFn } from '@tauri-apps/api/event';
  import TitleBar from '../../lib/TitleBar.svelte';
  import Toggle from '../../lib/Toggle.svelte';
  import {
    api,
    converter,
    onConvertJobNotice,
    onConvertProgress,
    type ConvertError,
    type ConvertNotice,
    type ConvertProgress,
    type ConvertReport,
    type ConverterInfo,
    type OutputNaming,
  } from '../../lib/api';
  import { t, type MessageKey } from '../../lib/i18n.svelte';

  const REASONS: Record<string, MessageKey> = {
    unsupportedExtension: 'converter.reason.unsupportedExtension',
    link: 'converter.reason.link',
    cancelled: 'converter.reason.cancelled',
    tooManyFiles: 'converter.reason.tooManyFiles',
    tooManyEntries: 'converter.reason.tooManyEntries',
    notFound: 'converter.reason.notFound',
    notAbsolute: 'converter.reason.notAbsolute',
    notFile: 'converter.reason.notFile',
    unreadable: 'converter.reason.unreadable',
  };
  const STATES: Record<ConvertProgress['state'], MessageKey> = {
    queued: 'converter.state.queued',
    running: 'converter.state.running',
    done: 'converter.state.done',
    failed: 'converter.state.failed',
    skipped: 'converter.state.skipped',
  };

  /** Códigos que devuelve `converter_start` / `converter_retry` (texto de error sin nombres internos). */
  const START_ERRORS: Record<string, MessageKey> = {
    outputNotAbsolute: 'converter.start.outputNotAbsolute',
    outputNotDirectory: 'converter.start.outputNotDirectory',
    outputNotWritable: 'converter.start.outputNotWritable',
    noInputs: 'converter.start.noInputs',
    invalidPath: 'converter.start.invalidPath',
    tooManyInputs: 'converter.start.tooManyInputs',
    jobNotFound: 'converter.start.jobNotFound',
    fileNotInJob: 'converter.start.fileNotInJob',
  };

  function startErrorText(e: unknown): string {
    const code = typeof e === 'string' && Object.hasOwn(START_ERRORS, e) ? START_ERRORS[e] : null;
    return code ? t(code) : t('converter.startFailed');
  }

  /** Errores de leer una salida (vista previa, abrir carpeta). Sin códigos internos en pantalla. */
  function readErrorText(e: unknown): string {
    return e === 'notAnOutput' ? t('converter.readFailed.notAnOutput') : t('converter.error.io');
  }

  /** Avisos recientes de los trabajos (lo que no entró en la cola). */
  let notices = $state<string[]>([]);

  let info = $state<ConverterInfo | null>(null);
  let rows = $state<ConvertProgress[]>([]);
  /** Posición de cada fila por clave (trabajo:índice). Solo crece o se vacía. */
  const rowIndex = new Map<string, number>();
  let recursive = $state(false);
  let overwrite = $state(false);
  let naming = $state<OutputNaming>('stemThenFullName');
  let outputDir = $state<string | null>(null);
  let dragging = $state(false);
  let error = $state<string | null>(null);
  let preview = $state<{ file: string; text: string; truncated: boolean; size: number } | null>(null);

  const summary = $derived.by(() => {
    const c = { queued: 0, running: 0, done: 0, failed: 0, skipped: 0 };
    for (const r of rows) {
      if (r.state === 'running') c.running += 1;
      else if (r.state === 'queued') c.queued += 1;
      else if (r.state === 'done') c.done += 1;
      else if (r.state === 'failed') c.failed += 1;
      else c.skipped += 1;
    }
    return t('converter.summary', { ...c });
  });
  const busy = $derived(rows.some((r) => r.state === 'queued' || r.state === 'running'));
  /** Salida más reciente (para «Abrir carpeta de salida»). */
  const lastOutput = $derived.by(() => {
    for (let i = rows.length - 1; i >= 0; i -= 1) {
      const out = rows[i].output;
      if (rows[i].state === 'done' && out) return out;
    }
    return null;
  });

  const keyOf = (p: Pick<ConvertProgress, 'job' | 'index'>) => `${p.job}:${p.index}`;

  function upsert(p: ConvertProgress) {
    const key = keyOf(p);
    const at = rowIndex.get(key);
    if (at === undefined) {
      rowIndex.set(key, rows.length);
      rows.push(p);
    } else {
      rows[at] = p;
    }
  }

  const baseName = (path: string) => path.split(/[\\/]/).pop() || path;

  function reasonText(reason: string | null): string {
    return reason && REASONS[reason] ? t(REASONS[reason]) : t('converter.reason.unknown');
  }

  function errorText(e: ConvertError | null): string {
    if (!e) return t('converter.error.unknown');
    switch (e.kind) {
      case 'unsupported':
        return t('converter.error.unsupported');
      case 'tooLarge':
        return t('converter.error.tooLarge');
      case 'corrupt':
        return t('converter.error.corrupt', { detail: e.detail });
      case 'limit':
        return t('converter.error.limit');
      case 'encrypted':
        return t('converter.error.encrypted');
      case 'cancelled':
        return t('converter.error.cancelled');
      case 'io':
        if (e.detail === 'outputExists') return t('converter.error.outputExists');
        if (e.detail === 'noOutputDir') return t('converter.error.noOutputDir');
        if (e.detail === 'accessDenied') return t('converter.error.accessDenied');
        if (e.detail === 'diskFull') return t('converter.error.diskFull');
        if (e.detail === 'notFound') return t('converter.error.notFound');
        if (e.detail === 'writeFailed') return t('converter.error.writeFailed');
        if (e.detail.startsWith('pdf-worker')) return t('converter.error.pdfWorker');
        return t('converter.error.io');
    }
  }

  function noticeText(n: ConvertNotice): string {
    const parts: string[] = [];
    if (n.omittedFiles > 0) parts.push(t('converter.notice.omittedFiles', { n: n.omittedFiles, max: n.maxFiles }));
    if (n.omittedSkipped > 0) parts.push(t('converter.notice.omittedSkipped', { n: n.omittedSkipped }));
    if (n.entriesTruncated) parts.push(t('converter.notice.truncated', { max: n.maxEntries }));
    return parts.join(' ');
  }

  function chipsOf(report: ConvertReport | null): { label: string; title?: string; warn: boolean }[] {
    if (!report) return [];
    const out: { label: string; title?: string; warn: boolean }[] = [];
    if (report.emptyOutput) out.push({ label: t('converter.chip.empty'), warn: true });
    if (report.pagesWithoutText.length > 0)
      out.push({ label: t('converter.chip.pagesNoText', { pages: report.pagesWithoutText.join(', ') }), warn: true });
    if (report.warnings.length > 0)
      out.push({ label: t('converter.chip.warnings', { n: report.warnings.length }), title: report.warnings.join('\n'), warn: true });
    if (report.imagesFound > 0) out.push({ label: t('converter.chip.images', { n: report.imagesFound }), warn: false });
    return out;
  }

  async function start(paths: string[]) {
    if (paths.length === 0) return;
    error = null;
    try {
      await converter.start(paths, { recursive, overwrite, outputDir, naming });
    } catch (e) {
      error = startErrorText(e);
      console.error(e);
    }
  }

  async function pickFiles() {
    try {
      const paths = await converter.pickFiles(t('converter.pickFilesTitle'), t('converter.filterName'));
      if (paths) await start(paths);
    } catch (e) {
      error = startErrorText(e);
      console.error(e);
    }
  }

  async function pickFolder() {
    try {
      const folder = await api.pickFolder(t('converter.pickFolderTitle'));
      if (folder) await start([folder]);
    } catch (e) {
      error = t('converter.startFailed');
      console.error(e);
    }
  }

  async function chooseOutput() {
    try {
      const folder = await api.pickFolder(t('converter.pickOutputTitle'), outputDir);
      if (folder) outputDir = folder;
    } catch (e) {
      error = t('converter.startFailed');
      console.error(e);
    }
  }

  async function retry(row: ConvertProgress) {
    error = null;
    try {
      await converter.retry(row.job, row.file);
    } catch (e) {
      error = startErrorText(e);
      console.error(e);
    }
  }

  async function cancelAll() {
    const jobs = new Set(rows.filter((r) => r.state === 'queued' || r.state === 'running').map((r) => r.job));
    for (const job of jobs) {
      await converter.cancel(job).catch((e) => console.error(e));
    }
  }

  async function showPreview(row: ConvertProgress) {
    if (!row.output) return;
    error = null;
    try {
      const doc = await converter.readOutput(row.output);
      preview = { file: row.output, text: doc.text, truncated: doc.truncated, size: doc.size };
    } catch (e) {
      error = readErrorText(e);
    }
  }

  async function openFolder() {
    if (!lastOutput) return;
    await converter.openOutputDir(lastOutput).catch((e) => {
      error = readErrorText(e);
    });
  }

  function clearList() {
    if (busy) return;
    rows = [];
    rowIndex.clear();
    notices = [];
    preview = null;
  }

  onMount(() => {
    const unlisten: Promise<UnlistenFn>[] = [];
    converter
      .state()
      .then((i) => {
        info = i;
        recursive = i.settings.recursive;
        overwrite = i.settings.overwrite;
        naming = i.settings.naming;
        outputDir = i.settings.outputDir;
      })
      .catch((e) => {
        error = startErrorText(e);
        console.error(e);
      });
    unlisten.push(onConvertProgress(upsert));
    unlisten.push(
      onConvertJobNotice((n) => {
        const text = noticeText(n);
        if (text) notices = [...notices, text].slice(-5);
      }),
    );
    unlisten.push(
      getCurrentWebview().onDragDropEvent((event) => {
        const p = event.payload;
        if (p.type === 'enter' || p.type === 'over') dragging = true;
        else if (p.type === 'leave') dragging = false;
        else {
          dragging = false;
          void start(p.paths);
        }
      }),
    );
    return () => {
      for (const u of unlisten) void u.then((f) => f());
    };
  });

  function onKeydown(e: KeyboardEvent) {
    if (e.key === 'Escape') void api.closeCurrentWindow();
  }
</script>

<svelte:window onkeydown={onKeydown} />

<div class="page">
  <TitleBar title={t('module.converter')} />
  <main class="body">
    <section class="drop" class:dragging class:compact={rows.length > 0}>
      <p class="drop-text">{t('converter.drop')}</p>
      <p class="faint small">{t('converter.formats', { formats: info?.extensions.join(', ') ?? '' })}</p>
      <div class="actions">
        <button class="primary" onclick={pickFiles}>{t('converter.pickFiles')}</button>
        <button onclick={pickFolder}>{t('converter.pickFolder')}</button>
      </div>
    </section>

    <section class="options">
      <div class="opt">
        <span>{t('converter.recursive')}</span>
        <Toggle bind:checked={recursive} label={t('converter.recursive')} />
      </div>
      <div class="opt">
        <span>{t('converter.overwrite')}</span>
        <Toggle bind:checked={overwrite} label={t('converter.overwrite')} />
      </div>
      <label class="opt">
        <span>{t('converter.naming')}</span>
        <select bind:value={naming}>
          <option value="stemThenFullName">{t('settings.converter.naming.stem')}</option>
          <option value="fullName">{t('settings.converter.naming.full')}</option>
        </select>
      </label>
      <label class="opt disabled" title={t('converter.ocrSoon')}>
        <input type="checkbox" disabled />
        <span>{t('converter.ocr')}</span>
        <span class="faint small">{t('converter.ocrSoon')}</span>
      </label>
    </section>

    <section class="outrow">
      <span class="faint">{t('converter.outputFolder')}</span>
      <span class="mono path" title={outputDir ?? ''}>{outputDir ?? t('converter.outputNearOriginal')}</span>
      <button class="ghost" onclick={chooseOutput}>{t('settings.converter.pick')}</button>
      {#if outputDir}
        <button class="ghost" onclick={() => (outputDir = null)}>{t('converter.outputNearOriginal')}</button>
      {/if}
    </section>

    {#if error}
      <div class="banner" role="alert">{error}</div>
    {/if}
    {#each notices as notice, i (i)}
      <div class="banner" role="status">{notice}</div>
    {/each}

    <section class="queue" aria-label={t('converter.queue')}>
      {#if rows.length === 0}
        <p class="faint empty">{t('converter.empty')}</p>
      {:else}
        <table>
          <thead>
            <tr>
              <th>{t('converter.colFile')}</th>
              <th>{t('converter.colState')}</th>
              <th>{t('converter.colResult')}</th>
            </tr>
          </thead>
          <tbody>
            {#each rows as row (keyOf(row))}
              <tr class={`st-${row.state}`}>
                <td class="file" title={row.file}>{baseName(row.file)}</td>
                <td class="state">{t(STATES[row.state])}</td>
                <td class="result">
                  {#if row.state === 'skipped'}
                    <span class="faint">{reasonText(row.reason)}</span>
                    {#if row.reason === 'cancelled'}
                      <button class="link" onclick={() => retry(row)}>{t('converter.retry')}</button>
                    {/if}
                  {:else if row.state === 'failed'}
                    <span class="err">{errorText(row.error)}</span>
                    <button class="link" onclick={() => retry(row)}>{t('converter.retry')}</button>
                  {:else if row.state === 'done'}
                    <button class="link" onclick={() => showPreview(row)}>{t('converter.preview')}</button>
                    {#each chipsOf(row.report) as chip (chip.label)}
                      <span class="chip" class:warn={chip.warn} title={chip.title ?? ''}>{chip.label}</span>
                    {/each}
                  {/if}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </section>

    {#if preview}
      <section class="preview">
        <div class="preview-head">
          <span class="mono small faint" title={preview.file}>{preview.file}</span>
          <button class="ghost" onclick={() => (preview = null)}>{t('common.close')}</button>
        </div>
        {#if preview.truncated}
          <p class="faint small">{t('converter.previewTruncated', { size: preview.size })}</p>
        {/if}
        <pre class="mono selectable">{preview.text}</pre>
      </section>
    {/if}

    <footer class="bar">
      <span class="faint small" role="status" aria-live="polite">{summary}</span>
      <span class="spacer"></span>
      {#if busy}
        <button onclick={cancelAll}>{t('converter.cancel')}</button>
      {:else if rows.length > 0}
        <button class="ghost" onclick={clearList}>{t('converter.clear')}</button>
      {/if}
      <button disabled={!lastOutput} onclick={openFolder}>{t('converter.openFolder')}</button>
    </footer>
  </main>
</div>

<style>
  .page {
    height: 100vh;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .body {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 12px 16px;
  }
  .drop {
    border: 1px dashed var(--border-strong);
    border-radius: var(--radius-lg);
    padding: 16px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    text-align: center;
  }
  .drop.compact {
    padding: 8px 12px;
    flex-direction: row;
    justify-content: space-between;
    text-align: left;
  }
  .drop.dragging {
    border-color: var(--accent);
    background: var(--bg-elev);
  }
  .drop-text {
    margin: 0;
    font-size: 15px;
  }
  .drop.compact .drop-text {
    font-size: 13px;
  }
  .drop.compact .small {
    display: none;
  }
  .actions {
    display: flex;
    gap: 8px;
  }
  .small {
    font-size: 12px;
  }
  .options {
    display: flex;
    flex-wrap: wrap;
    gap: 14px 22px;
    align-items: center;
  }
  .opt {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
  }
  .opt.disabled {
    opacity: 0.6;
  }
  .outrow {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    min-width: 0;
  }
  .path {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-dim);
  }
  .queue {
    flex: 1;
    min-height: 90px;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .empty {
    margin: 0;
    padding: 16px;
    text-align: center;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }
  th,
  td {
    text-align: left;
    padding: 5px 8px;
    border-bottom: 1px solid var(--border);
    vertical-align: middle;
  }
  th {
    position: sticky;
    top: 0;
    background: var(--bg-elev);
    font-weight: 600;
    color: var(--text-dim);
  }
  .file {
    max-width: 220px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--mono);
  }
  .state {
    white-space: nowrap;
  }
  .st-failed .state {
    color: var(--danger);
  }
  .st-done .state {
    color: var(--ok);
  }
  .err {
    color: var(--danger);
    margin-right: 6px;
  }
  .chip {
    display: inline-block;
    margin: 0 4px 2px 0;
    padding: 1px 6px;
    border-radius: 999px;
    background: var(--bg-hover);
    color: var(--text-dim);
    white-space: nowrap;
  }
  .chip.warn {
    background: var(--warn-bg);
    color: var(--warn);
  }
  .preview {
    max-height: 170px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-height: 0;
  }
  .preview-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .preview pre {
    margin: 0;
    overflow: auto;
    flex: 1;
    min-height: 0;
    padding: 8px;
    background: var(--bg-elev);
    border-radius: var(--radius);
    font-size: 12px;
    white-space: pre-wrap;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .spacer {
    flex: 1;
  }
</style>
