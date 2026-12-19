<script lang="ts">
  // Escora por manómetro: pop-up flotante como ClipNotes (atajo para mostrar/ocultar, Esc lo oculta, se oculta
  // al perder el foco salvo con la chincheta).
  // El cálculo lo hace el backend (`ac_marine::compute_heel`); aquí solo se anima el dibujo y se muestra.
  // Las lecturas admiten expresiones (40000+10000) y comas decimales. Cada cambio pide un cálculo nuevo;
  // una respuesta vieja nunca sobrescribe a una más reciente (contador de petición).
  import { onMount } from 'svelte';
  import PopupBar from '../../lib/PopupBar.svelte';
  import { api, marine, type HeelInput, type HeelResult, type MarineError } from '../../lib/api';
  import { t } from '../../lib/i18n.svelte';
  import { copyText, fieldOf, fixed, marineErrorText } from '../../lib/marine';

  const CX = 320;
  const CY = 270;
  /** Altura útil del tubo en el dibujo y cota de la base del manómetro. */
  const TUBE_H = 186;
  const Y0 = 232;
  /** Escalas «bonitas» del manómetro (cm), igual que la calculadora original. */
  const SCALES = [20, 30, 40, 50, 60, 80, 100, 150, 200, 300, 400, 500, 1000, 2000, 5000];

  function niceScale(maxReading: number): number {
    const need = maxReading * 1.15;
    for (const s of SCALES) if (s >= need) return s;
    return Math.ceil(need / 1000) * 1000;
  }

  /** Ondas del mar como trazado SVG que se desplaza con CSS. */
  function wave(y: number, amp: number, width: number, bottom: number): string {
    const x0 = -width;
    let x = x0;
    let d = `M${x0} ${y} Q${x + width / 4} ${y - amp} ${x + width / 2} ${y}`;
    x += width / 2;
    while (x < 640 + 2 * width) {
      d += ` T${x + width / 2} ${y}`;
      x += width / 2;
    }
    return `${d} L${x} ${bottom} L${x0} ${bottom} Z`;
  }
  const SEA_BACK = wave(CY - 4, 6, 200, 440);
  const SEA_FRONT = wave(CY + 1, 5, 160, 440);

  /** Graduación del transportador (±45° cada 5°; mayores cada 15°). */
  const PROTRACTOR = (() => {
    const r = 226;
    const out: { x1: number; y1: number; x2: number; y2: number; major: boolean; label?: { x: number; y: number; text: string; cls: string } }[] = [];
    for (let d = -45; d <= 45; d += 5) {
      const a = (d * Math.PI) / 180;
      const major = d % 15 === 0;
      const outer = r + (major ? 12 : 6);
      const tick = {
        x1: CX + r * Math.sin(a),
        y1: CY - r * Math.cos(a),
        x2: CX + outer * Math.sin(a),
        y2: CY - outer * Math.cos(a),
        major,
      };
      if (major) {
        const lr = r + 28;
        out.push({
          ...tick,
          label: {
            x: CX + lr * Math.sin(a),
            y: CY - lr * Math.cos(a),
            text: `${Math.abs(d)}°`,
            cls: d < 0 ? 'p' : d > 0 ? 's' : '',
          },
        });
      } else {
        out.push(tick);
      }
    }
    return out;
  })();
  const ARC = (() => {
    const r = 226;
    const a0 = (-45 * Math.PI) / 180;
    const a1 = (45 * Math.PI) / 180;
    return `M${(CX + r * Math.sin(a0)).toFixed(1)} ${(CY - r * Math.cos(a0)).toFixed(1)} A${r} ${r} 0 0 1 ${(CX + r * Math.sin(a1)).toFixed(1)} ${(CY - r * Math.cos(a1)).toFixed(1)}`;
  })();

  /** Cuña de color que marca el ángulo de escora. */
  function wedgePath(a: number): string {
    if (Math.abs(a) < 0.05) return '';
    const r = 200;
    const th = (a * Math.PI) / 180;
    const x = CX + r * Math.sin(th);
    const y = CY - r * Math.cos(th);
    return `M${CX} ${CY} L${CX} ${CY - r} A${r} ${r} 0 0 ${a > 0 ? 1 : 0} ${x.toFixed(2)} ${y.toFixed(2)} Z`;
  }

  // --- Entradas y resultado ---------------------------------------------------------------------
  let port = $state('22,0');
  let starboard = $state('28,0');
  let distance = $state('100');
  let invert = $state(false);
  let result = $state<HeelResult | null>(null);
  let fieldErrors = $state<Record<string, string>>({});
  let generalError = $state('');
  /** La última entrada no se pudo calcular: se muestra el último resultado válido, atenuado. */
  let failed = $state(false);
  let requestSeq = 0;

  async function calculate(): Promise<void> {
    const seq = ++requestSeq;
    const input: HeelInput = { port, starboard, distance, invert };
    try {
      const r = await marine.heel(input);
      if (seq !== requestSeq) return;
      result = r;
      failed = false;
      fieldErrors = {};
      generalError = '';
      setTarget(r);
    } catch (e) {
      if (seq !== requestSeq) return;
      const err = e as MarineError;
      failed = true;
      const field = fieldOf(err);
      fieldErrors = field ? { [field]: marineErrorText(err) } : {};
      generalError = field ? '' : marineErrorText(err);
    }
  }

  // --- Animación: ángulo con inercia, niveles del manómetro y escala -----------------------------
  const reduceMotion = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
  let angle = $state(0);
  let level = $state({ port: 22, starboard: 28, scale: 40 });
  let swellTime = $state(0);
  const target = { angle: 0, port: 22, starboard: 28, scale: 40 };
  let velocity = 0;
  let lastFrame = 0;
  let frameId = 0;

  function setTarget(r: HeelResult): void {
    target.angle = Math.max(-45, Math.min(45, r.angleDeg));
    target.port = r.portCm;
    target.starboard = r.starboardCm;
    target.scale = niceScale(Math.max(r.portCm, r.starboardCm));
    if (reduceMotion) {
      angle = target.angle;
      velocity = 0;
      level = { port: target.port, starboard: target.starboard, scale: target.scale };
    } else {
      kick();
    }
  }

  function frame(ts: number): void {
    frameId = 0;
    const dt = lastFrame ? Math.min(0.05, (ts - lastFrame) / 1000) : 0.016;
    lastFrame = ts;
    // Muelle amortiguado hacia el ángulo objetivo.
    const acc = 70 * (target.angle - angle) - 10 * velocity;
    velocity += acc * dt;
    angle += velocity * dt;
    const f = 1 - Math.exp(-dt * 7);
    level = {
      port: level.port + (target.port - level.port) * f,
      starboard: level.starboard + (target.starboard - level.starboard) * f,
      scale: level.scale + (target.scale - level.scale) * f,
    };
    swellTime = ts / 1000;
    const settled =
      Math.abs(target.angle - angle) < 0.001 && Math.abs(velocity) < 0.001 && Math.abs(target.port - level.port) < 0.001 && Math.abs(target.starboard - level.starboard) < 0.001;
    if (!settled) frameId = requestAnimationFrame(frame);
  }

  function kick(): void {
    if (!frameId) {
      lastFrame = 0;
      frameId = requestAnimationFrame(frame);
    }
  }

  // Oleaje y balanceo suave del buque (solo con movimiento permitido).
  const swell = $derived(reduceMotion ? 0 : 0.35 * Math.sin(swellTime * 1.2) + 0.15 * Math.sin(swellTime * 2.1 + 1));
  const bob = $derived(reduceMotion ? 0 : 1.8 * Math.sin(swellTime * 1.2 + 0.6));
  const shipTransform = $derived(`translate(0 ${bob.toFixed(2)}) rotate(${(angle + swell).toFixed(3)} ${CX} ${CY})`);
  const needleTransform = $derived(`rotate(${angle.toFixed(3)} ${CX} ${CY})`);
  const wedge = $derived(wedgePath(angle));
  const wedgeSide = $derived(angle < 0 ? 'p' : 's');

  const scaleSteps = $derived(
    Array.from({ length: 11 }, (_, i) => {
      const y = Y0 - (i * TUBE_H) / 10;
      return { y, value: (i * level.scale) / 10 };
    }),
  );
  const yPort = $derived(Y0 - Math.min(Math.max(level.port, 0) * (TUBE_H / level.scale), TUBE_H));
  const yStbd = $derived(Y0 - Math.min(Math.max(level.starboard, 0) * (TUBE_H / level.scale), TUBE_H));

  const side = $derived(result?.side ?? 'upright');
  const sideClass = $derived(side === 'starboard' ? 's' : side === 'port' ? 'p' : '');
  const sideText = $derived(
    side === 'upright' ? t('marine.heel.upright') : side === 'starboard' ? t('marine.heel.toStarboard') : t('marine.heel.toPort'),
  );
  const shipAria = $derived(
    result == null || side === 'upright'
      ? t('marine.heel.shipAriaUpright')
      : t('marine.heel.shipAriaHeel', {
          angle: fixed(result.absDeg, 2),
          side: side === 'starboard' ? t('marine.heel.sideStarboard') : t('marine.heel.sidePort'),
        }),
  );

  onMount(() => {
    marine
      .settings()
      .then((m) => {
        distance = String(m.heel.defaultDistanceCm).replace('.', ',');
        invert = m.heel.invertConvention;
      })
      .catch(() => {})
      .finally(() => void calculate());
    return () => {
      if (frameId) cancelAnimationFrame(frameId);
    };
  });

  // Recalcula al cambiar cualquier entrada (el primer cálculo lo lanza onMount).
  let mounted = false;
  $effect(() => {
    void port;
    void starboard;
    void distance;
    void invert;
    if (!mounted) {
      mounted = true;
      return;
    }
    void calculate();
  });

  const stale = $derived(failed);

  /** Vista del dibujo: buque animado o manómetro de tubo en U. */
  let view = $state<'ship' | 'gauge'>('ship');
  let portInput = $state<HTMLInputElement | null>(null);
  let copied = $state(false);
  let copiedTimer = 0;

  async function copyResult(): Promise<void> {
    if (!result) return;
    const text = t('marine.heel.copyText', {
      angle: fixed(result.absDeg, 2),
      side: side === 'upright' ? t('marine.heel.upright') : sideText,
      tan: fixed(Math.abs(result.tan), 4),
      port: fixed(result.portCm, 1),
      starboard: fixed(result.starboardCm, 1),
      distance: fixed(result.distanceCm, 0),
    });
    if (await copyText(text)) {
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

  // Al volver a mostrarse, el cursor va a la primera lectura si no hay otro campo activo.
  function onWindowFocus(): void {
    if (document.activeElement === document.body || document.activeElement == null) portInput?.select();
  }
</script>

<svelte:window onkeydown={onKeydown} onfocus={onWindowFocus} />

<div class="popup">
  <PopupBar title={t('marine.heel.title')} settingsTab="heel">
    {#snippet actions()}
      <button
        class="pb"
        disabled={!result || stale}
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
    <section class="scene card-box" aria-label={t('marine.heel.sceneAria')}>
      <div class="views" role="tablist" aria-label={t('marine.heel.viewAria')}>
        <button role="tab" class="seg" class:active={view === 'ship'} aria-selected={view === 'ship'} onclick={() => (view = 'ship')}>{t('marine.heel.viewShip')}</button>
        <button role="tab" class="seg" class:active={view === 'gauge'} aria-selected={view === 'gauge'} onclick={() => (view = 'gauge')}>{t('marine.heel.gauge')}</button>
      </div>
      {#if view === 'ship'}
        <svg viewBox="0 0 640 440" role="img" aria-label={shipAria}>
          <g>
            {#each PROTRACTOR as tick, i (i)}
              <line class="tick" class:maj={tick.major} x1={tick.x1} y1={tick.y1} x2={tick.x2} y2={tick.y2} />
              {#if tick.label}
                <text class="tl {tick.label.cls}" x={tick.label.x} y={tick.label.y} text-anchor="middle" dominant-baseline="central">{tick.label.text}</text>
              {/if}
            {/each}
            <path class="arc" d={ARC} />
          </g>
          <path class="wedge {wedgeSide}" d={wedge} />
          <line class="vref" x1={CX} y1="46" x2={CX} y2={CY - 4} />

          <g class="w1"><path class="sea-back" d={SEA_BACK} /></g>

          <g transform={shipTransform}>
            <path class="hull" d="M200 205 L440 205 L428 285 Q418 335 368 335 L272 335 Q222 335 212 285 Z" />
            <line class="cl" x1={CX} y1="205" x2={CX} y2="335" />
            <rect class="bridge" x="292" y="118" width="56" height="81" />
            <rect class="bridge" x="302" y="104" width="36" height="14" />
            <rect class="win" x="298" y="132" width="44" height="12" />
            <rect class="win" x="308" y="107" width="24" height="7" />
            <line class="mast" x1={CX} y1="104" x2={CX} y2="86" />
            <circle class="lamp-w" cx={CX} cy="83" r="3" />
            <rect class="deck" x="194" y="199" width="252" height="8" rx="1.5" />
            <circle class="lampP halo" cx="198" cy="190" r="9" />
            <circle class="lampP" cx="198" cy="190" r="4.5" />
            <circle class="lampS halo" cx="442" cy="190" r="9" />
            <circle class="lampS" cx="442" cy="190" r="4.5" />
          </g>

          <g class="w2"><path class="sea-front" d={SEA_FRONT} /></g>

          <g transform={needleTransform}>
            <line class="nl" x1={CX} y1="84" x2={CX} y2="66" />
            <polygon class="np" points="320,50 313,66 327,66" />
          </g>

          <circle class="lampP" cx="22" cy="30" r="5" />
          <text class="corner p" x="34" y="36">{t('marine.heel.portU')}</text>
          <circle class="lampS" cx="618" cy="30" r="5" />
          <text class="corner s" x="606" y="36" text-anchor="end">{t('marine.heel.stbdU')}</text>
        </svg>
        <p class="cap">{t('marine.heel.cap')}</p>
      {:else}
        <svg class="gauge" viewBox="0 0 360 290" role="img" aria-label={t('marine.heel.gaugeAria')}>
          <text class="ttl p" x="96" y="16" text-anchor="middle">{t('marine.heel.portU')}</text>
          <text class="val p" x="96" y="36" text-anchor="middle">{fixed(level.port, 1)} cm</text>
          <text class="ttl s" x="264" y="16" text-anchor="middle">{t('marine.heel.stbdU')}</text>
          <text class="val s" x="264" y="36" text-anchor="middle">{fixed(level.starboard, 1)} cm</text>

          <path class="bed" d="M82 46 H110 V232 H250 V46 H278 V246 H82 Z" />
          <rect class="liq" x="82" y={Y0} width="196" height="14" />
          <rect class="liq" x="82" y={yPort} width="28" height={Y0 - yPort + 2} />
          <rect class="liq" x="250" y={yStbd} width="28" height={Y0 - yStbd + 2} />
          <line class="men" x1="82" x2="110" y1={yPort} y2={yPort} />
          <line class="men" x1="250" x2="278" y1={yStbd} y2={yStbd} />
          <path class="glass" d="M82 46 V246 H278 V46" />
          <path class="glass" d="M110 46 V232 H250 V46" />
          {#each scaleSteps as step, i (i)}
            <line class="stick" x1="76" x2="82" y1={step.y} y2={step.y} />
            <line class="stick" x1="278" x2="284" y1={step.y} y2={step.y} />
            <text class="snum" x="72" y={step.y + 3.5} text-anchor="end">{fixed(step.value, 0)}</text>
            <text class="snum" x="288" y={step.y + 3.5}>{fixed(step.value, 0)}</text>
          {/each}

          <line class="surf" x1="96" y1={yPort} x2="264" y2={yStbd} />
          <circle class="mk" cx="96" cy={yPort} r="4" />
          <circle class="mk" cx="264" cy={yStbd} r="4" />

          <line class="dim" x1="96" y1="252" x2="96" y2="280" />
          <line class="dim" x1="264" y1="252" x2="264" y2="280" />
          <line class="dim" x1="96" y1="274" x2="264" y2="274" />
          <text class="dimt" x="180" y="268" text-anchor="middle">L = {fixed(result?.distanceCm ?? 0, 0)} cm</text>
        </svg>
      {/if}
    </section>

    <div class="panel">
      <section class="card-box">
        <h2>{t('marine.heel.inputs')}</h2>
        <div class="fields">
          <label class="field">
            <span class="lab"><span class="dot p"></span>{t('marine.heel.port')} · cm</span>
            <input bind:this={portInput} type="text" inputmode="decimal" spellcheck="false" bind:value={port} aria-invalid={fieldErrors.port ? 'true' : undefined} />
            {#if fieldErrors.port}<span class="err" role="alert">{fieldErrors.port}</span>{/if}
          </label>
          <label class="field">
            <span class="lab"><span class="dot s"></span>{t('marine.heel.starboard')} · cm</span>
            <input type="text" inputmode="decimal" spellcheck="false" bind:value={starboard} aria-invalid={fieldErrors.starboard ? 'true' : undefined} />
            {#if fieldErrors.starboard}<span class="err" role="alert">{fieldErrors.starboard}</span>{/if}
          </label>
          <label class="field full">
            <span class="lab" title={t('marine.heel.distanceHint')}><span class="dot l"></span>{t('marine.heel.distance')} · cm</span>
            <input type="text" inputmode="decimal" spellcheck="false" bind:value={distance} aria-invalid={fieldErrors.distance ? 'true' : undefined} />
            {#if fieldErrors.distance}<span class="err" role="alert">{fieldErrors.distance}</span>{/if}
          </label>
          <label class="check full" title={t('marine.heel.invertHint')}>
            <input type="checkbox" bind:checked={invert} />
            <span>{t('marine.heel.invert')}</span>
          </label>
        </div>
        {#if generalError}<p class="err" role="alert">{generalError}</p>{/if}
      </section>

      <section class="card-box result" class:stale aria-live="polite" aria-label={t('marine.heel.result')}>
        <div class="r-top">
          <div class="deg selectable">{result ? `${fixed(result.absDeg, 2)}°` : '—'}</div>
          <span class="side {sideClass}">{result ? sideText : '—'}</span>
        </div>
        {#if result}
          <dl class="stats selectable">
            <div><dt>{t('marine.heel.dms')}</dt><dd>{result.dmsDeg}° {fixed(result.dmsMinutes, 1)}′</dd></div>
            <div><dt>{t('marine.heel.tan')}</dt><dd>{fixed(Math.abs(result.tan), 4)}</dd></div>
            <div><dt>{t('marine.heel.dh')}</dt><dd>{fixed(result.levelDifferenceCm, 2)} cm</dd></div>
            <div><dt>{t('marine.heel.slope')}</dt><dd>{fixed(result.slopeCmPerM, 2)} cm/m</dd></div>
          </dl>
          {#if result.clipped}<p class="note">{t('marine.heel.clip')}</p>{/if}
          <details class="how">
            <summary>{t('marine.heel.howTitle')}</summary>
            <p class="calc selectable">
              <span>tan θ = ({fixed(result.minuendCm, 2)} − {fixed(result.subtrahendCm, 2)}) ÷ {fixed(result.distanceCm, 2)} = {fixed(result.tan, 4)}</span>
              <span>θ = arctan({fixed(result.tan, 4)}) = {fixed(result.angleDeg, 2)}° · {fixed(Math.abs(result.radians), 4)} rad</span>
            </p>
            <p class="howtext">{t('marine.heel.how')}</p>
          </details>
        {/if}
      </section>
    </div>
  </main>
</div>

<style>
  .popup { display: flex; flex-direction: column; height: 100vh; color: var(--text); font-family: var(--font); }
  .content {
    flex: 1;
    min-height: 0;
    overflow: auto;
    display: grid;
    grid-template-columns: minmax(0, 1.15fr) minmax(250px, 1fr);
    gap: 10px;
    padding: 10px;
    align-items: start;
  }
  @media (max-width: 640px) { .content { grid-template-columns: minmax(0, 1fr); } }
  .card-box { background: var(--bg-elev); border: 1px solid var(--border); border-radius: var(--radius-lg); padding: 10px 12px; min-width: 0; }
  .scene { display: flex; flex-direction: column; gap: 6px; position: sticky; top: 0; }
  .scene svg { display: block; width: 100%; height: auto; max-height: calc(100vh - 140px); }
  .views { display: inline-flex; align-self: flex-start; background: var(--bg); border: 1px solid var(--border); border-radius: 999px; padding: 2px; }
  .seg { min-height: 0; padding: 3px 12px; border: none; border-radius: 999px; background: transparent; font-size: 12px; color: var(--text-dim); }
  .seg.active { background: var(--bg-elev-2); color: var(--text); }
  .cap { margin: 0 2px; font-size: 11px; color: var(--text-faint); }
  .panel { display: grid; gap: 10px; min-width: 0; }
  h2 { margin: 0 0 8px; font: 600 11px/1 var(--font); letter-spacing: 0.1em; text-transform: uppercase; color: var(--text-dim); }
  .fields { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 8px 10px; }
  .field { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .field.full, .check.full { grid-column: 1 / -1; }
  .lab { display: flex; align-items: center; gap: 6px; font-size: 12px; color: var(--text-dim); }
  .dot { width: 8px; height: 8px; border-radius: 50%; flex: none; background: var(--accent); }
  .dot.p { background: var(--danger); } .dot.s { background: var(--ok); }
  input[type='text'] { font: 500 16px/1 var(--mono); padding: 6px 9px; min-width: 0; user-select: text; }
  input[aria-invalid='true'] { border-color: var(--warn); }
  .err { font-size: 12px; color: var(--warn); }
  .check { display: flex; gap: 8px; align-items: center; font-size: 12px; color: var(--text-dim); cursor: pointer; }
  .selectable { user-select: text; }
  .result { transition: opacity 0.2s; }
  .result.stale { opacity: 0.45; }
  .r-top { display: flex; align-items: center; justify-content: space-between; gap: 6px 12px; flex-wrap: wrap; }
  .deg { font: 600 44px/1 var(--font); font-variant-numeric: tabular-nums; }
  .side { font: 600 11px var(--font); text-transform: uppercase; letter-spacing: 0.04em; border: 1.5px solid currentColor; border-radius: 999px; padding: 3px 10px; color: var(--text-dim); }
  .side.p { color: var(--danger); } .side.s { color: var(--ok); }
  .stats { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 8px 12px; margin: 10px 0 0; }
  .stats dt { font-size: 10px; text-transform: uppercase; letter-spacing: 0.08em; color: var(--text-dim); }
  .stats dd { margin: 1px 0 0; font: 500 14px var(--mono); font-variant-numeric: tabular-nums; }
  .note { margin: 8px 0 0; font-size: 12px; color: var(--warn); }
  .how { margin-top: 10px; }
  .how summary { cursor: pointer; font-size: 12px; color: var(--text-dim); }
  .calc { margin: 8px 0 0; padding: 6px 8px; background: var(--bg); border-radius: var(--radius); font: 11px/1.7 var(--mono); color: var(--text-dim); overflow-wrap: anywhere; }
  .calc span { display: block; }
  .howtext { margin: 6px 0 0; font-size: 12px; color: var(--text-dim); }

  .sea-back { fill: var(--accent); opacity: 0.18; }
  .sea-front { fill: var(--accent); fill-opacity: 0.22; stroke: var(--accent); stroke-width: 1.5; }
  .w1 { animation: drift 12s linear infinite; }
  .w2 { animation: drift 8s linear infinite reverse; }
  @keyframes drift { to { transform: translateX(-200px); } }
  @media (prefers-reduced-motion: reduce) { .w1, .w2 { animation: none; } }
  .hull { fill: var(--text-dim); } .cl { stroke: var(--text-faint); stroke-width: 1.2; stroke-dasharray: 5 5; fill: none; }
  .deck { fill: var(--text-faint); } .bridge { fill: var(--border-strong); } .win { fill: var(--accent); opacity: 0.6; }
  .mast { stroke: var(--border-strong); stroke-width: 2.5; } .lamp-w { fill: var(--text); }
  .lampP { fill: var(--danger); } .lampS { fill: var(--ok); } .halo { opacity: 0.28; }
  .vref { stroke: var(--text-faint); stroke-width: 1; stroke-dasharray: 3 5; opacity: 0.7; }
  .arc { fill: none; stroke: var(--text-faint); stroke-width: 1.5; opacity: 0.55; }
  .tick { stroke: var(--text-faint); stroke-width: 1; } .tick.maj { stroke-width: 1.8; }
  .tl { font: 500 15px var(--mono); fill: var(--text-dim); } .tl.p { fill: var(--danger); } .tl.s { fill: var(--ok); }
  .wedge { opacity: 0.18; } .wedge.p { fill: var(--danger); } .wedge.s { fill: var(--ok); }
  .nl { stroke: var(--accent); stroke-width: 3; } .np { fill: var(--accent); }
  .corner { font: 600 18px var(--font); letter-spacing: 0.14em; } .corner.p { fill: var(--danger); } .corner.s { fill: var(--ok); }
  .bed { fill: var(--bg); } .glass { fill: none; stroke: var(--text-faint); stroke-width: 2; stroke-linejoin: round; }
  .liq { fill: var(--accent); fill-opacity: 0.85; } .men { stroke: var(--accent); stroke-width: 2.5; }
  .stick { stroke: var(--text-faint); stroke-width: 1; } .snum { font: 400 10px var(--mono); fill: var(--text-faint); }
  .surf { stroke: var(--accent); stroke-width: 2; stroke-dasharray: 6 4; } .mk { fill: var(--accent); }
  .ttl { font: 600 16px var(--font); letter-spacing: 0.14em; } .ttl.p { fill: var(--danger); } .ttl.s { fill: var(--ok); }
  .val { font: 500 14px var(--mono); } .val.p { fill: var(--danger); } .val.s { fill: var(--ok); }
  .dim { stroke: var(--text-faint); stroke-width: 1.2; } .dimt { font: 400 12px var(--mono); fill: var(--text-faint); }
</style>
