<script lang="ts">
  // A table in the ER diagram.
  import { Handle, NodeToolbar, Position, type Node, type NodeProps } from '@xyflow/svelte';
  import { getContext } from 'svelte';
  import type { ColumnDoc, TableDoc } from './api';
  import { shortType, HEAD, ROW, FOOT } from './erd';
  import type { DiagramView } from './Diagram.svelte';

  type TableNode = Node<{ table: TableDoc; shown: ColumnDoc[] }, 'table'>;
  let { data, selected }: NodeProps<TableNode> = $props();
  const view = getContext<DiagramView>('diagram');
  const t = $derived(data.table);
  const dim = $derived(!!view.near && !view.near.has(t.name));
  const about = (c: ColumnDoc) => `${c.name} ${c.type}${c.nullable ? '' : ' NOT NULL'}${c.references ? ` → ${c.references}` : ''}${c.comment ? `\n${c.comment}` : ''}`;
</script>

<NodeToolbar isVisible={selected && view.near !== null} position={Position.Top} offset={8}>
  <div class="tools">
    <button onclick={() => view.open(t.name)}>Open SQL</button>
    <button onclick={() => view.details(t.name)}>Details</button>
  </div>
</NodeToolbar>
<!-- Svelte Flow draws no line without them; FkEdge finds its own ends. -->
<Handle type="source" position={Position.Left} />
<Handle type="target" position={Position.Right} />
<div class="box" class:selected class:dim style="--head: {HEAD}px; --row: {ROW}px; --foot: {FOOT}px">
  <div class="head" title={t.comment ? `${t.name}\n${t.comment}` : t.name}>{t.name}</div>
  {#each data.shown as c (c.name)}
    <div class="row" title={about(c)}>
      <span class="name" class:pk={c.pk} class:fk={!!c.references}>{c.name}</span>
      {#if c.pk || c.references}<span class="key">{[c.pk && 'PK', c.references && 'FK'].filter(Boolean).join(' ')}</span>{/if}
      <span class="type">{shortType(c.type)}</span>
      <b class="must">{c.nullable ? '' : '•'}</b>
    </div>
  {/each}
</div>

<style>
  .box { width: 100%; height: 100%; background: var(--surface); border: 1px solid var(--border-strong); border-radius: 7px; overflow: hidden; }
  .box:hover { border-color: var(--accent); }
  .box.selected { border-color: var(--accent); box-shadow: 0 0 0 2px var(--accent-soft), var(--shadow); }
  /* Not the box itself: lines behind it would show through. */
  .box.dim { border-color: var(--border); }
  .box.dim > * { opacity: 0.28; }
  .head, .row { transition: opacity 0.12s; }
  .head { height: calc(var(--head) - 1px); padding: 0 10px; line-height: calc(var(--head) - 1px); background: var(--accent-soft); font: 600 12px/calc(var(--head) - 1px) var(--mono); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .row { display: flex; align-items: center; gap: 6px; height: var(--row); padding: 0 10px; font: 11.5px var(--mono); white-space: nowrap; }
  .name { overflow: hidden; text-overflow: ellipsis; }
  .pk { font-weight: 700; }
  .fk { color: var(--accent-strong); }
  .key { font-size: 9px; font-weight: 600; color: var(--muted); }
  .type { margin-left: auto; padding-left: 6px; font-size: 11px; color: var(--muted); overflow: hidden; text-overflow: ellipsis; flex: 0 1 auto; max-width: 60%; }
  .must { width: 6px; margin: 0 -4px 0 -3px; flex: none; color: var(--muted); }
  .tools { display: flex; gap: 2px; padding: 3px; background: var(--surface); border: 1px solid var(--border-strong); border-radius: 8px; box-shadow: var(--shadow); }
  .tools button { border: 0; background: none; border-radius: 5px; padding: 4px 9px; font-size: 12px; }
  .tools button:hover { background: var(--hover); }
</style>
