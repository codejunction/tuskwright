<script lang="ts">
  // A query editor on a live database: Ctrl+Enter / F5 runs the selection (or everything),
  // results come back as grids, one per statement, and every run goes into the query history.
  import { onMount } from 'svelte';
  import { db, saveText, type QueryRun } from './api';
  import { sqlEditor } from './cm';
  import { pushQuery, mask } from './prefs';
  import { fail } from './toast.svelte';

  let {
    url,
    target,
    sql = $bindable(''),
    autorun = false
  }: { url: string; target: string; sql?: string; autorun?: boolean } = $props();

  let running = $state(false);
  let run = $state<QueryRun | null>(null);
  let ran = '';
  let setIdx = $state(0);
  let editorEl = $state<HTMLElement & { runText?: () => string }>();

  async function execute(text: string) {
    if (!text.trim() || running) return;
    running = true;
    ran = text;
    try {
      run = await db.query(url, text);
      setIdx = Math.max(0, run.sets.findLastIndex((s) => s.columns.length) );
      const rows = run.sets.reduce((n, s) => n + s.count, 0);
      pushQuery({ sql: text.trim(), target, at: new Date().toISOString(), ok: !run.error, millis: run.millis, rows });
    } catch (e) {
      fail(e);
    } finally {
      running = false;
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
    <button class="btn primary" disabled={running} onclick={() => execute(editorEl?.runText?.() ?? sql)} title="Run the selection, or everything (Ctrl+Enter, F5)">
      {#if running}<span class="spinner"></span> Running…{:else}▶ Run{/if}
    </button>
    <span class="on">on <strong>{target}</strong> <span class="muted">{mask(url)}</span></span>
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
            <button class="btn ghost" onclick={exportCsv}>Export CSV</button>
          </div>
          <div class="grid-wrap">
            <table>
              <thead><tr><th class="n">#</th>{#each set.columns as c, i (i)}<th>{c}</th>{/each}</tr></thead>
              <tbody>
                {#each set.rows as r, i (i)}
                  <tr><td class="n">{i + 1}</td>{#each r as v, j (j)}<td class:null={v == null} title={v ?? 'NULL'}>{v ?? 'NULL'}</td>{/each}</tr>
                {/each}
              </tbody>
            </table>
          </div>
        {:else if !run.error}
          <p class="hint">Statement done{set.count ? ` · ${set.count} row${set.count === 1 ? '' : 's'} affected` : ''}.</p>
        {/if}
      {/if}
    {/if}
  </div>
</div>

<style>
  .qp { display: flex; flex-direction: column; flex: 1; min-height: 0; }
  .bar { display: flex; align-items: center; gap: 10px; padding: 6px 12px; border-bottom: 1px solid var(--border); background: var(--surface); }
  .on { font-size: 12.5px; }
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
  .grid-bar { display: flex; align-items: center; padding: 4px 12px; font-size: 12px; color: var(--muted); flex: none; }
  .grid-wrap { flex: 1; min-height: 0; overflow: auto; }
  table { border-collapse: separate; border-spacing: 0; font: 12px var(--mono); }
  th, td { padding: 4px 10px; border-right: 1px solid var(--border); border-bottom: 1px solid var(--border); text-align: left; white-space: nowrap; max-width: 420px; overflow: hidden; text-overflow: ellipsis; }
  th { position: sticky; top: 0; background: var(--surface-2); font-weight: 600; z-index: 1; }
  .n { color: var(--faint); text-align: right; background: var(--surface); position: sticky; left: 0; }
  th.n { z-index: 2; }
  td.null { color: var(--faint); font-style: italic; }
  tbody tr:hover td { background: var(--hover); }
</style>
