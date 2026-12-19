<script lang="ts">
  // Ventana del convertidor a Markdown (sin marco, persistente: Esc la oculta y conserva la cola).
  // - Las rutas llegan por arrastrar y soltar (Tauri), por los botones de elegir (diálogo nativo) o por
  //   la ventana de Configuración. El backend valida todo; aquí solo se muestra.
  // - Cada archivo tiene una fila que se actualiza con `converter-progress` (clave: trabajo + índice).
  // - El OCR depende de `info.ocrAvailable`: sin motor o modelos el interruptor queda desactivado con una pista.
  import { onMount } from 'svelte';
  import { getCurrentWebview } from '@tauri-apps/api/webview';
  import { type UnlistenFn } from '@tauri-apps/api/event';
  import TitleBar from '../../lib/TitleBar.svelte';
  import Toggle from '../../lib/Toggle.svelte';
  import {
    api,
    converter,
    markitdown,
    onConvertJobNotice,
    onConvertProgress,
    type ConvertError,
    type ConvertNotice,
    type ConvertProgress,
    type ConvertReport,
    type ConverterInfo,
    type OutputNaming,
    type RiskFile,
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
    removedByUser: 'converter.reason.removedByUser',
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
    pendingNotFound: 'converter.start.pendingNotFound',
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
  let ocrEnabled = $state(false);
  let ocrEmbedded = $state(false);
  /** Motor OCR listo (ejecutable del worker y modelos). Sin info aún, se trata como no disponible. */
  const ocrAvailable = $derived(info?.ocrAvailable ?? false);
  /** OCR efectivo para los trabajos: activo en ajustes y disponible. */
  const ocrOn = $derived(ocrEnabled && ocrAvailable);
  /** Interruptor de imágenes embebidas: activo solo si el ajuste está activo y el motor disponible. */
  const ocrEmbeddedOn = $derived(ocrEmbedded && ocrAvailable);
  /** MarkItDown: interruptor guardado y si hay endpoint configurado o servicio local (sin ellos no se intenta). */
  let markitdownEnabled = $state(true);
  let markitdownConfigured = $state(false);
  const markitdownOn = $derived(markitdownEnabled && markitdownConfigured);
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
        return e.detail === 'pdfBytes' ? t('converter.error.pdfBytes') : t('converter.error.limit');
      case 'ocrUnavailable':
        return t('converter.error.ocrUnavailable');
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

  /** Avisos sin valor (`nombre`), tal como los emite `ac-convert` (`ctx.warn`). */
  const SIMPLE_WARNINGS: Record<string, MessageKey> = {
    encodingLossy: 'converter.warning.encodingLossy',
    ocrUnavailable: 'converter.warning.ocrUnavailable',
    markitdownUnavailable: 'converter.warning.markitdownUnavailable',
    markitdownFailed: 'converter.warning.markitdownFailed',
    emlHtmlFailed: 'converter.warning.emlHtmlFailed',
    emlNoBody: 'converter.warning.emlNoBody',
    epubMissingItem: 'converter.warning.epubMissingItem',
    epubUnsafePath: 'converter.warning.epubUnsafePath',
    epubChapterFailed: 'converter.warning.epubChapterFailed',
    duplicateKeys: 'converter.warning.duplicateKeys',
    outputTruncated: 'converter.warning.outputTruncated',
    pptTruncated: 'converter.warning.pptTruncated',
    msgUnreadable: 'converter.warning.msgUnreadable',
    msgBodyRtfOnly: 'converter.warning.msgBodyRtfOnly',
    msgHtmlFailed: 'converter.warning.msgHtmlFailed',
    msgStreamTruncated: 'converter.warning.msgStreamTruncated',
    msgAttachmentDepth: 'converter.warning.msgAttachmentDepth',
    msgAttachmentUnreadable: 'converter.warning.msgAttachmentUnreadable',
  };

  /** Texto de un código de aviso `nombre` o `nombre:valor` (los desconocidos se muestran tal cual). */
  function warningText(code: string): string {
    const i = code.indexOf(':');
    const name = i < 0 ? code : code.slice(0, i);
    const value = i < 0 ? '' : code.slice(i + 1);
    if (Object.hasOwn(SIMPLE_WARNINGS, name)) return t(SIMPLE_WARNINGS[name]);
    switch (name) {
      case 'ocrPageError':
        return t('converter.warning.ocrPageError', { n: value });
      case 'ocrImageError':
        return t('converter.warning.ocrImageError', { n: value });
      case 'ocrPageFallback':
        return t('converter.warning.ocrPageFallback', { n: value });
      case 'imagesSkipped':
        return t('converter.warning.imagesSkipped', { n: value });
      case 'pdfPageError':
        return t('converter.warning.pdfPageError', { n: value });
      case 'sheetUnreadable':
        return t('converter.warning.sheetUnreadable', { sheet: value });
      default:
        return t('converter.warning.unknown', { code });
    }
  }

  function chipsOf(report: ConvertReport | null): { label: string; title?: string; warn: boolean }[] {
    if (!report) return [];
    const out: { label: string; title?: string; warn: boolean }[] = [];
    if (report.emptyOutput) out.push({ label: t('converter.chip.empty'), warn: true });
    if (report.pagesWithoutText.length > 0)
      out.push({ label: t('converter.chip.pagesNoText', { pages: report.pagesWithoutText.join(', ') }), warn: true });
    if (report.warnings.length > 0)
      out.push({
        label: t('converter.chip.warnings', { n: report.warnings.length }),
        title: report.warnings.map(warningText).join('\n'),
        warn: true,
      });
    if (report.imagesFound > 0) out.push({ label: t('converter.chip.images', { n: report.imagesFound }), warn: false });
    const ocrPages = report.ocrPages.length;
    if (ocrPages + report.ocrImages + report.imagesSkipped > 0)
      out.push({
        label: t('converter.ocrSummary', { pages: ocrPages, images: report.ocrImages, skipped: report.imagesSkipped }),
        warn: false,
      });
    return out;
  }

  /** Aviso de archivos grandes pendiente: no se convierte nada hasta confirmar o cancelar. */
  let risk = $state<{
    pending: number;
    token: string;
    files: RiskFile[];
    thresholdBytes: number;
    overwriteFiles: string[];
  } | null>(null);
  /** Elemento que tenía el foco antes del aviso: se le devuelve al cerrarlo. */
  let riskReturnFocus: HTMLElement | null = null;

  function openRisk(next: NonNullable<typeof risk>) {
    const active = document.activeElement;
    riskReturnFocus = active instanceof HTMLElement ? active : null;
    risk = next;
  }

  function closeRisk() {
    risk = null;
    const back = riskReturnFocus;
    riskReturnFocus = null;
    queueMicrotask(() => back?.focus());
  }

  async function start(paths: string[]) {
    if (paths.length === 0) return;
    error = null;
    try {
      const out = await converter.start(paths, {
        recursive,
        overwrite,
        outputDir,
        naming,
        ocrEnabled: ocrOn,
        ocrEmbeddedImages: ocrEmbedded,
        markitdown: markitdownOn,
      });
      if (out.status === 'needsConfirmation') {
        openRisk({
          pending: out.pending,
          token: out.token,
          files: out.files,
          thresholdBytes: out.thresholdBytes,
          overwriteFiles: out.overwriteFiles,
        });
      }
    } catch (e) {
      error = startErrorText(e);
      console.error(e);
    }
  }

  /** Continúa el inicio pendiente. `remove` = rutas de riesgo que se quitan («Quitar»); vacío = todas. */
  async function confirmRisk(remove: string[]) {
    const r = risk;
    if (!r) return;
    closeRisk();
    error = null;
    try {
      await converter.startConfirmed(r.pending, r.token, remove);
    } catch (e) {
      error = startErrorText(e);
      console.error(e);
    }
  }

  function removeRiskFiles() {
    const r = risk;
    void confirmRisk(r ? r.files.map((f) => f.path) : []);
  }

  async function dismissRisk() {
    const r = risk;
    if (!r) return;
    closeRisk();
    await converter.discardPending(r.pending, r.token).catch((e) => console.error(e));
  }

  /** Foco inicial del aviso: su acción principal (así Tab y Enter no llegan a la ventana de detrás). */
  function focusOnMount(node: HTMLElement) {
    queueMicrotask(() => node.focus());
  }

  /** Mantiene el Tab dentro del aviso mientras está abierto. */
  function trapTab(e: KeyboardEvent) {
    const dialog = document.querySelector<HTMLElement>('.risk');
    if (!dialog) return;
    const items = [...dialog.querySelectorAll<HTMLElement>('button:not([disabled]), [tabindex="0"]')];
    const first = items[0];
    const last = items[items.length - 1];
    if (!first || !last) return;
    const active = document.activeElement;
    const inside = active instanceof Node && dialog.contains(active);
    if (e.shiftKey && (!inside || active === first)) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && (!inside || active === last)) {
      e.preventDefault();
      first.focus();
    }
  }

  /** Tamaño en MiB para mostrar, redondeado hacia arriba a dos decimales: un archivo que supera el umbral
   * nunca se ve como «70» (ni «70.00»). */
  function mebibytes(bytes: number): string {
    return (Math.ceil((bytes / (1024 * 1024)) * 100) / 100).toFixed(2).replace(/\.?0+$/, '');
  }

  /** Nombre del archivo y carpeta por separado: el nombre, lo más útil, no se pierde al recortar. */
  function splitPath(path: string): { base: string; dir: string } {
    const i = Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/'));
    return i < 0 ? { base: path, dir: '' } : { base: path.slice(i + 1), dir: path.slice(0, i + 1) };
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
    // Los ajustes de OCR se leen aparte: si `state()` falla, el interruptor sigue reflejando el ajuste guardado.
    api
      .getSettings()
      .then(async (s) => {
        ocrEnabled = s.converter.ocrEnabled;
        ocrEmbedded = s.converter.ocrEmbeddedImages;
        markitdownEnabled = s.converter.markitdown.enabled;
        // Sin dirección propia vale el servicio local del instalador.
        markitdownConfigured =
          s.converter.markitdown.endpoint.trim() !== '' ||
          (await markitdown.localStatus().catch(() => null))?.installed === true;
      })
      .catch((e) => console.error(e));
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
    if (risk && e.key === 'Tab') {
      trapTab(e);
      return;
    }
    if (e.key !== 'Escape') return;
    // Con el aviso abierto, Esc cancela el aviso (no cierra la ventana ni convierte nada).
    if (risk) void dismissRisk();
    else void api.closeCurrentWindow();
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
      <div class="opt">
        <span>{t('converter.ocr')}</span>
        <Toggle bind:checked={() => ocrOn, (v) => (ocrEnabled = v)} label={t('converter.ocr')} disabled={!ocrAvailable} />
      </div>
      {#if ocrOn}
        <div class="opt">
          <span>{t('settings.converter.ocrImages')}</span>
          <Toggle
            bind:checked={() => ocrEmbeddedOn, (v) => (ocrEmbedded = v)}
            label={t('settings.converter.ocrImages')}
            disabled={!ocrAvailable}
          />
        </div>
      {/if}
      {#if markitdownConfigured}
        <div class="opt">
          <span>{t('converter.markitdown')}</span>
          <Toggle
            bind:checked={() => markitdownOn, (v) => (markitdownEnabled = v)}
            label={t('converter.markitdown')}
          />
        </div>
      {/if}
    </section>
    {#if info && !info.ocrAvailable}
      <p class="faint small hint">{t('converter.ocrUnavailable')}</p>
    {/if}
    {#if !markitdownConfigured}
      <p class="faint small hint">{t('converter.markitdownNotConfigured')}</p>
    {/if}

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
                    {#if row.engine}
                      <span class="chip">
                        {t(row.engine === 'markitdown' ? 'converter.engine.markitdown' : 'converter.engine.offline')}
                      </span>
                    {/if}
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

  {#if risk}
    <div class="backdrop" role="presentation">
      <div class="risk" role="dialog" aria-modal="true" aria-labelledby="risk-title" tabindex="-1">
        <h3 id="risk-title">
          {risk.files.length > 0 ? t('converter.risk.title') : t('converter.overwrite.title')}
        </h3>
        {#if risk.files.length > 0}
          <p class="risk-msg">
            {t('converter.risk.message', { n: risk.files.length, mib: mebibytes(risk.thresholdBytes) })}
          </p>
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <div class="risk-scroll" role="region" aria-label={t('converter.risk.listLabel')} tabindex="0">
            <ul class="risk-list">
              {#each risk.files as f (f.path)}
                {@const parts = splitPath(f.path)}
                <li title={f.path}>
                  <span class="risk-text">
                    <span class="risk-name">{parts.base}</span>
                    <span class="risk-dir faint small">{parts.dir}</span>
                  </span>
                  <span class="faint small risk-size">{mebibytes(f.size)} {t('converter.unit.mib')}</span>
                </li>
              {/each}
            </ul>
          </div>
        {/if}
        {#if risk.overwriteFiles.length > 0}
          <p class="risk-msg">
            {t('converter.overwrite.message', { n: risk.overwriteFiles.length })}
          </p>
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <div class="risk-scroll" role="region" aria-label={t('converter.overwrite.title')} tabindex="0">
            <ul class="risk-list">
              {#each risk.overwriteFiles as p (p)}
                {@const parts = splitPath(p)}
                <li title={p}>
                  <span class="risk-text">
                    <span class="risk-name">{parts.base}</span>
                    <span class="risk-dir faint small">{parts.dir}</span>
                  </span>
                </li>
              {/each}
            </ul>
          </div>
        {/if}
        <div class="risk-actions">
          <button use:focusOnMount onclick={dismissRisk}>{t('converter.risk.cancel')}</button>
          {#if risk.files.length > 0}
            <button onclick={removeRiskFiles}>{t('converter.risk.remove')}</button>
          {/if}
          <button class="primary" onclick={() => confirmRisk([])}>{t('converter.risk.continueAll')}</button>
        </div>
      </div>
    </div>
  {/if}
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.45);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    z-index: 50;
  }
  .risk {
    width: 100%;
    max-width: 440px;
    background: var(--bg-elev);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    box-shadow: 0 8px 28px rgba(0, 0, 0, 0.5);
    outline: none;
  }
  .risk h3 {
    font-size: 14px;
  }
  .risk-msg {
    margin: 0;
    color: var(--text-dim);
    font-size: 12px;
  }
  .risk-scroll {
    max-height: 180px;
    overflow: auto;
  }
  .risk-scroll:focus-visible {
    outline: 2px solid var(--border-strong);
    outline-offset: 2px;
  }
  .risk-list {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12px;
  }
  .risk-list li {
    display: flex;
    gap: 8px;
    align-items: flex-start;
    justify-content: space-between;
  }
  .risk-text {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
  }
  /* El nombre se muestra completo (envuelto); la carpeta debajo, también envuelta. Nunca se recorta. */
  .risk-name {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .risk-dir {
    overflow-wrap: anywhere;
  }
  .risk-size {
    white-space: nowrap;
  }
  .risk-actions {
    display: flex;
    gap: 8px;
    justify-content: flex-end;
    flex-wrap: wrap;
  }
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
  .hint {
    margin: 0;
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
