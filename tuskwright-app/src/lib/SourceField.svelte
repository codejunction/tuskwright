<script lang="ts">
  import { isDesktop, pick } from './api';

  let {
    label,
    hint,
    value = $bindable(''),
    recent = [] as string[],
    onenter
  }: { label: string; hint: string; value: string; recent?: string[]; onenter?: () => void } = $props();

  let open = $state(false);

  const kind = $derived(
    /^postgres(ql)?:\/\//i.test(value) ? 'database' : /\.sql$/i.test(value.trim()) ? 'dump' : value ? 'project' : ''
  );

  /** A URL with its password masked, for display. */
  function mask(s: string) {
    return s.replace(/^(postgres(?:ql)?:\/\/[^:@/]+):[^@]+@/i, '$1:•••@');
  }

  async function browse(k: 'project' | 'dump') {
    const p = await pick(k);
    if (p) value = p;
  }
</script>

<div class="field">
  <div class="label"><span>{label}</span><em>{hint}</em></div>
  <div class="box" class:focus={open}>
    <span class="kind {kind}" title={kind || 'source'}>
      {#if kind === 'database'}
        <svg viewBox="0 0 16 16"><ellipse cx="8" cy="3.5" rx="5.5" ry="2" /><path d="M2.5 3.5v9c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2v-9M2.5 8c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2" /></svg>
      {:else if kind === 'dump'}
        <svg viewBox="0 0 16 16"><path d="M4 1.5h5.5L13 5v9.5H4z" /><path d="M9.5 1.5V5H13M6 8.5h5M6 11h5" /></svg>
      {:else}
        <svg viewBox="0 0 16 16"><path d="M1.5 3.5h5l1.5 2h6.5v8h-13z" /></svg>
      {/if}
    </span>
    <input
      bind:value
      spellcheck="false"
      autocomplete="off"
      placeholder="postgres://user@host/db, a project folder or a .sql dump"
      aria-label={label}
      onfocus={() => (open = true)}
      oninput={() => (open = false)}
      onblur={() => setTimeout(() => (open = false), 150)}
      onkeydown={(e) => e.key === 'Enter' && onenter?.()}
    />
    {#if isDesktop}
      <button class="btn ghost small" title="Choose a project folder" onclick={() => browse('project')}>Folder</button>
      <button class="btn ghost small" title="Choose a .sql dump" onclick={() => browse('dump')}>File</button>
    {/if}
  </div>
  {#if open && recent.filter((r) => r !== value).length}
    <ul class="recent" role="listbox">
      {#each recent.filter((r) => r !== value).slice(0, 6) as r (r)}
        <li><button onmousedown={() => (value = r)} title={mask(r)}>{mask(r)}</button></li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .field { position: relative; flex: 1; min-width: 0; }
  .label { display: flex; gap: 8px; align-items: baseline; margin: 0 0 4px 2px; font-size: 11px; }
  .label span { font-weight: 600; letter-spacing: 0.06em; text-transform: uppercase; color: var(--muted); }
  .label em { font-style: normal; color: var(--faint); }
  .box {
    display: flex; align-items: center; gap: 2px; height: 34px; padding: 0 4px 0 8px;
    background: var(--surface); border: 1px solid var(--border); border-radius: var(--radius);
    transition: border-color 0.12s, box-shadow 0.12s;
  }
  .box.focus { border-color: var(--accent); box-shadow: 0 0 0 3px var(--accent-soft); }
  input { flex: 1; min-width: 0; border: 0; outline: 0; background: transparent; font-family: var(--mono); font-size: 12px; }
  input::placeholder { color: var(--faint); font-family: var(--sans); }
  .kind svg { width: 16px; height: 16px; fill: none; stroke: currentColor; stroke-width: 1.3; display: block; }
  .kind { color: var(--faint); margin-right: 4px; }
  .kind.database { color: var(--accent); }
  .kind.project, .kind.dump { color: var(--muted); }
  .small { height: 24px; padding: 0 8px; font-size: 12px; color: var(--muted); }
  .recent {
    position: absolute; z-index: 20; left: 0; right: 0; top: 100%; margin: 4px 0 0; padding: 4px;
    list-style: none; background: var(--surface); border: 1px solid var(--border); border-radius: var(--radius);
    box-shadow: var(--shadow);
  }
  .recent button {
    width: 100%; text-align: left; border: 0; background: transparent; padding: 6px 8px; border-radius: 5px;
    font: 12px var(--mono); color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
  }
  .recent button:hover { background: var(--hover); color: var(--text); }
</style>
