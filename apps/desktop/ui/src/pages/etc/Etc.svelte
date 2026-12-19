<script lang="ts">
  // Calculadora ETC: pop-up flotante como ClipNotes (atajo para mostrar/ocultar, Esc lo oculta, se oculta al
  // perder el foco salvo con la chincheta). El cálculo lo hace `ac_marine::compute_etc` con los parámetros de
  // este cálculo; los predeterminados se editan en Configuración → ETC (engranaje) o se guardan desde aquí.
  // Al volver a mostrarse se recalcula: «ahora» y las horas estimadas no deben quedarse viejas.
  import { onMount } from 'svelte';
  import PopupBar from '../../lib/PopupBar.svelte';
  import {
    api,
    marine,
    type EtcInput,
    type EtcParams,
    type EtcResult,
    type MarineError,
    type MarineSaveError,
  } from '../../lib/api';
  import { t, type MessageKey } from '../../lib/i18n.svelte';
  import { copyText, epochParts, fieldOf, fixed, formatEpoch, marineErrorText } from '../../lib/marine';

  /** Constantes originales de la calculadora (se usan al restaurar). */
  const ORIGINAL: EtcParams = {
    stepMinutes: 10,
    deadTimeBaseHours: 1,
    intermediateStepDeduction: 1,
    unberthingHours: 4,
    underwaterInspectionHours: 6,
  };

  let total = $state('');
  let loaded = $state('');
  let trimming = $state('');
  let rate = $state('');
  let steps = $state('');
  let params = $state<EtcParams>({ ...ORIGINAL });
  let result = $state<EtcResult | null>(null);
  let fieldErrors = $state<Record<string, string>>({});
  let generalError = $state('');
  let paramsNotice = $state<{ ok: boolean; text: string } | null>(null);
  let requestSeq = 0;
  let totalInput = $state<HTMLInputElement | null>(null);
  let copied = $state(false);
  let copiedTimer = 0;

  const PARAM_FIELDS: (keyof EtcParams)[] = [
    'stepMinutes',
    'deadTimeBaseHours',
    'intermediateStepDeduction',
    'unberthingHours',
    'underwaterInspectionHours',
  ];

  /** Los campos numéricos vacíos o escritos a medias dan `null`: no se calcula hasta que sean números. */
  // El descuento es un entero no negativo (Rust lo recibe como u32); el resto, números no negativos.
  const paramsValid = $derived(
    PARAM_FIELDS.every((k) => typeof params[k] === 'number' && Number.isFinite(params[k]) && params[k] >= 0) &&
      Number.isInteger(params.intermediateStepDeduction) &&
      params.stepMinutes > 0,
  );

  const cargoEmpty = $derived([total, loaded, trimming, rate, steps].every((v) => v.trim() === ''));

  async function calculate(): Promise<void> {
    const seq = ++requestSeq;
    if (!paramsValid) {
      result = null;
      fieldErrors = {};
      generalError = t('marine.err.invalidParam', { name: t('marine.etc.params') });
      return;
    }
    const input: EtcInput = {
      totalCargo: total,
      loadedCargo: loaded,
      trimmingCargo: trimming,
      loadingRate: rate,
      stepsRemaining: steps,
    };
    try {
      const r = await marine.etc(input, { ...params });
      if (seq !== requestSeq) return;
      result = r;
      fieldErrors = {};
      generalError = '';
    } catch (e) {
      if (seq !== requestSeq) return;
      const err = e as MarineError;
      result = null;
      const field = fieldOf(err);
      fieldErrors = field ? { [field]: marineErrorText(err) } : {};
      generalError = field ? '' : marineErrorText(err);
    }
  }

  async function saveDefaults(): Promise<void> {
    paramsNotice = null;
    if (!paramsValid) {
      paramsNotice = { ok: false, text: marineErrorText({ code: 'invalidParam', name: t('marine.etc.params') }) };
      return;
    }
    try {
      await marine.saveEtc({ ...params });
      paramsNotice = { ok: true, text: t('marine.etc.saved') };
    } catch (e) {
      const failure = e as MarineSaveError;
      paramsNotice = {
        ok: false,
        text: failure.kind === 'invalid' ? marineErrorText(failure.error) : t('marine.etc.saveFailed'),
      };
    }
  }

  onMount(() => {
    marine
      .settings()
      .then((m) => {
        params = { ...m.etc };
      })
      .catch(() => {});
  });

  // Cualquier cambio en las cargas o en los parámetros recalcula (la última petición gana). Con todos los
  // campos de carga vacíos no se muestra error: la ventana se abre limpia.
  $effect(() => {
    void [total, loaded, trimming, rate, steps];
    for (const k of PARAM_FIELDS) void params[k];
    paramsNotice = null;
    if (cargoEmpty) {
      result = null;
      fieldErrors = {};
      generalError = '';
      return;
    }
    void calculate();
  });

  const hours = (h: number) => `${fixed(h, 2)} h`;

  /** Hitos en orden cronológico, con lo que falta desde «ahora». */
  const timeline = $derived.by(() => {
    if (!result) return [];
    const r = result;
    const items: { key: MessageKey; epoch: number; hi: boolean }[] = [
      { key: 'marine.etc.estIntermediate', epoch: r.intermediateEpoch, hi: false },
      { key: 'marine.etc.etc', epoch: r.etcEpoch, hi: true },
      { key: 'marine.etc.estUnberthing', epoch: r.unberthingEpoch, hi: false },
      { key: 'marine.etc.estUnderwater', epoch: r.underwaterInspectionEpoch, hi: false },
    ];
    return items
      .sort((a, b) => a.epoch - b.epoch)
      .map((i) => ({ ...i, parts: epochParts(i.epoch), inH: (i.epoch - r.nowEpoch) / 3600 }));
  });
  const etcParts = $derived(result ? epochParts(result.etcEpoch) : null);

  async function copyResult(): Promise<void> {
    if (!result) return;
    const r = result;
    const lines = [
      `${t('marine.etc.etc')}: ${formatEpoch(r.etcEpoch)} (${hours(r.totalCompletionTimeH)})`,
      `${t('marine.etc.estIntermediate')}: ${formatEpoch(r.intermediateEpoch)} (${hours(r.timeToIntermediateH)})`,
      `${t('marine.etc.estUnberthing')}: ${formatEpoch(r.unberthingEpoch)}`,
      `${t('marine.etc.estUnderwater')}: ${formatEpoch(r.underwaterInspectionEpoch)}`,
      `${t('marine.etc.total')}: ${fixed(r.totalCargo, 2)} · ${t('marine.etc.loaded')}: ${fixed(r.loadedCargo, 2)} · ${t('marine.etc.rate')}: ${fixed(r.loadingRate, 2)}`,
    ];
    if (await copyText(lines.join('\n'))) {
      copied = true;
      clearTimeout(copiedTimer);
      copiedTimer = window.setTimeout(() => (copied = false), 1500);
    }
  }

  function onKeydown(e: KeyboardEvent): void {
    if (e.key === 'Escape') {
      e.preventDefault();
      void api.closeCurrentWindow();
    }
  }

  // Al volver a mostrarse: recalcula (la hora actual cambió) y lleva el cursor al primer campo.
  function onWindowFocus(): void {
    if (!cargoEmpty) void calculate();
    if (document.activeElement === document.body || document.activeElement == null) totalInput?.focus();
  }
</script>

<svelte:window onkeydown={onKeydown} onfocus={onWindowFocus} />

<div class="popup">
  <PopupBar title={t('marine.etc.title')} settingsTab="etc">
    {#snippet actions()}
      <button
        class="pb"
        disabled={!result}
        title={copied ? t('popup.copied') : t('popup.copy')}
        aria-label={copied ? t('popup.copied') : t('popup.copy')}
        onclick={copyResult}
      >
        {#if copied}
          <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="M3 8.5 6.5 12 13 4.5" fill="none" stroke="currentColor" stroke-width="1.6" /></svg>
        {:else}
          <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><rect x="5" y="5" width="8.5" height="9" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.2" /><path d="M10.5 3.5V3a1.5 1.5 0 0 0-1.5-1.5H4A1.5 1.5 0 0 0 2.5 3v6.5A1.5 1.5 0 0 0 4 11h.5" fill="none" stroke="currentColor" stroke-width="1.2" /></svg>
        {/if}
      </button>
    {/snippet}
  </PopupBar>

  <main class="content">
    <section class="box">
      <div class="fields">
        <label class="field wide">
          <span class="lab">{t('marine.etc.total')}</span>
          <input
            bind:this={totalInput}
            type="text"
            spellcheck="false"
            placeholder="50000 / 40000+10000"
            title={t('marine.etc.totalHint')}
            bind:value={total}
            aria-invalid={fieldErrors.totalCargo ? 'true' : undefined}
          />
          {#if fieldErrors.totalCargo}<span class="err" role="alert">{fieldErrors.totalCargo}</span>{/if}
        </label>
        <label class="field">
          <span class="lab">{t('marine.etc.loaded')}</span>
          <input type="text" spellcheck="false" placeholder="20000" bind:value={loaded} aria-invalid={fieldErrors.loadedCargo ? 'true' : undefined} />
          {#if fieldErrors.loadedCargo}<span class="err" role="alert">{fieldErrors.loadedCargo}</span>{/if}
        </label>
        <label class="field">
          <span class="lab">{t('marine.etc.trimming')}</span>
          <input type="text" spellcheck="false" placeholder="5000" bind:value={trimming} aria-invalid={fieldErrors.trimmingCargo ? 'true' : undefined} />
          {#if fieldErrors.trimmingCargo}<span class="err" role="alert">{fieldErrors.trimmingCargo}</span>{/if}
        </label>
        <label class="field">
          <span class="lab">{t('marine.etc.rate')}</span>
          <input type="text" spellcheck="false" placeholder="1500" bind:value={rate} aria-invalid={fieldErrors.loadingRate ? 'true' : undefined} />
          {#if fieldErrors.loadingRate}<span class="err" role="alert">{fieldErrors.loadingRate}</span>{/if}
        </label>
        <label class="field">
          <span class="lab">{t('marine.etc.steps')}</span>
          <input type="text" spellcheck="false" placeholder="3" bind:value={steps} aria-invalid={fieldErrors.stepsRemaining ? 'true' : undefined} />
          {#if fieldErrors.stepsRemaining}<span class="err" role="alert">{fieldErrors.stepsRemaining}</span>{/if}
        </label>
      </div>
      <p class="hint">{t('marine.etc.totalHint')}</p>
      {#if generalError}<p class="err block" role="alert">{generalError}</p>{/if}
    </section>

    {#if result && etcParts}
      <section class="box hero" aria-live="polite">
        <div class="hero-label">{t('marine.etc.etc')}</div>
        <div class="hero-row selectable">
          <span class="hero-time">{etcParts.time}</span>
          <span class="hero-date">{etcParts.date}-{etcParts.year}</span>
          <span class="hero-in">{t('marine.etc.inHours', { h: fixed(result.totalCompletionTimeH, 2) })}</span>
        </div>
      </section>

      <section class="box">
        <h2>{t('marine.etc.timeline')}</h2>
        <ol class="timeline selectable">
          <li class="now">
            <span class="tl-dot"></span>
            <span class="tl-name">{t('marine.etc.now')}</span>
            <span class="tl-when">{epochParts(result.nowEpoch).time} · {epochParts(result.nowEpoch).date}</span>
            <span class="tl-in"></span>
          </li>
          {#each timeline as item (item.key)}
            <li class:hi={item.hi}>
              <span class="tl-dot"></span>
              <span class="tl-name">{t(item.key)}</span>
              <span class="tl-when">{item.parts.time} · {item.parts.date}</span>
              <span class="tl-in">+{fixed(item.inH, 2)} h</span>
            </li>
          {/each}
        </ol>
      </section>

      <details class="box">
        <summary>{t('marine.etc.details')}</summary>
        <dl class="rows selectable">
          <div><dt>{t('marine.etc.cargoBefore')}</dt><dd>{fixed(result.cargoBeforeIntermediate, 2)} MT</dd></div>
          <div><dt>{t('marine.etc.loadingTime')}</dt><dd>{hours(result.loadingTimeH)}</dd></div>
          <div><dt>{t('marine.etc.deadTime')}</dt><dd>{hours(result.deadTimeH)}</dd></div>
          <div class="hi"><dt>{t('marine.etc.totalTime')}</dt><dd>{hours(result.totalCompletionTimeH)}</dd></div>
          <div><dt>{t('marine.etc.loadingBefore')}</dt><dd>{hours(result.loadingTimeBeforeIntermediateH)}</dd></div>
          <div><dt>{t('marine.etc.waiting')}</dt><dd>{hours(result.intermediateWaitingTimeH)}</dd></div>
          <div class="hi"><dt>{t('marine.etc.toIntermediate')}</dt><dd>{hours(result.timeToIntermediateH)}</dd></div>
        </dl>
      </details>
    {:else if !generalError}
      <div class="placeholder">{t('marine.etc.placeholder')}</div>
    {/if}

    <details class="box">
      <summary>
        {t('marine.etc.params')}
        <span class="psum">
          {t('marine.etc.paramsSummary', {
            step: params.stepMinutes ?? '—',
            base: params.deadTimeBaseHours ?? '—',
            ded: params.intermediateStepDeduction ?? '—',
            unb: params.unberthingHours ?? '—',
            uw: params.underwaterInspectionHours ?? '—',
          })}
        </span>
      </summary>
      <p class="hint">{t('marine.etc.paramsHint')}</p>
      <div class="fields params">
        <label class="field">
          <span class="lab">{t('marine.etc.stepMinutes')}</span>
          <input type="number" min="1" step="1" bind:value={params.stepMinutes} />
        </label>
        <label class="field">
          <span class="lab">{t('marine.etc.deadTimeBase')}</span>
          <input type="number" min="0" step="0.5" bind:value={params.deadTimeBaseHours} />
        </label>
        <label class="field">
          <span class="lab">{t('marine.etc.deduction')}</span>
          <input type="number" min="0" step="1" bind:value={params.intermediateStepDeduction} />
        </label>
        <label class="field">
          <span class="lab">{t('marine.etc.unberthing')}</span>
          <input type="number" min="0" step="0.5" bind:value={params.unberthingHours} />
        </label>
        <label class="field">
          <span class="lab">{t('marine.etc.underwater')}</span>
          <input type="number" min="0" step="0.5" bind:value={params.underwaterInspectionHours} />
        </label>
      </div>
      <div class="actions">
        <button type="button" class="ghost" onclick={() => (params = { ...ORIGINAL })}>{t('marine.etc.restoreOriginal')}</button>
        <button type="button" class="primary" onclick={saveDefaults}>{t('marine.etc.saveDefaults')}</button>
      </div>
      {#if paramsNotice}
        <p class="notice" class:ok={paramsNotice.ok} class:bad={!paramsNotice.ok} role="status">{paramsNotice.text}</p>
      {/if}
    </details>
  </main>
</div>

<style>
  .popup { display: flex; flex-direction: column; height: 100vh; color: var(--text); font-family: var(--font); }
  .content { flex: 1; min-height: 0; overflow: auto; display: flex; flex-direction: column; gap: 10px; padding: 10px; }
  .box { background: var(--bg-elev); border: 1px solid var(--border); border-radius: var(--radius-lg); padding: 10px 12px; min-width: 0; }
  h2 { margin: 0 0 8px; font: 600 11px/1 var(--font); letter-spacing: 0.1em; text-transform: uppercase; color: var(--text-dim); }
  .fields { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 8px 10px; }
  .field { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .field.wide { grid-column: 1 / -1; }
  .fields.params { grid-template-columns: repeat(auto-fill, minmax(160px, 1fr)); margin-top: 8px; }
  @media (max-width: 560px) { .fields { grid-template-columns: repeat(2, minmax(0, 1fr)); } }
  .lab { font-size: 12px; color: var(--text-dim); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  input { font: 500 15px/1 var(--mono); padding: 6px 9px; min-width: 0; user-select: text; }
  input[type='number'] {
    color: var(--text);
    background: var(--bg-elev-2);
    border: 1px solid var(--border-strong);
    border-bottom-color: var(--text-faint);
    border-radius: var(--radius);
    min-height: 32px;
    outline: none;
  }
  input[type='number']:focus { border-bottom: 2px solid var(--accent); }
  input[aria-invalid='true'] { border-color: var(--warn); }
  .hint { margin: 6px 0 0; font-size: 11px; color: var(--text-faint); }
  .err { font-size: 12px; color: var(--warn); }
  .err.block { margin: 6px 0 0; }
  .selectable { user-select: text; }

  .hero { border-color: var(--accent); background: linear-gradient(180deg, rgba(76, 194, 255, 0.1), var(--bg-elev)); }
  .hero-label { font: 600 11px/1 var(--font); letter-spacing: 0.1em; text-transform: uppercase; color: var(--accent); }
  .hero-row { display: flex; align-items: baseline; gap: 10px; flex-wrap: wrap; margin-top: 6px; }
  .hero-time { font: 600 40px/1 var(--font); font-variant-numeric: tabular-nums; }
  .hero-date { font: 500 16px var(--mono); color: var(--text-dim); }
  .hero-in { margin-left: auto; font: 500 13px var(--mono); color: var(--text-dim); }

  .timeline { list-style: none; margin: 0; padding: 0; display: grid; gap: 2px; position: relative; }
  .timeline li { display: grid; grid-template-columns: 14px minmax(0, 1fr) auto 64px; align-items: center; gap: 8px; padding: 5px 6px; border-radius: var(--radius); }
  .timeline li.hi { background: var(--bg); }
  .tl-dot { width: 9px; height: 9px; border-radius: 50%; border: 2px solid var(--text-faint); justify-self: center; }
  .timeline li.now .tl-dot { background: var(--text-faint); }
  .timeline li.hi .tl-dot { border-color: var(--accent); background: var(--accent); }
  .tl-name { font-size: 13px; color: var(--text-dim); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .timeline li.hi .tl-name { color: var(--text); font-weight: 600; }
  .tl-when { font: 600 13px var(--mono); font-variant-numeric: tabular-nums; }
  .tl-in { font: 12px var(--mono); color: var(--text-faint); text-align: right; }

  details > summary { cursor: pointer; font-size: 12px; color: var(--text-dim); display: flex; gap: 8px; align-items: baseline; flex-wrap: wrap; list-style: none; }
  details > summary::-webkit-details-marker { display: none; }
  details > summary::before { content: '▸'; display: inline-block; width: 10px; transition: transform 0.12s; }
  details[open] > summary::before { transform: rotate(90deg); }
  .psum { font: 11px var(--mono); color: var(--text-faint); }
  .rows { margin: 8px 0 0; display: grid; gap: 2px; }
  .rows > div { display: flex; justify-content: space-between; gap: 10px; padding: 4px 6px; border-bottom: 1px solid var(--border); }
  .rows > div.hi { background: var(--bg); border-radius: var(--radius); border-bottom: none; }
  dt { font-size: 12px; color: var(--text-dim); }
  dd { margin: 0; font: 600 13px var(--mono); font-variant-numeric: tabular-nums; text-align: right; }
  .actions { display: flex; gap: 8px; justify-content: flex-end; margin-top: 10px; }
  .notice { margin: 8px 0 0; font-size: 12px; }
  .notice.ok { color: var(--ok); } .notice.bad { color: var(--warn); }
  .placeholder { display: flex; align-items: center; justify-content: center; min-height: 120px; color: var(--text-faint); font-size: 13px; border: 1px dashed var(--border); border-radius: var(--radius-lg); }
</style>
