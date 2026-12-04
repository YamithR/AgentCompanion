<script lang="ts">
  // Fase 1: marcador de posición. La ventana ya se posiciona en la esquina superior derecha del
  // monitor del cursor y se oculta al perder el foco (lado Rust). Escape la oculta.
  import { onMount } from 'svelte';
  import Placeholder from '../../lib/Placeholder.svelte';
  import TitleBar from '../../lib/TitleBar.svelte';
  import { api, onSettingsChanged } from '../../lib/api';
  import { t } from '../../lib/i18n.svelte';

  let root = $state<string | null>(null);

  onMount(() => {
    let unlisten: (() => void) | undefined;
    (async () => {
      root = (await api.getSettings()).clipnotes.root;
      unlisten = await onSettingsChanged((s) => (root = s.clipnotes.root));
    })();
    return () => unlisten?.();
  });

  function onkeydown(e: KeyboardEvent) {
    if (e.key === 'Escape') api.closeCurrentWindow();
  }
</script>

<svelte:window {onkeydown} />

<div class="win">
  <TitleBar title={t('module.clipnotes')} />
  <div class="body">
    <Placeholder title={t('module.clipnotes')}>
      <p class="faint mono root">{t('clipnotes.root', { path: root ?? t('common.notSet') })}</p>
      <button onclick={() => api.showWindow('settings')}>{t('clipnotes.openSettings')}</button>
    </Placeholder>
  </div>
</div>

<style>
  .win {
    display: flex;
    flex-direction: column;
    height: 100%;
    border: 1px solid var(--border-strong);
  }
  .body {
    flex: 1;
    min-height: 0;
  }
  .root {
    margin: 8px 0;
    word-break: break-all;
  }
</style>
