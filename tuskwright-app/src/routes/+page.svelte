<script lang="ts">
  import { onMount } from 'svelte';
  import { api, project, isDesktop } from '$lib/api';
  import { load, store, pushRecent } from '$lib/prefs';
  import { toasts } from '$lib/toast.svelte';
  import Home from '$lib/Home.svelte';
  import Project from '$lib/Project.svelte';
  import Changes from '$lib/Changes.svelte';
  import SourceField from '$lib/SourceField.svelte';

  type View = { name: 'home' } | { name: 'project'; dir: string } | { name: 'compare' };
  let view = $state<View>({ name: 'home' });
  let mode = $state(isDesktop ? 'desktop' : 'web');
  let version = $state('');

  let theme = $state(load<'system' | 'light' | 'dark'>('tw.theme', 'system'));
  $effect(() => {
    store('tw.theme', theme);
    if (theme === 'system') document.documentElement.removeAttribute('data-theme');
    else document.documentElement.dataset.theme = theme;
  });

  onMount(async () => {
    const info = await api.info().catch(() => null);
    if (info) [mode, version] = [info.mode, info.version];
    const last = load<string | null>('tw.lastProject', null);
    if (last && (await project.isProject(last).catch(() => false))) openProject(last);
  });

  function openProject(dir: string) {
    pushRecent('tw.projects', dir);
    store('tw.lastProject', dir);
    view = { name: 'project', dir };
  }

  function home() {
    store('tw.lastProject', null);
    view = { name: 'home' };
  }

  // ---------------------------------------------------------------- free compare
  let a = $state(load('tw.a', ''));
  let b = $state(load('tw.b', ''));
  let run = $state<{ a: string; b: string } | null>(null);
  const recentSources = $derived(view.name === 'compare' ? load<string[]>('tw.recent', []) : []);

  function compare() {
    if (!a.trim() || !b.trim()) return;
    store('tw.a', a);
    store('tw.b', b);
    pushRecent('tw.recent', a.trim());
    pushRecent('tw.recent', b.trim());
    run = { a: a.trim(), b: b.trim() };
  }
</script>

<div class="app">
  {#if view.name !== 'project'}
    <header class="top">
      <button class="brand" onclick={home} title="Home">
        <svg viewBox="0 0 32 32" aria-hidden="true"><rect width="32" height="32" rx="8" /><path d="M9 23c0-7 3-13 10-14m-2 14c0-5 2-9 6-10" /></svg>
        <span><strong>Tuskwright</strong><em>PostgreSQL projects</em></span>
      </button>
      {#if view.name === 'compare'}
        <div class="sources">
          <SourceField label="A" hint="current" bind:value={a} recent={recentSources} onenter={compare} />
          <button class="btn ghost icon swap" title="Swap A and B" aria-label="Swap A and B" onclick={() => ([a, b] = [b, a])}>⇄</button>
          <SourceField label="B" hint="desired" bind:value={b} recent={recentSources} onenter={compare} />
        </div>
        <button class="btn primary go" disabled={!a.trim() || !b.trim()} onclick={compare}>Compare</button>
      {/if}
    </header>
  {/if}

  {#if view.name === 'home'}
    <Home onopen={openProject} oncompare={() => (view = { name: 'compare' })} />
  {:else if view.name === 'project'}
    {#key view.dir}
      <Project dir={view.dir} onclose={home} />
    {/key}
  {:else}
    <div class="compare">
      {#if run}
        {#key run}
          <Changes a={run.a} b={run.b} heading="A → B" />
        {/key}
      {:else}
        <div class="hint">
          <p>Compare any two sources: a database (<code>postgres://…</code>), a project folder or a <code>.sql</code> dump. The script turns A into B.</p>
        </div>
      {/if}
    </div>
  {/if}

  <footer class="status">
    <span class="mode">{mode === 'web' ? 'Web' : 'Desktop'}</span>
    {#if version}<span>v{version}</span>{/if}
    <div class="grow"></div>
    <div class="theme" role="radiogroup" aria-label="Theme">
      {#each ['system', 'light', 'dark'] as t (t)}
        <button role="radio" aria-checked={theme === t} class:on={theme === t} onclick={() => (theme = t as typeof theme)}>{t}</button>
      {/each}
    </div>
  </footer>
</div>

<div class="toasts" aria-live="polite">
  {#each toasts as t (t.id)}<div class="toast {t.kind}">{t.text}</div>{/each}
</div>

<style>
  .app { display: flex; flex-direction: column; height: 100vh; }
  .top { display: flex; align-items: flex-end; gap: 16px; padding: 10px 16px 12px; background: var(--surface); border-bottom: 1px solid var(--border); }
  .brand { display: flex; align-items: center; gap: 10px; border: 0; background: none; padding: 0 0 2px; text-align: left; min-width: 180px; }
  .brand svg { width: 28px; height: 28px; flex: none; }
  .brand rect { fill: var(--accent); }
  .brand path { stroke: var(--surface); stroke-width: 2.6; fill: none; stroke-linecap: round; }
  .brand strong { display: block; font-size: 15px; letter-spacing: -0.01em; }
  .brand em { display: block; font-style: normal; font-size: 11px; color: var(--muted); }
  .sources { flex: 1; display: flex; align-items: flex-end; gap: 6px; min-width: 0; }
  .swap { margin-bottom: 2px; color: var(--muted); }
  .go { height: 34px; }
  .compare { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .hint { margin: auto; max-width: 520px; color: var(--muted); text-align: center; padding: 24px; }
  .hint code { font: 12px var(--mono); color: var(--text); }
  .status { display: flex; gap: 14px; align-items: center; height: 26px; padding: 0 12px; border-top: 1px solid var(--border); background: var(--surface); font-size: 11.5px; color: var(--muted); flex: none; }
  .mode { font-weight: 600; color: var(--accent); }
  .grow { flex: 1; }
  .theme { display: flex; border: 1px solid var(--border); border-radius: 6px; overflow: hidden; }
  .theme button { border: 0; background: none; padding: 1px 8px; font-size: 11px; color: var(--muted); text-transform: capitalize; }
  .theme button.on { background: var(--hover); color: var(--text); }
  .toasts { position: fixed; right: 16px; bottom: 40px; display: grid; gap: 8px; z-index: 60; }
  .toast { padding: 10px 14px; border-radius: 9px; background: var(--text); color: var(--surface); box-shadow: var(--shadow); max-width: 440px; font-size: 12.5px; animation: in 0.18s ease-out; white-space: pre-wrap; }
  .toast.error { background: var(--danger-fill); color: #fff; }
  @keyframes in { from { transform: translateY(6px); opacity: 0; } }
  @media (prefers-reduced-motion: reduce) { .toast { animation: none; } }
</style>
