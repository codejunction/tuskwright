<script lang="ts">
  import { onMount } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { api, isDesktop, pick, saveText, type Compared, type Node, type Options, type Script } from '$lib/api';
  import { sqlView, mergeView } from '$lib/cm';
  import SourceField from '$lib/SourceField.svelte';

  // ---------------------------------------------------------------- persisted settings
  const load = <T,>(key: string, fallback: T): T => {
    try {
      const v = localStorage.getItem(key);
      return v ? (JSON.parse(v) as T) : fallback;
    } catch {
      return fallback;
    }
  };
  const store = (key: string, v: unknown) => {
    try {
      localStorage.setItem(key, JSON.stringify(v));
    } catch {
      /* private mode */
    }
  };

  const defaultOptions: Options = {
    transaction: true,
    ifExists: false,
    concurrently: false,
    dropBeforeCreate: false,
    commentsToEnd: false,
    notValid: false,
    noCheckBodies: false,
    ignoreColumnOrder: false,
    ignorePrivileges: false
  };
  const optionLabels: [keyof Options, string, string][] = [
    ['transaction', 'Wrap in a transaction', 'START TRANSACTION … COMMIT'],
    ['ifExists', 'IF EXISTS / IF NOT EXISTS', 'Tolerate objects that are already there'],
    ['concurrently', 'Build indexes concurrently', 'CREATE INDEX CONCURRENTLY'],
    ['dropBeforeCreate', 'Drop before create', 'For functions, views and triggers'],
    ['notValid', 'Add constraints NOT VALID', 'Then VALIDATE them separately'],
    ['commentsToEnd', 'Comments at the end', ''],
    ['noCheckBodies', 'Skip function body checks', 'SET check_function_bodies = false'],
    ['ignoreColumnOrder', 'Ignore column order', ''],
    ['ignorePrivileges', 'Ignore owners and privileges', '']
  ];

  let a = $state(load('tw.a', ''));
  let b = $state(load('tw.b', ''));
  let recent = $state(load<string[]>('tw.recent', []));
  let options = $state<Options>({ ...defaultOptions, ...load('tw.options', {}) });
  let theme = $state(load<'system' | 'light' | 'dark'>('tw.theme', 'system'));

  $effect(() => store('tw.a', a));
  $effect(() => store('tw.b', b));
  $effect(() => store('tw.options', options));
  $effect(() => {
    store('tw.theme', theme);
    if (theme === 'system') document.documentElement.removeAttribute('data-theme');
    else document.documentElement.dataset.theme = theme;
  });

  // ---------------------------------------------------------------- compare
  let compared = $state<Compared | null>(null);
  let comparing = $state(false);
  let error = $state('');
  const checked = new SvelteSet<number>();
  const collapsed = new SvelteSet<number>();
  let selected = $state<number | null>(null);
  let tab = $state<'object' | 'script'>('script');
  let mode = $state('');

  onMount(async () => {
    mode = (await api.info().catch(() => ({ mode: isDesktop ? 'desktop' : 'web' }))).mode;
  });

  function remember(s: string) {
    if (!s) return;
    recent = [s, ...recent.filter((r) => r !== s)].slice(0, 12);
    store('tw.recent', recent);
  }

  async function compare() {
    if (!a.trim() || !b.trim() || comparing) return;
    comparing = true;
    error = '';
    try {
      const r = await api.compare(a.trim(), b.trim(), $state.snapshot(options));
      compared = r;
      checked.clear();
      collapsed.clear();
      for (const n of r.nodes) checked.add(n.id);
      selected = r.nodes.find((n) => n.parent !== null || !children.get(n.id))?.id ?? null;
      tab = r.nodes.length ? 'script' : 'object';
      remember(a.trim());
      remember(b.trim());
    } catch (e) {
      error = String(e instanceof Error ? e.message : e);
    } finally {
      comparing = false;
    }
  }

  function swap() {
    [a, b] = [b, a];
    compared = null;
  }

  // ---------------------------------------------------------------- tree
  let query = $state('');
  let only = $state<'all' | 'added' | 'removed' | 'changed'>('all');

  const nodes = $derived(compared?.nodes ?? []);
  const byId = $derived(new Map(nodes.map((n) => [n.id, n])));
  const children = $derived.by(() => {
    const m = new Map<number | null, Node[]>();
    for (const n of nodes) {
      const k = n.parent;
      if (!m.has(k)) m.set(k, []);
      m.get(k)!.push(n);
    }
    return m;
  });
  const counts = $derived({
    added: nodes.filter((n) => n.change === 'added').length,
    removed: nodes.filter((n) => n.change === 'removed').length,
    changed: nodes.filter((n) => n.change === 'changed' && !children.get(n.id)).length
  });

  function descendants(id: number, out: number[] = []): number[] {
    for (const c of children.get(id) ?? []) {
      out.push(c.id);
      descendants(c.id, out);
    }
    return out;
  }

  /** Rows to show: matching nodes and their ancestors, in tree order. */
  const rows = $derived.by(() => {
    const q = query.trim().toLowerCase();
    const matches = (n: Node) =>
      (only === 'all' || n.change === only) &&
      (!q || n.name.toLowerCase().includes(q) || n.kind.toLowerCase().includes(q));
    const keep = new Set<number>();
    for (const n of nodes) {
      if (matches(n)) {
        let p: Node | undefined = n;
        while (p) {
          keep.add(p.id);
          p = p.parent !== null ? byId.get(p.parent) : undefined;
        }
      }
    }
    const out: { node: Node; depth: number }[] = [];
    const walk = (parent: number | null, depth: number) => {
      for (const n of children.get(parent) ?? []) {
        if (!keep.has(n.id)) continue;
        out.push({ node: n, depth });
        if (!collapsed.has(n.id) || q) walk(n.id, depth + 1);
      }
    };
    walk(null, 0);
    return out;
  });

  function checkState(id: number): 'on' | 'off' | 'some' {
    const d = descendants(id);
    const all = [id, ...d];
    const on = all.filter((x) => checked.has(x)).length;
    return on === 0 ? 'off' : on === all.length ? 'on' : 'some';
  }

  function toggle(id: number) {
    const turnOn = checkState(id) !== 'on';
    for (const x of [id, ...descendants(id)]) turnOn ? checked.add(x) : checked.delete(x);
  }

  function setAll(on: boolean) {
    for (const n of nodes) on ? checked.add(n.id) : checked.delete(n.id);
  }

  // ---------------------------------------------------------------- object view
  let docs = $state<{ a: string | null; b: string | null } | null>(null);
  $effect(() => {
    const id = selected;
    docs = null;
    if (id === null || !compared) return;
    api.objectSql(id).then((d) => {
      if (selected === id) docs = d;
    });
  });

  // ---------------------------------------------------------------- script
  let script = $state<Script | null>(null);
  let building = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    const ids = [...checked];
    const opts = $state.snapshot(options);
    if (!compared) {
      script = null;
      return;
    }
    clearTimeout(timer);
    building = true;
    timer = setTimeout(async () => {
      try {
        script = await api.script(ids, opts);
      } catch (e) {
        toast(String(e instanceof Error ? e.message : e), 'error');
      } finally {
        building = false;
      }
    }, 120);
  });

  const empty = $derived(!script || !script.sql.trim());
  const canDeploy = $derived(compared?.aKind === 'database' && !empty);
  const canUpdate = $derived(compared?.aKind === 'project' && checked.size > 0);

  // ---------------------------------------------------------------- actions
  let toasts = $state<{ id: number; text: string; kind: 'ok' | 'error' }[]>([]);
  let toastId = 0;
  function toast(text: string, kind: 'ok' | 'error' = 'ok') {
    const id = ++toastId;
    toasts.push({ id, text, kind });
    setTimeout(() => (toasts = toasts.filter((t) => t.id !== id)), kind === 'error' ? 7000 : 3500);
  }

  async function copy() {
    if (!script) return;
    await navigator.clipboard.writeText(script.sql);
    toast('Script copied');
  }

  async function save() {
    if (script && (await saveText('migration.sql', script.sql))) toast('Script saved');
  }

  let confirming = $state(false);
  let deploying = $state(false);
  let acknowledged = $state(false);

  async function deploy() {
    if (!script) return;
    deploying = true;
    try {
      await api.deploy(script.sql);
      confirming = false;
      toast('Deployed. Comparing again…');
      await compare();
    } catch (e) {
      toast(String(e instanceof Error ? e.message : e), 'error');
    } finally {
      deploying = false;
    }
  }

  async function updateProject() {
    try {
      const r = await api.updateProject([...checked]);
      toast(`Project updated: ${r.files} file${r.files === 1 ? '' : 's'} written`);
      await compare();
    } catch (e) {
      toast(String(e instanceof Error ? e.message : e), 'error');
    }
  }

  let exporting = $state(false);
  let exportSource = $state('');
  let exportDir = $state('');
  let exportBusy = $state(false);
  async function doExport() {
    exportBusy = true;
    try {
      const r = await api.exportProject(exportSource.trim(), exportDir.trim());
      toast(`Project created with ${r.files} files`);
      remember(exportDir.trim());
      exporting = false;
      a = exportDir.trim();
      b = exportSource.trim();
      await compare();
    } catch (e) {
      toast(String(e instanceof Error ? e.message : e), 'error');
    } finally {
      exportBusy = false;
    }
  }

  let showOptions = $state(false);

  function newProject() {
    showOptions = false;
    exportSource = [a, b].find((s) => /^postgres(ql)?:\/\//i.test(s.trim())) ?? '';
    exportDir = '';
    exporting = true;
  }

  async function browseDir() {
    const d = await pick('project');
    if (d) exportDir = d;
  }

  function onKey(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
      e.preventDefault();
      compare();
    }
    if (e.key === 'Escape') {
      showOptions = false;
      confirming = false;
      exporting = false;
    }
  }

  const changeLabel = { added: 'Added', removed: 'Removed', changed: 'Changed' } as const;
  const selectedNode = $derived(selected !== null ? byId.get(selected) : undefined);
</script>

<svelte:window onkeydown={onKey} />

<div class="app">
  <header class="top">
    <div class="brand">
      <svg viewBox="0 0 32 32" aria-hidden="true"><rect width="32" height="32" rx="8" /><path d="M9 23c0-7 3-13 10-14m-2 14c0-5 2-9 6-10" /></svg>
      <div>
        <strong>Tuskwright</strong>
        <span>PostgreSQL schema compare</span>
      </div>
    </div>

    <div class="sources">
      <SourceField label="A" hint="current" bind:value={a} {recent} onenter={compare} />
      <button class="btn ghost icon swap" title="Swap A and B" aria-label="Swap A and B" onclick={swap}>
        <svg viewBox="0 0 16 16"><path d="M3 5.5h10M10 2.5l3 3-3 3M13 10.5H3M6 7.5l-3 3 3 3" /></svg>
      </button>
      <SourceField label="B" hint="desired" bind:value={b} {recent} onenter={compare} />
    </div>

    <div class="actions">
      <button class="btn tall" onclick={newProject} title="Create a project from a database">New project…</button>
      <div class="menu-wrap">
        <button class="btn" aria-expanded={showOptions} onclick={() => (showOptions = !showOptions)}>
          Options
          <svg class="chev" viewBox="0 0 16 16"><path d="M4 6l4 4 4-4" /></svg>
        </button>
        {#if showOptions}
          <div class="menu" role="dialog" aria-label="Script options">
            {#each optionLabels as [key, title, sub] (key)}
              <label class="opt">
                <input type="checkbox" bind:checked={options[key]} />
                <span>{title}{#if sub}<em>{sub}</em>{/if}</span>
              </label>
            {/each}
            <div class="menu-foot">
              <button class="btn ghost" onclick={() => (options = { ...defaultOptions })}>Reset</button>
            </div>
          </div>
        {/if}
      </div>
      <button class="btn primary compare" disabled={!a.trim() || !b.trim() || comparing} onclick={compare}>
        {#if comparing}<span class="spinner" aria-hidden="true"></span> Comparing{:else}Compare <span class="kbd on">Ctrl ⏎</span>{/if}
      </button>
    </div>
  </header>

  {#if error}
    <div class="banner" role="alert">
      <strong>Could not compare.</strong>
      <span>{error}</span>
      <button class="btn ghost" onclick={() => (error = '')}>Dismiss</button>
    </div>
  {/if}

  {#if !compared}
    <section class="welcome">
      <div class="card">
        <h1>Compare two PostgreSQL schemas</h1>
        <p>
          Point <b>A</b> at what you have and <b>B</b> at what you want. Each can be a live database
          (<code>postgres://…</code>), a project folder or a <code>.sql</code> dump. Tuskwright lists every difference
          and writes the script that turns A into B, in dependency order.
        </p>
        <ul class="steps">
          <li><span>1</span>Deploy a project to a database: A = database, B = project.</li>
          <li><span>2</span>Pull database changes into a project: A = project, B = database.</li>
          <li><span>3</span>Review a release: A = last release's dump, B = this one.</li>
        </ul>
        <div class="cta">
          <div>
            <strong>No project yet?</strong>
            <span>Create one from an existing database: one SQL file per object, ready for version control.</span>
          </div>
          <button class="btn primary" onclick={newProject}>Create project from database…</button>
        </div>
        <p class="muted">Projects use pgCodeKeeper's layout, so existing pgCodeKeeper projects open as they are.</p>
      </div>
    </section>
  {:else}
    <main class="body">
      <aside class="side">
        <div class="side-head">
          <input class="search" placeholder="Filter objects" bind:value={query} aria-label="Filter objects" />
          <div class="chips" role="tablist">
            <button class="chip" class:on={only === 'all'} onclick={() => (only = 'all')}>All</button>
            <button class="chip added" class:on={only === 'added'} onclick={() => (only = 'added')}
              ><i></i>{counts.added}</button
            >
            <button class="chip removed" class:on={only === 'removed'} onclick={() => (only = 'removed')}
              ><i></i>{counts.removed}</button
            >
            <button class="chip changed" class:on={only === 'changed'} onclick={() => (only = 'changed')}
              ><i></i>{counts.changed}</button
            >
          </div>
          <div class="select-all">
            <span>{checked.size} of {nodes.length} selected</span>
            <button class="link" onclick={() => setAll(true)}>All</button>
            <button class="link" onclick={() => setAll(false)}>None</button>
          </div>
        </div>
        <div class="tree" role="tree">
          {#if !nodes.length}
            <div class="none">
              <svg viewBox="0 0 24 24"><path d="M5 12.5l4.5 4.5L19 7.5" /></svg>
              <strong>A and B are identical</strong>
              <span>Nothing to migrate.</span>
            </div>
          {/if}
          {#each rows as { node, depth } (node.id)}
            {@const kids = children.get(node.id)}
            {@const st = checkState(node.id)}
            <div
              class="row"
              class:sel={selected === node.id}
              style:padding-left="{8 + depth * 16}px"
              role="treeitem"
              aria-selected={selected === node.id}
              aria-expanded={kids ? !collapsed.has(node.id) : undefined}
              tabindex="0"
              onclick={() => {
                selected = node.id;
                tab = 'object';
              }}
              onkeydown={(e) => {
                if (e.key === ' ') {
                  e.preventDefault();
                  toggle(node.id);
                } else if (e.key === 'Enter') {
                  selected = node.id;
                  tab = 'object';
                }
              }}
            >
              {#if kids}
                <button
                  class="twisty"
                  aria-label={collapsed.has(node.id) ? 'Expand' : 'Collapse'}
                  onclick={(e) => {
                    e.stopPropagation();
                    collapsed.has(node.id) ? collapsed.delete(node.id) : collapsed.add(node.id);
                  }}
                >
                  <svg viewBox="0 0 16 16" class:closed={collapsed.has(node.id)}><path d="M4 6l4 4 4-4" /></svg>
                </button>
              {:else}
                <span class="twisty"></span>
              {/if}
              <input
                type="checkbox"
                checked={st === 'on'}
                indeterminate={st === 'some'}
                aria-label="Include {node.name}"
                onclick={(e) => {
                  e.stopPropagation();
                  toggle(node.id);
                }}
              />
              <span class="dot {node.change}" title={changeLabel[node.change]}></span>
              <span class="name" title={node.name}>{node.name}</span>
              <span class="type">{node.kind.toLowerCase()}</span>
            </div>
          {/each}
        </div>
      </aside>

      <section class="main">
        <nav class="tabs">
          <button class:on={tab === 'object'} onclick={() => (tab = 'object')}>Object</button>
          <button class:on={tab === 'script'} onclick={() => (tab = 'script')}>
            Script
            {#if script?.dangers.length}<span class="badge warn">{script.dangers.length}</span>{/if}
          </button>
          <div class="grow"></div>
          {#if tab === 'script'}
            <span class="muted small">{building ? 'Updating…' : ''}</span>
            <button class="btn ghost" disabled={empty} onclick={copy}>Copy</button>
            <button class="btn" disabled={empty} onclick={save}>Save…</button>
            {#if compared.aKind === 'project'}
              <button class="btn" disabled={!canUpdate} onclick={updateProject} title="Write B's version of the selected objects into project A">
                Update project A
              </button>
            {/if}
            {#if compared.aKind === 'database'}
              <button
                class="btn primary"
                disabled={!canDeploy}
                onclick={() => {
                  acknowledged = false;
                  confirming = true;
                }}>Deploy to A…</button
              >
            {/if}
          {/if}
        </nav>

        {#if tab === 'object'}
          <div class="pane">
            {#if selectedNode}
              <div class="obj-head">
                <span class="pill {selectedNode.change}">{changeLabel[selectedNode.change]}</span>
                <span class="obj-kind">{selectedNode.kind}</span>
                <strong>{selectedNode.schema && selectedNode.kind !== 'SCHEMA' ? selectedNode.schema + '.' : ''}{selectedNode.name}</strong>
              </div>
              <div class="sides"><span>A · current</span><span>B · desired</span></div>
              <div class="editor merge">
                {#if docs}
                  <div class="fill" use:mergeView={{ a: docs.a ?? '', b: docs.b ?? '' }}></div>
                {/if}
              </div>
            {:else}
              <div class="placeholder">Select an object to see A and B side by side.</div>
            {/if}
          </div>
        {:else}
          <div class="pane">
            {#if script?.dangers.length}
              <div class="dangers" role="status">
                <svg viewBox="0 0 16 16"><path d="M8 1.5l7 12.5H1z M8 6v4 M8 11.5v1" /></svg>
                <span>This script can lose data:</span>
                {#each script.dangers as d (d)}<span class="tag">{d.replace('_', ' ')}</span>{/each}
              </div>
            {/if}
            <div class="editor">
              {#if empty}
                <div class="placeholder">
                  {checked.size ? 'The selected objects need no changes.' : 'Select objects on the left to build a script.'}
                </div>
              {:else}
                <div class="fill" use:sqlView={script?.sql ?? ''}></div>
              {/if}
            </div>
          </div>
        {/if}
      </section>
    </main>
  {/if}

  <footer class="status">
    <span class="mode">{mode === 'web' ? 'Web' : 'Desktop'}</span>
    {#if compared}
      <span>{compared.aKind} → {compared.bKind}</span>
      <span>{nodes.length} differences</span>
      <span>compared in {compared.millis} ms</span>
    {:else}
      <span>Ready</span>
    {/if}
    <div class="grow"></div>
    <div class="theme" role="radiogroup" aria-label="Theme">
      {#each ['system', 'light', 'dark'] as t (t)}
        <button class:on={theme === t} onclick={() => (theme = t as typeof theme)}>{t}</button>
      {/each}
    </div>
  </footer>
</div>

{#if confirming && script}
  <div class="scrim" role="presentation" onclick={(e) => e.target === e.currentTarget && (confirming = false)}>
    <div class="dialog" role="dialog" aria-modal="true" aria-label="Deploy" tabindex="-1">
      <h2>Deploy to A?</h2>
      <p>The script runs on <code>{a.replace(/:[^:@/]+@/, ':•••@')}</code> as one batch.</p>
      {#if script.dangers.length}
        <div class="dangers inline">
          <span>It can lose data:</span>
          {#each script.dangers as d (d)}<span class="tag">{d.replace('_', ' ')}</span>{/each}
        </div>
        <label class="ack"><input type="checkbox" bind:checked={acknowledged} /> I understand and want to deploy anyway</label>
      {/if}
      <div class="dialog-foot">
        <button class="btn" onclick={() => (confirming = false)}>Cancel</button>
        <button
          class="btn primary"
          class:danger-fill={script.dangers.length}
          disabled={deploying || (script.dangers.length > 0 && !acknowledged)}
          onclick={deploy}>{deploying ? 'Deploying…' : 'Deploy'}</button
        >
      </div>
    </div>
  </div>
{/if}

{#if exporting}
  <div class="scrim" role="presentation" onclick={(e) => e.target === e.currentTarget && (exporting = false)}>
    <div class="dialog" role="dialog" aria-modal="true" aria-label="New project" tabindex="-1">
      <h2>Create a project from a database</h2>
      <p>
        Reads the schema and writes every object into a folder, one SQL file per object, in pgCodeKeeper's layout.
        The folder must be new or empty. A dump or another project works as the source too.
      </p>
      <SourceField label="Database" hint="postgres://user@host/db" bind:value={exportSource} {recent} />
      <label class="plain">
        <span>New project folder</span>
        <div class="row-input">
          <input bind:value={exportDir} placeholder="C:\\work\\my-db" spellcheck="false" />
          {#if isDesktop}<button class="btn" type="button" onclick={browseDir}>Browse…</button>{/if}
        </div>
      </label>
      <div class="dialog-foot">
        <button class="btn" onclick={() => (exporting = false)}>Cancel</button>
        <button class="btn primary" disabled={exportBusy || !exportSource.trim() || !exportDir.trim()} onclick={doExport}
          >{exportBusy ? 'Creating…' : 'Create project'}</button
        >
      </div>
    </div>
  </div>
{/if}

<div class="toasts" aria-live="polite">
  {#each toasts as t (t.id)}
    <div class="toast {t.kind}">{t.text}</div>
  {/each}
</div>

<style>
  .app { display: flex; flex-direction: column; height: 100vh; }
  .welcome, .body { flex: 1; min-height: 0; }

  /* top bar */
  .top {
    display: flex; align-items: flex-end; gap: 20px; padding: 12px 16px 14px;
    background: var(--surface); border-bottom: 1px solid var(--border);
  }
  .brand { display: flex; align-items: center; gap: 10px; padding-bottom: 2px; min-width: 190px; }
  .brand svg { width: 30px; height: 30px; flex: none; }
  .brand rect { fill: var(--accent); }
  .brand path { stroke: var(--surface); stroke-width: 2.6; fill: none; stroke-linecap: round; }
  .brand strong { display: block; font-size: 15px; letter-spacing: -0.01em; }
  .brand span { display: block; font-size: 11px; color: var(--muted); }
  .sources { flex: 1; display: flex; align-items: flex-end; gap: 6px; min-width: 0; }
  .swap { margin-bottom: 2px; color: var(--muted); }
  .swap svg, .chev { width: 16px; height: 16px; fill: none; stroke: currentColor; stroke-width: 1.4; }
  .actions { display: flex; gap: 8px; padding-bottom: 2px; }
  .compare { height: 34px; padding: 0 16px; }
  .kbd.on { color: inherit; opacity: 0.7; border-color: currentColor; }
  .menu-wrap { position: relative; }
  .menu-wrap > .btn { height: 34px; }
  .menu {
    position: absolute; right: 0; top: calc(100% + 6px); z-index: 30; width: 300px; padding: 6px;
    background: var(--surface); border: 1px solid var(--border); border-radius: 10px; box-shadow: var(--shadow);
  }
  .opt { display: flex; gap: 10px; padding: 7px 8px; border-radius: 6px; cursor: pointer; }
  .opt:hover { background: var(--hover); }
  .opt input { accent-color: var(--accent); margin-top: 2px; }
  .opt em { display: block; font-style: normal; font-size: 11px; color: var(--muted); }
  .menu-foot { display: flex; justify-content: space-between; border-top: 1px solid var(--border); margin-top: 6px; padding-top: 6px; }

  .banner {
    display: flex; align-items: center; gap: 10px; padding: 8px 16px;
    background: var(--danger-soft); color: var(--danger); border-bottom: 1px solid var(--border);
  }
  .banner span { flex: 1; color: var(--text); font-family: var(--mono); font-size: 12px; white-space: pre-wrap; }

  /* welcome */
  .welcome { display: grid; place-items: center; padding: 32px; overflow: auto; }
  .card {
    max-width: 620px; padding: 32px 36px; background: var(--surface); border: 1px solid var(--border);
    border-radius: 14px; box-shadow: var(--shadow);
  }
  .card h1 { margin: 0 0 10px; font-size: 22px; letter-spacing: -0.02em; }
  .card p { color: var(--muted); margin: 0 0 16px; font-size: 14px; }
  .card code { font: 12.5px var(--mono); color: var(--text); background: var(--surface-2); padding: 1px 5px; border-radius: 4px; }
  .steps { list-style: none; padding: 0; margin: 0 0 18px; display: grid; gap: 10px; }
  .steps li { display: flex; gap: 12px; align-items: center; font-size: 13.5px; }
  .steps span {
    display: grid; place-items: center; width: 22px; height: 22px; border-radius: 50%; flex: none;
    background: var(--accent-soft); color: var(--accent); font-weight: 700; font-size: 11px;
  }
  .muted { color: var(--muted); }
  .small { font-size: 12px; }

  /* body */
  .body { display: grid; grid-template-columns: minmax(280px, 340px) 1fr; min-height: 0; }
  .side { display: flex; flex-direction: column; min-height: 0; border-right: 1px solid var(--border); background: var(--surface); }
  .side-head { padding: 12px 12px 8px; display: grid; gap: 8px; border-bottom: 1px solid var(--border); }
  .search {
    height: 30px; padding: 0 10px; border: 1px solid var(--border); border-radius: 7px; background: var(--bg); outline: 0;
  }
  .search:focus { border-color: var(--accent); }
  .chips { display: flex; gap: 6px; }
  .chip {
    display: inline-flex; align-items: center; gap: 6px; height: 24px; padding: 0 10px; border-radius: 12px;
    border: 1px solid var(--border); background: transparent; font-size: 12px; color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  .chip.on { background: var(--text); border-color: var(--text); color: var(--surface); }
  .chip i { width: 7px; height: 7px; border-radius: 50%; }
  .chip.added i { background: var(--added); }
  .chip.removed i { background: var(--removed); }
  .chip.changed i { background: var(--changed); }
  .select-all { display: flex; gap: 10px; align-items: center; font-size: 12px; color: var(--muted); }
  .select-all span { flex: 1; }
  .link { border: 0; background: none; color: var(--accent); padding: 0; font-size: 12px; }
  .tree { overflow: auto; padding: 4px 0 12px; flex: 1; }
  .row {
    display: flex; align-items: center; gap: 6px; height: 28px; padding-right: 10px; cursor: default;
    border-left: 2px solid transparent; outline-offset: -2px;
  }
  .row:hover { background: var(--hover); }
  .row.sel { background: var(--accent-soft); border-left-color: var(--accent); }
  .row input { accent-color: var(--accent); margin: 0; flex: none; }
  .twisty { width: 16px; height: 16px; flex: none; display: grid; place-items: center; border: 0; background: none; padding: 0; color: var(--muted); }
  .twisty svg { width: 12px; height: 12px; fill: none; stroke: currentColor; stroke-width: 1.6; transition: transform 0.12s; }
  .twisty svg.closed { transform: rotate(-90deg); }
  .dot { width: 7px; height: 7px; border-radius: 50%; flex: none; }
  .dot.added { background: var(--added); }
  .dot.removed { background: var(--removed); }
  .dot.changed { background: var(--changed); }
  .name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--mono); font-size: 12px; }
  .type { font-size: 10.5px; color: var(--faint); letter-spacing: 0.02em; flex: none; }
  .none { display: grid; justify-items: center; gap: 4px; padding: 48px 16px; color: var(--muted); text-align: center; }
  .none svg { width: 32px; height: 32px; stroke: var(--added); fill: none; stroke-width: 2; margin-bottom: 6px; }
  .none strong { color: var(--text); }

  .main { display: flex; flex-direction: column; min-width: 0; min-height: 0; background: var(--bg); }
  .tabs { display: flex; align-items: center; gap: 8px; padding: 8px 16px; border-bottom: 1px solid var(--border); background: var(--surface); }
  .tabs > button:not(.btn) {
    border: 0; background: none; padding: 6px 2px; margin-right: 12px; color: var(--muted); font-weight: 600;
    border-bottom: 2px solid transparent; display: inline-flex; gap: 6px; align-items: center;
  }
  .tabs > button.on { color: var(--text); border-bottom-color: var(--accent); }
  .grow { flex: 1; }
  .badge { font-size: 10.5px; min-width: 18px; height: 18px; padding: 0 5px; border-radius: 9px; display: inline-grid; place-items: center; }
  .badge.warn { background: var(--danger-soft); color: var(--danger); }
  .pane { flex: 1; display: flex; flex-direction: column; min-height: 0; padding: 14px 16px 16px; gap: 10px; }
  .obj-head { display: flex; align-items: center; gap: 10px; }
  .obj-head strong { font-family: var(--mono); font-size: 13px; }
  .obj-kind { font-size: 11px; color: var(--muted); letter-spacing: 0.04em; }
  .pill { font-size: 11px; font-weight: 600; padding: 2px 8px; border-radius: 10px; }
  .pill.added { background: var(--added-soft); color: var(--added); }
  .pill.removed { background: var(--removed-soft); color: var(--removed); }
  .pill.changed { background: var(--changed-soft); color: var(--changed); }
  .sides { display: grid; grid-template-columns: 1fr 1fr; font-size: 11px; color: var(--muted); letter-spacing: 0.04em; text-transform: uppercase; padding: 0 4px; }
  .editor {
    position: relative; flex: 1; min-height: 0; background: var(--surface); border: 1px solid var(--border);
    border-radius: 10px; overflow: hidden;
  }
  .fill { position: absolute; inset: 0; overflow: auto; }
  .merge :global(.cm-mergeView) { height: 100%; }
  .merge :global(.cm-mergeViewEditors) { min-height: 100%; }
  .placeholder { display: grid; place-items: center; height: 100%; color: var(--muted); padding: 24px; text-align: center; }
  .dangers {
    display: flex; align-items: center; gap: 8px; flex-wrap: wrap; padding: 8px 12px; border-radius: 8px;
    background: var(--danger-soft); color: var(--danger); font-weight: 600;
  }
  .dangers svg { width: 15px; height: 15px; fill: none; stroke: currentColor; stroke-width: 1.5; }
  .tag { font: 600 10.5px var(--mono); padding: 2px 7px; border-radius: 4px; background: color-mix(in srgb, var(--danger) 14%, transparent); }

  .status {
    display: flex; gap: 16px; align-items: center; height: 28px; padding: 0 16px;
    border-top: 1px solid var(--border); background: var(--surface); font-size: 11.5px; color: var(--muted);
  }
  .mode { font-weight: 600; color: var(--accent); }
  .theme { display: flex; border: 1px solid var(--border); border-radius: 6px; overflow: hidden; }
  .theme button { border: 0; background: none; padding: 1px 8px; font-size: 11px; color: var(--muted); text-transform: capitalize; }
  .theme button.on { background: var(--hover); color: var(--text); }

  /* dialogs, toasts */
  .scrim { position: fixed; inset: 0; background: rgb(0 0 0 / 0.35); display: grid; place-items: center; z-index: 50; backdrop-filter: blur(2px); }
  .dialog {
    width: min(520px, calc(100vw - 32px)); padding: 22px 24px; background: var(--surface); border-radius: 14px;
    border: 1px solid var(--border); box-shadow: var(--shadow); display: grid; gap: 12px;
  }
  .dialog h2 { margin: 0; font-size: 17px; }
  .dialog p { margin: 0; color: var(--muted); }
  .dialog code { font: 12px var(--mono); color: var(--text); }
  .dangers.inline { font-weight: 500; }
  .ack { display: flex; gap: 8px; align-items: center; font-size: 13px; }
  .ack input { accent-color: var(--danger); }
  .dialog-foot { display: flex; justify-content: flex-end; gap: 8px; margin-top: 6px; }
  .danger-fill { background: var(--danger) !important; border-color: var(--danger) !important; color: #fff !important; }
  .plain { display: grid; gap: 4px; }
  .row-input { display: flex; gap: 6px; }
  .row-input input { flex: 1; min-width: 0; }
  .tall { height: 34px; }
  .cta {
    display: flex; align-items: center; gap: 16px; margin: 0 0 16px; padding: 14px 16px;
    border: 1px solid var(--border); border-radius: 10px; background: var(--surface-2);
  }
  .cta div { flex: 1; display: grid; gap: 2px; font-size: 13px; }
  .cta span { color: var(--muted); }
  .plain span { font-size: 11px; font-weight: 600; letter-spacing: 0.06em; text-transform: uppercase; color: var(--muted); }
  .plain input { height: 34px; padding: 0 10px; border: 1px solid var(--border); border-radius: 8px; background: var(--surface); font: 12px var(--mono); outline: 0; }
  .plain input:focus { border-color: var(--accent); }
  .toasts { position: fixed; right: 16px; bottom: 40px; display: grid; gap: 8px; z-index: 60; }
  .toast {
    padding: 10px 14px; border-radius: 9px; background: var(--text); color: var(--surface); box-shadow: var(--shadow);
    max-width: 420px; font-size: 12.5px; animation: in 0.18s ease-out; white-space: pre-wrap;
  }
  .toast.error { background: var(--danger); color: #fff; }
  @keyframes in { from { transform: translateY(6px); opacity: 0; } }
  .spinner { width: 12px; height: 12px; border: 2px solid currentColor; border-right-color: transparent; border-radius: 50%; animation: spin 0.7s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { .toast, .spinner { animation: none; } }
</style>
