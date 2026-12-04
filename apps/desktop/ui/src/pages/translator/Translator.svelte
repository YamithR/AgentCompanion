<script lang="ts">
  import Placeholder from '../../lib/Placeholder.svelte';
  import TitleBar from '../../lib/TitleBar.svelte';
  import { api } from '../../lib/api';
  import { t } from '../../lib/i18n.svelte';

  function onkeydown(e: KeyboardEvent) {
    if (e.key === 'Escape') api.closeCurrentWindow();
  }
</script>

<svelte:window {onkeydown} />

<div class="win">
  <TitleBar title={t('module.translator')} />
  <div class="body"><Placeholder title={t('module.translator')} /></div>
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
</style>
