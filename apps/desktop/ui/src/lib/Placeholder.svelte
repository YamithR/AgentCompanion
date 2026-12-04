<script lang="ts">
  import type { Snippet } from 'svelte';
  import { t } from './i18n.svelte';

  let { title, children }: { title: string; children?: Snippet } = $props();
</script>

<section class="placeholder">
  <svg width="56" height="56" viewBox="0 0 24 24" aria-hidden="true">
    <path
      fill="currentColor"
      d="M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20Zm0 1.5a8.5 8.5 0 1 1 0 17 8.5 8.5 0 0 1 0-17ZM11.25 6v6.31l4.22 2.53.77-1.28-3.49-2.1V6h-1.5Z"
    />
  </svg>
  <h2>{title}</h2>
  <p class="headline">{t('common.comingSoon')}</p>
  <p class="dim">{t('common.comingSoonDesc')}</p>
  {@render children?.()}
</section>

<style>
  .placeholder {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    text-align: center;
    gap: 6px;
    height: 100%;
    padding: 24px;
  }
  svg {
    color: var(--accent);
    margin-bottom: 8px;
  }
  .headline {
    margin: 4px 0 0;
    font-weight: 600;
  }
  p {
    margin: 0;
    max-width: 380px;
  }
</style>
