<script lang="ts">
  // Schema docs of a project (ADR-024): an ER diagram of the tables and their foreign keys, then
  // every table, view and function with its comments. Saved as Markdown with a Mermaid diagram.
  import { schemaDocs, saveText, project, type SchemaDoc, type TableDoc } from './api';
  import { toast, fail, errText } from './toast.svelte';

  let { dir, title, onsaved }: { dir: string; title: string; onsaved?: () => void } = $props();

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

  // ---- ER layout: a table sits one column right of every table it references.
  const HEAD = 26, ROW = 19, GAP_X = 90, GAP_Y = 26, PAD = 16, MIN_W = 200, MAX_W = 460, NAME_MAX_W = 600;
  // Character widths of the monospace labels (0.6em at 12, 11.5 and 11 px).
  const NAME_CH = 7.2, COL_CH = 6.9, TYPE_CH = 6.6;
  const fit = (s: string, n: number) => (s.length > n ? s.slice(0, Math.max(1, n - 1)) + '…' : s);
  const colLabel = (c: TableDoc['columns'][number]) => c.name + (c.pk ? ' PK' : c.references ? ' FK' : '');
  // PostgreSQL's own short names for the long types.
  const short = (t: string) =>
    t.replace(/^timestamp(\(\d+\))? with time zone/, 'timestamptz$1').replace(/^timestamp(\(\d+\))? without time zone/, 'timestamp$1')
      .replace(/^time(\(\d+\))? with time zone/, 'timetz$1').replace(/^time(\(\d+\))? without time zone/, 'time$1')
      .replace(/^character varying/, 'varchar').replace(/^character\b/, 'char').replace(/^double precision/, 'float8');
  const typeLabel = (c: TableDoc['columns'][number]) => fit(short(c.type), 20) + (c.nullable ? '' : ' ·');
  /** A box wide enough for its name (up to NAME_MAX_W) and its widest row (up to MAX_W). */
  const boxWidth = (t: TableDoc) =>
    Math.max(
      MIN_W,
      Math.min(NAME_MAX_W, t.name.length * NAME_CH + 20),
      ...t.columns.map((c) => Math.min(MAX_W, colLabel(c).length * COL_CH + typeLabel(c).length * TYPE_CH + 34))
    );
  const layout = $derived.by(() => {
    const byName = new Map(tables.map((t) => [t.name, t]));
    const level = new Map<string, number>();
    const depth = (t: TableDoc, seen: Set<string>): number => {
      if (level.has(t.name)) return level.get(t.name)!;
      seen.add(t.name);
      const refs = t.foreign_keys.map((f) => byName.get(f.table)).filter((r): r is TableDoc => !!r && !seen.has(r.name));
      const d = refs.length ? 1 + Math.max(...refs.map((r) => depth(r, seen))) : 0;
      level.set(t.name, d);
      return d;
    };
    tables.forEach((t) => depth(t, new Set()));
    const cols: TableDoc[][] = [];
    for (const t of tables) (cols[level.get(t.name)!] ??= []).push(t);
    // Every box in a column of the diagram takes that column's widest box.
    const box = new Map<string, { x: number; y: number; w: number; h: number }>();
    let x = PAD;
    for (const col of cols) {
      if (!col) continue;
      const w = Math.max(...col.map(boxWidth));
      let y = PAD;
      for (const t of col) {
        const h = HEAD + ROW * t.columns.length + 6;
        box.set(t.name, { x, y, w, h });
        y += h + GAP_Y;
      }
      x += w + GAP_X;
    }
    const links = tables.flatMap((t) =>
      t.foreign_keys.flatMap((f) => {
        const from = box.get(t.name), to = box.get(f.table);
        if (!from || !to) return [];
        const row = Math.max(0, t.columns.findIndex((c) => c.name === f.columns[0]));
        const y1 = from.y + HEAD + ROW * row + ROW / 2;
        const target = byName.get(f.table)!;
        const y2 = to.y + HEAD + ROW * Math.max(0, target.columns.findIndex((c) => c.name === f.refs[0])) + ROW / 2;
        const x1 = from.x, x2 = to.x + to.w;
        const bend = Math.max(40, Math.abs(x1 - x2) / 2);
        return [{ key: `${t.name}.${f.name}`, d: `M${x1},${y1} C${x1 - bend},${y1} ${x2 + bend},${y2} ${x2},${y2}`, x1, y1, x2, y2, label: f.name }];
      })
    );
    const width = Math.max(...[...box.values()].map((b) => b.x + b.w), 0) + PAD;
    const height = Math.max(...[...box.values()].map((b) => b.y + b.h), 0) + PAD;
    return { box, links, width, height };
  });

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
  function jump(n: string) {
    document.getElementById(anchor(n))?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }
</script>

<div class="docs">
  <div class="bar">
    <strong>{title}</strong>
    {#if schemas}<span class="muted small">{tables.length} tables · {schemas.reduce((n, s) => n + s.views.length, 0)} views · {schemas.reduce((n, s) => n + s.functions.length, 0)} functions</span>{/if}
    <div class="grow"></div>
    <button class="btn ghost" onclick={load}>Refresh</button>
    <button class="btn" disabled={!schemas} onclick={saveToProject} title="Write SCHEMA.md into the project, so it is committed with it">Save to project</button>
    <button class="btn" disabled={!schemas} onclick={saveMarkdown}>Save Markdown…</button>
  </div>
  <div class="body">
    {#if error}
      <div class="error"><strong>The project does not load</strong><pre>{error}</pre></div>
    {:else if !schemas}
      <p class="muted pad"><span class="spinner"></span> Reading the project…</p>
    {:else if !tables.length && !schemas.length}
      <p class="muted pad">The project has no objects yet.</p>
    {:else}
      {#if tables.length}
        <h2>Diagram</h2>
        <div class="er">
          <svg width={layout.width} height={layout.height} viewBox="0 0 {layout.width} {layout.height}" role="img" aria-label="Entity relationship diagram">
            {#each layout.links as l (l.key)}
              <path class="link" d={l.d}><title>{l.label}</title></path>
              <circle class="end" cx={l.x2} cy={l.y2} r="3" />
              <path class="crow" d="M{l.x1},{l.y1} l-9,-5 M{l.x1},{l.y1} l-9,5 M{l.x1},{l.y1} l-9,0" />
            {/each}
            {#each tables as t (t.name)}
              {@const b = layout.box.get(t.name)!}
              <g class="table" transform="translate({b.x},{b.y})" role="button" tabindex="0" onclick={() => jump(t.name)} onkeydown={(e) => e.key === 'Enter' && jump(t.name)}>
                <title>{t.name}</title>
                <rect class="frame" width={b.w} height={b.h} rx="7" />
                <path class="head" d="M0,7 a7,7 0 0 1 7,-7 h{b.w - 14} a7,7 0 0 1 7,7 v{HEAD - 7} h-{b.w} z" />
                <text class="tname" x="10" y="17">{fit(t.name, Math.floor((b.w - 20) / NAME_CH))}</text>
                {#each t.columns as c, i (c.name)}
                  {@const type = typeLabel(c)}
                  <g>
                    <title>{c.name} {c.type}{c.nullable ? '' : ' NOT NULL'}</title>
                    <text class="col" class:pk={c.pk} class:fk={c.references} x="10" y={HEAD + ROW * i + 14}>{fit(colLabel(c), Math.floor((b.w - 34 - type.length * TYPE_CH) / COL_CH))}</text>
                    <text class="type" x={b.w - 10} y={HEAD + ROW * i + 14} text-anchor="end">{type}</text>
                  </g>
                {/each}
              </g>
            {/each}
          </svg>
        </div>
        <p class="muted small legend">PK: primary key · FK: foreign key, its line goes to the table it references · a dot after the type: NOT NULL. Click a table for its details.</p>
      {/if}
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
  .bar { display: flex; align-items: center; gap: 10px; padding: 8px 14px; border-bottom: 1px solid var(--border); background: var(--surface); }
  .grow { flex: 1; }
  .muted { color: var(--muted); }
  .small { font-size: 12px; }
  .pad { padding: 16px; }
  .body { flex: 1; overflow: auto; padding: 4px 22px 30px; }
  h2 { font-size: 15px; margin: 20px 0 10px; }
  h3 { font-size: 13.5px; margin: 0 0 6px; overflow-wrap: anywhere; }
  .kind { font: 600 10.5px var(--sans, inherit); text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); margin-right: 4px; }
  .er { overflow: auto; border: 1px solid var(--border); border-radius: 10px; background: var(--surface); max-height: 62vh; }
  svg { display: block; }
  .link { fill: none; stroke: var(--border-strong); stroke-width: 1.4; }
  .crow { stroke: var(--border-strong); stroke-width: 1.4; fill: none; }
  .end { fill: var(--border-strong); }
  .table { cursor: pointer; }
  .frame { fill: var(--surface); stroke: var(--border-strong); }
  .table:hover .frame, .table:focus .frame { stroke: var(--accent); }
  .head { fill: var(--accent-soft); }
  .tname { font: 600 12px var(--mono); fill: var(--text); }
  .col { font: 11.5px var(--mono); fill: var(--text); }
  .col.pk { font-weight: 700; }
  .col.fk { fill: var(--accent-strong); }
  .type { font: 11px var(--mono); fill: var(--muted); }
  .legend { margin: 6px 0 0; }
  .obj { margin: 0 0 18px; scroll-margin-top: 10px; }
  table { border-collapse: collapse; width: 100%; font-size: 12.5px; background: var(--surface); border: 1px solid var(--border); }
  th { text-align: left; font-weight: 600; color: var(--muted); font-size: 11.5px; background: var(--bg); }
  th, td { padding: 5px 9px; border-bottom: 1px solid var(--border); vertical-align: top; }
  code { font: 12px var(--mono); overflow-wrap: anywhere; }
  .tag { margin-left: 6px; font: 600 10px var(--mono); padding: 1px 5px; border-radius: 5px; background: var(--accent-soft); color: var(--accent-strong); }
  .ref { margin-left: 6px; font-size: 11.5px; color: var(--accent); }
  .other { margin: 6px 0 0; padding-left: 18px; font-size: 12px; display: grid; gap: 2px; }
  .error { margin: 16px 0; padding: 10px 12px; border: 1px solid color-mix(in srgb, var(--danger) 45%, var(--border)); border-radius: 8px; }
  .error pre { margin: 6px 0 0; font: 12px var(--mono); white-space: pre-wrap; }
</style>
