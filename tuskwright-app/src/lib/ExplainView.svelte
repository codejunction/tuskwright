<script lang="ts">
  // A query plan (EXPLAIN (FORMAT JSON)) as a tree (ADR-024). Each step shows its own share of
  // the time (EXPLAIN ANALYZE) or of the cost (plain EXPLAIN), so the slowest steps stand out;
  // estimated rows far from the actual rows are flagged, a common reason for a bad plan.
  type PlanNode = Record<string, unknown> & { 'Node Type': string; Plans?: PlanNode[] };
  let { result }: { result: { Plan: PlanNode; 'Planning Time'?: number; 'Execution Time'?: number }[] } = $props();

  const top = $derived(result[0]);
  const analyzed = $derived(top.Plan['Actual Total Time'] !== undefined);
  type Step = { id: number; depth: number; node: PlanNode; total: number; self: number };
  const steps = $derived.by(() => {
    const out: Step[] = [];
    const total = (n: PlanNode) =>
      analyzed ? Number(n['Actual Total Time'] ?? 0) * Number(n['Actual Loops'] ?? 1) : Number(n['Total Cost'] ?? 0);
    const walk = (n: PlanNode, depth: number) => {
      const t = total(n);
      const kids = n.Plans ?? [];
      out.push({ id: out.length, depth, node: n, total: t, self: Math.max(0, t - kids.reduce((s, k) => s + total(k), 0)) });
      kids.forEach((k) => walk(k, depth + 1));
    };
    walk(top.Plan, 0);
    return out;
  });
  const sum = $derived(Math.max(steps.reduce((s, x) => s + x.self, 0), 1e-9));
  const slowest = $derived([...steps].sort((a, b) => b.self - a.self).slice(0, 3).filter((s) => s.self > 0));
  let picked = $state<number | null>(null);

  const fmt = (v: number) => (analyzed ? (v >= 100 ? v.toFixed(0) : v.toFixed(2)) + ' ms' : v.toFixed(v >= 100 ? 0 : 1));
  const pct = (s: Step) => Math.round((s.self / sum) * 100);
  function title(n: PlanNode) {
    const on = n['Relation Name'] ? ` on ${n['Schema'] ? n['Schema'] + '.' : ''}${n['Relation Name']}${n['Alias'] && n['Alias'] !== n['Relation Name'] ? ' ' + n['Alias'] : ''}` : '';
    const idx = n['Index Name'] ? ` using ${n['Index Name']}` : '';
    const join = n['Join Type'] && n['Join Type'] !== 'Inner' ? ` (${n['Join Type']})` : '';
    const other = n['CTE Name'] ? ` on ${n['CTE Name']}` : n['Function Name'] ? ` on ${n['Function Name']}()` : '';
    return `${n['Node Type']}${join}${on}${idx}${other}`;
  }
  const DETAILS = ['Index Cond', 'Recheck Cond', 'Hash Cond', 'Merge Cond', 'Join Filter', 'Filter', 'Sort Key', 'Group Key', 'Strategy', 'Sort Method'];
  const details = (n: PlanNode) =>
    DETAILS.filter((k) => n[k] !== undefined).map((k) => `${k}: ${Array.isArray(n[k]) ? (n[k] as string[]).join(', ') : n[k]}`);
  /** How far the planner's row estimate is off, when it is off by 10× or more. */
  function misestimate(n: PlanNode) {
    if (!analyzed) return '';
    const est = Number(n['Plan Rows'] ?? 0), act = Number(n['Actual Rows'] ?? 0);
    const r = Math.max(est, 1) / Math.max(act, 1);
    return r >= 10 ? `estimated ${Math.round(r)}× too many rows` : r <= 0.1 ? `estimated ${Math.round(1 / r)}× too few rows` : '';
  }
  function pick(id: number) {
    picked = id;
    document.getElementById('plan-' + id)?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
  }
</script>

<div class="plan">
  <div class="sum">
    {#if analyzed}
      <span>Planning <b>{top['Planning Time']?.toFixed(2)} ms</b></span>
      <span>Execution <b>{top['Execution Time']?.toFixed(2)} ms</b></span>
      <span class="muted">The statement ran and was rolled back.</span>
    {:else}
      <span>Estimated cost <b>{Number(top.Plan['Total Cost']).toFixed(2)}</b></span>
      <span class="muted">Not run: shares are of the planner's cost estimate. Use Explain analyze for real times.</span>
    {/if}
  </div>
  {#if slowest.length}
    <div class="slowest">
      <span class="label">{analyzed ? 'Slowest steps' : 'Costliest steps'}</span>
      {#each slowest as s (s.id)}
        <button class="hot" onclick={() => pick(s.id)}><b>{pct(s)}%</b> {title(s.node)}</button>
      {/each}
    </div>
  {/if}
  <div class="tree">
    {#each steps as s (s.id)}
      {@const n = s.node}
      {@const miss = misestimate(n)}
      <div class="step" id="plan-{s.id}" class:picked={picked === s.id} style="--d: {s.depth}">
        <div class="bar" style="width: {pct(s)}%" class:heavy={pct(s) >= 30}></div>
        <div class="line">
          <span class="name">{s.depth ? '↳ ' : ''}{title(n)}</span>
          <span class="grow"></span>
          {#if analyzed}
            <span class="rows" title="Actual rows per loop · planner estimate">{Number(n['Actual Rows']).toLocaleString()} rows{Number(n['Actual Loops']) > 1 ? ` × ${n['Actual Loops']} loops` : ''}</span>
          {:else}
            <span class="rows">~{Number(n['Plan Rows']).toLocaleString()} rows</span>
          {/if}
          <span class="self" title="This step alone, without the steps under it">{fmt(s.self)} · {pct(s)}%</span>
        </div>
        {#if details(n).length || miss || n['Rows Removed by Filter']}
          <div class="det">
            {#each details(n) as d, i (i)}<code>{d}</code>{/each}
            {#if n['Rows Removed by Filter']}<span>{Number(n['Rows Removed by Filter']).toLocaleString()} rows removed by the filter</span>{/if}
            {#if miss}<span class="warn">{miss}</span>{/if}
          </div>
        {/if}
      </div>
    {/each}
  </div>
</div>

<style>
  .plan { flex: 1; min-height: 0; overflow: auto; padding: 8px 12px 14px; display: flex; flex-direction: column; gap: 8px; }
  .sum { display: flex; gap: 16px; flex-wrap: wrap; font-size: 12.5px; }
  .muted { color: var(--muted); }
  .slowest { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; font-size: 12px; }
  .label { font-weight: 600; color: var(--muted); margin-right: 2px; }
  .hot { border: 1px solid color-mix(in srgb, var(--danger) 35%, var(--border)); background: var(--surface); border-radius: 7px; padding: 3px 8px; font-size: 12px; color: var(--text); }
  .hot b { color: var(--danger); }
  .tree { display: grid; gap: 3px; }
  .step { position: relative; margin-left: calc(var(--d) * 18px); padding: 5px 9px; border: 1px solid var(--border); border-radius: 7px; background: var(--surface); overflow: hidden; }
  .step.picked { border-color: var(--accent); }
  .bar { position: absolute; inset: 0 auto 0 0; background: color-mix(in srgb, var(--accent) 10%, transparent); pointer-events: none; }
  .bar.heavy { background: color-mix(in srgb, var(--danger) 12%, transparent); }
  .line { position: relative; display: flex; align-items: baseline; gap: 12px; font-size: 12.5px; }
  .name { font-weight: 600; }
  .grow { flex: 1; }
  .rows { color: var(--muted); font-size: 12px; white-space: nowrap; }
  .self { font: 12px var(--mono); white-space: nowrap; min-width: 120px; text-align: right; }
  .det { position: relative; display: flex; flex-wrap: wrap; gap: 4px 12px; margin-top: 3px; font-size: 11.5px; color: var(--muted); }
  .det code { font: 11.5px var(--mono); }
  .warn { color: var(--danger); font-weight: 600; }
</style>
