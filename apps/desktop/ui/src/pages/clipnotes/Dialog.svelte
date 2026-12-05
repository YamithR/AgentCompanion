<script lang="ts">
  // Diálogo modal dentro de la ventana: pide un nombre (prompt) o una confirmación.
  // Enter acepta, Esc cancela. Mientras está abierto, la ventana no se oculta al perder el foco
  // (lo gestiona ClipNotes.svelte con clipnotes_set_modal).
  import { onMount } from 'svelte';
  import { t } from '../../lib/i18n.svelte';

  let {
    title,
    message = '',
    value = $bindable(''),
    prompt = false,
    okLabel,
    danger = false,
    error = '',
    busy = false,
    onsubmit,
    oncancel,
  }: {
    title: string;
    message?: string;
    value?: string;
    prompt?: boolean;
    okLabel: string;
    danger?: boolean;
    error?: string;
    busy?: boolean;
    onsubmit: () => void;
    oncancel: () => void;
  } = $props();

  let input = $state<HTMLInputElement | null>(null);
  let okBtn = $state<HTMLButtonElement | null>(null);

  onMount(() => {
    if (prompt && input) {
      input.focus();
      input.select();
    } else {
      okBtn?.focus();
    }
  });

  function onkeydown(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!busy) oncancel();
    } else if (e.key === 'Enter' && !e.isComposing) {
      e.preventDefault();
      e.stopPropagation();
      if (!busy && (!prompt || value.trim())) onsubmit();
    }
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="backdrop" role="presentation" onmousedown={(e) => e.target === e.currentTarget && !busy && oncancel()}>
  <div class="dialog" role="dialog" aria-modal="true" aria-label={title} tabindex="-1" {onkeydown}>
    <h3>{title}</h3>
    {#if message}
      <p class="msg">{message}</p>
    {/if}
    {#if prompt}
      <input
        type="text"
        bind:this={input}
        bind:value
        placeholder={t('clipnotes.dialog.namePlaceholder')}
        spellcheck="false"
        autocomplete="off"
        disabled={busy}
      />
    {/if}
    {#if error}
      <div class="banner error">{error}</div>
    {/if}
    <div class="actions">
      <button onclick={oncancel} disabled={busy}>{t('clipnotes.dialog.cancel')}</button>
      <button
        bind:this={okBtn}
        class={danger ? 'danger' : 'primary'}
        onclick={onsubmit}
        disabled={busy || (prompt && !value.trim())}>{okLabel}</button
      >
    </div>
  </div>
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
  .dialog {
    width: 100%;
    max-width: 340px;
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
  h3 {
    font-size: 14px;
    word-break: break-word;
  }
  .msg {
    margin: 0;
    color: var(--text-dim);
    font-size: 13px;
    word-break: break-word;
  }
  input {
    width: 100%;
    user-select: text;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .danger {
    background: #c42b1c;
    border-color: #c42b1c;
    color: #fff;
    font-weight: 600;
  }
  .danger:hover:not(:disabled) {
    background: #d13b2b !important;
  }
</style>
