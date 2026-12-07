<script lang="ts">
  import type { Snippet } from 'svelte';
  let { title, onclose, children, foot, wide = false }: {
    title: string; onclose: () => void; children: Snippet; foot?: Snippet; wide?: boolean;
  } = $props();
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && onclose()} />

<div class="scrim" role="presentation" onclick={(e) => e.target === e.currentTarget && onclose()}>
  <div class="dialog" class:wide role="dialog" aria-modal="true" aria-label={title} tabindex="-1">
    <h2>{title}</h2>
    {@render children()}
    {#if foot}<div class="foot">{@render foot()}</div>{/if}
  </div>
</div>

<style>
  .scrim { position: fixed; inset: 0; background: rgb(0 0 0 / 0.35); display: grid; place-items: center; z-index: 50; backdrop-filter: blur(2px); }
  .dialog {
    width: min(520px, calc(100vw - 32px)); max-height: calc(100vh - 48px); overflow: auto; padding: 22px 24px;
    background: var(--surface); border-radius: 14px; border: 1px solid var(--border); box-shadow: var(--shadow);
    display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; overflow-wrap: anywhere;
  }
  .dialog.wide { width: min(680px, calc(100vw - 32px)); }
  h2 { margin: 0; font-size: 17px; }
  .dialog :global(p) { margin: 0; color: var(--muted); }
  .foot { display: flex; justify-content: flex-end; gap: 8px; margin-top: 6px; }
</style>
