<script lang="ts">
  import { onMount } from 'svelte';
  import { api, type AppInfo } from './api';
  import { t } from './i18n.svelte';

  let info = $state<AppInfo | null>(null);
  let message = $state<{ kind: 'ok' | 'error'; text: string } | null>(null);

  onMount(async () => {
    info = await api.getAppInfo();
  });

  async function copyDiagnostics() {
    try {
      await api.copyDiagnostics();
      message = { kind: 'ok', text: t('common.copied') };
    } catch (e) {
      message = { kind: 'error', text: String(e) };
    }
  }

  async function openLicenses() {
    try {
      await api.openLicensesFolder();
    } catch (e) {
      message = { kind: 'error', text: e === 'licensesMissing' ? t('about.licensesMissing') : String(e) };
    }
  }

  async function openLogs() {
    try {
      await api.openLogsFolder();
    } catch (e) {
      message = { kind: 'error', text: String(e) };
    }
  }
</script>

<div class="about">
  <div class="brand">
    <img src="/app-icon.png" alt="" width="64" height="64" />
    <div>
      <h1>{t('app.name')}</h1>
      <div class="dim">{info ? t('about.version', { version: info.version }) : t('common.loading')}{info?.debug ? ' (debug)' : ''}</div>
      <div class="faint">{t('about.tagline')}</div>
    </div>
  </div>

  {#if info}
    <div class="card sys">
      <h3>{t('about.system')}</h3>
      <div class="faint mono">{info.os}</div>
      <div class="faint mono">Tauri {info.tauriVersion} · WebView2 {info.webviewVersion ?? '?'}</div>
    </div>
  {/if}

  <div class="actions">
    <button class="link" onclick={openLicenses}>{t('about.licenses')}</button>
    <button class="link" onclick={openLogs}>{t('about.openLogs')}</button>
  </div>

  <div class="diag">
    <button class="primary" onclick={copyDiagnostics}>{t('about.diagnostics')}</button>
    <span class="faint">{t('about.diagnosticsDesc')}</span>
  </div>

  {#if message}
    <div class="banner {message.kind}">{message.text}</div>
  {/if}
</div>

<style>
  .about {
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  .brand {
    display: flex;
    gap: 16px;
    align-items: center;
  }
  .sys {
    padding: 12px 16px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    user-select: text;
  }
  .actions {
    display: flex;
    gap: 20px;
  }
  .diag {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 6px;
  }
</style>
