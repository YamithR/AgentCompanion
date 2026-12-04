<script lang="ts">
  // Barra de título para ventanas sin marco: arrastrable y con botón de cerrar (oculta la ventana).
  import { api } from './api';
  import { t } from './i18n.svelte';

  let { title }: { title: string } = $props();
</script>

<header class="titlebar" data-tauri-drag-region>
  <span class="title" data-tauri-drag-region>{title}</span>
  <button title={t('common.close')} aria-label={t('common.close')} onclick={() => api.closeCurrentWindow()}>
    <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
      <path d="M1 1 9 9M9 1 1 9" stroke="currentColor" stroke-width="1.2" />
    </svg>
  </button>
</header>
