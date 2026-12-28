<script module lang="ts">
  /** What the diagram's tables and lines know of it. */
  export type DiagramView = {
    /** The one table selected. */
    readonly focus: string | null;
    /** It and the tables around it; the others are dimmed. */
    readonly near: Set<string> | null;
    open: (table: string) => void;
    details: (table: string) => void;
  };
</script>

<script lang="ts">
  // The ER diagram (ADR-034): Svelte Flow for moving about, dagre (erd.ts) for the places. Tables
  // that were dragged stay where they were put, per project, until "Arrange".
  import { Background, Controls, MiniMap, Panel, SvelteFlow, useSvelteFlow, useViewport, type Edge, type Node } from '@xyflow/svelte';
  import '@xyflow/svelte/dist/base.css';
  import { setContext, tick, untrack } from 'svelte';
  import type { ColumnDoc, TableDoc } from './api';
  import { arrange, near, rows, rowY, targets } from './erd';
  import { load, store } from './prefs';
  import TableNode from './TableNode.svelte';
  import FkEdge from './FkEdge.svelte';

  let { dir, tables, onopen, ondetails }: { dir: string; tables: TableDoc[]; onopen: (table: string) => void; ondetails: (table: string) => void } = $props();

  type T = Node<{ table: TableDoc; shown: ColumnDoc[] }, 'table'>;
  const nodeTypes = { table: TableNode }, edgeTypes = { fk: FkEdge };
  const flow = useSvelteFlow<T>();
  const PLACES = $derived(`tw.erd:${dir}`);

  let keysOnly = $state(load('tw.erd-keys', false));
  let nodes = $state.raw<T[]>([]);
  let edges = $state.raw<Edge[]>([]);

  function draw() {
    const at = arrange(tables, keysOnly), to = targets(tables);
    const moved = load<Record<string, [number, number]>>(PLACES, {});
    const selected = new Set(nodes.filter((n) => n.selected).map((n) => n.id));
    const shown = new Map(tables.map((t) => [t.name, rows(t, keysOnly, to.get(t.name)!)]));
    nodes = tables.map((t) => {
      const b = at.get(t.name)!;
      const [x, y] = Object.hasOwn(moved, t.name) ? moved[t.name] : [b.x, b.y];
      return { id: t.name, type: 'table', position: { x, y }, width: b.w, height: b.h, deletable: false, selected: selected.has(t.name), ariaLabel: `Table ${t.name}`, data: { table: t, shown: shown.get(t.name)! } };
    });
    edges = tables.flatMap((t) =>
      t.foreign_keys.filter((f) => shown.has(f.table)).map((f) => ({
        id: `${t.name}.${f.name}`, type: 'fk', source: t.name, target: f.table, deletable: false,
        data: {
          from: rowY(shown.get(t.name)!, f.columns[0]), to: rowY(shown.get(f.table)!, f.refs[0]),
          title: `${f.name}\n${t.name} (${f.columns.join(', ')}) → ${f.table}${f.refs.length ? ` (${f.refs.join(', ')})` : ''}`
        }
      }))
    );
  }
  $effect.pre(() => {
    void [tables, keysOnly, dir];
    untrack(draw);
  });

  const focus = $derived.by(() => {
    const chosen = nodes.filter((n) => n.selected);
    return chosen.length === 1 ? chosen[0].id : null;
  });
  const around = $derived(focus ? near(tables, focus) : null);
  setContext<DiagramView>('diagram', {
    get focus() { return focus; },
    get near() { return around; },
    open: (t) => onopen(t),
    details: (t) => ondetails(t)
  });

  // Below the search field and above the legend.
  const fit = { padding: { top: '60px', right: '24px', bottom: '48px', left: '24px' }, maxZoom: 1 } as const;
  function keep(moved: T[]) {
    const places = load<Record<string, [number, number]>>(PLACES, {});
    for (const n of moved) places[n.id] = [Math.round(n.position.x), Math.round(n.position.y)];
    store(PLACES, places);
  }
  async function rearrange() {
    store(PLACES, {});
    draw();
    await tick();
    flow.fitView({ ...fit, duration: 250 });
  }
  async function toggleKeys() {
    keysOnly = !keysOnly;
    store('tw.erd-keys', keysOnly);
    await tick();
    flow.fitView({ ...fit, duration: 250 });
  }

  // The overview is there when some of the diagram is not: else it would only cover tables.
  const viewport = useViewport();
  let width = $state(0), height = $state(0);
  const allInView = $derived.by(() => {
    const { x, y, zoom } = viewport.current;
    return nodes.every((n) => {
      const left = n.position.x * zoom + x, top = n.position.y * zoom + y;
      return left >= 0 && top >= 0 && left + (n.width ?? 0) * zoom <= width && top + (n.height ?? 0) * zoom <= height;
    });
  });

  // ---- find a table
  let query = $state('');
  let at = $state(0);
  const words = $derived(query.toLowerCase().split(/\s+/).filter(Boolean));
  const found = $derived(words.length ? tables.filter((t) => words.every((w) => t.name.toLowerCase().includes(w))).slice(0, 8) : []);
  function go(name: string) {
    query = '';
    nodes = nodes.map((n) => (n.selected === (n.id === name) ? n : { ...n, selected: n.id === name }));
    const n = nodes.find((x) => x.id === name)!;
    // The top of a table with many columns, not its middle.
    flow.setCenter(n.position.x + (n.width ?? 0) / 2, n.position.y + Math.min((n.height ?? 0) / 2, 200), { zoom: 1, duration: 250 });
  }
  function keys(e: KeyboardEvent) {
    if (e.key === 'Escape') query = '';
    else if (!found.length) return;
    else if (e.key === 'ArrowDown') at = (at + 1) % found.length;
    else if (e.key === 'ArrowUp') at = (at + found.length - 1) % found.length;
    else if (e.key === 'Enter') go(found[at].name);
    else return;
    e.preventDefault();
  }
</script>

<div class="er" bind:clientWidth={width} bind:clientHeight={height}>
  <SvelteFlow
    bind:nodes
    bind:edges
    {nodeTypes}
    {edgeTypes}
    fitView
    fitViewOptions={fit}
    minZoom={0.03}
    maxZoom={2}
    nodesConnectable={false}
    edgesFocusable={false}
    elevateEdgesOnSelect={false}
    onlyRenderVisibleElements
    zoomOnDoubleClick={false}
    onnodedragstop={(e) => keep(e.nodes)}
  >
    <Background gap={22} size={1} />
    <Controls showLock={false} position="bottom-left" fitViewOptions={fit} />
    {#if !allInView}<MiniMap pannable zoomable position="bottom-right" ariaLabel="Overview of the diagram" />{/if}
    <Panel position="top-left">
      <div class="find">
        <input type="search" placeholder="Find a table…" aria-label="Find a table" bind:value={query} oninput={() => (at = 0)} onkeydown={keys} />
        {#if words.length}
          <ul>
            {#each found as t, i (t.name)}
              <li><button class:on={i === at} onclick={() => go(t.name)}>{t.name}</button></li>
            {:else}
              <li class="none">No table has that in its name</li>
            {/each}
          </ul>
        {/if}
      </div>
    </Panel>
    <Panel position="bottom-center">
      <span class="legend">PK primary key, FK foreign key, <b>•</b> not null</span>
    </Panel>
    <Panel position="top-right">
      <div class="do">
        <label title="Only primary keys, foreign keys and what they reference"><input type="checkbox" checked={keysOnly} onchange={toggleKeys} /> Keys only</label>
        <button onclick={rearrange} title="Put every table back where the diagram places it">Arrange</button>
      </div>
    </Panel>
  </SvelteFlow>
</div>

<style>
  .er {
    height: 100%;
    --xy-background-color: var(--bg);
    --xy-background-pattern-color: var(--border-strong);
    --xy-minimap-background-color: var(--surface);
    --xy-minimap-mask-background-color: color-mix(in srgb, var(--bg) 70%, transparent);
    --xy-minimap-node-background-color: var(--border-strong);
    --xy-attribution-background-color: transparent;
  }
  .er :global(.svelte-flow__handle) { opacity: 0; pointer-events: none; }
  .er :global(.svelte-flow__minimap), .er :global(.svelte-flow__controls) { border: 1px solid var(--border); border-radius: 8px; overflow: hidden; box-shadow: none; }
  .er :global(.svelte-flow__controls-button) { border: 0; border-bottom: 1px solid var(--border); background: var(--surface); color: var(--text); }
  .er :global(.svelte-flow__controls-button:hover) { background: var(--hover); }
  .er :global(.svelte-flow__controls-button:last-child) { border-bottom: 0; }
  .er :global(.svelte-flow__attribution a) { color: var(--muted); }
  .find { position: relative; }
  .find input { width: 230px; height: 30px; padding: 0 10px; border: 1px solid var(--border-strong); border-radius: 7px; background: var(--surface); }
  .find ul { position: absolute; top: 34px; left: 0; min-width: 100%; margin: 0; padding: 4px; list-style: none; background: var(--surface); border: 1px solid var(--border-strong); border-radius: 8px; box-shadow: var(--shadow); }
  .find li button { width: 100%; padding: 5px 8px; border: 0; border-radius: 5px; background: none; text-align: left; font: 12px var(--mono); white-space: nowrap; }
  .find li button.on, .find li button:hover { background: var(--accent-soft); color: var(--accent-strong); }
  .legend { padding: 2px 8px; border-radius: 6px; background: var(--bg); color: var(--muted); font-size: 11.5px; white-space: nowrap; }
  .none { padding: 5px 8px; color: var(--muted); font-size: 12px; white-space: nowrap; }
  .do { display: flex; align-items: center; gap: 4px; height: 30px; padding: 0 4px 0 10px; border: 1px solid var(--border-strong); border-radius: 7px; background: var(--surface); font-size: 12.5px; }
  .do label { display: flex; align-items: center; gap: 6px; }
  .do button { height: 22px; padding: 0 8px; border: 0; border-radius: 5px; background: none; }
  .do button:hover { background: var(--hover); }
</style>
