<script lang="ts">
  // The change view: what differs between A (current) and B (desired), each object side by
  // side, and the script that turns A into B. Deploys it when A is a database; writes B's
  // objects into A when A is a project.
  import { SvelteSet } from 'svelte/reactivity';
  import { api, envApi, project, saveText, type Compared, type Loss, type Node, type Options, type Script } from './api';
  import { sqlView, mergeView } from './cm';
  import { load, store, defaultOptions, optionLabels, mask, isUrl } from './prefs';
  import { toast, fail, errText } from './toast.svelte';
  import PgToolsHint from './PgToolsHint.svelte';
  import Modal from './Modal.svelte';
  import DataPane from './DataPane.svelte';
  import { untrack } from 'svelte';
  import { jobs, migrating, ensureBaseline, type JobMeta } from './job.svelte';

  let {
    a,
    b,
    heading,
    aLabel = 'A · current',
    bLabel = 'B · desired',
    ondeployed,
    onapplied,
    sources = [],
    job,
    promoteFrom
  }: {
    a: string;
    b: string;
    heading: string;
    aLabel?: string;
    bLabel?: string;
    ondeployed?: (sql: string) => Promise<void> | void;
    onapplied?: () => Promise<void> | void;
    /** Databases the Data tab can copy rows from (when A is a database). */
    sources?: { name: string; url: string }[];
    /** Where a data migration records its deployment (the Data tab). */
    job?: Omit<JobMeta, 'sql'>;
    /** A promotion from this environment (B) into A: schema, data or both (ADR-022). */
    promoteFrom?: { name: string; url: string };
  } = $props();

  let options = $state<Options>({ ...defaultOptions, ...load('tw.options', {}) });
  $effect(() => store('tw.options', $state.snapshot(options)));

  let compared = $state<Compared | null>(null);
  let comparing = $state(false);
  let error = $state('');
  const checked = new SvelteSet<number>();
  const collapsed = new SvelteSet<number>();
  let selected = $state<number | null>(null);
  /** The background migration into this target: the tab opens on it. */
  const attached = untrack(() => (jobs.job?.target === a ? jobs.job : null));
  let tab = $state<'object' | 'script' | 'data'>(attached ? 'data' : 'script');
  /** Rows come from here when set (the Data tab); the script then holds back post-data. */
  let dataSource = $state(attached?.source ?? '');
  type Mode = 'schema' | 'data' | 'both';
  /** What a promotion deploys. Data only copies into A's tables as they are. */
  let mode = $state<Mode>(attached ? (attached.plan.options.asIs ? 'data' : 'both') : 'schema');
  function setMode(m: Mode) {
    mode = m;
    dataSource = m === 'schema' ? '' : (promoteFrom?.url ?? '');
    tab = m === 'schema' ? 'script' : 'data';
  }

  async function compare(keepTab = false) {
    comparing = true;
    error = '';
    try {
      const r = await api.compare(a, b, $state.snapshot(options));
      compared = r;
      checked.clear();
      collapsed.clear();
      for (const n of r.nodes) checked.add(n.id);
      selected = null;
      if (!keepTab) tab = dataSource ? 'data' : 'script';
    } catch (e) {
      error = errText(e);
      compared = null;
    } finally {
      comparing = false;
    }
  }

  $effect(() => {
    void [a, b];
    compare();
  });

  // ------------------------------------------------------------------ tree
  let query = $state('');
  let only = $state<'all' | 'added' | 'removed' | 'changed'>('all');
  const nodes = $derived(compared?.nodes ?? []);
  const byId = $derived(new Map(nodes.map((n) => [n.id, n])));
  const children = $derived.by(() => {
    const m = new Map<number | null, Node[]>();
    for (const n of nodes) {
      if (!m.has(n.parent)) m.set(n.parent, []);
      m.get(n.parent)!.push(n);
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

  const rows = $derived.by(() => {
    const q = query.trim().toLowerCase();
    const matches = (n: Node) =>
      (only === 'all' || n.change === only) && (!q || n.name.toLowerCase().includes(q) || n.kind.toLowerCase().includes(q));
    const keep = new Set<number>();
    for (const n of nodes) {
      if (!matches(n)) continue;
      let p: Node | undefined = n;
      while (p) {
        keep.add(p.id);
        p = p.parent !== null ? byId.get(p.parent) : undefined;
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
    const all = [id, ...descendants(id)];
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

  // ------------------------------------------------------------------ object + script
  let docs = $state<{ a: string | null; b: string | null } | null>(null);
  $effect(() => {
    const id = selected;
    docs = null;
    if (id === null || !compared) return;
    api.objectSql(id).then((d) => {
      if (selected === id) docs = d;
    }, fail);
  });

  let script = $state<Script | null>(null);
  let building = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    const ids = [...checked];
    const opts = { ...$state.snapshot(options), data: !!dataSource };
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
        fail(e);
      } finally {
        building = false;
      }
    }, 120);
  });

  /** The project's ignore list is not read yet, so what it hides is compared like the rest (ADR-030). */
  let ignoreList = $state(false);
  $effect(() => {
    const dirs = job ? [job.dir] : [a, b].filter((s) => !isUrl(s));
    Promise.all(dirs.map(project.hasIgnoreList)).then((r) => (ignoreList = r.includes(true)), fail);
  });
  /** What has to be confirmed before the script runs. */
  const risks = $derived([...(script?.dangers ?? []), ...(ignoreList && script?.sql.trim() ? ['IGNORE_LIST'] : [])]);

  /** What the script loses, with the rows in A that hold data there (ADR-023). */
  let losses = $state<Loss[] | null>(null);
  $effect(() => {
    const s = script;
    losses = null;
    if (!s?.dangers.length) return;
    envApi.losses(s.sql, isUrl(a) ? a : '').then((l) => {
      if (script === s) losses = l;
    }, fail);
  });
  const lostRows = $derived((losses ?? []).reduce((n, l) => n + (l.rows ?? 0), 0));
  const lossText: Record<string, string> = {
    DROP_TABLE: 'Drops table',
    DROP_COLUMN: 'Drops column',
    ALTER_COLUMN: 'Changes the type of',
    RESTART_WITH: 'Restarts sequence',
    UPDATE: 'Updates rows of'
  };
  const rowsText = (l: Loss) =>
    l.rows === null ? '' : l.rows > 1_000_000 ? 'over 1,000,000 rows' : `${l.rows.toLocaleString()} row${l.rows === 1 ? '' : 's'}${l.danger.endsWith('COLUMN') ? ' with a value' : ''}`;

  const empty = $derived(!script || !script.sql.trim());
  const selectedNode = $derived(selected !== null ? byId.get(selected) : undefined);
  const changeLabel = { added: 'Added', removed: 'Removed', changed: 'Changed' } as const;

  // ------------------------------------------------------------------ actions
  let showOptions = $state(false);
  let confirming = $state(false);
  let acknowledged = $state(false);
  let busy = $state(false);

  async function copy() {
    if (!script) return;
    await navigator.clipboard.writeText(script.sql);
    toast('Script copied');
  }

  async function save() {
    if (script && (await saveText('migration.sql', script.sql))) toast('Script saved');
  }

  async function deploy() {
    if (!script) return;
    busy = true;
    try {
      const sql = script.sql;
      if (job) await ensureBaseline(job.dir, job.targetName, a);
      const { unfinished } = await api.deploy(sql);
      confirming = false;
      if (unfinished) fail(unfinished);
      else toast('Deployed');
      // Part of a script is a deployment too: the history has to have it.
      await ondeployed?.(unfinished ? `${sql}\n\n-- Not finished:\n${unfinished.replace(/^/gm, '-- ')}\n` : sql);
      await compare();
    } catch (e) {
      fail(e);
    } finally {
      busy = false;
    }
  }

  async function apply() {
    busy = true;
    try {
      const r = await api.updateProject([...checked]);
      toast(`Project updated: ${r.files} file${r.files === 1 ? '' : 's'} written`);
      await onapplied?.();
      await compare();
    } catch (e) {
      fail(e);
    } finally {
      busy = false;
    }
  }
</script>

<div class="changes">
  <header class="bar">
    <div class="title">
      <strong>{heading}</strong>
      {#if compared}
        <span class="muted">
          {nodes.length ? `${nodes.length} differences` : 'in sync'} · {compared.millis} ms
        </span>
      {:else if comparing}
        <span class="muted">Comparing…</span>
      {/if}
    </div>
    <div class="grow"></div>
    {#if promoteFrom}
      <div class="seg" role="radiogroup" aria-label="What to promote">
        {#each [['schema', 'Schema'], ['data', 'Data'], ['both', 'Schema and data']] as [m, label] (m)}
          <button role="radio" aria-checked={mode === m} class:on={mode === m} disabled={!!attached && jobs.job === attached && !attached.progress?.finished} onclick={() => setMode(m as Mode)}>{label}</button>
        {/each}
      </div>
    {/if}
    <button class="btn ghost" onclick={() => compare()} disabled={comparing} title="Compare again">
      {#if comparing}<span class="spinner"></span>{/if} Refresh
    </button>
    <div class="menu-wrap">
      <button class="btn" aria-expanded={showOptions} onclick={() => (showOptions = !showOptions)}>Script options</button>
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
            <button class="btn ghost" onclick={() => { showOptions = false; compare(); }}>Apply and compare</button>
          </div>
        </div>
      {/if}
    </div>
    {#if compared?.aKind === 'database' && dataSource}
      <button class="btn primary" onclick={() => (tab = 'data')} title="Runs from the Data tab: schema, data, then indexes and keys">
        {mode === 'data' ? 'Copy data…' : 'Deploy with data…'}
      </button>
    {:else if compared?.aKind === 'database'}
      <button
        class="btn primary"
        disabled={empty || busy || migrating()}
        title={migrating() ? 'Waits for the data migration to finish or stop' : undefined}
        onclick={() => { acknowledged = false; confirming = true; }}>
        Deploy…
      </button>
    {:else if compared?.aKind === 'project'}
      <button class="btn primary" disabled={!checked.size || busy} onclick={apply} title="Write the selected objects into the project">
        {busy ? 'Applying…' : 'Apply to project'}
      </button>
    {/if}
  </header>

  {#if migrating() && compared?.aKind === 'database'}
    <div class="busy" role="status">
      <span class="spinner"></span>
      A data migration into <strong>{jobs.job?.meta.targetName}</strong> is running. Deploys wait until it finishes or is stopped.
    </div>
  {/if}
  {#if ignoreList && nodes.length}
    <div class="warn note" role="status">
      This project has an ignore list (<code>.pgcodekeeperignore</code>), which Tuskwright does not read yet. What it hides is
      listed here too, and is changed or dropped like the rest: clear it on the left first.
    </div>
  {/if}
  {#if error}
    <div class="banner" role="alert"><strong>Could not compare.</strong><span>{error}</span><PgToolsHint {error} onready={compare} /></div>
  {:else if !compared}
    <div class="loading"><span class="spinner big"></span><span>Reading both sides…</span></div>
  {:else}
    <div class="body">
      <aside class="side">
        <div class="side-head">
          <input class="search" placeholder="Filter objects" bind:value={query} aria-label="Filter objects" />
          <div class="chips">
            <button class="chip" class:on={only === 'all'} onclick={() => (only = 'all')}>All</button>
            <button class="chip added" class:on={only === 'added'} onclick={() => (only = 'added')} title="Only in B"><i></i>{counts.added}</button>
            <button class="chip removed" class:on={only === 'removed'} onclick={() => (only = 'removed')} title="Only in A"><i></i>{counts.removed}</button>
            <button class="chip changed" class:on={only === 'changed'} onclick={() => (only = 'changed')} title="Different"><i></i>{counts.changed}</button>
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
              <strong>In sync</strong>
              <span>Nothing to change.</span>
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
              onclick={() => { selected = node.id; tab = 'object'; }}
              onkeydown={(e) => {
                if (e.key === ' ') { e.preventDefault(); toggle(node.id); }
                else if (e.key === 'Enter') { selected = node.id; tab = 'object'; }
              }}
            >
              {#if kids}
                <button
                  class="twisty"
                  aria-label={collapsed.has(node.id) ? 'Expand' : 'Collapse'}
                  onclick={(e) => { e.stopPropagation(); collapsed.has(node.id) ? collapsed.delete(node.id) : collapsed.add(node.id); }}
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
                onclick={(e) => { e.stopPropagation(); toggle(node.id); }}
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
            Script {#if script?.dangers.length}<span class="badge warn">{script.dangers.length}</span>{/if}
          </button>
          {#if compared.aKind === 'database'}
            <button class:on={tab === 'data'} onclick={() => (tab = 'data')}>
              Data {#if dataSource}<span class="badge on">on</span>{/if}
            </button>
          {/if}
          <div class="grow"></div>
          {#if tab === 'script'}
            <span class="muted small">{building ? 'Updating…' : ''}</span>
            <button class="btn ghost" disabled={empty} onclick={copy}>Copy</button>
            <button class="btn" disabled={empty} onclick={save}>Save…</button>
          {/if}
        </nav>
        {#if compared.aKind === 'database'}
          <div class="pane" style:display={tab === 'data' ? null : 'none'}>
            {#if mode === 'data' && !empty}
              <div class="warn">
                The schemas differ. Data only copies rows into the tables of {aLabel.split(' · ')[0]} as they are now:
                promote the schema too when the copy needs its changes.
              </div>
            {/if}
            {#key mode}
              <DataPane
                target={a}
                {sources}
                sql={mode === 'data' ? '' : (script?.sql ?? '')}
                dangers={mode === 'data' ? [] : risks}
                asIs={mode === 'data'}
                bind:source={dataSource}
                meta={job ?? { dir: b, project: '', targetName: a }}
                ondone={() => compare(true)}
              />
            {/key}
          </div>
        {/if}
        {#if tab === 'data'}
          <!-- the Data tab stays mounted above, so a run keeps its progress -->
        {:else if tab === 'object'}
          <div class="pane">
            {#if selectedNode}
              <div class="obj-head">
                <span class="pill {selectedNode.change}">{changeLabel[selectedNode.change]}</span>
                <span class="obj-kind">{selectedNode.kind}</span>
                <strong>{selectedNode.schema && selectedNode.kind !== 'SCHEMA' ? selectedNode.schema + '.' : ''}{selectedNode.name}</strong>
              </div>
              <div class="sides"><span>{aLabel}</span><span>{bLabel}</span></div>
              <div class="editor merge">
                {#if docs}<div class="fill" use:mergeView={{ a: docs.a ?? '', b: docs.b ?? '' }}></div>{/if}
              </div>
            {:else}
              <div class="placeholder">Select an object to see both sides.</div>
            {/if}
          </div>
        {:else}
          <div class="pane">
            {#if script?.dangers.length}
              <div class="dangers" role="status">
                <svg viewBox="0 0 16 16"><path d="M8 1.5l7 12.5H1z M8 6v4 M8 11.5v1" /></svg>
                <span>This script can lose data{lostRows ? ` (${lostRows.toLocaleString()} rows hold data there)` : ''}:</span>
                {#each script.dangers as d (d)}<span class="tag">{d.replace('_', ' ')}</span>{/each}
              </div>
              {@render lossList()}
            {/if}
            <div class="editor">
              {#if empty}
                <div class="placeholder">
                  {!nodes.length ? 'In sync: no script needed.' : checked.size ? 'The selected objects need no changes.' : 'Select objects on the left to build a script.'}
                </div>
              {:else}
                <div class="fill" use:sqlView={script?.sql ?? ''}></div>
              {/if}
            </div>
          </div>
        {/if}
      </section>
    </div>
  {/if}
</div>

{#snippet lossList()}
  {#if losses?.length}
    <ul class="losses">
      {#each losses as l, i (i)}
        <li>{lossText[l.danger] ?? l.danger} <code>{l.object}</code>{#if rowsText(l)}<b>{rowsText(l)}</b>{/if}</li>
      {/each}
    </ul>
  {:else if losses === null}
    <p class="small muted">Counting the rows it touches…</p>
  {/if}
{/snippet}

{#if confirming && script}
  <Modal title="Deploy?" onclose={() => (confirming = false)}>
    <p>The script runs on <code>{mask(a)}</code> as one batch.</p>
    {#if script.builds}
      <p>
        {script.builds === 1 ? 'One index is' : `${script.builds} indexes are`} built concurrently: on {script.builds === 1 ? 'its' : 'their'} own
        after the batch, because PostgreSQL does not allow it in a transaction. If a build fails, the rest stays deployed.
      </p>
    {/if}
    {#if ignoreList}
      <p>It can also change or drop what the project's ignore list hides: Tuskwright does not read that list yet.</p>
    {/if}
    {#if script.dangers.length}
      <div class="dangers">
        <span>It can lose data:</span>
        {#each script.dangers as d (d)}<span class="tag">{d.replace('_', ' ')}</span>{/each}
      </div>
      {@render lossList()}
      <p class="small">A rollback brings back the schema, not the rows: back up the data first if you need it.</p>
    {/if}
    {#if risks.length}
      <label class="ack"><input type="checkbox" bind:checked={acknowledged} /> {lostRows ? `I understand ${lostRows.toLocaleString()} rows of data will be lost` : 'I understand and want to deploy anyway'}</label>
    {/if}
    {#snippet foot()}
      <button class="btn" onclick={() => (confirming = false)}>Cancel</button>
      <button
        class="btn primary"
        class:danger-fill={risks.length}
        disabled={busy || migrating() || (risks.length > 0 && !acknowledged)}
        onclick={deploy}>{busy ? 'Deploying…' : 'Deploy'}</button
      >
    {/snippet}
  </Modal>
{/if}

<style>
  .changes { display: flex; flex-direction: column; height: 100%; min-height: 0; }
  .bar { display: flex; align-items: center; gap: 8px; padding: 8px 14px; border-bottom: 1px solid var(--border); background: var(--surface); }
  .title { display: flex; align-items: baseline; gap: 10px; min-width: 0; }
  .title strong { font-size: 14px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .grow { flex: 1; }
  .muted { color: var(--muted); }
  .small { font-size: 12px; }
  .menu-wrap { position: relative; }
  .menu {
    position: absolute; right: 0; top: calc(100% + 6px); z-index: 30; width: 300px; padding: 6px;
    background: var(--surface); border: 1px solid var(--border); border-radius: 10px; box-shadow: var(--shadow);
  }
  .opt { display: flex; gap: 10px; padding: 7px 8px; border-radius: 6px; cursor: pointer; }
  .opt:hover { background: var(--hover); }
  .opt input { accent-color: var(--accent); margin-top: 2px; }
  .opt em { display: block; font-style: normal; font-size: 11px; color: var(--muted); }
  .menu-foot { display: flex; justify-content: space-between; border-top: 1px solid var(--border); margin-top: 6px; padding-top: 6px; }
  .banner { display: grid; gap: 6px; margin: 16px; padding: 12px 14px; border-radius: 10px; background: var(--danger-soft); color: var(--danger); }
  .banner span { color: var(--text); font: 12px var(--mono); white-space: pre-wrap; }
  .loading { display: grid; place-items: center; align-content: center; gap: 12px; flex: 1; color: var(--muted); }

  .body { display: grid; grid-template-columns: minmax(260px, 320px) 1fr; flex: 1; min-height: 0; }
  .side { display: flex; flex-direction: column; min-height: 0; border-right: 1px solid var(--border); background: var(--surface); }
  .side-head { padding: 10px 12px 8px; display: grid; gap: 8px; border-bottom: 1px solid var(--border); }
  .search { height: 30px; padding: 0 10px; border: 1px solid var(--border); border-radius: 7px; background: var(--bg); outline: 0; }
  .search:focus { border-color: var(--accent); }
  .chips { display: flex; gap: 6px; }
  .chip {
    display: inline-flex; align-items: center; gap: 6px; height: 24px; padding: 0 10px; border-radius: 12px;
    border: 1px solid var(--border); background: transparent; font-size: 12px; color: var(--muted); font-variant-numeric: tabular-nums;
  }
  .chip.on { background: var(--text); border-color: var(--text); color: var(--surface); }
  .chip i { width: 7px; height: 7px; border-radius: 50%; }
  .chip.added i, .dot.added { background: var(--added); }
  .chip.removed i, .dot.removed { background: var(--removed); }
  .chip.changed i, .dot.changed { background: var(--changed); }
  .select-all { display: flex; gap: 10px; align-items: center; font-size: 12px; color: var(--muted); }
  .select-all span { flex: 1; }
  .link { border: 0; background: none; color: var(--accent); padding: 0; font-size: 12px; }
  .tree { overflow: auto; padding: 4px 0 12px; flex: 1; }
  .row { display: flex; align-items: center; gap: 6px; height: 28px; padding-right: 10px; outline-offset: -2px; }
  .row:hover { background: var(--hover); }
  .row.sel { background: var(--accent-soft); }
  .row input { accent-color: var(--accent); margin: 0; flex: none; }
  .twisty { width: 16px; height: 16px; flex: none; display: grid; place-items: center; border: 0; background: none; padding: 0; color: var(--muted); }
  .twisty svg { width: 12px; height: 12px; fill: none; stroke: currentColor; stroke-width: 1.6; transition: transform 0.12s; }
  .twisty svg.closed { transform: rotate(-90deg); }
  .dot { width: 7px; height: 7px; border-radius: 50%; flex: none; }
  .name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--mono); font-size: 12px; }
  .type { font-size: 10.5px; color: var(--faint); flex: none; }
  .none { display: grid; justify-items: center; gap: 4px; padding: 48px 16px; color: var(--muted); text-align: center; }
  .none svg { width: 32px; height: 32px; stroke: var(--added); fill: none; stroke-width: 2; margin-bottom: 6px; }
  .none strong { color: var(--text); }

  .main { display: flex; flex-direction: column; min-width: 0; min-height: 0; background: var(--bg); }
  .tabs { display: flex; align-items: center; gap: 8px; padding: 6px 14px; border-bottom: 1px solid var(--border); background: var(--surface); }
  .tabs > button:not(.btn) {
    border: 0; background: none; padding: 6px 2px; margin-right: 12px; color: var(--muted); font-weight: 600;
    border-bottom: 2px solid transparent; display: inline-flex; gap: 6px; align-items: center;
  }
  .tabs > button.on { color: var(--text); border-bottom-color: var(--accent); }
  .badge { font-size: 10.5px; min-width: 18px; height: 18px; padding: 0 5px; border-radius: 9px; display: inline-grid; place-items: center; }
  .badge.warn { background: var(--danger-soft); color: var(--danger); }
  .badge.on { background: var(--accent-soft); color: var(--accent-strong); }
  .pane { flex: 1; display: flex; flex-direction: column; min-height: 0; padding: 12px 14px 14px; gap: 10px; }
  .obj-head { display: flex; align-items: center; gap: 10px; }
  .obj-head strong { font-family: var(--mono); font-size: 13px; }
  .obj-kind { font-size: 11px; color: var(--muted); letter-spacing: 0.04em; }
  .pill { font-size: 11px; font-weight: 600; padding: 2px 8px; border-radius: 10px; }
  .pill.added { background: var(--added-soft); color: var(--added); }
  .pill.removed { background: var(--removed-soft); color: var(--removed); }
  .pill.changed { background: var(--changed-soft); color: var(--changed); }
  .sides { display: grid; grid-template-columns: 1fr 1fr; font-size: 11px; color: var(--muted); letter-spacing: 0.04em; text-transform: uppercase; padding: 0 4px; }
  .editor { position: relative; flex: 1; min-height: 0; background: var(--surface); border: 1px solid var(--border); border-radius: 10px; overflow: hidden; }
  .fill { position: absolute; inset: 0; overflow: auto; }
  .merge :global(.cm-mergeView) { height: 100%; }
  .placeholder { display: grid; place-items: center; height: 100%; color: var(--muted); padding: 24px; text-align: center; }
  .dangers { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; padding: 8px 12px; border-radius: 8px; background: var(--danger-soft); color: var(--danger); font-weight: 600; }
  .losses { margin: 6px 0 0; padding: 0 0 0 18px; font-size: 12.5px; display: grid; gap: 3px; }
  .losses b { margin-left: 8px; color: var(--danger); font-weight: 600; }
  .dangers svg { width: 15px; height: 15px; fill: none; stroke: currentColor; stroke-width: 1.5; }
  .tag { font: 600 10.5px var(--mono); padding: 2px 7px; border-radius: 4px; background: color-mix(in srgb, var(--danger) 14%, transparent); }
  .ack { display: flex; gap: 8px; align-items: center; font-size: 13px; }
  .ack input { accent-color: var(--danger); }
  code { font: 12px var(--mono); color: var(--text); }
  .danger-fill { background: var(--danger) !important; border-color: var(--danger) !important; color: #fff !important; }
  .busy { display: flex; align-items: center; gap: 8px; margin: 0 0 8px; padding: 7px 12px; border-radius: 8px; background: var(--accent-soft); font-size: 12.5px; }
  .seg { display: inline-flex; border: 1px solid var(--border); border-radius: 8px; overflow: hidden; }
  .seg button { border: 0; background: none; padding: 5px 12px; color: var(--muted); font-size: 12.5px; }
  .seg button.on { background: var(--accent-soft); color: var(--accent-strong); font-weight: 600; }
  .note { margin: 8px 14px; }
  .warn { margin-bottom: 8px; padding: 7px 10px; border-radius: 8px; background: var(--changed-soft); font-size: 12.5px; }
</style>
