<script lang="ts">
  // Overlay de captura por monitor (fase 6). Muestra el fotograma del monitor a pantalla completa;
  // el usuario arrastra una zona y elige Copiar o Traducir. Esc cancela la sesión entera.
  // Coordenadas: el arrastre se mide en px CSS de la ventana y se convierte a px de la captura.
  import { onMount } from 'svelte';
  import {
    api,
    screenOcr,
    type ScreenOcrAction,
    type ScreenOverlayFrame,
    type ScreenRect,
    type ScreenOcrMode,
  } from '../../lib/api';
  import { t, screenOcrErrorText } from '../../lib/i18n.svelte';

  const params = new URLSearchParams(location.hash.slice(1));
  const session = params.get('session') ?? '';
  const monitor = Number(params.get('monitor') ?? '0');

  let frame = $state<ScreenOverlayFrame | null>(null);
  let loadError = $state('');
  let runError = $state('');
  let mode = $state<ScreenOcrMode>('fast');
  let start = $state<{ x: number; y: number } | null>(null);
  let end = $state<{ x: number; y: number } | null>(null);
  let dragging = $state(false);
  let busy = $state(false);

  /** Selección normalizada en px CSS de la ventana. */
  const box = $derived(
    start && end
      ? {
          x: Math.min(start.x, end.x),
          y: Math.min(start.y, end.y),
          w: Math.abs(end.x - start.x),
          h: Math.abs(end.y - start.y),
        }
      : null,
  );
  const canAct = $derived(!busy && frame !== null && box !== null && box.w >= 2 && box.h >= 2);

  onMount(() => {
    api.getSettings().then((s) => (mode = s.screenOcr.mode)).catch(() => {});
    screenOcr
      .overlayFrame(session, monitor)
      .then((f) => (frame = f))
      .catch((e) => (loadError = screenOcrErrorText(e)));
    // La selección con el ratón no llama al backend: el latido evita que la sesión caduque mientras se elige.
    const heartbeat = setInterval(() => void screenOcr.touch(session).catch(() => {}), 15_000);
    return () => clearInterval(heartbeat);
  });

  /** Pasa la selección CSS a píxeles de la captura, recortada a sus límites. */
  function toCapture(r: { x: number; y: number; w: number; h: number }): ScreenRect | null {
    if (!frame) return null;
    const sx = frame.width / window.innerWidth;
    const sy = frame.height / window.innerHeight;
    const x0 = Math.max(0, Math.min(Math.round(r.x * sx), frame.width - 1));
    const y0 = Math.max(0, Math.min(Math.round(r.y * sy), frame.height - 1));
    const w = Math.min(Math.round(r.w * sx), frame.width - x0);
    const h = Math.min(Math.round(r.h * sy), frame.height - y0);
    return w < 2 || h < 2 ? null : { x: x0, y: y0, w, h };
  }

  async function run(action: ScreenOcrAction) {
    if (!canAct || !box) return;
    const rect = toCapture(box);
    if (!rect) {
      runError = t('overlay.error.invalidSelection');
      return;
    }
    busy = true;
    runError = '';
    try {
      // El backend cierra los overlays de la sesión y libera la captura al terminar con éxito.
      await screenOcr.run(session, monitor, rect, mode, action);
    } catch (e) {
      runError = screenOcrErrorText(e);
      busy = false;
    }
  }

  /** Esc cancela también durante un OCR en curso: el backend descarta el texto si la sesión ya no existe. */
  function cancel() {
    screenOcr.cancel(session).catch(() => api.closeCurrentWindow());
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      cancel();
    } else if (e.key === 'Enter' && !(e.target instanceof HTMLButtonElement)) {
      // Con el foco en un botón, Enter lo activa (Traducir, Cancelar); no copiar a la vez.
      e.preventDefault();
      void run('copy');
    }
  }

  function down(e: PointerEvent) {
    if (busy || e.button !== 0) return;
    dragging = true;
    runError = '';
    start = { x: e.clientX, y: e.clientY };
    end = start;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }

  function move(e: PointerEvent) {
    if (dragging) end = { x: e.clientX, y: e.clientY };
  }

  function up() {
    dragging = false;
  }
</script>

<svelte:window onkeydown={onKey} />

<div
  class="overlay"
  role="application"
  onpointerdown={down}
  onpointermove={move}
  onpointerup={up}
  onpointercancel={up}
>
  {#if frame}
    <img class="shot" src={frame.pngDataUrl} alt="" draggable="false" />
  {/if}
  {#if box && box.w > 0 && box.h > 0}
    <div class="sel" style:left="{box.x}px" style:top="{box.y}px" style:width="{box.w}px" style:height="{box.h}px"></div>
  {/if}
  {#if !frame && !loadError}
    <div class="status">{t('overlay.working')}</div>
  {/if}
</div>

<div class="bar">
  {#if loadError}
    <span class="err">{loadError}</span>
  {:else if runError}
    <span class="err">{runError}</span>
  {:else if busy}
    <span class="hint">{t('overlay.working')}</span>
  {:else}
    <span class="hint">{t('overlay.hint')}</span>
  {/if}
  <button disabled={!canAct} onclick={() => run('copy')}>{t('overlay.copy')}</button>
  <button disabled={!canAct} onclick={() => run('translate')}>{t('overlay.translate')}</button>
  <button class="ghost" onclick={cancel}>{t('overlay.cancel')}</button>
</div>

<style>
  :global(body) {
    background: #000;
    overflow: hidden;
  }
  .overlay {
    position: fixed;
    inset: 0;
    cursor: crosshair;
    user-select: none;
    touch-action: none;
  }
  .shot {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: fill;
    pointer-events: none;
  }
  .sel {
    position: absolute;
    border: 2px solid #4da3ff;
    box-shadow: 0 0 0 100vmax rgba(0, 0, 0, 0.45);
    pointer-events: none;
  }
  .status {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    color: #fff;
  }
  .bar {
    position: fixed;
    left: 50%;
    bottom: 24px;
    transform: translateX(-50%);
    display: flex;
    gap: 8px;
    align-items: center;
    padding: 8px 12px;
    border-radius: 10px;
    background: rgba(20, 20, 24, 0.92);
    color: #fff;
    max-width: 90vw;
  }
  .hint {
    opacity: 0.85;
    margin-right: 8px;
  }
  .err {
    color: #ffb4a8;
    margin-right: 8px;
  }
</style>
