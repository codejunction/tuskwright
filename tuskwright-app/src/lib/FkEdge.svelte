<script lang="ts">
  // A foreign key in the ER diagram: from the row of its first column to the one it references,
  // out of whichever sides face each other.
  import { useInternalNode, type Edge, type EdgeProps, type InternalNode } from '@xyflow/svelte';
  import { getContext } from 'svelte';
  import { route } from './erd';
  import type { DiagramView } from './Diagram.svelte';

  type FkEdge = Edge<{ from: number; to: number; title: string }, 'fk'>;
  let { source, target, data }: EdgeProps<FkEdge> = $props();
  const view = getContext<DiagramView>('diagram');
  const a = useInternalNode(() => ({ id: source }));
  const b = useInternalNode(() => ({ id: target }));
  const box = (n: InternalNode) => ({ ...n.internals.positionAbsolute, w: n.width ?? 0, h: n.height ?? 0 });
  const line = $derived.by(() => {
    if (!a.current || !b.current || !data) return null;
    const from = box(a.current), to = box(b.current);
    return { ...route(from, from.y + data.from, to, to.y + data.to), y2: to.y + data.to };
  });
  const lit = $derived(!!view.focus && (source === view.focus || target === view.focus));
</script>

{#if line}
  <g class:lit class:dim={!!view.focus && !lit}>
    <path class="reach" d={line.d}><title>{data?.title}</title></path>
    <path class="line" d="{line.d} {line.foot}" />
    <circle cx={line.ends.x2} cy={line.y2} r="3" />
  </g>
{/if}

<style>
  .line { fill: none; stroke: var(--faint); stroke-width: 1.4; pointer-events: none; }
  .reach { fill: none; stroke: transparent; stroke-width: 14; pointer-events: stroke; }
  circle { fill: var(--faint); }
  .lit .line, g:hover .line { stroke: var(--accent); stroke-width: 2; }
  .lit circle, g:hover circle { fill: var(--accent); }
  .dim { opacity: 0.2; }
</style>
