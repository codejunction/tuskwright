<script lang="ts">
  import { api, project, isDesktop, pick } from './api';
  import { load, store, baseName, isUrl } from './prefs';
  import { toast, fail, errText } from './toast.svelte';
  import Modal from './Modal.svelte';
  import PgToolsHint from './PgToolsHint.svelte';
  import SourceField from './SourceField.svelte';
  import EnvEditor from './EnvEditor.svelte';
  import { defaultEnvs, saveEnvs, envProblem, type Env } from './envs';

  let { onopen, oncompare }: { onopen: (dir: string) => void; oncompare: () => void } = $props();

  let recent = $state(load<string[]>('tw.projects', []));
  let path = $state('');

  async function open(dir: string) {
    dir = dir.trim();
    if (!dir) return;
    try {
      if (!(await project.isProject(dir))) {
        toast(`${dir} is not a project. Create one there with New project.`, 'error');
        return;
      }
      onopen(dir);
    } catch (e) {
      fail(e);
    }
  }

  async function browse() {
    const d = await pick('project');
    if (d) open(d);
  }

  function forget(dir: string) {
    recent = recent.filter((r) => r !== dir);
    store('tw.projects', recent);
  }

  // ---------------------------------------------------------------- new project
  let creating = $state(false);
  let createError = $state('');
  let from = $state<'database' | 'empty'>('database');
  let source = $state('');
  let dir = $state('');
  let busy = $state(false);
  const sources = load<string[]>('tw.recent', []);
  /** The project's environments, in promotion order (ADR-022). */
  let envs = $state<Env[]>(defaultEnvs());
  const envError = $derived(envProblem(envs));

  function newProject(start: 'database' | 'empty') {
    from = start;
    source = sources.find(isUrl) ?? '';
    dir = '';
    envs = defaultEnvs();
    creating = true;
  }

  async function browseDir() {
    const d = await pick('project');
    if (d) dir = d;
  }

  async function create() {
    busy = true;
    createError = '';
    try {
      if (from === 'empty') {
        await project.create(dir.trim());
        toast('Empty project created');
      } else {
        const r = await api.exportProject(source.trim(), dir.trim());
        toast(`Project created with ${r.files} files`);
      }
      // The first environment is the database the project came from, unless set.
      if (from === 'database' && envs[0] && !envs[0].url.trim()) envs[0].url = source.trim();
      await saveEnvs(dir.trim(), envs);
      creating = false;
      onopen(dir.trim());
    } catch (e) {
      if (errText(e).includes('needs pg_dump')) createError = errText(e);
      else fail(e);
    } finally {
      busy = false;
    }
  }
</script>

<div class="home">
  <section class="hero">
    <h1>Your database, as a project</h1>
    <p>
      Keep every table, view and function as a SQL file you can review and version. Build it, compare it with a
      database, publish the changes, and pull changes made in the database back into the project.
    </p>
    <div class="actions">
      <button class="card-btn primary" onclick={() => newProject('database')}>
        <svg viewBox="0 0 24 24"><ellipse cx="12" cy="5.5" rx="7.5" ry="2.8" /><path d="M4.5 5.5v13c0 1.5 3.4 2.8 7.5 2.8M19.5 5.5V11M4.5 12c0 1.5 3.4 2.8 7.5 2.8M17 15v6M14 18h6" /></svg>
        <strong>New project from database</strong>
        <span>Import an existing schema</span>
      </button>
      <button class="card-btn" onclick={() => newProject('empty')}>
        <svg viewBox="0 0 24 24"><path d="M3 6.5h7l2 2.5h9v10.5H3z M12 12v5M9.5 14.5h5" /></svg>
        <strong>New empty project</strong>
        <span>Start from scratch</span>
      </button>
      <button class="card-btn" onclick={() => (isDesktop ? browse() : document.getElementById('open-path')?.focus())}>
        <svg viewBox="0 0 24 24"><path d="M3 6.5h7l2 2.5h9v10.5H3z" /></svg>
        <strong>Open project</strong>
        <span>pgCodeKeeper projects open as they are</span>
      </button>
    </div>
    <form class="open-row" onsubmit={(e) => { e.preventDefault(); open(path); }}>
      <input id="open-path" bind:value={path} placeholder="Project folder path" spellcheck="false" aria-label="Project folder path" />
      <button class="btn" disabled={!path.trim()}>Open</button>
    </form>
  </section>

  <section class="recent">
    <h2>Recent projects</h2>
    {#if recent.length}
      <ul>
        {#each recent as r (r)}
          <li>
            <button class="proj" title={r} onclick={() => open(r)}>
              <strong>{baseName(r)}</strong>
              <span>{r}</span>
            </button>
            <button class="btn ghost icon" title="Remove from list" aria-label="Remove {baseName(r)} from list" onclick={() => forget(r)}>×</button>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="muted">Projects you open appear here.</p>
    {/if}
    <div class="side-tool">
      <span>Two databases or dumps, no project?</span>
      <button class="link" onclick={oncompare}>Compare schemas →</button>
    </div>
  </section>
</div>

{#if creating}
  <Modal title="New project" wide onclose={() => (creating = false)}>
    <div class="seg" role="radiogroup" aria-label="Start from">
      <button class:on={from === 'database'} onclick={() => (from = 'database')}>From a database</button>
      <button class:on={from === 'empty'} onclick={() => (from = 'empty')}>Empty</button>
    </div>
    {#if from === 'database'}
      <p>Reads the schema and writes every object as its own SQL file. A dump or another project works as the source too.</p>
      <SourceField label="Database" hint="postgres://user@host/db" bind:value={source} recent={sources} />
      {#if createError}<PgToolsHint error={createError} onready={create} />{/if}
    {/if}
    <label class="plain">
      <span>Project folder (new or empty)</span>
      <div class="row-input">
        <input bind:value={dir} placeholder={isDesktop ? 'Choose a folder' : 'Folder path on the server'} spellcheck="false" />
        {#if isDesktop}<button class="btn" type="button" onclick={browseDir}>Browse…</button>{/if}
      </div>
    </label>
    <div class="plain">
      <span>Environments</span>
      <EnvEditor bind:envs />
      {#if from === 'database'}<p class="hint">The first one is the database above unless you give it a connection.</p>{/if}
    </div>
    {#snippet foot()}
      {#if envError}<span class="err">{envError}</span>{/if}
      <button class="btn" onclick={() => (creating = false)}>Cancel</button>
      <button class="btn primary" disabled={busy || !!envError || !dir.trim() || (from === 'database' && !source.trim())} onclick={create}>
        {busy ? 'Creating…' : 'Create project'}
      </button>
    {/snippet}
  </Modal>
{/if}

<style>
  .home { flex: 1; overflow: auto; display: grid; grid-template-columns: minmax(0, 1.5fr) minmax(280px, 1fr); gap: 32px; padding: 48px clamp(16px, 5vw, 64px); align-content: start; }
  @media (max-width: 860px) { .home { grid-template-columns: 1fr; } }
  h1 { margin: 0 0 10px; font-size: 28px; letter-spacing: -0.02em; }
  .hero p { margin: 0 0 24px; color: var(--muted); font-size: 14.5px; max-width: 620px; }
  .actions { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 12px; }
  .card-btn {
    display: grid; gap: 4px; justify-items: start; text-align: left; padding: 16px; border-radius: 12px;
    background: var(--surface); border: 1px solid var(--border); transition: border-color 0.12s, transform 0.12s;
  }
  .card-btn:hover { border-color: var(--accent); }
  .card-btn svg { width: 26px; height: 26px; fill: none; stroke: var(--accent); stroke-width: 1.5; margin-bottom: 8px; }
  .card-btn strong { font-size: 14px; }
  .card-btn span { font-size: 12px; color: var(--muted); }
  .card-btn.primary { background: var(--accent-soft); border-color: color-mix(in srgb, var(--accent) 40%, var(--border)); }
  .open-row { display: flex; gap: 8px; margin-top: 16px; }
  .open-row input, .plain input {
    flex: 1; min-width: 0; height: 34px; padding: 0 10px; border: 1px solid var(--border); border-radius: 8px;
    background: var(--surface); font: 12px var(--mono); outline: 0;
  }
  .open-row input:focus, .plain input:focus { border-color: var(--accent); }
  .recent h2 { font-size: 12px; letter-spacing: 0.06em; text-transform: uppercase; color: var(--muted); margin: 6px 0 10px; }
  .recent ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 4px; }
  .recent li { display: flex; align-items: center; gap: 4px; }
  .proj { flex: 1; min-width: 0; display: grid; text-align: left; padding: 8px 10px; border: 0; border-radius: 8px; background: transparent; }
  .proj:hover { background: var(--hover); }
  .proj strong { font-size: 13.5px; }
  .proj span { font: 11.5px var(--mono); color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .muted { color: var(--muted); }
  .side-tool { margin-top: 24px; padding-top: 16px; border-top: 1px solid var(--border); display: flex; gap: 8px; align-items: center; font-size: 12.5px; color: var(--muted); flex-wrap: wrap; }
  .link { border: 0; background: none; color: var(--accent); padding: 0; font-weight: 600; }
  .seg { display: inline-flex; border: 1px solid var(--border); border-radius: 8px; overflow: hidden; justify-self: start; }
  .seg button { border: 0; background: none; padding: 6px 14px; color: var(--muted); }
  .seg button.on { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
  .plain { display: grid; gap: 4px; }
  .plain span { font-size: 11px; font-weight: 600; letter-spacing: 0.06em; text-transform: uppercase; color: var(--muted); }
  .row-input { display: flex; gap: 6px; }
  .hint { font-size: 12px; }
  .err { color: var(--danger); font-size: 12.5px; margin-right: auto; align-self: center; }
</style>
