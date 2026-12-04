<script lang="ts">
  // Captura de una combinación de teclas con validación en vivo (Rust `validate_hotkey`).
  // Mientras se captura, los atajos globales se suspenden para que la combinación llegue a la UI.
  import { api, type AcceleratorError, type HotkeyAction } from './api';
  import { acceleratorFromEvent, displayAccelerator, isModifierOnly } from './hotkey';
  import { acceleratorErrorText, hotkeyActionLabel, t } from './i18n.svelte';

  let {
    value = $bindable(''),
    action,
    others,
  }: { value?: string; action: HotkeyAction; others: Partial<Record<HotkeyAction, string>> } = $props();

  let capturing = $state(false);
  let preview = $state('');
  let error = $state('');
  let button: HTMLButtonElement | undefined = $state();

  async function start() {
    if (capturing) return;
    error = '';
    preview = '';
    capturing = true;
    try {
      await api.setHotkeysSuspended(true);
    } catch (e) {
      console.error(e);
    }
    button?.focus();
  }

  async function stop() {
    if (!capturing) return;
    capturing = false;
    preview = '';
    try {
      await api.setHotkeysSuspended(false);
    } catch (e) {
      console.error(e);
    }
  }

  function duplicateOf(accel: string): HotkeyAction | null {
    for (const [a, v] of Object.entries(others) as [HotkeyAction, string][]) {
      if (a !== action && v && v.toLowerCase() === accel.toLowerCase()) return a;
    }
    return null;
  }

  async function onkeydown(e: KeyboardEvent) {
    if (!capturing) return;
    e.preventDefault();
    e.stopPropagation();
    const bare = !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey;
    if (bare && e.code === 'Escape') {
      error = '';
      await stop();
      return;
    }
    if (bare && (e.code === 'Delete' || e.code === 'Backspace')) {
      value = '';
      error = '';
      await stop();
      return;
    }
    if (isModifierOnly(e)) {
      const mods = [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Win'].filter(Boolean);
      preview = mods.join(' + ') + ' + …';
      return;
    }
    const accel = acceleratorFromEvent(e);
    if (!accel) {
      error = acceleratorErrorText({ code: 'unknownKey', token: e.key });
      return;
    }
    try {
      const canonical = await api.validateHotkey(accel);
      if (!canonical) return;
      const dup = duplicateOf(canonical);
      if (dup) {
        error = t('settings.hotkeys.duplicateLocal', { other: hotkeyActionLabel(dup) });
        preview = displayAccelerator(canonical);
        return;
      }
      value = canonical;
      error = '';
      await stop();
    } catch (err) {
      error = acceleratorErrorText(err as AcceleratorError);
      preview = displayAccelerator(accel);
    }
  }
</script>

<div class="hotkey">
  <button
    bind:this={button}
    class:capturing
    class="keys"
    onclick={start}
    {onkeydown}
    onblur={stop}
    aria-label={hotkeyActionLabel(action)}
  >
    {#if capturing}
      <span class="dim">{preview || t('settings.hotkeys.press')}</span>
    {:else if value}
      {#each displayAccelerator(value).split(' + ') as k, i (i)}
        <kbd>{k}</kbd>
      {/each}
    {:else}
      <span class="faint">{t('settings.hotkeys.disabled')}</span>
    {/if}
  </button>
  {#if error}
    <div class="err">{error}</div>
  {/if}
</div>

<style>
  .hotkey {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 4px;
  }
  .keys {
    display: flex;
    gap: 4px;
    align-items: center;
    min-width: 200px;
    justify-content: flex-end;
  }
  .keys.capturing {
    border-color: var(--accent);
    outline: 1px solid var(--accent);
  }
  kbd {
    font-family: var(--font);
    font-size: 12px;
    background: var(--accent);
    color: var(--accent-text);
    border-radius: 4px;
    padding: 1px 7px;
    font-weight: 600;
  }
  .err {
    color: var(--danger);
    font-size: 12px;
    max-width: 280px;
    text-align: right;
  }
</style>
