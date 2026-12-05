<script lang="ts">
  // Editor en línea de una nota. Ctrl+S guarda (el backend conserva codificación y saltos de línea),
  // Esc cancela (pide confirmación si hay cambios).
  // - Al guardar se envía la versión que se abrió: si la nota cambió en disco (otro programa,
  //   sincronización) el backend responde `conflict` y se ofrece recargar o sobrescribir.
  // - Una nota con bytes no decodificables (`lossy`) se abre en solo lectura.
  // - `libGen` es la generación de la biblioteca al abrir: si la raíz cambió, no se guarda.
  import { onMount } from 'svelte';
  import Dialog from './Dialog.svelte';
  import { clipnotes, isClipError, type Entry } from '../../lib/api';
  import { clipErrorText, t } from '../../lib/i18n.svelte';

  const MONO_KEY = 'clipnotes.editor.mono';

  let {
    entry,
    initial,
    version: initialVersion,
    lossy = false,
    libGen,
    onclose,
  }: {
    entry: Entry;
    initial: string;
    version: string | null;
    lossy?: boolean;
    libGen?: number;
    onclose: (saved: Entry | null) => void;
  } = $props();

  // Copia inicial deliberada: el editor trabaja sobre su propio borrador.
  // svelte-ignore state_referenced_locally
  let original = $state(initial);
  // svelte-ignore state_referenced_locally
  let content = $state(initial);
  // svelte-ignore state_referenced_locally
  let version = $state<string | null>(initialVersion);
  let conflict = $state(false);
  let saving = $state(false);
  let error = $state('');
  let savedFlash = $state(false);
  let lastSaved = $state<Entry | null>(null);
  let confirmDiscard = $state(false);
  let mono = $state(localStorage.getItem(MONO_KEY) === '1');
  let area = $state<HTMLTextAreaElement | null>(null);

  const dirty = $derived(content !== original);

  onMount(() => {
    area?.focus();
    area?.setSelectionRange(0, 0);
  });

  $effect(() => {
    localStorage.setItem(MONO_KEY, mono ? '1' : '0');
  });

  async function save(overwrite = false) {
    if (saving || lossy) return;
    saving = true;
    error = '';
    conflict = false;
    try {
      const snapshot = content;
      const out = await clipnotes.save(entry.rel, snapshot, overwrite ? null : version, libGen);
      lastSaved = out.entry;
      version = out.version;
      original = snapshot;
      savedFlash = true;
      setTimeout(() => (savedFlash = false), 1500);
    } catch (e) {
      if (isClipError(e) && e.kind === 'conflict') conflict = true;
      else error = clipErrorText(e);
    } finally {
      saving = false;
      area?.focus();
    }
  }

  /** Conflicto: descarta los cambios locales y carga la versión del disco. */
  async function reload() {
    if (saving) return;
    saving = true;
    error = '';
    try {
      const doc = await clipnotes.openNote(entry.rel, libGen);
      original = doc.text;
      content = doc.text;
      version = doc.version;
      conflict = false;
    } catch (e) {
      error = clipErrorText(e);
    } finally {
      saving = false;
      area?.focus();
    }
  }

  function cancel() {
    if (dirty) confirmDiscard = true;
    else onclose(lastSaved);
  }

  function onkeydown(e: KeyboardEvent) {
    if (confirmDiscard) return;
    if (e.ctrlKey && !e.altKey && e.key.toLowerCase() === 's') {
      e.preventDefault();
      e.stopPropagation();
      if (dirty && !lossy) save();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      cancel();
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="editor" {onkeydown}>
  <div class="head">
    <span class="title" title={entry.rel}>{t('clipnotes.editor.title', { name: entry.displayName })}</span>
    <label class="mono-opt">
      <input type="checkbox" bind:checked={mono} />
      {t('clipnotes.editor.mono')}
    </label>
  </div>
  {#if lossy}
    <div class="banner warn">{t('clipnotes.editor.readOnly')}</div>
  {/if}
  <textarea
    bind:this={area}
    bind:value={content}
    class:mono
    spellcheck="false"
    disabled={saving}
    readonly={lossy}
  ></textarea>
  {#if conflict}
    <div class="banner error conflict">
      <span>{t('clipnotes.editor.conflictDesc', { name: entry.displayName })}</span>
      <span class="actions">
        <button onclick={reload} disabled={saving}>{t('clipnotes.editor.reload')}</button>
        <button class="danger" onclick={() => save(true)} disabled={saving}>{t('clipnotes.editor.overwrite')}</button>
      </span>
    </div>
  {/if}
  {#if error}
    <div class="banner error">{error}</div>
  {/if}
  <div class="foot">
    <span class="faint">
      {#if savedFlash}
        <span class="ok">{t('clipnotes.editor.saved')}</span>
      {:else}
        {t('clipnotes.editor.hint')}
      {/if}
    </span>
    <button onclick={cancel} disabled={saving}>{t('clipnotes.dialog.cancel')}</button>
    <button class="primary" onclick={() => save()} disabled={saving || !dirty || lossy}>{t('common.save')}</button>
  </div>
</div>

{#if confirmDiscard}
  <Dialog
    title={t('clipnotes.editor.discardTitle')}
    message={t('clipnotes.editor.discardDesc', { name: entry.displayName })}
    okLabel={t('common.discard')}
    danger
    onsubmit={() => {
      confirmDiscard = false;
      onclose(lastSaved);
    }}
    oncancel={() => {
      confirmDiscard = false;
      area?.focus();
    }}
  />
{/if}

<style>
  .editor {
    display: flex;
    flex-direction: column;
    gap: 8px;
    height: 100%;
    padding: 8px;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .title {
    flex: 1;
    min-width: 0;
    font-size: 12px;
    color: var(--text-dim);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .mono-opt {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 12px;
    color: var(--text-dim);
    cursor: pointer;
  }
  textarea {
    flex: 1;
    min-height: 0;
    resize: none;
    font: inherit;
    font-size: 13px;
    color: var(--text);
    background: var(--bg-elev);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    padding: 8px;
    outline: none;
    user-select: text;
    white-space: pre-wrap;
    tab-size: 4;
  }
  textarea:focus {
    border-color: var(--accent);
  }
  textarea.mono {
    font-family: var(--mono);
    font-size: 12.5px;
    white-space: pre;
  }
  .foot {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .foot .faint {
    flex: 1;
    min-width: 0;
  }
  .ok {
    color: var(--ok);
  }
  .conflict {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .conflict .actions {
    display: flex;
    gap: 6px;
    justify-content: flex-end;
  }
  .conflict .danger {
    background: #c42b1c;
    border-color: #c42b1c;
    color: #fff;
  }
</style>
