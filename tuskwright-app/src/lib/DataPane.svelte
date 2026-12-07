<script lang="ts">
  // Data migration with the schema (ADR-020): copy the rows of a source database into the
  // publish target. Plans batches per table, saves the plan as a bash script, or runs it here
  // with parallel workers and shows the progress. The run itself is a background job
  // (job.svelte.ts): leaving the tab does not stop or lose it.
  import { SvelteSet } from 'svelte/reactivity';
  import { untrack } from 'svelte';
  import { api, data, saveText, type DataOptions, type DataPlan } from './api';
  import { jobs, migrating, startJob, stopJob, dismissJob, type JobMeta } from './job.svelte';
  import { load, store, mask, isUrl } from './prefs';
  import { toast, fail, errText } from './toast.svelte';
  import Modal from './Modal.svelte';
  import Select from './Select.svelte';

  let {
    target,
    sources,
    sql,
    dangers,
    source = $bindable(''),
    asIs = false,
    meta,
    ondone
  }: {
    target: string;
    sources: { name: string; url: string }[];
    /** The schema script, made with `data: true`. */
    sql: string;
    dangers: string[];
    /** The database the rows come from; empty: no data copy. */
    source?: string;
    /** Data only: into the target's tables as they are. */
    asIs?: boolean;
    /** Where the run records its deployment. */
    meta: Omit<JobMeta, 'sql'>;
    /** A run into this target ended while the pane was open. */
    ondone?: () => void;
  } = $props();

  /** The background run into this target, if any. */
  const mine = $derived(jobs.job?.target === target ? jobs.job : null);
  const attached = untrack(() => mine);

  type Knobs = Omit<DataOptions, 'tables'>;
  let knobs = $state<Knobs>({
    workers: 4,
    batchRows: 50000,
    truncate: false,
    skipTriggers: false,
    ...load('tw.dataOptions', {}),
    ...(attached ? attached.plan.options : {})
  });
  $effect(() => store('tw.dataOptions', { workers: knobs.workers, batchRows: knobs.batchRows }));

  // The starting values only: later the fields drive `source`.
  const start = untrack(() => sources.find((s) => s.url === source)?.url ?? (source ? 'other' : ''));
  let choice = $state(start);
  let other = $state(untrack(() => (start === 'other' ? source : '')));
  $effect(() => {
    source = choice === 'other' ? (isUrl(other) ? other.trim() : '') : choice;
  });

  let plan = $state<DataPlan | null>(untrack(() => (attached ? $state.snapshot(attached.plan) as DataPlan : null)));
  let planning = $state(false);
  let planError = $state('');
  const key = (t: { schema: string; name: string }) => `${t.schema}.${t.name}`;
  const picked = new SvelteSet<string>(untrack(() => plan?.tables.map(key) ?? []));

  async function makePlan() {
    if (!source) return;
    planning = true;
    planError = '';
    try {
      const p = await api.dataPlan(source, { tables: [], ...$state.snapshot(knobs), asIs });
      plan = p;
      picked.clear();
      for (const t of p.tables) picked.add(key(t));
    } catch (e) {
      planError = errText(e);
      plan = null;
    } finally {
      planning = false;
    }
  }
  $effect(() => {
    const s = source;
    untrack(() => {
      if (attached && s === attached.source && plan) return; // showing the running job
      return s ? makePlan() : (plan = null);
    });
  });

  const stale = $derived(
    !!plan && (plan.options.truncate !== knobs.truncate || plan.options.skipTriggers !== knobs.skipTriggers || plan.options.batchRows !== knobs.batchRows)
  );
  /** The plan as it runs: the picked tables and the current worker count. */
  const chosen = $derived.by((): DataPlan | null => {
    if (!plan) return null;
    const p = $state.snapshot(plan) as DataPlan;
    return { ...p, options: { ...p.options, workers: knobs.workers }, tables: p.tables.filter((t) => picked.has(key(t))) };
  });
  const totals = $derived({
    rows: chosen?.tables.reduce((n, t) => n + Math.max(t.rows, 0), 0) ?? 0,
    /** Some table has no statistics in the source. */
    unknown: !!chosen?.tables.some((t) => t.rows < 0),
    batches: chosen?.tables.reduce((n, t) => n + t.batches.length, 0) ?? 0,
    levels: chosen ? new Set(chosen.tables.map((t) => t.level)).size : 0
  });
  const allDangers = $derived([...dangers, ...(knobs.truncate ? ['TRUNCATE'] : [])]);
  const fmt = (n: number) => (n < 0 ? '—' : n.toLocaleString());
  const rowsText = $derived(totals.unknown && !totals.rows ? 'unknown' : `~${fmt(totals.rows)}${totals.unknown ? '+' : ''}`);

  async function saveScript() {
    if (!chosen) return;
    try {
      if (await saveText('migrate.sh', await data.script(chosen, sql))) toast('Script saved');
    } catch (e) {
      fail(e);
    }
  }

  // ------------------------------------------------------------------ the run
  let confirming = $state(false);
  let acknowledged = $state(false);
  const progress = $derived(mine?.progress ?? null);
  const runId = $derived(mine?.id ?? '');
  const stopping = $derived(!!mine?.stopping);
  /** Another target's migration is running: this one waits. */
  const elsewhere = $derived(migrating() && !mine);

  // Refresh the comparison when a run into this target ends while the pane is open.
  let seen = untrack(() => jobs.ended);
  $effect(() => {
    if (jobs.ended !== seen && mine) untrack(() => ondone?.());
    seen = jobs.ended;
  });

  async function run() {
    if (!chosen) return;
    confirming = false;
    try {
      await startJob(source, target, chosen, { ...meta, sql });
    } catch (e) {
      fail(e);
    }
  }

  const stop = stopJob;

  const phases = [
    ['schema', 'Schema'],
    ['data', 'Data'],
    ['post-data', 'Indexes, foreign keys, triggers'],
    ['finish', 'Sequences, statistics']
  ] as const;
  const phaseIndex = (p: string) => (p === 'done' ? phases.length : phases.findIndex(([k]) => k === p));
  const running = $derived(!!runId && !progress?.finished);
</script>

<div class="data">
  <div class="source">
    <label class="field">
      <span>Copy rows from</span>
      <Select
        bind:value={choice}
        disabled={running}
        label="Data source"
        options={[{ value: '', label: 'No data copy (schema only)' }, ...sources.map((s) => ({ value: s.url, label: s.name })), { value: 'other', label: 'Another database…' }]}
      />
    </label>
    {#if choice === 'other'}
      <input class="url" placeholder="postgres://user@host/db" bind:value={other} disabled={running} aria-label="Source database URL" />
    {/if}
    <span class="arrow" aria-hidden="true">→</span>
    <span class="tgt" title="The publish target">{mask(target)}</span>
  </div>

  {#if !source}
    <div class="intro">
      <strong>Migrate data along with the schema</strong>
      <p>
        Pick a database to copy rows from. Tuskwright deploys the schema first, copies every table in batches on
        parallel connections from one consistent snapshot, then creates the new indexes, foreign keys and triggers,
        and sets sequences.
      </p>
    </div>
  {:else}
    <div class="knobs">
      <label>Workers <input type="number" min="1" max="32" bind:value={knobs.workers} disabled={running} /></label>
      <label>Rows per batch <input type="number" min="100" step="1000" bind:value={knobs.batchRows} disabled={running} /></label>
      <label class="check"><input type="checkbox" bind:checked={knobs.truncate} disabled={running} /> Empty the target tables first</label>
      <label class="check" title="session_replication_role = replica: needs a superuser or that privilege">
        <input type="checkbox" bind:checked={knobs.skipTriggers} disabled={running} /> Skip triggers and foreign key checks
      </label>
      <div class="grow"></div>
      <button class="btn ghost" onclick={makePlan} disabled={planning || running}>
        {#if planning}<span class="spinner"></span>{/if} {stale ? 'Plan again' : 'Refresh plan'}
      </button>
      <button class="btn" onclick={saveScript} disabled={!chosen?.tables.length || stale || running}>Save script…</button>
      <button
        class="btn primary"
        onclick={() => { acknowledged = false; confirming = true; }}
        disabled={!chosen?.tables.length || stale || running || elsewhere}>Run migration…</button
      >
    </div>

    {#if planError}
      <div class="banner" role="alert"><strong>Could not plan.</strong><span>{planError}</span></div>
    {:else if planning && !plan}
      <div class="placeholder"><span class="spinner big"></span> Reading both databases…</div>
    {:else if plan}
      <div class="summary">
        <span><b>{chosen?.tables.length}</b> of {plan.tables.length} tables</span>
        <span title="From the source's statistics"><b>{rowsText}</b> rows</span>
        <span><b>{totals.batches}</b> batches</span>
        <span><b>{totals.levels}</b> level{totals.levels === 1 ? '' : 's'}</span>
        <span><b>{knobs.workers}</b> worker{knobs.workers === 1 ? '' : 's'}</span>
        {#if stale}<span class="stale">Options changed: plan again</span>{/if}
      </div>
      {#each plan.warnings as w (w)}<div class="warn">{w}</div>{/each}

      {#if progress || runId}
        <ol class="phases">
          {#each phases as [k, label], i (k)}
            {@const at = phaseIndex(progress?.phase ?? 'schema')}
            <li class:done={i < at} class:now={i === at && !progress?.finished} class:failed={i === at && !!progress?.error}>{label}</li>
          {/each}
          <div class="grow"></div>
          {#if running}
            <button class="btn" onclick={stop} disabled={stopping}>{stopping ? 'Stopping…' : 'Stop'}</button>
          {:else}
            <button class="btn ghost" onclick={() => { dismissJob(); makePlan(); }}>Back to the plan</button>
          {/if}
        </ol>
        {#if progress?.error}
          <div class="banner" role="alert"><strong>The migration stopped.</strong><span>{progress.error}</span></div>
        {/if}
      {/if}

      <div class="list" role="table" aria-label="Tables to copy">
        <div class="head" role="row">
          <span></span><span>Level</span><span>Table</span><span class="num">Rows</span><span class="num">Batches</span><span>Notes</span>
        </div>
        {#each plan.tables as t (key(t))}
          {@const pr = progress?.tables.find((x) => x.table === key(t))}
          <div class="row" role="row" class:off={!picked.has(key(t))}>
            <input
              type="checkbox"
              checked={picked.has(key(t))}
              disabled={running || !!runId}
              aria-label="Copy {key(t)}"
              onchange={() => (picked.has(key(t)) ? picked.delete(key(t)) : picked.add(key(t)))}
            />
            <span class="lvl">{t.level + 1}</span>
            <span class="name" title="{t.columns.length} columns: {t.columns.join(', ')}">{key(t)}</span>
            <span class="num">{pr ? pr.rows.toLocaleString() : fmt(t.rows)}</span>
            <span class="num">
              {#if pr}
                <span class="bar" style:--p="{pr.batches ? (pr.done / pr.batches) * 100 : 0}%"></span>{pr.done}/{pr.batches}
              {:else}{t.batches.length}{/if}
            </span>
            <span class="notes">
              {#if t.targetRows && !knobs.truncate}<span class="tag">has rows</span>{/if}
              {#each t.notes as n (n)}<span class="note">{n}</span>{/each}
            </span>
          </div>
        {/each}
        {#if !plan.tables.length}<div class="placeholder">No table is in both the source and the target schema.</div>{/if}
      </div>
      {#if plan.skipped.length}
        <details class="skipped">
          <summary>{plan.skipped.length} source table{plan.skipped.length === 1 ? '' : 's'} not copied</summary>
          <ul>{#each plan.skipped as s (s)}<li>{s}</li>{/each}</ul>
        </details>
      {/if}
    {/if}
  {/if}
</div>

{#if confirming && chosen}
  <Modal title="Run the migration?" onclose={() => (confirming = false)}>
    <p>
      Into <code>{mask(target)}</code> from <code>{mask(source)}</code>: {sql.trim() ? 'the schema script, then ' : 'no schema change; '}
      {chosen.tables.length} table{chosen.tables.length === 1 ? '' : 's'} ({rowsText} rows) in {totals.batches}
      batches on {knobs.workers} worker{knobs.workers === 1 ? '' : 's'}, then {sql.trim() ? 'indexes, foreign keys, triggers and ' : ''}sequences.
    </p>
    <p>Each batch commits on its own: if the run stops, the rows copied so far stay in the target.</p>
    {#if allDangers.length}
      <div class="dangers">
        <span>It can lose data:</span>
        {#each allDangers as d (d)}<span class="tag">{d.replace('_', ' ')}</span>{/each}
      </div>
      <label class="ack"><input type="checkbox" bind:checked={acknowledged} /> I understand and want to run it anyway</label>
    {/if}
    {#snippet foot()}
      <button class="btn" onclick={() => (confirming = false)}>Cancel</button>
      <button class="btn primary" class:danger-fill={allDangers.length} disabled={allDangers.length > 0 && !acknowledged} onclick={run}>Run</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .data { display: flex; flex-direction: column; gap: 10px; flex: 1; min-height: 0; }
  .source, .knobs, .summary, .phases { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .field { display: flex; align-items: center; gap: 8px; font-weight: 600; }
  .field :global(.trigger) { --h: 30px; font-weight: 400; }
  .url, .knobs input[type='number'] {
    height: 30px; padding: 0 8px; border: 1px solid var(--border); border-radius: 7px; background: var(--surface); color: var(--text);
  }
  .url { width: 320px; font: 12px var(--mono); }
  .knobs input[type='number'] { width: 86px; margin-left: 6px; }
  .knobs label { font-size: 12.5px; color: var(--muted); display: inline-flex; align-items: center; }
  .check { gap: 6px; }
  .check input { accent-color: var(--accent); }
  .arrow { color: var(--faint); }
  .tgt { font: 12px var(--mono); color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 360px; }
  .grow { flex: 1; }
  .intro { padding: 18px; border: 1px dashed var(--border-strong); border-radius: 10px; display: grid; gap: 6px; max-width: 720px; }
  .intro p { margin: 0; color: var(--muted); line-height: 1.5; }
  .summary { font-size: 12.5px; color: var(--muted); gap: 16px; }
  .summary b { color: var(--text); font-variant-numeric: tabular-nums; }
  .stale { color: var(--changed); font-weight: 600; }
  .warn { padding: 7px 10px; border-radius: 8px; background: var(--changed-soft); color: var(--text); font-size: 12.5px; }
  .banner { display: grid; gap: 6px; padding: 10px 12px; border-radius: 10px; background: var(--danger-soft); color: var(--danger); }
  .banner span { color: var(--text); font: 12px var(--mono); white-space: pre-wrap; }
  .phases { list-style: none; margin: 0; padding: 0; gap: 6px; counter-reset: ph; }
  .phases li { counter-increment: ph; font-size: 12px; padding: 4px 10px; border-radius: 12px; border: 1px solid var(--border); color: var(--muted); }
  .phases li::before { content: counter(ph) '  '; font-weight: 700; }
  .phases li.done { background: var(--added-soft); border-color: transparent; color: var(--added); }
  .phases li.now { background: var(--accent-soft); border-color: var(--accent); color: var(--accent-strong); font-weight: 600; }
  .phases li.failed { background: var(--danger-soft); border-color: var(--danger); color: var(--danger); }
  .list { flex: 1; min-height: 0; overflow: auto; background: var(--surface); border: 1px solid var(--border); border-radius: 10px; }
  .head, .row { display: grid; grid-template-columns: 28px 48px minmax(160px, 1.2fr) 100px 110px 2fr; align-items: center; gap: 8px; padding: 0 12px; }
  .head { position: sticky; top: 0; height: 30px; background: var(--surface); border-bottom: 1px solid var(--border); font-size: 11px; color: var(--muted); text-transform: uppercase; letter-spacing: 0.04em; }
  .row { min-height: 32px; border-bottom: 1px solid var(--border); font-size: 12.5px; }
  .row:last-child { border-bottom: 0; }
  .row.off { opacity: 0.5; }
  .row input { accent-color: var(--accent); margin: 0; }
  .lvl { color: var(--muted); font-variant-numeric: tabular-nums; }
  .name { font-family: var(--mono); font-size: 12px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .num { text-align: right; font-variant-numeric: tabular-nums; display: flex; align-items: center; justify-content: flex-end; gap: 6px; }
  .bar { width: 48px; height: 5px; border-radius: 3px; background: linear-gradient(90deg, var(--accent) var(--p), var(--hover) var(--p)); }
  .head span:last-child, .notes { padding-left: 12px; }
  .notes { display: flex; flex-wrap: wrap; gap: 4px 8px; padding: 6px 0; color: var(--muted); font-size: 11.5px; }
  .tag { font: 600 10.5px var(--mono); padding: 1px 6px; border-radius: 4px; background: var(--changed-soft); color: var(--changed); }
  .skipped { font-size: 12px; color: var(--muted); }
  .skipped ul { margin: 6px 0 0; padding-left: 18px; font-family: var(--mono); }
  .placeholder { display: flex; gap: 10px; align-items: center; justify-content: center; padding: 24px; color: var(--muted); }
  .dangers { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; padding: 8px 12px; border-radius: 8px; background: var(--danger-soft); color: var(--danger); font-weight: 600; }
  .dangers .tag { background: color-mix(in srgb, var(--danger) 14%, transparent); color: var(--danger); }
  .ack { display: flex; gap: 8px; align-items: center; font-size: 13px; }
  .ack input { accent-color: var(--danger); }
  code { font: 12px var(--mono); color: var(--text); }
  .danger-fill { background: var(--danger) !important; border-color: var(--danger) !important; color: #fff !important; }
</style>
