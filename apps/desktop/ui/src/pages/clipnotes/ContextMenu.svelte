<script lang="ts" module>
  export interface MenuItem {
    id: string;
    label: string;
    danger?: boolean;
    disabled?: boolean;
    separator?: boolean;
  }
</script>

<script lang="ts">
  // Menú contextual flotante. Se recoloca para no salirse de la ventana. Esc o clic fuera lo cierra.
  import { onMount } from 'svelte';

  let {
    x,
    y,
    items,
    onpick,
    onclose,
  }: {
    x: number;
    y: number;
    items: MenuItem[];
    onpick: (id: string) => void;
    onclose: () => void;
  } = $props();

  let el = $state<HTMLDivElement | null>(null);
  // svelte-ignore state_referenced_locally
  let pos = $state({ left: x, top: y });
  let active = $state(-1);

  onMount(() => {
    if (!el) return;
    const r = el.getBoundingClientRect();
    pos = {
      left: Math.max(4, Math.min(x, window.innerWidth - r.width - 4)),
      top: Math.max(4, Math.min(y, window.innerHeight - r.height - 4)),
    };
    el.focus();
  });

  const enabled = $derived(items.map((it, i) => (it.disabled ? -1 : i)).filter((i) => i >= 0));

  function onkeydown(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === 'Escape') {
      e.preventDefault();
      onclose();
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (!enabled.length) return;
      const at = enabled.indexOf(active);
      const next = e.key === 'ArrowDown' ? (at + 1) % enabled.length : (at - 1 + enabled.length) % enabled.length;
      active = enabled[at < 0 ? (e.key === 'ArrowDown' ? 0 : enabled.length - 1) : next];
    } else if (e.key === 'Enter' && active >= 0) {
      e.preventDefault();
      onpick(items[active].id);
    }
  }
</script>

<div
  class="shield"
  role="presentation"
  onmousedown={onclose}
  oncontextmenu={(e) => {
    e.preventDefault();
    onclose();
  }}
></div>
<div
  bind:this={el}
  class="menu"
  role="menu"
  tabindex="-1"
  style:left="{pos.left}px"
  style:top="{pos.top}px"
  {onkeydown}
>
  {#each items as it, i (it.id)}
    {#if it.separator}
      <div class="sep" role="separator"></div>
    {/if}
    <button
      role="menuitem"
      class:danger={it.danger}
      class:active={i === active}
      disabled={it.disabled}
      onmouseenter={() => (active = i)}
      onclick={() => onpick(it.id)}>{it.label}</button
    >
  {/each}
</div>

<style>
  .shield {
    position: fixed;
    inset: 0;
    z-index: 40;
  }
  .menu {
    position: fixed;
    z-index: 41;
    min-width: 190px;
    max-width: calc(100vw - 8px);
    padding: 4px;
    background: var(--bg-elev);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.5);
    display: flex;
    flex-direction: column;
    outline: none;
  }
  button {
    text-align: left;
    background: transparent;
    border: none;
    border-radius: 4px;
    min-height: 28px;
    padding: 3px 10px;
    font-size: 13px;
    white-space: nowrap;
  }
  button.active:not(:disabled) {
    background: var(--bg-hover);
  }
  button.danger {
    color: var(--danger);
  }
  .sep {
    height: 1px;
    margin: 4px 2px;
    background: var(--border);
  }
</style>
