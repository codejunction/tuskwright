<script lang="ts">
  // A query editor on a live database: Ctrl+Enter / F5 runs the selection (or everything),
  // results come back as grids, one per statement, and every run goes into the query history.
  import { onMount } from 'svelte';
  import { db, saveText, type QueryRun } from './api';
  import { sqlEditor } from './cm';
  import { pushQuery, mask } from './prefs';
  import { fail } from './toast.svelte';
  import ResultGrid from './ResultGrid.svelte';
  import ExplainView from './ExplainView.svelte';

  let {
    url,
    target,
    sql = $bindable(''),
    autorun = false
  }: { url: string; target: string; sql?: string; autorun?: boolean } = $props();

  let running = $state(false);
  let run = $state<QueryRun | null>(null);
  let ran = '';
  let runId = '';
  let stopping = $state(false);
  let setIdx = $state(0);
  let editorEl = $state<HTMLElement & { runText?: () => string }>();

  /** The plan of the last Explain, when the last run was one. */
  let plan = $state<{ result: any } | null>(null);

  /** Shows the plan of the selection (or everything); with `analyze` it runs, in a transaction
   * that is rolled back, so an UPDATE or DELETE changes nothing. */
  async function explain(analyze: boolean) {
    const text = (editorEl?.runText?.() ?? sql).trim().replace(/;\s*$/, '');
    if (!text || running) return;
    const q = analyze ? `BEGIN; EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) ${text}; ROLLBACK;` : `EXPLAIN (FORMAT JSON) ${text}`;
    await execute(q, false);
    const s = run?.sets.find((x) => x.columns[0] === 'QUERY PLAN');
    plan = s?.rows[0]?.[0] ? { result: JSON.parse(s.rows[0][0]) } : null;
  }

  async function execute(text: string, history = true) {
    if (!text.trim() || running) return;
    plan = null;
    running = true;
    stopping = false;
    ran = text;
    runId = Date.now().toString(36) + Math.random().toString(36).slice(2);
    try {
      run = await db.query(url, text, runId);
      setIdx = Math.max(0, run.sets.findLastIndex((s) => s.columns.length) );
      const rows = run.sets.reduce((n, s) => n + s.count, 0);
      if (history) pushQuery({ sql: text.trim(), target, at: new Date().toISOString(), ok: !run.error, millis: run.millis, rows });
    } catch (e) {
      fail(e);
    } finally {
      running = false;
    }
  }

  /** Asks the server to cancel the running statement; the run then ends with its error. */
  async function stop() {
    stopping = true;
    try {
      await db.cancel(runId);
    } catch (e) {
      stopping = false;
      fail(e);
    }
  }

  onMount(() => {
    if (autorun) execute(sql);
  });

  const set = $derived(run?.sets[setIdx]);
  const errorLine = $derived.by(() => {
    if (!run?.position) return null;
    const before = [...ran].slice(0, run.position - 1).join('');
    return before.split('\n').length;
  });

  const csvCell = (v: string | null) => (v == null ? '' : /[",\n\r]/.test(v) ? `"${v.replace(/"/g, '""')}"` : v);
  async function exportCsv() {
    if (!set) return;
    const lines = [set.columns, ...set.rows].map((r) => r.map(csvCell).join(','));
    await saveText('result.csv', lines.join('\r\n') + '\r\n');
  }
</script>

<div class="qp">
  <div class="bar">
    {#if running}
      <button class="btn stop" disabled={stopping} onclick={stop} title="Cancel the running query">
        <span class="spinner"></span> {stopping ? 'Stopping…' : '■ Stop'}
      </button>
    {:else}
      <button class="btn primary" onclick={() => execute(editorEl?.runText?.() ?? sql)} title="Run the selection, or everything (Ctrl+Enter, F5)">▶ Run</button>
    {/if}
    {#if !running}
      <button class="btn" onclick={() => explain(false)} title="Show the query plan without running the query">Explain</button>
      <button class="btn" onclick={() => explain(true)} title="Run the query and show its plan with real times; changes are rolled back">Explain analyze</button>
    {/if}
    <span class="on" title={mask(url)}>on <strong>{target}</strong> <span class="muted">{mask(url)}</span></span>
    <div class="grow"></div>
    {#if run}
      <span class="muted small">{run.error ? 'Failed' : 'Done'} · {run.millis} ms</span>
    {/if}
  </div>
  <div class="editor">
    <div class="fill" bind:this={editorEl} use:sqlEditor={{ doc: sql, onchange: (x) => (sql = x), onrun: execute }}></div>
  </div>
  <div class="results">
    {#if !run}
      <p class="hint">Write SQL and press <kbd class="kbd">Ctrl+Enter</kbd>. With text selected, only the selection runs.</p>
    {:else if plan && !run.error}
      <ExplainView result={plan.result} />
    {:else}
      {#if run.sets.length > 1}
        <div class="sets" role="tablist">
          {#each run.sets as s, i (i)}
            <button role="tab" aria-selected={setIdx === i} class:on={setIdx === i} onclick={() => (setIdx = i)}>
              {s.columns.length ? `Result ${i + 1} · ${s.count} rows` : `Statement ${i + 1}`}
            </button>
          {/each}
        </div>
      {/if}
      {#if run.error}
        <div class="error">
          <strong>Error{errorLine ? ` at line ${errorLine}` : ''}</strong>
          <pre>{run.error}</pre>
          {#if run.sets.length}<p class="muted small">{run.sets.length} statement{run.sets.length === 1 ? '' : 's'} ran before it. Unless they were committed in their own transaction, they were rolled back.</p>{/if}
        </div>
      {/if}
      {#if set}
        {#if set.columns.length}
          <div class="grid-bar">
            <span>{set.count} row{set.count === 1 ? '' : 's'}{set.truncated ? ` (first ${set.rows.length} shown)` : ''}</span>
            <div class="grow"></div>
            <span class="tip">Click a header to sort, drag its edge to resize, click a cell to copy</span>
            <button class="btn ghost" onclick={exportCsv}>Export CSV</button>
          </div>
          {#key set}<ResultGrid {set} />{/key}
        {:else if !run.error}
          <p class="hint">Statement done{set.count ? ` · ${set.count} row${set.count === 1 ? '' : 's'} affected` : ''}.</p>
        {/if}
      {/if}
    {/if}
  </div>
</div>

<style>
  .qp { display: flex; flex-direction: column; flex: 1; min-height: 0; }
  .bar { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 10px; padding: 6px 12px; border-bottom: 1px solid var(--border); background: var(--surface); }
  .on { font-size: 12.5px; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .muted { color: var(--muted); }
  .small { font-size: 12px; }
  .grow { flex: 1; }
  .editor { position: relative; flex: 0 0 38%; min-height: 120px; background: var(--surface); border-bottom: 1px solid var(--border); }
  .fill { position: absolute; inset: 0; overflow: auto; }
  .fill :global(.cm-editor) { height: 100%; }
  .results { flex: 1; min-height: 0; display: flex; flex-direction: column; background: var(--bg); }
  .hint { padding: 12px; margin: 0; color: var(--muted); font-size: 12.5px; }
  .sets { display: flex; gap: 2px; padding: 6px 8px 0; border-bottom: 1px solid var(--border); overflow-x: auto; flex: none; }
  .sets button { border: 0; background: none; padding: 5px 10px; font-size: 12px; color: var(--muted); border-radius: 6px 6px 0 0; white-space: nowrap; }
  .sets button.on { background: var(--surface); color: var(--text); box-shadow: inset 0 2px 0 var(--accent); }
  .error { margin: 10px 12px; padding: 10px 12px; border: 1px solid color-mix(in srgb, var(--danger) 45%, var(--border)); border-radius: 8px; background: color-mix(in srgb, var(--danger) 8%, var(--surface)); }
  .error strong { color: var(--danger); font-size: 12.5px; }
  .error pre { margin: 6px 0 0; font: 12px var(--mono); white-space: pre-wrap; }
  .error p { margin: 6px 0 0; }
  .grid-bar { display: flex; flex-wrap: wrap; align-items: center; padding: 4px 12px; font-size: 12px; color: var(--muted); flex: none; }
  .tip { margin-right: 10px; color: var(--faint); font-size: 11.5px; }
  .stop { color: var(--danger); border-color: color-mix(in srgb, var(--danger) 45%, var(--border)); }
</style>
