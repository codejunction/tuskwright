<script lang="ts">
  // One result set: click a header to sort (ascending, descending, off), drag its edge to resize
  // (double-click the edge to fit again), click a cell to copy its value.
  import type { ResultSet } from './api';
  import { toast, fail } from './toast.svelte';

  let { set }: { set: ResultSet } = $props();

  let sortCol = $state(-1);
  let sortDir = $state(1);
  let widths = $state<(number | undefined)[]>([]);
  let picked = $state('');

  const coll = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });
  const num = (v: string | null) => (v != null && v.trim() !== '' && Number.isFinite(Number(v)) ? Number(v) : null);

  /** Row indexes in display order; NULLs last either way. */
  const order = $derived.by(() => {
    const idx = set.rows.map((_, i) => i);
    if (sortCol < 0) return idx;
    const c = sortCol;
    const numeric = set.rows.every((r) => r[c] == null || num(r[c]) != null);
    return idx.sort((a, b) => {
      const x = set.rows[a][c];
      const y = set.rows[b][c];
      if (x == null || y == null) return x == y ? 0 : x == null ? 1 : -1;
      return sortDir * (numeric ? num(x)! - num(y)! : coll.compare(x, y));
    });
  });

  function sortBy(c: number) {
    if (sortCol !== c) [sortCol, sortDir] = [c, 1];
    else if (sortDir === 1) sortDir = -1;
    else sortCol = -1;
  }

  function resize(e: PointerEvent, c: number) {
    e.preventDefault();
    const grip = e.currentTarget as HTMLElement;
    const start = e.clientX;
    const w0 = grip.parentElement!.offsetWidth;
    grip.setPointerCapture(e.pointerId);
    const move = (m: PointerEvent) => (widths[c] = Math.max(48, w0 + m.clientX - start));
    const up = () => {
      grip.removeEventListener('pointermove', move);
      grip.removeEventListener('pointerup', up);
    };
    grip.addEventListener('pointermove', move);
    grip.addEventListener('pointerup', up);
  }

  async function copy(key: string, v: string | null) {
    picked = key;
    try {
      await navigator.clipboard.writeText(v ?? 'NULL');
      toast('Copied');
    } catch (e) {
      fail(e);
    }
  }

  const w = (c: number) => (widths[c] ? `${widths[c]}px` : undefined);
</script>

<div class="grid-wrap">
  <table>
    <thead>
      <tr>
        <th class="n">#</th>
        {#each set.columns as c, j (j)}
          <th style:width={w(j)} style:min-width={w(j)} style:max-width={w(j)} aria-sort={sortCol === j ? (sortDir === 1 ? 'ascending' : 'descending') : 'none'}>
            <button class="head" onclick={() => sortBy(j)} title="Sort by {c}">
              <span>{c}</span>
              <b class:on={sortCol === j}>{sortCol === j && sortDir === -1 ? '▼' : '▲'}</b>
            </button>
            <span class="grip" role="separator" aria-orientation="vertical" aria-label="Resize {c}" onpointerdown={(e) => resize(e, j)} ondblclick={() => (widths[j] = undefined)}></span>
          </th>
        {/each}
      </tr>
    </thead>
    <tbody>
      {#each order as i, k (i)}
        {@const r = set.rows[i]}
        <tr>
          <td class="n">{k + 1}</td>
          {#each r as v, j (j)}
            <td
              class:null={v == null}
              class:picked={picked === `${i}:${j}`}
              style:max-width={w(j)}
              title={v ?? 'NULL'}
              onclick={() => copy(`${i}:${j}`, v)}
            >{v ?? 'NULL'}</td>
          {/each}
        </tr>
      {/each}
    </tbody>
  </table>
</div>

<style>
  .grid-wrap { flex: 1; min-height: 0; overflow: auto; }
  table { border-collapse: separate; border-spacing: 0; font: 12px var(--mono); }
  th, td { padding: 4px 10px; border-right: 1px solid var(--border); border-bottom: 1px solid var(--border); text-align: left; white-space: nowrap; max-width: 420px; overflow: hidden; text-overflow: ellipsis; }
  th { position: sticky; top: 0; background: var(--surface-2); font-weight: 600; z-index: 1; padding: 0; }
  td { cursor: default; }
  .head { display: flex; align-items: center; gap: 6px; width: 100%; padding: 4px 14px 4px 10px; border: 0; background: none; font: inherit; color: inherit; text-align: left; }
  .head span { overflow: hidden; text-overflow: ellipsis; }
  .head b { font-size: 8px; color: var(--faint); visibility: hidden; }
  .head:hover b { visibility: visible; }
  .head b.on { visibility: visible; color: var(--accent); }
  .grip { position: absolute; top: 0; right: -3px; width: 7px; height: 100%; cursor: col-resize; z-index: 1; }
  .grip:hover { background: color-mix(in srgb, var(--accent) 40%, transparent); }
  .n { color: var(--faint); text-align: right; background: var(--surface); position: sticky; left: 0; padding: 4px 10px; }
  th.n { z-index: 2; }
  td.null { color: var(--faint); font-style: italic; }
  tbody tr:hover td { background: var(--hover); }
  td.picked, tbody tr:hover td.picked { background: var(--accent-soft); box-shadow: inset 0 0 0 1px var(--accent); }
</style>
