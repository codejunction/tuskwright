<script lang="ts" generics="F extends ProjectFile">
  // Schema → kind → object tree of project-style files: the project's own files, or a live
  // database's objects as the files they would be.
  import type { Snippet } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import type { ProjectFile } from './api';

  let {
    files,
    active = null,
    onopen,
    onadd,
    actions,
    empty,
    label = 'Objects'
  }: {
    files: F[];
    active?: string | null;
    onopen: (f: F) => void;
    onadd?: (schema: string) => void;
    actions?: Snippet<[F]>;
    empty?: Snippet;
    label?: string;
  } = $props();

  const kindOrder = ['TABLE', 'VIEW', 'FUNCTION', 'PROCEDURE', 'AGGREGATE', 'SEQUENCE', 'TYPE', 'DOMAIN'];
  const kindRank = (k: string) => (kindOrder.includes(k) ? kindOrder.indexOf(k) : 99);
  const kindLabel = (k: string) => {
    const l = k.toLowerCase().replace(/_/g, ' ');
    return l.charAt(0).toUpperCase() + l.slice(1) + (l.endsWith('s') ? 'es' : 's');
  };

  let filter = $state('');
  const collapsed = new SvelteSet<string>();
  const toggle = (key: string) => (collapsed.has(key) ? collapsed.delete(key) : collapsed.add(key));

  const tree = $derived.by(() => {
    const q = filter.trim().toLowerCase();
    const schemas = new Map<string, { file?: F; kinds: Map<string, F[]> }>();
    const top = new Map<string, F[]>();
    const add = (m: Map<string, F[]>, k: string, f: F) => {
      if (!m.has(k)) m.set(k, []);
      m.get(k)!.push(f);
    };
    for (const f of files) {
      if (q && !f.name.toLowerCase().includes(q) && !(f.schema ?? '').toLowerCase().includes(q)) continue;
      if (f.schema) {
        if (!schemas.has(f.schema)) schemas.set(f.schema, { kinds: new Map() });
        const s = schemas.get(f.schema)!;
        if (f.kind === 'SCHEMA') s.file = f;
        else add(s.kinds, f.kind, f);
      } else add(top, f.kind, f);
    }
    const sortKinds = (m: Map<string, F[]>) => [...m].sort(([a], [b]) => kindRank(a) - kindRank(b) || a.localeCompare(b));
    return {
      schemas: [...schemas].sort(([a], [b]) => a.localeCompare(b)).map(([s, v]) => ({ schema: s, file: v.file, kinds: sortKinds(v.kinds) })),
      top: sortKinds(top)
    };
  });
</script>

<input class="search" placeholder="Filter objects" bind:value={filter} aria-label="Filter {label.toLowerCase()}" />
<div class="tree" role="tree" aria-label={label}>
  {#each tree.schemas as s (s.schema)}
    {@const key = 's:' + s.schema}
    <div class="node schema" role="treeitem" aria-selected="false" aria-expanded={!collapsed.has(key)}>
      <button class="twisty" aria-label="Toggle {s.schema}" onclick={() => toggle(key)}>
        <svg viewBox="0 0 16 16" class:closed={collapsed.has(key)}><path d="M4 6l4 4 4-4" /></svg>
      </button>
      <button class="label" title={s.schema} onclick={() => (s.file ? onopen(s.file) : toggle(key))}>
        <span class="ico schema-ico"></span><span class="nm">{s.schema}</span>
      </button>
      {#if onadd}
        <button class="act" title="New object in {s.schema}" aria-label="New object in {s.schema}" onclick={() => onadd(s.schema)}>+</button>
      {/if}
    </div>
    {#if !collapsed.has(key) || filter}
      {#each s.kinds as [kind, list] (kind)}
        {@const kkey = `k:${s.schema}/${kind}`}
        <div class="node kind" role="treeitem" aria-selected="false" aria-expanded={!collapsed.has(kkey)}>
          <button class="twisty" aria-label="Toggle {kindLabel(kind)}" onclick={() => toggle(kkey)}>
            <svg viewBox="0 0 16 16" class:closed={collapsed.has(kkey)}><path d="M4 6l4 4 4-4" /></svg>
          </button>
          <button class="label" onclick={() => toggle(kkey)}>{kindLabel(kind)} <em>{list.length}</em></button>
        </div>
        {#if !collapsed.has(kkey) || filter}
          {#each list as f (f.path)}
            <div class="node file" class:on={active === f.path}>
              <button class="label" onclick={() => onopen(f)} title={f.path}><span class="ico k-{kind.toLowerCase()}"></span><span class="nm">{f.name}</span></button>
              {@render actions?.(f)}
            </div>
          {/each}
        {/if}
      {/each}
    {/if}
  {/each}
  {#each tree.top as [kind, list] (kind)}
    {@const kkey = 't:' + kind}
    <div class="node schema" role="treeitem" aria-selected="false" aria-expanded={!collapsed.has(kkey)}>
      <button class="twisty" aria-label="Toggle {kindLabel(kind)}" onclick={() => toggle(kkey)}>
        <svg viewBox="0 0 16 16" class:closed={collapsed.has(kkey)}><path d="M4 6l4 4 4-4" /></svg>
      </button>
      <button class="label" onclick={() => toggle(kkey)}>{kindLabel(kind)} <em>{list.length}</em></button>
    </div>
    {#if !collapsed.has(kkey) || filter}
      {#each list as f (f.path)}
        <div class="node file top" class:on={active === f.path}>
          <button class="label" onclick={() => onopen(f)} title={f.path}><span class="ico"></span><span class="nm">{f.name}</span></button>
          {@render actions?.(f)}
        </div>
      {/each}
    {/if}
  {/each}
  {#if !files.length}{@render empty?.()}{/if}
</div>

<style>
  .search { margin: 10px; height: 30px; padding: 0 10px; border: 1px solid var(--border); border-radius: 7px; background: var(--bg); outline: 0; flex: none; }
  .search:focus { border-color: var(--accent); }
  .tree { flex: 1; overflow: auto; padding-bottom: 8px; min-height: 0; }
  .node { display: flex; align-items: center; gap: 2px; width: 100%; height: 26px; padding: 0 8px; font-size: 12.5px; }
  .node:hover { background: var(--hover); }
  .label { flex: 1; min-width: 0; display: flex; align-items: center; gap: 6px; border: 0; background: none; padding: 0; text-align: left; height: 100%; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .nm { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
  .node.schema .label { font-weight: 600; }
  .node.kind { padding-left: 22px; color: var(--muted); }
  .node em { font-style: normal; font-size: 11px; color: var(--faint); }
  .node.file { padding-left: 54px; }
  .node.file .label { font-family: var(--mono); font-size: 12px; }
  .node.file.top { padding-left: 30px; }
  .node.file.on { background: var(--accent-soft); }
  .node :global(.act) { border: 0; background: none; color: var(--muted); min-width: 20px; height: 20px; border-radius: 4px; opacity: 0; font-size: 12px; line-height: 1; padding: 0 4px; flex: none; }
  .node .act { font-size: 15px; }
  .node:hover :global(.act), .node :global(.act:focus-visible) { opacity: 1; }
  .node :global(.act:hover) { background: var(--border); color: var(--text); }
  .twisty { width: 16px; height: 16px; flex: none; display: grid; place-items: center; border: 0; background: none; padding: 0; color: var(--muted); }
  .twisty svg { width: 12px; height: 12px; fill: none; stroke: currentColor; stroke-width: 1.6; transition: transform 0.12s; }
  .twisty svg.closed { transform: rotate(-90deg); }
  .ico { width: 8px; height: 8px; border-radius: 2px; flex: none; background: var(--line); }
  .schema-ico { background: var(--accent); }
  .k-table { background: #3b82f6; }
  .k-view { background: #8b5cf6; }
  .k-function, .k-procedure, .k-aggregate { background: #f59e0b; }
  .k-sequence { background: #10b981; }
  .k-type, .k-domain, .k-collation { background: #ec4899; }
</style>
