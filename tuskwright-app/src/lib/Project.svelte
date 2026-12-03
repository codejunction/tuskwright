<script lang="ts">
  // The project workspace: explorer of object files, editor tabs, build, publish to a target
  // database, pull changes from it, and the deployment history.
  import { onMount } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { project, type Build, type ProjectFile } from './api';
  import { sqlEditor, sqlView } from './cm';
  import { load, store, baseName, mask, isUrl } from './prefs';
  import { toast, fail } from './toast.svelte';
  import Changes from './Changes.svelte';
  import Modal from './Modal.svelte';
  import SourceField from './SourceField.svelte';

  let { dir, onclose }: { dir: string; onclose: () => void } = $props();

  type Target = { name: string; url: string };
  type Tab =
    | { id: string; type: 'file'; path: string; title: string; text: string; saved: string }
    | { id: string; type: 'changes'; mode: 'publish' | 'pull'; target: Target; title: string }
    | { id: string; type: 'history'; path: string; title: string; text: string };

  const name = $derived(baseName(dir));

  // ---------------------------------------------------------------- files
  let files = $state<ProjectFile[]>([]);
  let deployments = $state<string[]>([]);

  async function refresh() {
    try {
      [files, deployments] = await Promise.all([project.files(dir), project.deployments(dir)]);
    } catch (e) {
      fail(e);
    }
  }
  onMount(refresh);

  const kindOrder = ['TABLE', 'VIEW', 'FUNCTION', 'PROCEDURE', 'SEQUENCE', 'TYPE', 'DOMAIN'];
  const kindRank = (k: string) => (kindOrder.includes(k) ? kindOrder.indexOf(k) : 99);
  const kindLabel = (k: string) => {
    const l = k.toLowerCase().replace(/_/g, ' ');
    return l.charAt(0).toUpperCase() + l.slice(1) + (l.endsWith('s') ? 'es' : 's');
  };

  let filter = $state('');
  const collapsed = new SvelteSet<string>();

  const tree = $derived.by(() => {
    const q = filter.trim().toLowerCase();
    const schemas = new Map<string, { file?: ProjectFile; kinds: Map<string, ProjectFile[]> }>();
    const top = new Map<string, ProjectFile[]>();
    const add = (m: Map<string, ProjectFile[]>, k: string, f: ProjectFile) => {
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
    const sortKinds = (m: Map<string, ProjectFile[]>) =>
      [...m].sort(([a], [b]) => kindRank(a) - kindRank(b) || a.localeCompare(b));
    return {
      schemas: [...schemas].sort(([a], [b]) => a.localeCompare(b)).map(([s, v]) => ({ schema: s, file: v.file, kinds: sortKinds(v.kinds) })),
      top: sortKinds(top)
    };
  });
  const schemaNames = $derived([...new Set(files.map((f) => f.schema).filter((s): s is string => !!s))].sort());

  function toggleNode(key: string) {
    collapsed.has(key) ? collapsed.delete(key) : collapsed.add(key);
  }

  // ---------------------------------------------------------------- tabs
  let tabs = $state<Tab[]>([]);
  let active = $state<string | null>(null);
  const current = $derived(tabs.find((t) => t.id === active));
  const dirty = (t: Tab) => t.type === 'file' && t.text !== t.saved;
  const anyDirty = $derived(tabs.some(dirty));

  async function openFile(path: string) {
    const id = 'f:' + path;
    if (!tabs.some((t) => t.id === id)) {
      try {
        const text = await project.read(dir, path);
        tabs.push({ id, type: 'file', path, title: baseName(path).replace(/\.sql$/i, ''), text, saved: text });
      } catch (e) {
        return fail(e);
      }
    }
    active = id;
  }

  async function openHistory(path: string) {
    const id = 'h:' + path;
    if (!tabs.some((t) => t.id === id)) {
      try {
        const text = await project.read(dir, path);
        tabs.push({ id, type: 'history', path, title: historyTitle(path), text });
      } catch (e) {
        return fail(e);
      }
    }
    active = id;
  }

  function openChanges(mode: 'publish' | 'pull', target: Target) {
    const id = `c:${mode}:${target.url}`;
    tabs = tabs.filter((t) => t.id !== id);
    tabs.push({ id, type: 'changes', mode, target, title: mode === 'publish' ? `Publish → ${target.name}` : `Pull ← ${target.name}` });
    active = id;
  }

  function close(id: string) {
    const t = tabs.find((x) => x.id === id);
    if (t && dirty(t) && !confirm(`Discard unsaved changes to ${t.title}?`)) return;
    const i = tabs.findIndex((x) => x.id === id);
    tabs.splice(i, 1);
    if (active === id) active = tabs[Math.min(i, tabs.length - 1)]?.id ?? null;
  }

  async function saveTab(t: Tab | undefined) {
    if (!t || t.type !== 'file' || !dirty(t)) return;
    try {
      const text = t.text;
      await project.write(dir, t.path, text);
      t.saved = text;
    } catch (e) {
      fail(e);
    }
  }

  async function saveAll() {
    for (const t of tabs) await saveTab(t);
  }

  /** After the project changed on disk: re-list files and reload open tabs without edits. */
  async function reloadFromDisk() {
    await refresh();
    for (const t of tabs) {
      if (t.type !== 'file' || dirty(t)) continue;
      try {
        const text = await project.read(dir, t.path);
        t.text = t.saved = text;
      } catch {
        tabs.splice(tabs.indexOf(t), 1);
      }
    }
    if (!tabs.some((t) => t.id === active)) active = tabs[0]?.id ?? null;
  }

  // ---------------------------------------------------------------- build
  let build = $state<Build | null>(null);
  let building = $state(false);
  let showProblems = $state(false);

  async function runBuild() {
    building = true;
    try {
      await saveAll();
      build = await project.build(dir);
      showProblems = build.problems.length > 0;
      if (!build.problems.length) toast(`Build succeeded: ${build.objects} objects`);
    } catch (e) {
      fail(e);
    } finally {
      building = false;
    }
  }

  // ---------------------------------------------------------------- targets
  const targetsKey = $derived(`tw.targets:${dir}`);
  let targets = $state<Target[]>([]);
  let targetIdx = $state(0);
  $effect(() => {
    targets = load<Target[]>(targetsKey, []);
    targetIdx = Math.min(load(targetsKey + ':sel', 0), Math.max(targets.length - 1, 0));
  });
  const target = $derived(targets[targetIdx]);
  function saveTargets() {
    store(targetsKey, $state.snapshot(targets));
    store(targetsKey + ':sel', targetIdx);
  }

  let managing = $state(false);
  let newUrl = $state('');
  let newName = $state('');
  let after: ((t: Target) => void) | null = null;

  function manage(then: ((t: Target) => void) | null = null) {
    after = then;
    newUrl = '';
    newName = '';
    managing = true;
  }

  function addTarget() {
    const url = newUrl.trim();
    const t = { name: newName.trim() || url.split('/').pop()?.split('?')[0] || 'database', url };
    targets.push(t);
    targetIdx = targets.length - 1;
    saveTargets();
    managing = false;
    after?.(t);
  }

  function removeTarget(i: number) {
    targets.splice(i, 1);
    targetIdx = Math.min(targetIdx, Math.max(targets.length - 1, 0));
    saveTargets();
  }

  async function publish() {
    if (!target) return manage((t) => publish2(t));
    publish2(target);
  }
  async function publish2(t: Target) {
    await saveAll();
    openChanges('publish', t);
  }
  async function pull() {
    if (!target) return manage((t) => pull2(t));
    pull2(target);
  }
  async function pull2(t: Target) {
    await saveAll();
    openChanges('pull', t);
  }

  async function recordDeployment(t: Target, sql: string) {
    const stamp = new Date().toISOString().slice(0, 19) + 'Z';
    const header = `-- Deployed by Tuskwright\n-- Project: ${name}\n-- Target: ${t.name} (${mask(t.url)})\n-- At: ${stamp}\n\n`;
    try {
      await project.recordDeployment(dir, stamp, t.name, header + sql);
      deployments = await project.deployments(dir);
    } catch (e) {
      fail(e);
    }
  }

  const historyTitle = (p: string) => {
    const f = baseName(p).replace(/\.sql$/, '');
    const m = f.match(/^(\d{4}-\d{2}-\d{2})T(\d{2})_(\d{2})_\d{2}[^_]*_(.*)$/);
    return m ? `${m[1]} ${m[2]}:${m[3]} → ${m[4]}` : f;
  };

  // ---------------------------------------------------------------- new / delete
  let adding = $state(false);
  let newKind = $state('TABLE');
  let newSchema = $state('public');
  let newObjName = $state('');

  function startAdd(kind = 'TABLE', schema = schemaNames[0] ?? 'public') {
    newKind = kind;
    newSchema = schema;
    newObjName = '';
    adding = true;
  }

  async function addObject() {
    try {
      const path = await project.newObject(dir, newKind, newSchema.trim(), newObjName.trim());
      adding = false;
      await refresh();
      await openFile(path);
    } catch (e) {
      fail(e);
    }
  }

  let deleting = $state<string | null>(null);
  async function deleteFile() {
    if (!deleting) return;
    const path = deleting;
    try {
      await project.remove(dir, path);
      tabs = tabs.filter((t) => !(t.type === 'file' && t.path === path));
      if (!tabs.some((t) => t.id === active)) active = tabs[0]?.id ?? null;
      deleting = null;
      await refresh();
      toast(`Deleted ${path}`);
    } catch (e) {
      fail(e);
    }
  }

  function leave() {
    if (anyDirty && !confirm('Close the project and discard unsaved changes?')) return;
    onclose();
  }

  function onKey(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === 'b') {
      e.preventDefault();
      runBuild();
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="ws">
  <header class="bar">
    <button class="btn ghost icon" title="Close project" aria-label="Close project" onclick={leave}>
      <svg viewBox="0 0 16 16"><path d="M10 3L5 8l5 5" /></svg>
    </button>
    <div class="proj">
      <strong>{name}</strong>
      <span title={dir}>{dir}</span>
    </div>
    <div class="grow"></div>
    <button class="btn" onclick={() => startAdd()}>New object</button>
    <button class="btn" onclick={runBuild} disabled={building} title="Check every file (Ctrl+Shift+B)">
      {#if building}<span class="spinner"></span>{/if} Build
    </button>
    <div class="target">
      <svg viewBox="0 0 16 16" aria-hidden="true"><ellipse cx="8" cy="3.5" rx="5.5" ry="2" /><path d="M2.5 3.5v9c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2v-9" /></svg>
      {#if targets.length}
        <select
          aria-label="Target database"
          value={targetIdx}
          onchange={(e) => {
            const v = (e.currentTarget as HTMLSelectElement).value;
            if (v === 'manage') {
              (e.currentTarget as HTMLSelectElement).value = String(targetIdx);
              manage();
            } else {
              targetIdx = +v;
              saveTargets();
            }
          }}
        >
          {#each targets as t, i (t.url)}<option value={i}>{t.name}</option>{/each}
          <option value="manage">Manage targets…</option>
        </select>
      {:else}
        <button class="link" onclick={() => manage()}>Add a target database</button>
      {/if}
    </div>
    <button class="btn" onclick={pull} title="Compare the project with the target and bring its changes into the project">Pull</button>
    <button class="btn primary" onclick={publish} title="Compare the project with the target and deploy the differences">Publish</button>
  </header>

  <div class="body">
    <aside class="explorer">
      <input class="search" placeholder="Filter objects" bind:value={filter} aria-label="Filter objects" />
      <div class="tree" role="tree" aria-label="Project objects">
        {#each tree.schemas as s (s.schema)}
          {@const key = 's:' + s.schema}
          <div class="node schema" role="treeitem" aria-selected="false" aria-expanded={!collapsed.has(key)}>
            <button class="twisty" aria-label="Toggle {s.schema}" onclick={() => toggleNode(key)}>
              <svg viewBox="0 0 16 16" class:closed={collapsed.has(key)}><path d="M4 6l4 4 4-4" /></svg>
            </button>
            <button class="label" onclick={() => (s.file ? openFile(s.file.path) : toggleNode(key))}>
              <span class="ico schema-ico"></span>{s.schema}
            </button>
            <button class="add" title="New object in {s.schema}" aria-label="New object in {s.schema}" onclick={() => startAdd('TABLE', s.schema)}>+</button>
          </div>
          {#if !collapsed.has(key) || filter}
            {#each s.kinds as [kind, list] (kind)}
              {@const kkey = `k:${s.schema}/${kind}`}
              <div class="node kind" role="treeitem" aria-selected="false" aria-expanded={!collapsed.has(kkey)}>
                <button class="twisty" aria-label="Toggle {kindLabel(kind)}" onclick={() => toggleNode(kkey)}>
                  <svg viewBox="0 0 16 16" class:closed={collapsed.has(kkey)}><path d="M4 6l4 4 4-4" /></svg>
                </button>
                <button class="label" onclick={() => toggleNode(kkey)}>{kindLabel(kind)} <em>{list.length}</em></button>
              </div>
              {#if !collapsed.has(kkey) || filter}
                {#each list as f (f.path)}
                  <button class="node file" class:on={active === 'f:' + f.path} onclick={() => openFile(f.path)} title={f.path}>
                    <span class="ico k-{kind.toLowerCase()}"></span>{f.name}
                  </button>
                {/each}
              {/if}
            {/each}
          {/if}
        {/each}
        {#each tree.top as [kind, list] (kind)}
          {@const kkey = 't:' + kind}
          <div class="node schema" role="treeitem" aria-selected="false" aria-expanded={!collapsed.has(kkey)}>
            <button class="twisty" aria-label="Toggle {kindLabel(kind)}" onclick={() => toggleNode(kkey)}>
              <svg viewBox="0 0 16 16" class:closed={collapsed.has(kkey)}><path d="M4 6l4 4 4-4" /></svg>
            </button>
            <button class="label" onclick={() => toggleNode(kkey)}>{kindLabel(kind)} <em>{list.length}</em></button>
          </div>
          {#if !collapsed.has(kkey) || filter}
            {#each list as f (f.path)}
              <button class="node file top" class:on={active === 'f:' + f.path} onclick={() => openFile(f.path)} title={f.path}>
                <span class="ico"></span>{f.name}
              </button>
            {/each}
          {/if}
        {/each}
        {#if !files.length}
          <div class="empty">
            <p>No objects yet.</p>
            <button class="btn" onclick={() => startAdd('SCHEMA', '')}>Add a schema</button>
          </div>
        {/if}
      </div>

      <div class="history">
        <div class="section-head">
          <span>Deployments</span>
          <em>{deployments.length}</em>
        </div>
        <div class="history-list">
          {#each deployments as d (d)}
            <button class="node file top" class:on={active === 'h:' + d} onclick={() => openHistory(d)} title={d}>
              <span class="ico k-history"></span>{historyTitle(d)}
            </button>
          {:else}
            <p class="hint">Scripts you publish are kept here, in <code>.tuskwright/deployments</code>.</p>
          {/each}
        </div>
      </div>
    </aside>

    <section class="main">
      {#if tabs.length}
        <div class="tabstrip" role="tablist">
          {#each tabs as t (t.id)}
            <div class="tab" class:on={active === t.id} class:changes={t.type === 'changes'} role="tab" aria-selected={active === t.id}>
              <button class="tab-label" onclick={() => (active = t.id)} title={t.type === 'changes' ? t.title : t.path}>{t.title}</button>
              <button class="tab-x" class:dirty={dirty(t)} aria-label="Close {t.title}" onclick={() => close(t.id)}>
                <span class="dot"></span><span class="x">×</span>
              </button>
            </div>
          {/each}
        </div>
      {/if}

      <div class="content">
        {#if !current}
          <div class="welcome">
            <h2>{name}</h2>
            <p>{files.length} object files. Open one from the explorer, or:</p>
            <ul>
              <li><kbd class="kbd">Build</kbd> checks every file and the whole project.</li>
              <li><kbd class="kbd">Publish</kbd> compares the project with the target database and deploys the differences you select.</li>
              <li><kbd class="kbd">Pull</kbd> brings changes made in the database back into the project files.</li>
            </ul>
          </div>
        {:else if current.type === 'file'}
          {@const t = current}
          <div class="file-bar">
            <span class="path">{t.path}</span>
            <div class="grow"></div>
            <span class="muted small">{dirty(t) ? 'Unsaved · Ctrl+S' : 'Saved'}</span>
            <button class="btn ghost" onclick={() => (deleting = t.path)}>Delete</button>
            <button class="btn" disabled={!dirty(t)} onclick={() => saveTab(t)}>Save</button>
          </div>
          <div class="editor">
            {#key t.id}
              <div class="fill" use:sqlEditor={{ doc: t.text, onchange: (x) => (t.text = x), onsave: () => saveTab(t) }}></div>
            {/key}
          </div>
        {:else if current.type === 'history'}
          <div class="file-bar"><span class="path">{current.path}</span><div class="grow"></div><span class="muted small">Read only</span></div>
          <div class="editor"><div class="fill" use:sqlView={current.text}></div></div>
        {:else}
          {@const t = current}
          {#key t.id}
            {#if t.mode === 'publish'}
              <Changes
                a={t.target.url}
                b={dir}
                heading="Publish {name} to {t.target.name}"
                aLabel="{t.target.name} · database"
                bLabel="{name} · project"
                ondeployed={(sql) => recordDeployment(t.target, sql)}
              />
            {:else}
              <Changes
                a={dir}
                b={t.target.url}
                heading="Pull changes from {t.target.name} into {name}"
                aLabel="{name} · project"
                bLabel="{t.target.name} · database"
                onapplied={reloadFromDisk}
              />
            {/if}
          {/key}
        {/if}
      </div>

      {#if build && showProblems}
        <div class="problems">
          <div class="section-head">
            <span>Problems</span><em>{build.problems.length}</em>
            <div class="grow"></div>
            <button class="btn ghost" onclick={() => (showProblems = false)}>Hide</button>
          </div>
          <ul>
            {#each build.problems as p, i (i)}
              <li>
                <button disabled={!p.path} onclick={() => p.path && openFile(p.path)}>
                  <span class="err">●</span>
                  {#if p.path}<strong>{p.path}</strong>{/if}
                  <span>{p.message}</span>
                </button>
              </li>
            {/each}
          </ul>
        </div>
      {/if}
    </section>
  </div>
  <footer class="status-strip">
    {#if build}
      <button class="link-plain" class:bad={build.problems.length} onclick={() => (showProblems = !!build?.problems.length)}>
        {build.problems.length ? `Build: ${build.problems.length} problem${build.problems.length === 1 ? '' : 's'}` : `Build OK · ${build.objects} objects · ${build.millis} ms`}
      </button>
    {:else}
      <span>Not built yet</span>
    {/if}
    <span>{files.length} files</span>
    {#if target}<span>Target: {target.name} · {mask(target.url)}</span>{/if}
  </footer>
</div>

{#if managing}
  <Modal title="Target databases" onclose={() => (managing = false)}>
    <p>Publish and Pull compare the project with the selected target. Targets are kept on this computer only.</p>
    {#if targets.length}
      <ul class="targets">
        {#each targets as t, i (t.url)}
          <li><strong>{t.name}</strong><span>{mask(t.url)}</span><button class="btn ghost" onclick={() => removeTarget(i)}>Remove</button></li>
        {/each}
      </ul>
    {/if}
    <SourceField label="Database URL" hint="postgres://user@host:5432/db" bind:value={newUrl} recent={load<string[]>('tw.recent', []).filter(isUrl)} />
    <label class="plain"><span>Name</span><input bind:value={newName} placeholder="e.g. staging" /></label>
    {#snippet foot()}
      <button class="btn" onclick={() => (managing = false)}>Close</button>
      <button class="btn primary" disabled={!isUrl(newUrl)} onclick={addTarget}>Add target</button>
    {/snippet}
  </Modal>
{/if}

{#if adding}
  <Modal title="New object" onclose={() => (adding = false)}>
    <div class="grid2">
      <label class="plain">
        <span>Type</span>
        <select bind:value={newKind}>
          {#each ['SCHEMA', 'TABLE', 'VIEW', 'FUNCTION', 'PROCEDURE', 'SEQUENCE', 'TYPE', 'DOMAIN'] as k (k)}
            <option value={k}>{k.charAt(0) + k.slice(1).toLowerCase()}</option>
          {/each}
        </select>
      </label>
      {#if newKind !== 'SCHEMA'}
        <label class="plain">
          <span>Schema</span>
          <input bind:value={newSchema} list="schemas" spellcheck="false" />
          <datalist id="schemas">{#each schemaNames as s (s)}<option value={s}></option>{/each}</datalist>
        </label>
      {/if}
    </div>
    <label class="plain">
      <span>Name</span>
      <input bind:value={newObjName} spellcheck="false" onkeydown={(e) => e.key === 'Enter' && newObjName.trim() && addObject()} />
    </label>
    <p>Creates the file from a template at its place in the project and opens it.</p>
    {#snippet foot()}
      <button class="btn" onclick={() => (adding = false)}>Cancel</button>
      <button class="btn primary" disabled={!newObjName.trim() || (newKind !== 'SCHEMA' && !newSchema.trim())} onclick={addObject}>Create</button>
    {/snippet}
  </Modal>
{/if}

{#if deleting}
  <Modal title="Delete file?" onclose={() => (deleting = null)}>
    <p><code>{deleting}</code> will be deleted from the project folder. The object is dropped from the database the next time you publish.</p>
    {#snippet foot()}
      <button class="btn" onclick={() => (deleting = null)}>Cancel</button>
      <button class="btn primary danger-fill" onclick={deleteFile}>Delete</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .ws { display: flex; flex-direction: column; flex: 1; min-height: 0; }
  .bar { display: flex; align-items: center; gap: 8px; padding: 8px 12px; background: var(--surface); border-bottom: 1px solid var(--border); }
  .bar svg { width: 16px; height: 16px; fill: none; stroke: currentColor; stroke-width: 1.5; }
  .proj { display: grid; min-width: 0; }
  .proj strong { font-size: 14.5px; }
  .proj span { font: 11px var(--mono); color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 40vw; }
  .grow { flex: 1; }
  .target { display: flex; align-items: center; gap: 6px; height: 30px; padding: 0 4px 0 10px; border: 1px solid var(--border); border-radius: 7px; color: var(--accent); }
  .target select { border: 0; background: transparent; color: var(--text); height: 28px; outline: 0; max-width: 180px; }
  .target select option { background: var(--surface); }
  .link { border: 0; background: none; color: var(--accent); font-size: 12.5px; padding: 0 6px; }

  .body { display: grid; grid-template-columns: minmax(220px, 280px) 1fr; flex: 1; min-height: 0; }
  .explorer { display: flex; flex-direction: column; min-height: 0; background: var(--surface); border-right: 1px solid var(--border); }
  .search { margin: 10px; height: 30px; padding: 0 10px; border: 1px solid var(--border); border-radius: 7px; background: var(--bg); outline: 0; }
  .search:focus { border-color: var(--accent); }
  .tree { flex: 1; overflow: auto; padding-bottom: 8px; }
  .node { display: flex; align-items: center; gap: 2px; width: 100%; height: 26px; padding: 0 8px; border: 0; background: none; text-align: left; font-size: 12.5px; }
  .node:hover { background: var(--hover); }
  .node .label { flex: 1; min-width: 0; display: flex; align-items: center; gap: 6px; border: 0; background: none; padding: 0; text-align: left; height: 100%; overflow: hidden; white-space: nowrap; }
  .node.schema .label { font-weight: 600; }
  .node.kind { padding-left: 22px; color: var(--muted); }
  .node em { font-style: normal; font-size: 11px; color: var(--faint); }
  .node.file { padding-left: 54px; gap: 6px; font-family: var(--mono); font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; border-left: 2px solid transparent; }
  .node.file.top { padding-left: 30px; }
  .node.file.on { background: var(--accent-soft); border-left-color: var(--accent); }
  .add { border: 0; background: none; color: var(--muted); width: 20px; height: 20px; border-radius: 4px; opacity: 0; font-size: 15px; line-height: 1; }
  .node:hover .add, .add:focus-visible { opacity: 1; }
  .add:hover { background: var(--border); color: var(--text); }
  .twisty { width: 16px; height: 16px; flex: none; display: grid; place-items: center; border: 0; background: none; padding: 0; color: var(--muted); }
  .twisty svg { width: 12px; height: 12px; fill: none; stroke: currentColor; stroke-width: 1.6; transition: transform 0.12s; }
  .twisty svg.closed { transform: rotate(-90deg); }
  .ico { width: 8px; height: 8px; border-radius: 2px; flex: none; background: var(--faint); }
  .schema-ico { background: var(--accent); }
  .k-table { background: #3b82f6; }
  .k-view { background: #8b5cf6; }
  .k-function, .k-procedure { background: #f59e0b; }
  .k-sequence { background: #10b981; }
  .k-type, .k-domain { background: #ec4899; }
  .k-history { background: var(--added); border-radius: 50%; }
  .empty { padding: 24px 16px; color: var(--muted); display: grid; gap: 10px; justify-items: start; }
  .empty p { margin: 0; }
  .history { border-top: 1px solid var(--border); max-height: 34%; display: flex; flex-direction: column; min-height: 0; }
  .history-list { overflow: auto; padding-bottom: 8px; }
  .section-head { display: flex; align-items: center; gap: 8px; padding: 8px 12px; font-size: 11px; font-weight: 600; letter-spacing: 0.06em; text-transform: uppercase; color: var(--muted); }
  .section-head em { font-style: normal; color: var(--faint); }
  .hint { margin: 0; padding: 0 12px 8px; font-size: 12px; color: var(--faint); }
  .hint code { font: 11px var(--mono); }

  .main { display: flex; flex-direction: column; min-width: 0; min-height: 0; background: var(--bg); }
  .tabstrip { display: flex; overflow-x: auto; background: var(--surface-2); border-bottom: 1px solid var(--border); flex: none; }
  .tab { display: flex; align-items: center; height: 34px; border-right: 1px solid var(--border); color: var(--muted); flex: none; max-width: 260px; }
  .tab.on { background: var(--bg); color: var(--text); box-shadow: inset 0 2px 0 var(--accent); }
  .tab.changes .tab-label { font-weight: 600; }
  .tab-label { border: 0; background: none; padding: 0 4px 0 12px; height: 100%; font-size: 12.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .tab-x { width: 22px; height: 22px; margin-right: 6px; border: 0; background: none; border-radius: 4px; display: grid; place-items: center; color: var(--muted); }
  .tab-x:hover { background: var(--hover); }
  .tab-x .dot { display: none; width: 8px; height: 8px; border-radius: 50%; background: var(--text); }
  .tab-x.dirty .dot { display: block; }
  .tab-x.dirty .x { display: none; }
  .tab-x.dirty:hover .dot { display: none; }
  .tab-x.dirty:hover .x { display: block; }
  .content { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .welcome { margin: auto; max-width: 560px; padding: 32px; color: var(--muted); }
  .welcome h2 { color: var(--text); margin: 0 0 6px; font-size: 20px; }
  .welcome ul { padding-left: 18px; display: grid; gap: 8px; }
  .file-bar { display: flex; align-items: center; gap: 8px; padding: 6px 12px; border-bottom: 1px solid var(--border); background: var(--surface); }
  .path { font: 12px var(--mono); color: var(--muted); }
  .muted { color: var(--muted); }
  .small { font-size: 12px; }
  .editor { position: relative; flex: 1; min-height: 0; background: var(--surface); }
  .fill { position: absolute; inset: 0; overflow: auto; }
  .fill :global(.cm-editor) { height: 100%; }
  .problems { border-top: 1px solid var(--border); background: var(--surface); max-height: 32%; overflow: auto; flex: none; }
  .problems ul { list-style: none; margin: 0; padding: 0 0 8px; }
  .problems li button { display: flex; gap: 8px; width: 100%; text-align: left; border: 0; background: none; padding: 5px 12px; font-size: 12.5px; align-items: baseline; }
  .problems li button:hover:not(:disabled) { background: var(--hover); }
  .problems strong { font: 600 12px var(--mono); white-space: nowrap; }
  .problems span:last-child { color: var(--muted); font-family: var(--mono); font-size: 12px; white-space: pre-wrap; }
  .err { color: var(--danger); }
  .status-strip { display: flex; gap: 16px; align-items: center; height: 24px; padding: 0 12px; font-size: 11.5px; color: var(--muted); background: var(--surface-2); border-top: 1px solid var(--border); }
  .link-plain { border: 0; background: none; padding: 0; font-size: 11.5px; color: var(--added); }
  .link-plain.bad { color: var(--danger); }

  .targets { list-style: none; margin: 0; padding: 0; display: grid; gap: 4px; }
  .targets li { display: flex; align-items: center; gap: 10px; padding: 6px 8px; border: 1px solid var(--border); border-radius: 8px; }
  .targets span { flex: 1; min-width: 0; font: 12px var(--mono); color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .plain { display: grid; gap: 4px; }
  .plain span { font-size: 11px; font-weight: 600; letter-spacing: 0.06em; text-transform: uppercase; color: var(--muted); }
  .plain input, .plain select { height: 34px; padding: 0 10px; border: 1px solid var(--border); border-radius: 8px; background: var(--surface); font: 12.5px var(--mono); outline: 0; }
  .plain input:focus, .plain select:focus { border-color: var(--accent); }
  .grid2 { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }
  code { font: 12px var(--mono); color: var(--text); }
  .danger-fill { background: var(--danger) !important; border-color: var(--danger) !important; color: #fff !important; }
</style>
