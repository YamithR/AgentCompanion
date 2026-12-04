<script lang="ts">
  import { onMount } from 'svelte';
  import AboutPanel from '../../lib/AboutPanel.svelte';
  import HotkeyInput from '../../lib/HotkeyInput.svelte';
  import Toggle from '../../lib/Toggle.svelte';
  import {
    api,
    onSettingsChanged,
    type AppInfo,
    type HotkeyAction,
    type HotkeyFailure,
    type HotkeyStatus,
    type SaveError,
    type SaveWarning,
    type Settings,
  } from '../../lib/api';
  import { hotkeyActionLabel, saveErrorText, t, type MessageKey } from '../../lib/i18n.svelte';

  type Tab = 'general' | 'hotkeys' | 'clipnotes' | 'translator' | 'converter' | 'about';
  const tabs: Tab[] = ['general', 'hotkeys', 'clipnotes', 'translator', 'converter', 'about'];
  const actions: HotkeyAction[] = ['clipnotes', 'translateSelection', 'translator', 'screenOcr'];
  const DEFAULT_HOTKEYS: Record<HotkeyAction, string> = {
    clipnotes: 'Ctrl+Alt+N',
    translateSelection: 'Ctrl+Alt+T',
    translator: 'Ctrl+Alt+Shift+T',
    screenOcr: 'Ctrl+Alt+O',
  };

  const initialTab = location.hash.slice(1) as Tab;
  let tab = $state<Tab>(tabs.includes(initialTab) ? initialTab : 'general');
  let saved = $state<Settings | null>(null);
  let draft = $state<Settings | null>(null);
  let info = $state<AppInfo | null>(null);
  let saving = $state(false);
  let error = $state('');
  let warnings = $state<string[]>([]);
  let justSaved = $state(false);
  let hotkeyStatus = $state<HotkeyStatus[]>([]);
  let startupFailures = $state<HotkeyFailure[]>([]);

  const dirty = $derived(!!saved && !!draft && JSON.stringify(saved) !== JSON.stringify(draft));

  function clone(s: Settings): Settings {
    return JSON.parse(JSON.stringify(s)) as Settings;
  }

  async function refreshHotkeyStatus() {
    [hotkeyStatus, startupFailures] = await api.getHotkeyStatus();
  }

  onMount(() => {
    let unlisten: (() => void) | undefined;
    (async () => {
      const s = await api.getSettings();
      saved = s;
      draft = clone(s);
      info = await api.getAppInfo();
      await refreshHotkeyStatus();
      unlisten = await onSettingsChanged((s) => {
        // Cambios guardados desde otra ventana: solo se adoptan si aquí no hay edición en curso.
        const wasDirty = dirty;
        saved = s;
        if (!wasDirty) draft = clone(s);
      });
    })();
    return () => unlisten?.();
  });

  function warningText(w: SaveWarning): string {
    return t(`warn.${w.code}` as MessageKey, {
      detail: w.detail,
      accelerator: w.accelerator ?? '',
      action: w.action ? hotkeyActionLabel(w.action) : '',
    });
  }

  async function save() {
    if (!draft) return;
    saving = true;
    error = '';
    warnings = [];
    try {
      const out = await api.saveSettings($state.snapshot(draft) as Settings);
      saved = out.settings;
      draft = clone(out.settings);
      warnings = out.warnings.map(warningText);
      justSaved = true;
      setTimeout(() => (justSaved = false), 2500);
    } catch (e) {
      error = typeof e === 'object' && e && 'kind' in e ? saveErrorText(e as SaveError) : String(e);
    } finally {
      saving = false;
      await refreshHotkeyStatus();
    }
  }

  function discard() {
    if (saved) draft = clone(saved);
    error = '';
    warnings = [];
  }

  async function pickClipnotesRoot() {
    if (!draft) return;
    const p = await api.pickFolder(t('settings.clipnotes.pick'), draft.clipnotes.root);
    if (p) draft.clipnotes.root = p;
  }

  async function pickOutputDir() {
    if (!draft) return;
    const p = await api.pickFolder(t('settings.converter.pick'), draft.converter.outputDir);
    if (p) draft.converter.outputDir = p;
  }

  function statusFor(a: HotkeyAction): HotkeyFailure | undefined {
    const st = hotkeyStatus.find((s) => s.action === a);
    if (st && !st.registered) {
      return startupFailures.find((f) => f.action === a) ?? { action: a, accelerator: st.accelerator, message: '' };
    }
    if (!st) return startupFailures.find((f) => f.action === a);
    return undefined;
  }

  function onKey(e: KeyboardEvent) {
    if (e.ctrlKey && e.key.toLowerCase() === 's' && dirty) {
      e.preventDefault();
      save();
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="layout">
  <nav>
    <div class="nav-title">{t('settings.title')}</div>
    {#each tabs as id (id)}
      <button class="ghost tab" class:active={tab === id} onclick={() => (tab = id)}>
        {t(`settings.tab.${id}` as MessageKey)}
      </button>
    {/each}
  </nav>

  <main>
    {#if !draft}
      <p class="dim">{t('common.loading')}</p>
    {:else}
      <h1>{t(`settings.tab.${tab}` as MessageKey)}</h1>

      {#if tab === 'general'}
        <div class="card">
          <div class="row">
            <div class="label">
              <div>{t('settings.general.language')}</div>
              <div class="desc">{t('settings.general.languageDesc')}</div>
            </div>
            <select bind:value={draft.general.uiLanguage}>
              <option value="es">Español</option>
              <option value="en">English</option>
            </select>
          </div>
          <div class="row">
            <div class="label">
              <div>{t('settings.general.autostart')}</div>
              <div class="desc">{t('settings.general.autostartDesc')}</div>
            </div>
            <Toggle bind:checked={draft.general.autostart} label={t('settings.general.autostart')} />
          </div>
        </div>
        {#if info}
          <div class="card">
            <div class="row">
              <div class="label">
                <div>{t('settings.general.dataFolder')}</div>
                <div class="desc mono selectable">{info.settingsPath}</div>
              </div>
            </div>
            <div class="row">
              <div class="label">
                <div>{t('settings.general.logs')}</div>
                <div class="desc mono selectable">{info.logsDir}</div>
              </div>
              <button onclick={() => api.openLogsFolder()}>{t('settings.general.openLogs')}</button>
            </div>
          </div>
        {/if}
      {:else if tab === 'hotkeys'}
        <p class="dim">{t('settings.hotkeys.intro')}</p>
        {#if startupFailures.length}
          <div class="banner warn">{t('settings.hotkeys.startupFailures')}</div>
        {/if}
        <div class="card">
          {#each actions as a (a)}
            {@const failure = statusFor(a)}
            <div class="row">
              <div class="label">
                <div>{hotkeyActionLabel(a)}</div>
                {#if failure && draft.hotkeys[a] === saved?.hotkeys[a]}
                  <div class="desc warn-text">{t('settings.hotkeys.notRegistered', { message: failure.message })}</div>
                {/if}
              </div>
              <HotkeyInput bind:value={draft.hotkeys[a]} action={a} others={draft.hotkeys} />
              <button
                class="ghost small"
                title={t('settings.hotkeys.reset')}
                disabled={draft.hotkeys[a] === DEFAULT_HOTKEYS[a]}
                onclick={() => draft && (draft.hotkeys[a] = DEFAULT_HOTKEYS[a])}>↺</button
              >
            </div>
          {/each}
        </div>
      {:else if tab === 'clipnotes'}
        <div class="card">
          <div class="row">
            <div class="label">
              <div>{t('settings.clipnotes.root')}</div>
              <div class="desc">{t('settings.clipnotes.rootDesc')}</div>
              <div class="desc mono selectable">{draft.clipnotes.root ?? t('common.notSet')}</div>
            </div>
            {#if draft.clipnotes.root}
              <button class="ghost" onclick={() => draft && (draft.clipnotes.root = null)}>{t('common.clear')}</button>
            {/if}
            <button onclick={pickClipnotesRoot}>{t('common.browse')}</button>
          </div>
          <div class="row">
            <div class="label">
              <div>{t('settings.clipnotes.strip')}</div>
              <div class="desc">{t('settings.clipnotes.stripDesc')}</div>
            </div>
            <Toggle bind:checked={draft.clipnotes.stripExtensions} label={t('settings.clipnotes.strip')} />
          </div>
          <div class="row">
            <div class="label">
              <div>{t('settings.clipnotes.onTop')}</div>
              <div class="desc">{t('settings.clipnotes.onTopDesc')}</div>
            </div>
            <Toggle bind:checked={draft.clipnotes.alwaysOnTop} label={t('settings.clipnotes.onTop')} />
          </div>
        </div>
      {:else if tab === 'translator'}
        <div class="card">
          <div class="row">
            <div class="label">{t('settings.translator.source')}</div>
            <select bind:value={draft.translator.sourceLang}>
              <option value="auto">{t('settings.translator.auto')}</option>
              <option value="es">{t('lang.es')}</option>
              <option value="en">{t('lang.en')}</option>
            </select>
          </div>
          <div class="row">
            <div class="label">{t('settings.translator.target')}</div>
            <select bind:value={draft.translator.targetLang}>
              <option value="es">{t('lang.es')}</option>
              <option value="en">{t('lang.en')}</option>
            </select>
          </div>
          <div class="row">
            <div class="label">{t('settings.translator.autoCopy')}</div>
            <Toggle bind:checked={draft.translator.autoCopy} label={t('settings.translator.autoCopy')} />
          </div>
        </div>
        <div class="card">
          <div class="row">
            <div class="label">
              <div>{t('settings.translator.engine')}</div>
              <div class="desc">{t('settings.translator.engineDesc')}</div>
            </div>
            <select bind:value={draft.translator.onlineEngine}>
              <option value="none">{t('settings.translator.engine.none')}</option>
              <option value="deepl">{t('settings.translator.engine.deepl')}</option>
              <option value="azure">{t('settings.translator.engine.azure')}</option>
            </select>
          </div>
          {#if draft.translator.onlineEngine === 'azure'}
            <div class="row">
              <div class="label">{t('settings.translator.azureRegion')}</div>
              <input type="text" placeholder="westeurope" bind:value={draft.translator.azureRegion} />
            </div>
          {/if}
          {#if draft.translator.onlineEngine !== 'none'}
            <div class="row">
              <div class="label">
                <div>{t('settings.translator.apiKey')}</div>
                <div class="desc">{t('settings.translator.apiKeyDesc')}</div>
              </div>
              <input type="text" placeholder="••••••••••••" disabled />
            </div>
          {/if}
        </div>
      {:else if tab === 'converter'}
        <div class="card">
          <div class="row">
            <div class="label">
              <div>{t('settings.converter.outputDir')}</div>
              <div class="desc">{t('settings.converter.outputDirDesc')}</div>
              <div class="desc mono selectable">{draft.converter.outputDir ?? t('common.notSet')}</div>
            </div>
            {#if draft.converter.outputDir}
              <button class="ghost" onclick={() => draft && (draft.converter.outputDir = null)}>{t('common.clear')}</button>
            {/if}
            <button onclick={pickOutputDir}>{t('common.browse')}</button>
          </div>
          <div class="row">
            <div class="label">{t('settings.converter.naming')}</div>
            <select bind:value={draft.converter.naming}>
              <option value="stemThenFullName">{t('settings.converter.naming.stem')}</option>
              <option value="fullName">{t('settings.converter.naming.full')}</option>
            </select>
          </div>
          <div class="row">
            <div class="label">
              <div>{t('settings.converter.ocr')}</div>
              <div class="desc">{t('settings.converter.ocrDesc')}</div>
            </div>
            <Toggle bind:checked={draft.converter.ocrEnabled} label={t('settings.converter.ocr')} />
          </div>
          <div class="row">
            <div class="label">
              <div>{t('settings.converter.ocrImages')}</div>
              <div class="desc">{t('settings.converter.ocrImagesDesc')}</div>
            </div>
            <Toggle bind:checked={draft.converter.ocrEmbeddedImages} label={t('settings.converter.ocrImages')} />
          </div>
          <div class="row">
            <div class="label">{t('settings.converter.recursive')}</div>
            <Toggle bind:checked={draft.converter.recursive} label={t('settings.converter.recursive')} />
          </div>
          <div class="row">
            <div class="label">{t('settings.converter.overwrite')}</div>
            <Toggle bind:checked={draft.converter.overwrite} label={t('settings.converter.overwrite')} />
          </div>
        </div>
      {:else if tab === 'about'}
        <AboutPanel />
      {/if}
    {/if}
  </main>

  {#if dirty || error || warnings.length || justSaved}
    <footer>
      <div class="messages">
        {#if error}
          <div class="banner error">{error}</div>
        {/if}
        {#each warnings as w, i (i)}
          <div class="banner warn">{w}</div>
        {/each}
        {#if justSaved && !error && !warnings.length}
          <span class="ok-text">{t('common.saved')}</span>
        {:else if dirty && !error}
          <span class="dim">{t('common.unsaved')}</span>
        {/if}
      </div>
      <button onclick={discard} disabled={!dirty || saving}>{t('common.discard')}</button>
      <button class="primary" onclick={save} disabled={!dirty || saving}>{t('common.save')}</button>
    </footer>
  {/if}
</div>

<style>
  .layout {
    display: grid;
    grid-template-columns: 220px 1fr;
    grid-template-rows: 1fr auto;
    height: 100%;
  }
  nav {
    grid-row: 1 / 3;
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 16px 8px;
    background: #1c1c1c;
    border-right: 1px solid var(--border);
  }
  .nav-title {
    font-size: 12px;
    color: var(--text-faint);
    padding: 0 12px 10px;
  }
  .tab {
    text-align: left;
    position: relative;
  }
  .tab.active {
    background: var(--bg-elev-2);
  }
  .tab.active::before {
    content: '';
    position: absolute;
    left: 0;
    top: 9px;
    bottom: 9px;
    width: 3px;
    border-radius: 2px;
    background: var(--accent);
  }
  main {
    overflow-y: auto;
    padding: 24px 32px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  footer {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 32px;
    border-top: 1px solid var(--border);
    background: var(--bg-elev);
  }
  .messages {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .selectable {
    user-select: text;
    word-break: break-all;
  }
  .warn-text {
    color: var(--warn) !important;
  }
  .ok-text {
    color: var(--ok);
  }
  .small {
    min-width: 32px;
    padding: 0 8px;
  }
  input[type='text'] {
    width: 220px;
  }
</style>
