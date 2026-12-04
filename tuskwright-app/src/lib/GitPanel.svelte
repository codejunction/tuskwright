<script lang="ts">
  // Source control for the project folder: changed files (open one to see its diff against the
  // last commit, or discard it), commit everything, switch or create branches, pull and push, and
  // the commit history.
  import { git, type Branches, type Commit, type GitStatus } from './api';
  import { toast, fail } from './toast.svelte';
  import Modal from './Modal.svelte';

  let {
    dir,
    stamp = 0,
    beforecommit,
    ondiff,
    oncommit,
    onchanged
  }: {
    dir: string;
    /** Bump to refresh (after saves, pulls, applied changes). */
    stamp?: number;
    beforecommit: () => Promise<void>;
    ondiff: (path: string, status: string) => void;
    oncommit: (c: Commit) => void;
    /** The project's files changed on disk (switch, pull, discard). */
    onchanged: () => void;
  } = $props();

  let status = $state<GitStatus | null>(null);
  let log = $state<Commit[]>([]);
  let branches = $state<Branches | null>(null);
  let newBranch = $state<string | null>(null);
  let discarding = $state<{ path: string; label: string } | null>(null);
  let message = $state('');
  let busy = $state('');

  async function refresh() {
    try {
      status = await git.status(dir);
      [log, branches] = status.repo ? await Promise.all([git.log(dir), git.branches(dir)]) : [[], null];
    } catch (e) {
      fail(e);
    }
  }
  $effect(() => {
    void stamp;
    refresh();
  });

  /** `files`: the project's files may have changed. */
  async function act(name: string, f: () => Promise<string>, done: string, files = false) {
    busy = name;
    try {
      const out = await f();
      toast(out.trim().split('\n').pop() || done);
      if (files) onchanged();
      await refresh();
      return true;
    } catch (e) {
      fail(e);
      return false;
    } finally {
      busy = '';
    }
  }

  async function commit() {
    await beforecommit();
    if (await act('commit', () => git.commit(dir, message.trim()), 'Committed')) message = '';
  }

  async function pickBranch(e: Event) {
    const sel = e.currentTarget as HTMLSelectElement;
    const name = sel.value;
    sel.value = branches?.current ?? '';
    if (name === '+new') newBranch = '';
    else if (name && name !== branches?.current) await act('switch', () => git.switch(dir, name), `Switched to ${name}`, true);
  }

  async function createBranch() {
    const name = newBranch?.trim();
    if (!name) return;
    if (await act('switch', () => git.newBranch(dir, name), `Switched to a new branch ${name}`)) newBranch = null;
  }

  async function discard() {
    if (!discarding) return;
    const path = discarding.path;
    discarding = null;
    await act('discard', () => git.discard(dir, path), 'Discarded', true);
  }

  const label: Record<string, string> = { M: 'Modified', A: 'Added', D: 'Deleted', R: 'Renamed', '?': 'Untracked' };
  const when = (d: string) => new Date(d).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
</script>

<div class="git">
  {#if !status}
    <p class="hint"><span class="spinner"></span> Reading git status…</p>
  {:else if !status.repo}
    <div class="empty">
      <p>This project is not in a git repository. Keep its history, review changes before you publish, and share it.</p>
      <button class="btn primary" disabled={!!busy} onclick={() => act('init', () => git.init(dir), 'Repository created')}>Initialize repository</button>
    </div>
  {:else}
    <div class="branch">
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 3v12M18 9a9 9 0 0 1-9 9M21 6a3 3 0 1 1-6 0a3 3 0 1 1 6 0M9 18a3 3 0 1 1-6 0a3 3 0 1 1 6 0" /></svg>
      {#if branches && (branches.local.length || branches.remote.length)}
        <select class="branch-pick" value={branches.current} onchange={pickBranch} disabled={!!busy} aria-label="Branch" title="Switch branch">
          {#if !branches.current}<option value="">{status.branch || 'detached'}</option>{/if}
          {#each branches.local as b (b)}<option value={b}>{b}</option>{/each}
          {#if branches.remote.length}
            <optgroup label="Remote">{#each branches.remote as b (b)}<option value={b}>{b}</option>{/each}</optgroup>
          {/if}
          <option value="+new">+ New branch…</option>
        </select>
      {:else}
        <strong>{status.branch || 'no branch'}</strong>
        <button class="btn ghost small" onclick={() => (newBranch = '')} title="Create a branch">+ Branch</button>
      {/if}
      {#if status.sync}<em>{status.sync}</em>{/if}
      <div class="grow"></div>
      <button class="btn ghost small" disabled={!!busy} onclick={() => act('pull', () => git.pull(dir), 'Up to date', true)} title="git pull --ff-only">{busy === 'pull' ? '…' : 'Pull'}</button>
      <button class="btn ghost small" disabled={!!busy} onclick={() => act('push', () => git.push(dir), 'Pushed')} title="git push">{busy === 'push' ? '…' : 'Push'}</button>
      <button class="btn ghost small" onclick={refresh} title="Refresh" aria-label="Refresh">↻</button>
    </div>
    {#if newBranch !== null}
      <div class="new-branch">
        <!-- svelte-ignore a11y_autofocus -->
        <input
          bind:value={newBranch}
          placeholder="New branch name"
          spellcheck="false"
          autofocus
          onkeydown={(e) => (e.key === 'Enter' ? createBranch() : e.key === 'Escape' && (newBranch = null))}
        />
        <button class="btn primary small" disabled={!newBranch.trim() || !!busy} onclick={createBranch}>Create</button>
        <button class="btn ghost small" onclick={() => (newBranch = null)}>Cancel</button>
      </div>
    {/if}
    <div class="commit">
      <textarea
        bind:value={message}
        placeholder="Commit message (Ctrl+Enter)"
        rows="2"
        onkeydown={(e) => (e.ctrlKey || e.metaKey) && e.key === 'Enter' && message.trim() && commit()}
      ></textarea>
      <button class="btn primary" disabled={!message.trim() || !status.changes.length || !!busy} onclick={commit}>
        {busy === 'commit' ? 'Committing…' : `Commit ${status.changes.length || ''}`}
      </button>
    </div>
    <div class="section-head">
      <span>Changes</span><em>{status.changes.length}</em>
      <div class="grow"></div>
      {#if status.changes.length}
        <button class="btn ghost tiny" disabled={!!busy} onclick={() => (discarding = { path: '', label: `all ${status?.changes.length} changes in the project` })} title="Discard every change since the last commit">Discard all</button>
      {/if}
    </div>
    <div class="list">
      {#each status.changes as c (c.path)}
        <div class="row change">
          <button class="open" onclick={() => ondiff(c.path, c.status)} title="{label[c.status]}: {c.path}">
            <span class="name">{c.path.split('/').pop()}</span>
            <span class="dir">{c.path.split('/').slice(0, -1).join('/')}</span>
          </button>
          <button class="undo" disabled={!!busy} onclick={() => (discarding = { path: c.path, label: c.path })} title="Discard changes" aria-label="Discard changes to {c.path}">
            <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3.5 6.5h6a3.5 3.5 0 0 1 0 7H6M3.5 6.5 6.5 3.5M3.5 6.5l3 3" /></svg>
          </button>
          <b class="st st-{c.status === '?' ? 'u' : c.status}">{c.status === '?' ? 'U' : c.status}</b>
        </div>
      {:else}
        <p class="hint">No changes since the last commit.</p>
      {/each}
    </div>
    <div class="section-head"><span>History</span><em>{log.length}</em></div>
    <div class="list log">
      {#each log as c (c.hash)}
        <button class="row commit-row" onclick={() => oncommit(c)} title={c.hash}>
          <span class="name">{c.subject}</span>
          <span class="dir">{c.author} · {when(c.date)}</span>
        </button>
      {:else}
        <p class="hint">No commits yet.</p>
      {/each}
    </div>
  {/if}
</div>

{#if discarding}
  <Modal title="Discard changes?" onclose={() => (discarding = null)}>
    <p>Discard {discarding.label}? Edited files go back to the last commit and new files are deleted. This cannot be undone.</p>
    {#snippet foot()}
      <button class="btn" onclick={() => (discarding = null)}>Cancel</button>
      <button class="btn primary danger-fill" onclick={discard}>Discard</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .git { display: flex; flex-direction: column; flex: 1; min-height: 0; }
  .hint { margin: 0; padding: 8px 12px; font-size: 12px; color: var(--faint); }
  .empty { padding: 16px 12px; display: grid; gap: 10px; justify-items: start; color: var(--muted); font-size: 12.5px; }
  .empty p { margin: 0; }
  .branch { display: flex; align-items: center; gap: 6px; padding: 10px 8px 6px 12px; font-size: 12.5px; }
  .branch svg { width: 15px; height: 15px; fill: none; stroke: var(--accent); stroke-width: 1.8; stroke-linecap: round; flex: none; }
  .branch-pick { min-width: 0; max-width: 150px; height: 26px; padding: 0 4px; border: 1px solid transparent; border-radius: 6px; background: transparent; color: var(--text); font-family: inherit; font-size: 12.5px; font-weight: 600; outline: 0; }
  .branch-pick:hover, .branch-pick:focus { border-color: var(--border); background: var(--bg); }
  .branch-pick option, .branch-pick optgroup { background: var(--surface); font-weight: 400; }
  .new-branch { display: flex; gap: 6px; padding: 0 10px 6px; }
  .new-branch input { flex: 1; min-width: 0; height: 26px; padding: 0 8px; border: 1px solid var(--accent); border-radius: 6px; background: var(--bg); color: var(--text); font: 12.5px var(--mono); outline: 0; }
  .tiny { height: 20px; padding: 0 6px; font-size: 11px; text-transform: none; letter-spacing: 0; font-weight: 500; }
  .change { padding: 0 8px 0 0; }
  .change .open { display: flex; align-items: center; gap: 6px; flex: 1; min-width: 0; height: 100%; padding: 0 0 0 12px; border: 0; background: none; text-align: left; font-size: 12.5px; }
  .undo { width: 22px; height: 22px; display: grid; place-items: center; border: 0; border-radius: 4px; background: none; color: var(--muted); visibility: hidden; }
  .change:hover .undo, .undo:focus-visible { visibility: visible; }
  .undo:hover { background: var(--hover); color: var(--text); }
  .undo svg { width: 14px; height: 14px; fill: none; stroke: currentColor; stroke-width: 1.5; stroke-linecap: round; stroke-linejoin: round; }
  .danger-fill { background: var(--danger) !important; border-color: var(--danger) !important; color: #fff !important; }
  .branch em { font-style: normal; font-size: 11px; color: var(--muted); }
  .grow { flex: 1; }
  .small { height: 24px; padding: 0 8px; font-size: 12px; }
  .commit { display: grid; gap: 6px; padding: 4px 10px 8px; }
  textarea { resize: vertical; min-height: 44px; padding: 6px 8px; border: 1px solid var(--border); border-radius: 7px; background: var(--bg); color: var(--text); font: 12.5px var(--sans, inherit); outline: 0; }
  textarea:focus { border-color: var(--accent); }
  .section-head { display: flex; align-items: center; gap: 8px; padding: 8px 12px 4px; font-size: 11px; font-weight: 600; letter-spacing: 0.06em; text-transform: uppercase; color: var(--muted); }
  .section-head em { font-style: normal; color: var(--faint); }
  .list { overflow: auto; min-height: 0; flex: 0 1 auto; max-height: 40%; }
  .list.log { flex: 1; max-height: none; }
  .row { display: flex; align-items: center; gap: 6px; width: 100%; height: 26px; padding: 0 10px 0 12px; border: 0; background: none; text-align: left; font-size: 12.5px; }
  .row:hover { background: var(--hover); }
  .name { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex: none; max-width: 65%; }
  .dir { flex: 1; min-width: 0; font-size: 11px; color: var(--faint); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .commit-row { display: grid; height: auto; padding: 5px 12px; gap: 1px; }
  .commit-row .name { max-width: 100%; }
  .st { font: 600 11px var(--mono); width: 14px; text-align: center; }
  .st-M, .st-R { color: var(--changed, #d97706); }
  .st-A, .st-u { color: var(--added); }
  .st-D { color: var(--danger); }
</style>
