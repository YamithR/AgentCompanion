<script lang="ts">
  // Barra de los pop-ups de herramientas (Escora, ETC): arrastrable, con acciones propias de la herramienta,
  // chincheta (fijado = no se oculta al perder el foco), acceso a su pestaña de Configuración y cerrar (oculta).
  import { onMount, type Snippet } from 'svelte';
  import { api, popup } from './api';
  import { t } from './i18n.svelte';

  let {
    title,
    settingsTab,
    actions,
  }: { title: string; settingsTab?: 'heel' | 'etc'; actions?: Snippet } = $props();

  let pinned = $state(false);

  onMount(() => {
    popup
      .pinned()
      .then((p) => (pinned = p))
      .catch(() => {});
  });

  async function togglePin() {
    const next = !pinned;
    try {
      await popup.setPinned(next);
      pinned = next;
    } catch {
      // Sin cambio: la ventana sigue con su comportamiento anterior.
    }
  }
</script>

<header class="popupbar" data-tauri-drag-region>
  <span class="title" data-tauri-drag-region>{title}</span>
  {@render actions?.()}
  <button
    class="pb"
    class:on={pinned}
    aria-pressed={pinned}
    title={pinned ? t('popup.unpin') : t('popup.pin')}
    aria-label={pinned ? t('popup.unpin') : t('popup.pin')}
    onclick={togglePin}
  >
    <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true">
      <path
        d="M10.5 1.5 14.5 5.5 12 6.5 9.5 9 9.8 12.3 8.6 13.5 5.6 10.4 2 14 2 14 5.6 10.4 2.5 7.4 3.7 6.2 7 6.5 9.5 4Z"
        fill={pinned ? 'currentColor' : 'none'}
        stroke="currentColor"
        stroke-width="1.2"
        stroke-linejoin="round"
      />
    </svg>
  </button>
  {#if settingsTab}
    <button
      class="pb"
      title={t('popup.settings')}
      aria-label={t('popup.settings')}
      onclick={() => api.showWindow('settings', settingsTab)}
    >
      <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="2.2" fill="none" stroke="currentColor" stroke-width="1.2" />
        <path
          d="M8 1.5v2M8 12.5v2M1.5 8h2M12.5 8h2M3.4 3.4l1.4 1.4M11.2 11.2l1.4 1.4M3.4 12.6l1.4-1.4M11.2 4.8l1.4-1.4"
          stroke="currentColor"
          stroke-width="1.2"
          stroke-linecap="round"
        />
      </svg>
    </button>
  {/if}
  <button class="pb close" title={t('common.close')} aria-label={t('common.close')} onclick={() => api.closeCurrentWindow()}>
    <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
      <path d="M1 1 9 9M9 1 1 9" stroke="currentColor" stroke-width="1.2" />
    </svg>
  </button>
</header>

<style>
  .popupbar {
    display: flex;
    align-items: center;
    height: 36px;
    padding-left: 12px;
    gap: 2px;
    background: var(--bg);
    border-bottom: 1px solid var(--border);
    flex: none;
  }
  .title {
    flex: 1;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-dim);
    pointer-events: none;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .popupbar :global(.pb) {
    min-height: 0;
    height: 36px;
    width: 40px;
    border: none;
    border-radius: 0;
    background: transparent;
    padding: 0;
    color: var(--text-dim);
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .popupbar :global(.pb:hover:not(:disabled)) {
    background: var(--bg-hover);
    color: var(--text);
  }
  .pb.on {
    color: var(--accent);
  }
  .pb.close:hover {
    background: #c42b1c;
    color: #fff;
  }
</style>
