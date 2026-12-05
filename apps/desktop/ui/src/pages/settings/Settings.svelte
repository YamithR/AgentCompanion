<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import AboutPanel from '../../lib/AboutPanel.svelte';
  import HotkeyInput from '../../lib/HotkeyInput.svelte';
  import Toggle from '../../lib/Toggle.svelte';
  import {
    api,
    isSecretError,
    isTranslateFailure,
    onSettingsChanged,
    onWorkerStatus,
    translator,
    translatorKeys,
    type EngineId,
    type KeyStatus,
    type KeyedEngine,
    type WorkerInfo,
    SETTINGS_OPEN_TAB,
    type AppInfo,
    type HotkeyAction,
    type HotkeyFailure,
    type HotkeyStatus,
    type SaveError,
    type SaveWarning,
    type Settings,
  } from '../../lib/api';
  import {
    hotkeyActionLabel,
    saveErrorText,
    t,
    translateFailureText,
    workerStatusText,
    type MessageKey,
  } from '../../lib/i18n.svelte';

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

  // Editor de extensiones de ClipNotes (texto separado por comas, validado).
  const EXT_RE = /^[a-z0-9_+-]{1,16}$/;
  const DEFAULT_EXTENSIONS =
    'txt, md, json, xml, html, css, js, ts, py, java, c, cpp, h, yaml, yml, ini, cfg, conf, log, csv, env, sh, bat, ps1, sql, rb, php, go, rs, toml';
  let extText = $state('');
  let extError = $state('');

  function parseExtensions(text: string): { list: string[]; bad: string | null } {
    const list: string[] = [];
    for (const raw of text.split(/[,;\s]+/)) {
      const ext = raw.trim().replace(/^\.+/, '').toLowerCase();
      if (!ext) continue;
      if (!EXT_RE.test(ext)) return { list, bad: raw.trim() };
      if (!list.includes(ext)) list.push(ext);
    }
    return { list, bad: null };
  }

  function onExtInput() {
    const { list, bad } = parseExtensions(extText);
    if (bad !== null) {
      extError = t('settings.clipnotes.extensionsInvalid', { ext: bad });
      return;
    }
    extError = '';
    if (draft) draft.clipnotes.extensions = list;
  }

  // Sincroniza el texto cuando el borrador cambia por otra vía (descartar, guardar, otra ventana).
  $effect(() => {
    const list = draft?.clipnotes.extensions;
    if (!list) return;
    const parsed = untrack(() => parseExtensions(extText));
    if (parsed.bad !== null || parsed.list.join(',') !== list.join(',')) {
      extText = list.join(', ');
      extError = '';
    }
  });

  function clone(s: Settings): Settings {
    return JSON.parse(JSON.stringify(s)) as Settings;
  }

  async function refreshHotkeyStatus() {
    [hotkeyStatus, startupFailures] = await api.getHotkeyStatus();
  }

  // Claves de los motores online: van directas al Administrador de credenciales (no al borrador).
  // La clave escrita nunca se vuelve a mostrar: tras guardar (o fallar) el campo se vacía.
  const keyedEngines: KeyedEngine[] = ['deepl', 'azure'];
  let keyStatus = $state<KeyStatus>({ deepl: false, azure: false });
  let keyInput = $state<Record<KeyedEngine, string>>({ deepl: '', azure: '' });
  let keyBusy = $state(false);
  let keyMessage = $state<Partial<Record<KeyedEngine, { ok: boolean; text: string }>>>({});

  function secretErrorText(e: unknown): string {
    if (!isSecretError(e)) return String(e);
    return e.kind === 'store'
      ? t('settings.translator.apiKey.err.store', { detail: e.detail })
      : t(`settings.translator.apiKey.err.${e.kind}` as MessageKey);
  }

  async function saveKey(engine: KeyedEngine) {
    if (!keyInput[engine].trim() || keyBusy) return;
    keyBusy = true;
    keyMessage[engine] = undefined;
    try {
      keyStatus = await translatorKeys.set(engine, keyInput[engine]);
      keyMessage[engine] = { ok: true, text: t('settings.translator.apiKey.done') };
    } catch (e) {
      keyMessage[engine] = { ok: false, text: secretErrorText(e) };
    } finally {
      keyInput[engine] = ''; // nunca se deja la clave en memoria de la UI
      keyBusy = false;
    }
  }

  async function clearKey(engine: KeyedEngine) {
    if (keyBusy) return;
    keyBusy = true;
    keyMessage[engine] = undefined;
    try {
      keyStatus = await translatorKeys.clear(engine);
      keyMessage[engine] = { ok: true, text: t('settings.translator.apiKey.removed') };
    } catch (e) {
      keyMessage[engine] = { ok: false, text: secretErrorText(e) };
    } finally {
      keyBusy = false;
    }
  }

  // «Probar»: traduce una frase corta con el motor (los online usan la clave guardada).
  let tests = $state<Partial<Record<EngineId, { state: 'running' | 'ok' | 'error'; text: string }>>>({});

  async function testEngine(engine: EngineId) {
    if (tests[engine]?.state === 'running') return;
    tests[engine] = { state: 'running', text: t('settings.translator.test.running') };
    try {
      const region = engine === 'azure' ? draft?.translator.azureRegion : undefined;
      const r = await translator.testEngine(engine, region);
      tests[engine] = { state: 'ok', text: t('settings.translator.test.ok', { ms: r.elapsedMs, sample: r.sample }) };
    } catch (e) {
      const reason = isTranslateFailure(e) ? translateFailureText(e) : String(e);
      tests[engine] = { state: 'error', text: t('settings.translator.test.failed', { reason }) };
    }
  }

  // Estado del worker `mt` (motor offline).
  let worker = $state<WorkerInfo | null>(null);
  let resettingWorker = $state(false);

  /** «Reiniciar motor offline»: rearma el worker deshabilitado (también lo hace «Probar motor offline»). */
  async function resetWorker() {
    if (resettingWorker) return;
    resettingWorker = true;
    try {
      worker = await translator.resetWorker();
      tests.offline = { state: 'ok', text: t('translator.worker.resetDone') };
    } catch (e) {
      tests.offline = { state: 'error', text: String(e) };
    } finally {
      resettingWorker = false;
    }
  }

  // Términos protegidos: uno por línea (el backend los normaliza al guardar).
  const MAX_TERMS = 500;
  const MAX_TERM_CHARS = 100;
  let termsText = $state('');
  let termError = $state('');

  function parseTerms(text: string): string[] {
    const seen = new Set<string>();
    const out: string[] = [];
    for (const raw of text.split(/\r?\n/)) {
      const term = raw.trim().replace(/\s+/g, ' ');
      if (!term || seen.has(term.toLowerCase())) continue;
      seen.add(term.toLowerCase());
      out.push(term);
    }
    return out;
  }

  function onTermsInput() {
    const list = parseTerms(termsText);
    if (list.some((x) => x.length > MAX_TERM_CHARS)) {
      termError = t('settings.translator.terms.tooLong', { max: MAX_TERM_CHARS });
      return;
    }
    if (list.length > MAX_TERMS) {
      termError = t('settings.translator.terms.tooMany', { max: MAX_TERMS });
      return;
    }
    termError = '';
    if (draft) draft.translator.protectedTerms = list;
  }

  // Sincroniza el texto cuando el borrador cambia por otra vía (descartar, guardar, otra ventana).
  $effect(() => {
    const list = draft?.translator.protectedTerms;
    if (!list) return;
    const parsed = untrack(() => parseTerms(termsText));
    const hasError = untrack(() => termError !== '');
    if (!hasError && parsed.join('\n') !== list.join('\n')) {
      termsText = list.join('\n');
    }
  });

  function onHistorySizeInput() {
    if (!draft) return;
    const n = Math.round(Number(draft.translator.historySize));
    draft.translator.historySize = Number.isFinite(n) ? Math.min(1000, Math.max(0, n)) : 50;
  }

  onMount(() => {
    let unlisten: (() => void) | undefined;
    (async () => {
      translatorKeys
        .status()
        .then((k) => (keyStatus = k))
        .catch(() => {});
      translator
        .workerStatus()
        .then((w) => (worker = w))
        .catch(() => {});
      const s = await api.getSettings();
      saved = s;
      draft = clone(s);
      info = await api.getAppInfo();
      await refreshHotkeyStatus();
      const u1 = await onSettingsChanged((s) => {
        // Cambios guardados desde otra ventana: solo se adoptan si aquí no hay edición en curso.
        const wasDirty = dirty;
        const prev = saved;
        saved = s;
        if (!wasDirty || !draft || !prev) {
          draft = clone(s);
          return;
        }
        // Hay edición en curso: aun así se adoptan los campos que se cambian fuera de esta
        // ventana (carpeta elegida desde ClipNotes, tamaño de su ventana) si aquí no se tocaron;
        // si no, «Guardar» los revertiría al valor antiguo del borrador.
        const c = draft.clipnotes;
        if (c.root === prev.clipnotes.root) c.root = s.clipnotes.root;
        if (c.windowWidth === prev.clipnotes.windowWidth) c.windowWidth = s.clipnotes.windowWidth;
        if (c.windowHeight === prev.clipnotes.windowHeight) c.windowHeight = s.clipnotes.windowHeight;
        const tr = draft.translator;
        if (tr.windowWidth === prev.translator.windowWidth) tr.windowWidth = s.translator.windowWidth;
        if (tr.windowHeight === prev.translator.windowHeight) tr.windowHeight = s.translator.windowHeight;
      });
      // Otra ventana (p. ej. el engranaje de ClipNotes) pide una pestaña concreta.
      const u2 = await listen<string>(SETTINGS_OPEN_TAB, (e) => {
        const wanted = e.payload as Tab;
        if (tabs.includes(wanted)) tab = wanted;
      });
      const u3 = await onWorkerStatus((w) => (worker = w));
      unlisten = () => {
        u1();
        u2();
        u3();
      };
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
    if (!draft || extError || termError) return;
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
    if (draft) extText = draft.clipnotes.extensions.join(', ');
    if (draft) termsText = draft.translator.protectedTerms.join('\n');
    extError = '';
    termError = '';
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
    if (e.ctrlKey && e.key.toLowerCase() === 's' && dirty && !extError && !termError) {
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
          <div class="row ext-row">
            <div class="label">
              <div>{t('settings.clipnotes.extensions')}</div>
              <div class="desc">{t('settings.clipnotes.extensionsDesc')}</div>
              <input
                type="text"
                class="ext-input mono"
                class:invalid={!!extError}
                bind:value={extText}
                oninput={onExtInput}
                spellcheck="false"
                autocomplete="off"
                aria-label={t('settings.clipnotes.extensions')}
              />
              {#if extError}
                <div class="desc warn-text">{extError}</div>
              {/if}
            </div>
            <button
              class="ghost"
              onclick={() => {
                extText = DEFAULT_EXTENSIONS;
                onExtInput();
              }}>{t('settings.clipnotes.extensionsDefault')}</button
            >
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
            <div class="label">
              <div>{t('settings.translator.autoCopy')}</div>
              <div class="desc">{t('settings.translator.autoCopyDesc')}</div>
            </div>
            <Toggle bind:checked={draft.translator.autoCopy} label={t('settings.translator.autoCopy')} />
          </div>
          <div class="row">
            <div class="label">
              <div>{t('settings.translator.autoTranslate')}</div>
              <div class="desc">{t('settings.translator.autoTranslateDesc')}</div>
            </div>
            <Toggle bind:checked={draft.translator.autoTranslate} label={t('settings.translator.autoTranslate')} />
          </div>
          <div class="row">
            <div class="label">
              <div>{t('settings.translator.historySize')}</div>
              <div class="desc">{t('settings.translator.historySizeDesc')}</div>
            </div>
            <input
              type="number"
              class="num"
              min="0"
              max="1000"
              step="10"
              bind:value={draft.translator.historySize}
              onchange={onHistorySizeInput}
              aria-label={t('settings.translator.historySize')}
            />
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
        </div>

        <div class="card">
          <div class="row">
            <div class="label">
              <div>{t('settings.translator.keys')}</div>
              <div class="desc">{t('settings.translator.apiKeyDesc')}</div>
            </div>
          </div>
          {#each keyedEngines as engine (engine)}
            {@const msg = keyMessage[engine]}
            {@const test = tests[engine]}
            <div class="row key-row">
              <div class="label">
                <div>{t(`settings.translator.key.${engine}` as MessageKey)}</div>
                <div class="desc" class:key-ok={keyStatus[engine]}>
                  {keyStatus[engine] ? t('settings.translator.apiKey.saved') : t('settings.translator.apiKey.missing')}
                </div>
                {#if msg}<div class="desc" class:key-ok={msg.ok} class:key-err={!msg.ok} role="status">{msg.text}</div>{/if}
                {#if test}
                  <div class="desc" class:key-ok={test.state === 'ok'} class:key-err={test.state === 'error'} role="status">
                    {test.text}
                  </div>
                {/if}
              </div>
              <input
                type="password"
                autocomplete="off"
                spellcheck="false"
                placeholder={t('settings.translator.apiKey.placeholder')}
                aria-label={t(`settings.translator.key.${engine}` as MessageKey)}
                bind:value={keyInput[engine]}
                onkeydown={(e) => e.key === 'Enter' && saveKey(engine)}
              />
              <button disabled={keyBusy || !keyInput[engine].trim()} onclick={() => saveKey(engine)}>
                {t('common.save')}
              </button>
              <button class="ghost" disabled={keyBusy || !keyStatus[engine]} onclick={() => clearKey(engine)}>
                {t('settings.translator.apiKey.remove')}
              </button>
              <button
                class="ghost"
                disabled={!keyStatus[engine] || test?.state === 'running'}
                onclick={() => testEngine(engine)}
              >
                {t('settings.translator.key.test')}
              </button>
            </div>
          {/each}
        </div>

        <div class="card">
          <div class="row terms-row">
            <div class="label">
              <div>{t('settings.translator.terms')}</div>
              <div class="desc">{t('settings.translator.termsLines')}</div>
              <textarea
                class="terms-input mono"
                class:invalid={!!termError}
                rows="6"
                bind:value={termsText}
                oninput={onTermsInput}
                spellcheck="false"
                placeholder={'MV NORDIC SEA\nCOCTG'}
                aria-label={t('settings.translator.terms')}
              ></textarea>
              {#if termError}
                <div class="desc key-err" role="alert">{termError}</div>
              {:else}
                <div class="desc">{t('settings.translator.terms.count', { n: draft.translator.protectedTerms.length })}</div>
              {/if}
            </div>
          </div>
        </div>

        <div class="card">
          <div class="row">
            <div class="label">
              <div>{t('settings.translator.worker')}</div>
              <div class="desc">{t('settings.translator.workerDesc')}</div>
              {#if worker}
                <div class="desc mono selectable" class:warn-text={worker.status.state === 'disabled' || !worker.exeFound}>
                  {workerStatusText(worker)}
                </div>
              {/if}
              {#if tests.offline}
                <div
                  class="desc"
                  class:key-ok={tests.offline.state === 'ok'}
                  class:key-err={tests.offline.state === 'error'}
                  role="status"
                >
                  {tests.offline.text}
                </div>
              {/if}
            </div>
            {#if worker?.status.state === 'disabled'}
              <button disabled={resettingWorker} onclick={resetWorker}>{t('translator.worker.reset')}</button>
            {/if}
            <button disabled={tests.offline?.state === 'running'} onclick={() => testEngine('offline')}>
              {t('settings.translator.worker.test')}
            </button>
          </div>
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

  {#if dirty || error || warnings.length || justSaved || extError || termError}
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
      <button onclick={discard} disabled={(!dirty && !extError && !termError) || saving}>{t('common.discard')}</button>
      <button class="primary" onclick={save} disabled={!dirty || saving || !!extError || !!termError}
        >{t('common.save')}</button
      >
    </footer>
  {/if}
</div>

<style>
  .key-ok {
    color: var(--ok, #2e7d32);
  }
  .key-err {
    color: var(--danger, #c62828);
  }
  input[type='password'] {
    font: inherit;
    color: var(--text);
    background: var(--bg-elev-2);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    padding: 5px 10px;
    min-height: 32px;
  }
  .key-row input[type='password'] {
    width: 180px;
    min-width: 0;
  }
  .terms-row {
    align-items: flex-start;
  }
  textarea.terms-input {
    width: 100%;
    margin-top: 6px;
    resize: vertical;
    font-size: 12px;
    color: var(--text);
    background: var(--bg-elev-2);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    padding: 6px 10px;
    outline: none;
    user-select: text;
  }
  textarea.terms-input:focus {
    border-color: var(--accent);
  }
  textarea.terms-input.invalid {
    border-color: var(--warn);
  }
  input.num {
    width: 90px;
    font: inherit;
    color: var(--text);
    background: var(--bg-elev-2);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    padding: 5px 10px;
    min-height: 32px;
  }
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
  .ext-row {
    align-items: flex-start;
  }
  input.ext-input {
    width: 100%;
    margin-top: 6px;
    font-size: 12px;
    user-select: text;
  }
  input.ext-input.invalid {
    border-bottom-color: var(--warn);
  }
</style>
