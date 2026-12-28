<script lang="ts">
  // Schema docs of a project (ADR-024): an ER diagram of the tables and their foreign keys, and
  // every table, view and function with its comments. Saved as Markdown with a Mermaid diagram.
  import { schemaDocs, saveText, project, type SchemaDoc } from './api';
  import { SvelteFlowProvider } from '@xyflow/svelte';
  import { tick } from 'svelte';
  import Diagram from './Diagram.svelte';
  import { toast, fail, errText } from './toast.svelte';

  let { dir, title, onsaved, onopen }: { dir: string; title: string; onsaved?: () => void; onopen: (table: string) => void } = $props();

  let schemas = $state<SchemaDoc[] | null>(null);
  let markdown = '';
  let error = $state('');
  async function load() {
    try {
      const r = await schemaDocs(dir, title);
      schemas = r.docs.schemas;
      markdown = r.markdown;
      error = '';
    } catch (e) {
      error = errText(e);
    }
  }
  load();

  const tables = $derived((schemas ?? []).flatMap((s) => s.tables));

  let view = $state<'diagram' | 'details'>('diagram');
  const shown = $derived(tables.length ? view : 'details');

  async function saveMarkdown() {
    if (await saveText('SCHEMA.md', markdown)) toast('Docs saved');
  }
  async function saveToProject() {
    try {
      await project.write(dir, 'SCHEMA.md', markdown);
      toast('Docs written to SCHEMA.md in the project');
      onsaved?.();
    } catch (e) {
      fail(e);
    }
  }
  const anchor = (n: string) => 't-' + n.replace(/[^A-Za-z0-9_-]/g, '_');
  async function jump(n: string) {
    view = 'details';
    await tick();
    document.getElementById(anchor(n))?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }
</script>

<div class="docs">
  <div class="bar">
    <strong>{title}</strong>
    {#if schemas}<span class="muted small">{tables.length} tables · {schemas.reduce((n, s) => n + s.views.length, 0)} views · {schemas.reduce((n, s) => n + s.functions.length, 0)} functions</span>{/if}
    {#if tables.length}
      <div class="seg" role="radiogroup" aria-label="Show">
        <button role="radio" aria-checked={view === 'diagram'} class:on={view === 'diagram'} onclick={() => (view = 'diagram')}>Diagram</button>
        <button role="radio" aria-checked={view === 'details'} class:on={view === 'details'} onclick={() => (view = 'details')}>Details</button>
      </div>
    {/if}
    <div class="grow"></div>
    <button class="btn ghost" onclick={load}>Refresh</button>
    <button class="btn" disabled={!schemas} onclick={saveToProject} title="Write SCHEMA.md into the project, so it is committed with it">Save to project</button>
    <button class="btn" disabled={!schemas} onclick={saveMarkdown}>Save Markdown…</button>
  </div>
  {#if tables.length && !error}
    <!-- Kept when it is not shown, with its place and zoom. -->
    <div class="diagram" class:off={shown !== 'diagram'}>
      <SvelteFlowProvider><Diagram {dir} {tables} {onopen} ondetails={jump} /></SvelteFlowProvider>
    </div>
  {/if}
  <div class="body" class:off={shown === 'diagram' && !error}>
    {#if error}
      <div class="error"><strong>The project does not load</strong><pre>{error}</pre></div>
    {:else if !schemas}
      <p class="muted pad"><span class="spinner"></span> Reading the project…</p>
    {:else if !tables.length && !schemas.length}
      <p class="muted pad">The project has no objects yet.</p>
    {:else}
      {#each schemas as s (s.name)}
        <h2>Schema {s.name}</h2>
        {#if s.comment}<p>{s.comment}</p>{/if}
        {#each s.tables as t (t.name)}
          <section class="obj" id={anchor(t.name)}>
            <h3><span class="kind">Table</span> {t.name}</h3>
            {#if t.comment}<p>{t.comment}</p>{/if}
            <table>
              <thead><tr><th>Column</th><th>Type</th><th>Null</th><th>Default</th><th>Description</th></tr></thead>
              <tbody>
                {#each t.columns as c (c.name)}
                  <tr>
                    <td><code>{c.name}</code>{#if c.pk}<span class="tag">PK</span>{/if}{#if c.references}<button class="link-plain ref" onclick={() => jump(c.references!)}>→ {c.references}</button>{/if}</td>
                    <td><code>{c.type}</code></td>
                    <td>{c.nullable ? 'yes' : 'no'}</td>
                    <td>{#if c.default}<code>{c.default}</code>{/if}</td>
                    <td>{c.comment ?? ''}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
            {#if t.other.length}<ul class="other">{#each t.other as o, i (i)}<li><code>{o}</code></li>{/each}</ul>{/if}
          </section>
        {/each}
        {#each s.views as v (v.name)}
          <section class="obj">
            <h3><span class="kind">{v.materialized ? 'Materialized view' : 'View'}</span> {v.name}</h3>
            {#if v.comment}<p>{v.comment}</p>{/if}
            {#if v.columns.length}<p class="muted small">Columns: {v.columns.join(', ')}</p>{/if}
          </section>
        {/each}
        {#if s.functions.length}
          <section class="obj">
            <h3><span class="kind">Functions</span></h3>
            <ul class="other">{#each s.functions as f (f.name)}<li><code>{f.name}</code>{#if f.comment}: {f.comment}{/if}</li>{/each}</ul>
          </section>
        {/if}
      {/each}
    {/if}
  </div>
</div>

<style>
  .docs { display: flex; flex-direction: column; height: 100%; min-height: 0; }
  .bar { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 10px; white-space: nowrap; padding: 8px 14px; border-bottom: 1px solid var(--border); background: var(--surface); }
  .grow { flex: 1; }
  .muted { color: var(--muted); }
  .small { font-size: 12px; }
  .pad { padding: 16px; }
  .body { flex: 1; overflow: auto; padding: 4px 22px 30px; }
  h2 { font-size: 15px; margin: 20px 0 10px; }
  h3 { font-size: 13.5px; margin: 0 0 6px; overflow-wrap: anywhere; }
  .kind { font: 600 10.5px var(--sans, inherit); text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); margin-right: 4px; }
  .diagram { flex: 1; min-height: 0; }
  .off { display: none; }
  .seg { display: inline-flex; margin-left: 6px; border: 1px solid var(--border); border-radius: 8px; overflow: hidden; }
  .seg button { border: 0; background: none; padding: 5px 12px; color: var(--muted); font-size: 12.5px; }
  .seg button.on { background: var(--accent-soft); color: var(--accent-strong); font-weight: 600; }
  .obj { margin: 0 0 18px; scroll-margin-top: 10px; }
  table { border-collapse: collapse; width: 100%; font-size: 12.5px; background: var(--surface); border: 1px solid var(--border); }
  th { text-align: left; font-weight: 600; color: var(--muted); font-size: 11.5px; background: var(--bg); }
  th, td { padding: 5px 9px; border-bottom: 1px solid var(--border); vertical-align: top; }
  code { font: 12px var(--mono); overflow-wrap: anywhere; }
  .tag { margin-left: 6px; font: 600 10px var(--mono); padding: 1px 5px; border-radius: 5px; background: var(--accent-soft); color: var(--accent-strong); }
  .ref { margin-left: 6px; padding: 0; border: 0; background: none; font-size: 11.5px; color: var(--accent); }
  .other { margin: 6px 0 0; padding-left: 18px; font-size: 12px; display: grid; gap: 2px; }
  .error { margin: 16px 0; padding: 10px 12px; border: 1px solid color-mix(in srgb, var(--danger) 45%, var(--border)); border-radius: 8px; }
  .error pre { margin: 6px 0 0; font: 12px var(--mono); white-space: pre-wrap; }
</style>
