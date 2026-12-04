// Arranque común de cada ventana: CSS compartido, i18n y montaje del componente raíz.
import '../styles/app.css';
import { mount, type Component } from 'svelte';
import { initI18n } from './i18n.svelte';

export async function boot(App: Component): Promise<void> {
  // Sin menú contextual del navegador (salvo en campos de texto).
  document.addEventListener('contextmenu', (e) => {
    const el = e.target as HTMLElement | null;
    if (!el?.closest('input, textarea, [contenteditable="true"]')) e.preventDefault();
  });
  await initI18n();
  const target = document.getElementById('app');
  if (target) mount(App, { target });
}
