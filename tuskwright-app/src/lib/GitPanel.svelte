<script lang="ts">
  // Source control for the project folder: changed files (open one to see its diff against the
  // last commit), commit everything, pull and push, and the commit history.
  import { git, type Commit, type GitStatus } from './api';
  import { toast, fail } from './toast.svelte';

  let {
    dir,
    stamp = 0,
    beforecommit,
    ondiff,
    oncommit
  }: {
    dir: string;
    /** Bump to refresh (after saves, pulls, applied changes). */
    stamp?: number;
    beforecommit: () => Promise<void>;
    ondiff: (path: string, status: string) => void;
    oncommit: (c: Commit) => void;
  } = $props();

  let status = $state<GitStatus | null>(null);
  let log = $state<Commit[]>([]);
  let message = $state('');
  let busy = $state('');

  async function refresh() {
    try {
      status = await git.status(dir);
      log = status.repo ? await git.log(dir) : [];
    } catch (e) {
      fail(e);
    }
  }
  $effect(() => {
    void stamp;
    refresh();
  });

  async function act(name: string, f: () => Promise<string>, done: string) {
    busy = name;
    try {
      const out = await f();
      toast(out.trim().split('\n').pop() || done);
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
      <svg viewBox="0 0 16 16" aria-hidden="true"><circle cx="4.5" cy="3.5" r="1.6" /><circle cx="4.5" cy="12.5" r="1.6" /><circle cx="11.5" cy="5.5" r="1.6" /><path d="M4.5 5.1v5.8M11.5 7.1c0 2.4-2.5 2.6-7 4" /></svg>
      <strong>{status.branch || 'no branch'}</strong>
      {#if status.sync}<em>{status.sync}</em>{/if}
      <div class="grow"></div>
      <button class="btn ghost small" disabled={!!busy} onclick={() => act('pull', () => git.pull(dir), 'Up to date')} title="git pull --ff-only">{busy === 'pull' ? '…' : 'Pull'}</button>
      <button class="btn ghost small" disabled={!!busy} onclick={() => act('push', () => git.push(dir), 'Pushed')} title="git push">{busy === 'push' ? '…' : 'Push'}</button>
      <button class="btn ghost small" onclick={refresh} title="Refresh" aria-label="Refresh">↻</button>
    </div>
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
    <div class="section-head"><span>Changes</span><em>{status.changes.length}</em></div>
    <div class="list">
      {#each status.changes as c (c.path)}
        <button class="row" onclick={() => ondiff(c.path, c.status)} title="{label[c.status]}: {c.path}">
          <span class="name">{c.path.split('/').pop()}</span>
          <span class="dir">{c.path.split('/').slice(0, -1).join('/')}</span>
          <b class="st st-{c.status === '?' ? 'u' : c.status}">{c.status === '?' ? 'U' : c.status}</b>
        </button>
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

<style>
  .git { display: flex; flex-direction: column; flex: 1; min-height: 0; }
  .hint { margin: 0; padding: 8px 12px; font-size: 12px; color: var(--faint); }
  .empty { padding: 16px 12px; display: grid; gap: 10px; justify-items: start; color: var(--muted); font-size: 12.5px; }
  .empty p { margin: 0; }
  .branch { display: flex; align-items: center; gap: 6px; padding: 10px 8px 6px 12px; font-size: 12.5px; }
  .branch svg { width: 14px; height: 14px; fill: none; stroke: var(--accent); stroke-width: 1.4; }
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
