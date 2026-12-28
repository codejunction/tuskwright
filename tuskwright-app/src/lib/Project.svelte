<script lang="ts">
  // The project workspace: explorer of object files, editor tabs, build, publish to a target
  // database and pull changes from it; the live target database (objects, queries); source
  // control; and the history of queries and deployments.
  import { onMount, untrack } from 'svelte';
  import { api, project, db, git, envApi, type Build, type Commit, type DbObject } from './api';
  import { sqlEditor, sqlView, mergeView, type EditorEl } from './cm';
  import { load, store, baseName, mask, isUrl, queryHistory, clearQueryHistory, type QueryEntry } from './prefs';
  import ObjectTree from './ObjectTree.svelte';
  import QueryPane from './QueryPane.svelte';
  import GitPanel from './GitPanel.svelte';
  import { toast, fail } from './toast.svelte';
  import Changes from './Changes.svelte';
  import Modal from './Modal.svelte';
  import Terminal from './Terminal.svelte';
  import PgToolsHint from './PgToolsHint.svelte';
  import { jobs, migrating, stopJob, recordDeployment as record, ofEnv, stampOf } from './job.svelte';
  import EnvEditor from './EnvEditor.svelte';
  import SchemaDocs from './SchemaDocs.svelte';
  import AgentChat from './AgentChat.svelte';
  import Select from './Select.svelte';
  import { loadEnvs, saveEnvs, defaultEnvs, envProblem, type Env } from './envs';

  let { dir, onclose }: { dir: string; onclose: () => void } = $props();

  type Target = { name: string; url: string };
  type Tab =
    | { id: string; type: 'file'; path: string; title: string; text: string; saved: string }
    | { id: string; type: 'changes'; mode: 'publish' | 'pull' | 'promote' | 'rollback'; target: Target; from?: Target; title: string; snapshot?: string; before?: string; commit?: string }
    | { id: string; type: 'history'; path: string; title: string; text: string }
    | { id: string; type: 'query'; title: string; target: Target; sql: string; autorun: boolean }
    | { id: string; type: 'definition'; title: string; path: string; text: string; target: Target }
    | { id: string; type: 'diff'; title: string; path: string; head: string; work: string }
    | { id: string; type: 'commit'; title: string; text: string }
    | { id: string; type: 'docs'; title: string };

  const name = $derived(baseName(dir));

  // ---------------------------------------------------------------- files
  let files = $state<import('./api').ProjectFile[]>([]);
  let deployments = $state<string[]>([]);
  let snapshots = $state<string[]>([]);

  async function refresh() {
    try {
      [files, deployments, snapshots] = await Promise.all([project.files(dir), project.deployments(dir), envApi.snapshots(dir)]);
    } catch (e) {
      fail(e);
    }
  }
  onMount(refresh);

  const schemaNames = $derived([...new Set(files.map((f) => f.schema).filter((s): s is string => !!s))].sort());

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

  /** The file of `schema.table`, as the ER diagram names it. */
  function openTable(table: string) {
    const f = files.find((f) => f.kind === 'TABLE' && `${f.schema}.${f.name}` === table);
    if (f) openFile(f.path);
    else fail(`${table} has no file of its own`);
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

  function openChanges(mode: 'publish' | 'pull' | 'promote', target: Target, from?: Target) {
    const id = `c:${mode}:${from?.url ?? ''}>${target.url}`;
    tabs = tabs.filter((t) => t.id !== id);
    const title = from ? `${from.name} → ${target.name}` : mode === 'publish' ? `Publish → ${target.name}` : `Pull ← ${target.name}`;
    tabs.push({ id, type: 'changes', mode, target, from, title });
    active = id;
  }

  async function openDocs() {
    await saveAll();
    const id = 'docs:' + Date.now();
    tabs = tabs.filter((t) => t.type !== 'docs');
    tabs.push({ id, type: 'docs', title: 'Schema docs' });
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
      gitStamp++;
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
    gitStamp++;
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

  // ---------------------------------------------------------------- environments (ADR-022)
  let envs = $state<Env[]>([]);
  /** The environments with a connection: what Publish, Pull, promotion and queries use. */
  const targets = $derived(envs.filter((e) => isUrl(e.url)));
  let targetName = $state('');
  $effect(() => {
    const d = dir;
    untrack(() =>
      loadEnvs(d)
        .then((list) => {
          envs = list;
          targetName = load(`tw.env:${d}`, '');
        })
        .catch(fail)
    );
  });
  const target = $derived(targets.find((t) => t.name === targetName) ?? targets[0]);
  function selectTarget(n: string) {
    targetName = n;
    store(`tw.env:${dir}`, n);
  }

  let managing = $state(false);
  let draft = $state<Env[]>([]);
  const draftError = $derived(envProblem(draft));
  let after: ((t: Target) => void) | null = null;

  function manage(then: ((t: Target) => void) | null = null) {
    after = then;
    draft = $state.snapshot(envs.length ? envs : defaultEnvs());
    managing = true;
  }

  async function saveEnvironments() {
    try {
      await saveEnvs(dir, draft);
      envs = $state.snapshot(draft);
      managing = false;
      gitStamp++;
      if (after && target) after(target);
    } catch (e) {
      fail(e);
    }
  }

  /** Compares environment `to` with `from` and deploys the differences: schema, data or both. */
  async function promote(from: Target, to: Target) {
    await saveAll();
    openChanges('promote', to, from);
  }

  /** The environment a deployment file went to. */
  const deployedTo = (p: string) => baseName(p).replace(/\.sql$/, '').match(/^\d{4}-\d{2}-\d{2}T\d{2}_\d{2}_\d{2}(?:_\d+)?Z?_(.*)$/)?.[1];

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

  async function recordDeployment(t: Target, sql: string, commit?: string) {
    try {
      await record(dir, name, t, sql, commit);
      await deploymentsChanged();
    } catch (e) {
      fail(e);
    }
  }
  async function deploymentsChanged() {
    [deployments, snapshots] = await Promise.all([project.deployments(dir), envApi.snapshots(dir)]);
    for (const t of Object.values(tracks)) delete t.drift;
    gitStamp++;
  }

  // ---------------------------------------------------------------- environment tracking (ADR-023)
  type Track = { commit?: string; behind?: number | null; drift?: number | 'checking' | 'failed' };
  let tracks = $state<Record<string, Track>>({});
  /** The commit each environment last got, and how far the project has moved on since. */
  $effect(() => {
    const list = deployments;
    void gitStamp;
    for (const e of untrack(() => envs)) {
      const last = list.find((d) => deployedTo(d) === e.name);
      if (!last) continue;
      project
        .read(dir, last)
        .then(async (text) => {
          const commit = text.match(/^-- Commit: (\S+)/m)?.[1];
          const behind = commit ? await envApi.behind(dir, commit, 'HEAD').catch(() => null) : null;
          tracks[e.name] = { ...tracks[e.name], commit, behind };
        })
        .catch(() => {});
    }
  });
  /** Compares an environment with the snapshot of its last deployment: changes made by hand. */
  async function checkDrift(e: Target) {
    const snap = ofEnv(snapshots, e.name)[0];
    if (!snap) return;
    tracks[e.name] = { ...tracks[e.name], drift: 'checking' };
    try {
      tracks[e.name].drift = await envApi.drift(dir, snap, e.url);
    } catch (err) {
      tracks[e.name].drift = 'failed';
      fail(err);
    }
  }

  let rollingBack = $state<Target | null>(null);
  /** The snapshot taken before deployment `d`: the newest one of its environment older than it. */
  const snapshotBefore = (env: string, d: string) =>
    ofEnv(snapshots, env).find((s) => stampOf(s) < stampOf(d) || (stampOf(s) === stampOf(d) && s.endsWith('.baseline.sql')));
  /** The commit an environment has once it is back at snapshot `snap`: its deployment's. */
  async function commitAt(snap: string) {
    const d = !snap.endsWith('.baseline.sql') && deployments.find((x) => stampOf(x) === stampOf(snap));
    return d ? ((await project.read(dir, d)).match(/^-- Commit: (\S+)/m)?.[1] ?? '') : '';
  }
  /** Opens the script that returns `e` to snapshot `snap` (its state before deployment `before`). */
  async function rollback(e: Target, snap: string, before: string) {
    rollingBack = null;
    await saveAll();
    const id = `c:rollback:${e.url}`;
    tabs = tabs.filter((t) => t.id !== id);
    const commit = await commitAt(snap).catch(() => '');
    tabs.push({ id, type: 'changes', mode: 'rollback', target: e, snapshot: snap, before, commit, title: `Roll back ${e.name}` });
    active = id;
  }
  // A background data migration recorded its deployment.
  let recorded = jobs.recorded;
  $effect(() => {
    if (jobs.recorded !== recorded) deploymentsChanged().catch(fail);
    recorded = jobs.recorded;
  });

  /** Opens the publish tab of the running migration. */
  function viewJob() {
    const j = jobs.job;
    if (!j) return;
    const to = targets.find((t) => t.url === j.target) ?? { name: j.meta.targetName, url: j.target };
    const from = j.meta.from ? targets.find((t) => t.name === j.meta.from) : undefined;
    if (from) openChanges('promote', to, from);
    else openChanges('publish', to);
  }

  const historyTitle = (p: string) => {
    const f = baseName(p).replace(/\.sql$/, '');
    const m = f.match(/^(\d{4}-\d{2}-\d{2})T(\d{2})_(\d{2})_\d{2}(?:_\d+)?Z?_(.*)$/);
    return m ? `${m[1]} ${m[2]}:${m[3]} → ${m[4]}` : f;
  };

  // ---------------------------------------------------------------- new / delete
  let adding = $state(false);
  let newKind = $state('TABLE');
  let newSchema = $state('public');
  let newObjName = $state('');
  let newOn = $state('');
  const objectKinds = [
    'SCHEMA', 'TABLE', 'VIEW', 'MATERIALIZED VIEW', 'FUNCTION', 'TRIGGER FUNCTION', 'PROCEDURE', 'AGGREGATE',
    'SEQUENCE', 'ENUM TYPE', 'COMPOSITE TYPE', 'DOMAIN', 'COLLATION', 'EXTENSION', 'SERVER'
  ];
  const childKinds = ['INDEX', 'CONSTRAINT', 'TRIGGER', 'POLICY'];
  const extensions = [
    ['vector', 'pgvector: vector similarity search'],
    ['postgis', 'Spatial types and functions'],
    ['pg_trgm', 'Trigram similarity and indexes'],
    ['citext', 'Case-insensitive text'],
    ['hstore', 'Key/value pairs'],
    ['uuid-ossp', 'UUID generators'],
    ['pgcrypto', 'Cryptographic functions'],
    ['ltree', 'Hierarchical labels'],
    ['unaccent', 'Text search without accents'],
    ['btree_gist', 'B-tree operators for GiST'],
    ['pg_stat_statements', 'Query statistics'],
    ['postgres_fdw', 'Remote PostgreSQL tables']
  ];
  const relations = $derived(files.filter((f) => f.kind === 'TABLE' || f.kind === 'VIEW'));
  const isChild = $derived(childKinds.includes(newKind));
  const needsSchema = $derived(!isChild && newKind !== 'SCHEMA' && newKind !== 'SERVER');
  const sentence = (k: string) => k.charAt(0) + k.slice(1).toLowerCase();

  function startAdd(kind = 'TABLE', schema = schemaNames[0] ?? 'public') {
    newKind = kind;
    newSchema = schema;
    const cur = tabs.find((t) => t.id === active);
    newOn = cur?.type === 'file' && relations.some((r) => r.path === cur.path) ? cur.path : (relations[0]?.path ?? '');
    newObjName = '';
    adding = true;
  }

  async function addObject() {
    try {
      await saveAll();
      const path = await project.newObject(dir, newKind, newSchema.trim(), newObjName.trim(), isChild ? newOn : '');
      adding = false;
      await reloadFromDisk();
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
      gitStamp++;
      toast(`Deleted ${path}`);
    } catch (e) {
      fail(e);
    }
  }

  // ---------------------------------------------------------------- side bar
  type Activity = 'explorer' | 'envs' | 'database' | 'git' | 'history';
  let activity = $state<Activity>(load<Activity>('tw.activity', 'explorer'));
  $effect(() => store('tw.activity', activity));
  let gitStamp = $state(0);

  // ---------------------------------------------------------------- live database
  let dbObjects = $state<DbObject[]>([]);
  let dbOf = $state('');
  let dbLoading = $state(false);
  let dbError = $state('');

  async function loadDb() {
    if (!target) return;
    const url = target.url;
    dbLoading = true;
    dbError = '';
    try {
      dbObjects = await db.objects(url);
      dbOf = url;
    } catch (e) {
      dbError = e instanceof Error ? e.message : String(e);
      dbObjects = [];
      dbOf = url;
    } finally {
      dbLoading = false;
    }
  }
  $effect(() => {
    if (activity === 'database' && target && dbOf !== target.url && !dbLoading) loadDb();
  });

  const qident = (s: string) => (/^[a-z_][a-z0-9_]*$/.test(s) ? s : `"${s.replace(/"/g, '""')}"`);
  let queryN = 0;
  function newQuery(sql = '', autorun = false, t: Target | undefined = target) {
    if (!t) return manage((x) => newQuery(sql, autorun, x));
    const id = `q:${++queryN}`;
    tabs.push({ id, type: 'query', title: `Query ${queryN} · ${t.name}`, target: t, sql, autorun });
    active = id;
  }
  function selectTop(o: DbObject) {
    newQuery(`SELECT *\nFROM ${qident(o.schema ?? '')}.${qident(o.name)}\nLIMIT 100;`, true);
  }
  function openDefinition(o: DbObject) {
    if (!target) return;
    const id = `d:${target.url}:${o.path}`;
    if (!tabs.some((t) => t.id === id)) tabs.push({ id, type: 'definition', title: `${o.name} · ${target.name}`, path: o.path, text: o.sql, target });
    active = id;
  }

  // ---------------------------------------------------------------- source control
  async function openDiff(path: string, status: string) {
    const id = 'g:' + path;
    try {
      const [head, work] = await Promise.all([
        status === '?' || status === 'A' ? Promise.resolve('') : git.head(dir, path),
        status === 'D' ? Promise.resolve('') : project.read(dir, path)
      ]);
      tabs = tabs.filter((t) => t.id !== id);
      tabs.push({ id, type: 'diff', title: `${baseName(path)} (changes)`, path, head, work });
      active = id;
    } catch (e) {
      fail(e);
    }
  }
  async function openCommit(c: Commit) {
    const id = 'x:' + c.hash;
    if (!tabs.some((t) => t.id === id)) {
      try {
        tabs.push({ id, type: 'commit', title: `${c.hash.slice(0, 7)} ${c.subject}`, text: await git.show(dir, c.hash) });
      } catch (e) {
        return fail(e);
      }
    }
    active = id;
  }

  // ---------------------------------------------------------------- query history
  let queries = $state<QueryEntry[]>(queryHistory());
  onMount(() => {
    const on = () => (queries = queryHistory());
    addEventListener('tw-query-history', on);
    return () => removeEventListener('tw-query-history', on);
  });
  function rerun(q: QueryEntry) {
    newQuery(q.sql, false, targets.find((t) => t.name === q.target) ?? target);
  }
  const ago = (iso: string) => new Date(iso).toLocaleString(undefined, { dateStyle: 'short', timeStyle: 'short' });

  // ---------------------------------------------------------------- terminal
  let canTerminal = $state(false);
  // The assistant stays mounted once opened, so closing the panel keeps the conversation.
  let assistantOpen = $state(false);
  let assistantUsed = $state(false);
  function toggleAssistant() {
    assistantOpen = !assistantOpen;
    assistantUsed = true;
  }
  onMount(() => {
    api.info().then((i) => (canTerminal = !!i.terminal), () => {});
  });
  let terminalOpen = $state(false);
  let terminalRun = $state(0);
  let terminalExit = $state('');
  let terminalHeight = $state(load('tw.termHeight', 240));
  function toggleTerminal() {
    if (!canTerminal) return;
    terminalOpen = !terminalOpen;
  }
  function restartTerminal() {
    terminalExit = '';
    terminalRun++;
  }
  function dragTerminal(e: PointerEvent) {
    e.preventDefault();
    const grip = e.currentTarget as HTMLElement;
    const start = e.clientY;
    const h0 = terminalHeight;
    grip.setPointerCapture(e.pointerId);
    const move = (m: PointerEvent) => (terminalHeight = Math.min(Math.max(100, h0 + start - m.clientY), innerHeight - 160));
    const up = () => {
      grip.removeEventListener('pointermove', move);
      grip.removeEventListener('pointerup', up);
      store('tw.termHeight', terminalHeight);
    };
    grip.addEventListener('pointermove', move);
    grip.addEventListener('pointerup', up);
  }

  let fileEl = $state<EditorEl>();
  /** Bumped to recreate the editor (Revert). */
  let editorRev = $state(0);

  function leave() {
    if (anyDirty && !confirm('Close the project and discard unsaved changes?')) return;
    onclose();
  }

  function onKey(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === 'b') {
      e.preventDefault();
      runBuild();
    } else if (e.ctrlKey && e.key === '`') {
      e.preventDefault();
      toggleTerminal();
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
      <strong title={name}>{name}</strong>
      <span title={dir}>{dir}</span>
    </div>
    <div class="grow"></div>
    <button class="btn" onclick={() => startAdd()}>New object</button>
    <button class="btn" onclick={runBuild} disabled={building} title="Check every file (Ctrl+Shift+B)">
      {#if building}<span class="spinner"></span>{/if} Build
    </button>
    <button class="btn" onclick={openDocs} title="Schema docs and an ER diagram of the project">Docs</button>
    {#if canTerminal}<button class="btn" class:on={assistantOpen} onclick={toggleAssistant} title="Ask Claude Code or Devin to find and change things in this project">Assistant</button>{/if}
    <div class="target">
      <svg viewBox="0 0 16 16" aria-hidden="true"><ellipse cx="8" cy="3.5" rx="5.5" ry="2" /><path d="M2.5 3.5v9c0 1.1 2.5 2 5.5 2s5.5-.9 5.5-2v-9" /></svg>
      {#if targets.length}
        <Select
          label="Environment"
          bare
          controlled
          value={target?.name ?? ''}
          options={[...targets.map((t) => ({ value: t.name, label: t.name })), { value: '\u0000edit', label: 'Edit environments…', action: true }]}
          onchange={(v) => (v === '\u0000edit' ? manage() : selectTarget(v))}
        />
      {:else}
        <button class="link" onclick={() => manage()}>Set up environments</button>
      {/if}
    </div>
    <button class="btn" onclick={pull} title="Compare the project with the target and bring its changes into the project">Pull</button>
    <button class="btn primary" onclick={publish} title="Compare the project with the target and deploy the differences">Publish</button>
  </header>

  <div class="body" class:with-assistant={assistantOpen}>
    <nav class="activity" aria-label="Views">
      {#each [['explorer', 'Project', 'M3 4.5h6l1.5 2H21v13H3z'], ['envs', 'Environments', 'M5 3.5h14v5H5zM5 15.5h14v5H5zM12 8.5v7M9.5 13l2.5 2.5 2.5-2.5'], ['database', 'Database', 'M12 3c4.4 0 8 1.3 8 3s-3.6 3-8 3-8-1.3-8-3 3.6-3 8-3zM4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3'], ['git', 'Source control', 'M6 3v12M18 9a9 9 0 0 1-9 9M21 6a3 3 0 1 1-6 0a3 3 0 1 1 6 0M9 18a3 3 0 1 1-6 0a3 3 0 1 1 6 0'], ['history', 'History', 'M12 7v5l3 2M3.5 12a8.5 8.5 0 1 0 2.5-6L3.5 8.5M3.5 4v4.5H8']] as [id, label, d] (id)}
        <button class:on={activity === id} title={label} aria-label={label} aria-pressed={activity === id} onclick={() => (activity = id as Activity)}>
          <svg viewBox="0 0 24 24"><path {d} /></svg>
        </button>
      {/each}
    </nav>
    <aside class="side">
      {#if activity === 'explorer'}
        <div class="side-head"><span>Project</span><div class="grow"></div><button class="btn ghost tiny" onclick={() => startAdd()} title="New object">+ New</button></div>
        <ObjectTree {files} active={current?.type === 'file' ? current.path : null} onopen={(f) => openFile(f.path)} onadd={(s) => startAdd('TABLE', s)} label="Project objects">
          {#snippet empty()}
            <div class="empty">
              <p>No objects yet.</p>
              <button class="btn" onclick={() => startAdd('SCHEMA', '')}>Add a schema</button>
            </div>
          {/snippet}
        </ObjectTree>
      {:else if activity === 'database'}
        <div class="side-head">
          <span>Database</span>
          <div class="grow"></div>
          {#if target}
            <button class="btn ghost tiny" onclick={() => newQuery()} title="New query on {target.name}">New query</button>
            <button class="btn ghost tiny" onclick={loadDb} disabled={dbLoading} title="Read the database again" aria-label="Refresh">↻</button>
          {/if}
        </div>
        {#if !target}
          <div class="empty"><p>Add a target database to browse it and run queries.</p><button class="btn" onclick={() => manage()}>Add a target</button></div>
        {:else}
          <div class="live"><span class="dot-live" class:bad={!!dbError}></span>{target.name} <span title={mask(target.url)}>{mask(target.url)}</span></div>
          {#if dbLoading}
            <p class="hint"><span class="spinner"></span> Reading the schema…</p>
          {:else if dbError}
            <p class="hint err-text">{dbError}</p>
            <div class="pg-hint"><PgToolsHint error={dbError} onready={loadDb} /></div>
          {:else}
            <ObjectTree files={dbObjects} active={current?.type === 'definition' ? current.path : null} onopen={openDefinition} label="Database objects">
              {#snippet actions(o)}
                {#if o.kind === 'TABLE' || o.kind === 'VIEW'}
                  <button class="act" title="Select the first 100 rows" onclick={() => selectTop(o)}>Top 100</button>
                {/if}
              {/snippet}
              {#snippet empty()}<p class="hint">The database has no objects.</p>{/snippet}
            </ObjectTree>
          {/if}
        {/if}
      {:else if activity === 'envs'}
        <div class="side-head">
          <span>Environments</span><em>{envs.length}</em><div class="grow"></div>
          <button class="btn ghost tiny" onclick={() => manage()}>Edit</button>
        </div>
        <div class="pipeline">
          {#each envs as e, i (i)}
            {@const mine = deployments.filter((d) => deployedTo(d) === e.name)}
            {@const next = envs[i + 1]}
            {@const tr = tracks[e.name]}
            <div class="env" class:on={target?.name === e.name}>
              <button class="env-name" disabled={!isUrl(e.url)} onclick={() => selectTarget(e.name)} title="Make it the current environment">
                {e.name}{#if target?.name === e.name}<span class="cur">current</span>{/if}
              </button>
              {#if isUrl(e.url)}
                <span class="env-url" title={mask(e.url)}>{mask(e.url)}</span>
              {:else if e.provider}
                <span class="env-url" title="Deploy to it with `tuskwright env`: the app does not use plugins yet">{e.provider}: {e.provider_resource_id} · command line only</span>
              {:else}
                <button class="link env-set" onclick={() => manage()}>Set its connection</button>
              {/if}
              {#if mine.length}
                <button class="link-plain env-last" onclick={() => openHistory(mine[0])} title={mine[0]}>
                  Last deployed {historyTitle(mine[0]).split(' → ')[0]} · {mine.length} in all
                </button>
              {:else}
                <span class="env-last none">Nothing deployed yet</span>
              {/if}
              {#if tr?.commit}
                <span class="env-track">
                  Commit <code>{tr.commit}</code>{#if tr.behind}<em class="behind"> · {tr.behind} commit{tr.behind === 1 ? '' : 's'} behind the project</em>{:else if tr.behind === 0}<em> · up to date</em>{/if}
                </span>
              {/if}
              {#if ofEnv(snapshots, e.name).length && isUrl(e.url)}
                <span class="env-track">
                  {#if tr?.drift === 'checking'}Checking for changes made by hand…
                  {:else if tr?.drift === 0}<em class="ok">✓ Matches its last deployment</em>
                  {:else if typeof tr?.drift === 'number'}
                    <em class="drift">{tr.drift} change{tr.drift === 1 ? '' : 's'} made outside Tuskwright</em>
                    <button class="link-plain" onclick={() => rollback(e, ofEnv(snapshots, e.name)[0], '')} title="Return {e.name} to its last deployment">Undo</button>
                    <button class="link-plain" onclick={() => pull2(e)} title="Keep them: bring them into the project">Pull</button>
                  {/if}
                  {#if tr?.drift !== 'checking'}<button class="link-plain" onclick={() => checkDrift(e)}>{tr?.drift === undefined ? 'Check for changes made by hand' : 'Check again'}</button>{/if}
                </span>
              {/if}
              <div class="env-actions">
                <button class="btn tiny" disabled={!isUrl(e.url)} onclick={() => publish2(e)} title="Deploy the project to {e.name}">Publish project</button>
                <button class="btn ghost tiny" disabled={!isUrl(e.url)} onclick={() => pull2(e)} title="Bring changes made in {e.name} into the project">Pull</button>
                {#if mine.length}<button class="btn ghost tiny" disabled={!isUrl(e.url)} onclick={() => (rollingBack = e)} title="Return {e.name} to its schema before a deployment">Roll back…</button>{/if}
              </div>
            </div>
            {#if next}
              <button
                class="promote"
                disabled={!isUrl(e.url) || !isUrl(next.url)}
                onclick={() => promote(e, next)}
                title="Compare {next.name} with {e.name} and deploy the schema, the data or both">
                <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 2v11M4 9l4 4 4-4" /></svg> Promote to {next.name}
              </button>
            {/if}
          {:else}
            <p class="hint">Environments are the databases your changes move through, such as develop, staging and prod.</p>
            <button class="btn" onclick={() => manage()}>Set up environments</button>
          {/each}
        </div>
      {:else if activity === 'git'}
        <div class="side-head"><span>Source control</span></div>
        <GitPanel {dir} stamp={gitStamp} beforecommit={saveAll} ondiff={openDiff} oncommit={openCommit} onchanged={reloadFromDisk} />
      {:else}
        <div class="side-head"><span>Queries</span><em>{queries.length}</em><div class="grow"></div>{#if queries.length}<button class="btn ghost tiny" onclick={clearQueryHistory}>Clear</button>{/if}</div>
        <div class="history-list">
          {#each queries as q (q.at)}
            <button class="hrow" onclick={() => rerun(q)} title={q.sql}>
              <span class="sql">{q.sql.replace(/\s+/g, ' ').slice(0, 120)}</span>
              <span class="meta"><b class:bad={!q.ok}>{q.ok ? '✓' : '✕'}</b> {q.target} · {ago(q.at)} · {q.millis} ms</span>
            </button>
          {:else}
            <p class="hint">Queries you run are kept here, on this computer.</p>
          {/each}
        </div>
        <div class="side-head"><span>Deployments</span><em>{deployments.length}</em></div>
        <div class="history-list">
          {#each deployments as d (d)}
            <button class="hrow" class:on={active === 'h:' + d} onclick={() => openHistory(d)} title={d}>
              <span class="sql">{historyTitle(d)}</span>
            </button>
          {:else}
            <p class="hint">Every script you publish is kept in the project, in <code>.tuskwright/deployments</code>: the migration history of each target.</p>
          {/each}
        </div>
      {/if}
    </aside>

    <section class="main">
      {#if tabs.length}
        <div class="tabstrip" role="tablist">
          {#each tabs as t (t.id)}
            <div class="tab" class:on={active === t.id} class:changes={t.type === 'changes'} role="tab" aria-selected={active === t.id}>
              <button class="tab-label" onclick={() => (active = t.id)} title={'path' in t ? t.path : t.title}>{t.title}</button>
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
              <li><strong>Database</strong> (left bar) browses the target database and runs queries; <strong>Source control</strong> commits the project with git; <strong>History</strong> keeps your queries and every deployment.</li>
            </ul>
          </div>
        {:else if current.type === 'file'}
          {@const t = current}
          <div class="file-bar">
            <span class="path">{t.path}</span>
            <div class="grow"></div>
            <span class="muted small">{dirty(t) ? 'Unsaved · Ctrl+S' : 'Saved'}</span>
            <button class="btn ghost icon" onclick={() => fileEl?.undo?.()} title="Undo (Ctrl+Z)" aria-label="Undo">
              <svg viewBox="0 0 16 16"><path d="M3.5 6.5h6a3.5 3.5 0 0 1 0 7H6M3.5 6.5 6.5 3.5M3.5 6.5l3 3" /></svg>
            </button>
            <button class="btn ghost icon" onclick={() => fileEl?.redo?.()} title="Redo (Ctrl+Y)" aria-label="Redo">
              <svg viewBox="0 0 16 16"><path d="M12.5 6.5h-6a3.5 3.5 0 0 0 0 7H10M12.5 6.5 9.5 3.5M12.5 6.5l-3 3" /></svg>
            </button>
            <button class="btn ghost" disabled={!dirty(t)} onclick={() => ((t.text = t.saved), editorRev++)} title="Throw away the edits since the last save">Revert</button>
            <button class="btn ghost" onclick={() => (deleting = t.path)}>Delete</button>
            <button class="btn" disabled={!dirty(t)} onclick={() => saveTab(t)}>Save</button>
          </div>
          <div class="editor">
            {#key `${t.id}:${editorRev}`}
              <div class="fill" bind:this={fileEl} use:sqlEditor={{ doc: t.text, onchange: (x) => (t.text = x), onsave: () => saveTab(t) }}></div>
            {/key}
          </div>
        {:else if current.type === 'history'}
          <div class="file-bar"><span class="path">{current.path}</span><div class="grow"></div><span class="muted small">Read only</span></div>
          <div class="editor"><div class="fill" use:sqlView={current.text}></div></div>
        {:else if current.type === 'query'}
          {@const t = current}
          {#key t.id}
            <QueryPane url={t.target.url} target={t.target.name} bind:sql={t.sql} autorun={t.autorun} />
          {/key}
        {:else if current.type === 'definition'}
          {@const t = current}
          <div class="file-bar">
            <span class="path">{t.target.name} · {t.path}</span>
            <div class="grow"></div>
            {#if files.some((f) => f.path === t.path)}
              <button class="btn ghost" onclick={() => openFile(t.path)}>Open project file</button>
            {:else}
              <span class="muted small">Not in the project</span>
            {/if}
            <button class="btn" onclick={() => newQuery(t.text)}>Edit as query</button>
          </div>
          <div class="editor"><div class="fill" use:sqlView={t.text}></div></div>
        {:else if current.type === 'diff'}
          {@const t = current}
          <div class="file-bar"><span class="path">{t.path}</span><div class="grow"></div><span class="muted small">Last commit ← → working copy</span></div>
          <div class="editor">{#key t.id}<div class="fill" use:mergeView={{ a: t.head, b: t.work }}></div>{/key}</div>
        {:else if current.type === 'commit'}
          <div class="editor"><div class="fill" use:sqlView={current.text}></div></div>
        {:else if current.type === 'docs'}
          {#key current.id}<SchemaDocs {dir} title="{name} schema" onsaved={refresh} onopen={openTable} />{/key}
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
                sources={targets.filter((x) => x.url !== t.target.url)}
                job={{ dir, project: name, targetName: t.target.name }}
                ondeployed={(sql) => recordDeployment(t.target, sql)}
              />
            {:else if t.mode === 'promote' && t.from}
              {@const from = t.from}
              <Changes
                a={t.target.url}
                b={from.url}
                heading="Promote {from.name} to {t.target.name}"
                aLabel="{t.target.name} · database"
                bLabel="{from.name} · database"
                sources={[from, ...targets.filter((x) => x.url !== t.target.url && x.url !== from.url)]}
                promoteFrom={from}
                job={{ dir, project: name, targetName: t.target.name, from: from.name, commit: tracks[from.name]?.commit ?? '' }}
                ondeployed={(sql) => recordDeployment(t.target, `-- Promoted from ${from.name}\n\n${sql}`, tracks[from.name]?.commit ?? '')}
              />
            {:else if t.mode === 'rollback' && t.snapshot}
              <Changes
                a={t.target.url}
                b="{dir}/{t.snapshot}"
                heading="Roll back {t.target.name} to {historyTitle(t.snapshot).split(' → ')[0]}"
                aLabel="{t.target.name} · database"
                bLabel="before {t.before ? historyTitle(t.before).split(' → ')[0] : 'the changes'} · snapshot"
                job={{ dir, project: name, targetName: t.target.name }}
                ondeployed={(sql) => recordDeployment(t.target, `-- Rolled back to ${t.snapshot}${t.before ? ` (before ${t.before})` : ''}\n\n${sql}`, t.commit ?? '')}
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

      {#if terminalOpen}
        <div class="terminal" style:height="{terminalHeight}px">
          <div class="term-grip" role="separator" aria-orientation="horizontal" aria-label="Resize the terminal" onpointerdown={dragTerminal}></div>
          <div class="section-head">
            <span>Terminal</span><em title={dir}>{dir}</em>
            <div class="grow"></div>
            {#if terminalExit}<span class="exit">{terminalExit}</span>{/if}
            <button class="btn ghost" onclick={restartTerminal} title="Start a new shell">Restart</button>
            <button class="btn ghost" onclick={() => (terminalOpen = false)} title="Close (Ctrl+`)">Close</button>
          </div>
          {#key terminalRun}
            <Terminal {dir} onexit={(why) => (terminalExit = why)} />
          {/key}
        </div>
      {/if}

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
    {#if assistantUsed}
      <aside class="assistant" hidden={!assistantOpen}>
        <AgentChat {dir} onchanged={reloadFromDisk} onclose={() => (assistantOpen = false)} />
      </aside>
    {/if}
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
    {#if target}<span class="where" title={mask(target.url)}>Environment: {target.name} · {mask(target.url)}</span>{/if}
    <div class="grow"></div>
    {#if migrating() && jobs.job}
      {@const j = jobs.job}
      {@const done = j.progress?.tables.reduce((n, t) => n + t.done, 0) ?? 0}
      {@const all = j.plan.tables.reduce((n, t) => n + t.batches.length, 0)}
      <span class="job" role="status">
        <span class="spinner"></span>
        Migrating data into {j.meta.targetName}{j.meta.dir === dir ? '' : ` (${j.meta.project})`} · {j.progress?.phase ?? 'schema'} · {done}/{all} batches
        {#if j.meta.dir === dir}<button class="link-plain" onclick={viewJob}>View</button>{/if}
        <button class="link-plain" onclick={stopJob} disabled={j.stopping}>{j.stopping ? 'Stopping…' : 'Stop'}</button>
      </span>
    {/if}
    {#if canTerminal}
      <button class="link-plain term-toggle" class:on={terminalOpen} onclick={toggleTerminal} title="A shell in the project folder (Ctrl+`)">
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M2.5 3.5h11v9h-11zM5 6.5l2 1.5-2 1.5M8.5 10h2.5" /></svg> Terminal
      </button>
    {/if}
  </footer>
</div>

{#if managing}
  <Modal title="Environments" wide onclose={() => (managing = false)}>
    <p>The databases this project moves through, in order. Publish and Pull work with the current one; Promote moves changes from one to the next.</p>
    <EnvEditor bind:envs={draft} />
    {#snippet foot()}
      {#if draftError}<span class="err">{draftError}</span>{/if}
      <button class="btn" onclick={() => (managing = false)}>Cancel</button>
      <button class="btn primary" disabled={!!draftError} onclick={saveEnvironments}>Save</button>
    {/snippet}
  </Modal>
{/if}

{#if rollingBack}
  {@const e = rollingBack}
  <Modal title="Roll back {e.name}" wide onclose={() => (rollingBack = null)}>
    <p>Pick a deployment: {e.name} gets back the schema it had just before it. You see the script and confirm it before it runs. Rows a deployment removed do not come back.</p>
    <ul class="rollbacks">
      {#each deployments.filter((d) => deployedTo(d) === e.name) as d (d)}
        {@const snap = snapshotBefore(e.name, d)}
        <li>
          <button class="link-plain" onclick={() => openHistory(d)} title="See what it deployed">{historyTitle(d).split(' → ')[0]}</button>
          <div class="grow"></div>
          {#if snap}
            <button class="btn tiny" onclick={() => rollback(e, snap, d)}>Roll back to before it</button>
          {:else}
            <span class="muted small" title="Deployed before Tuskwright kept snapshots">No snapshot from before it</span>
          {/if}
        </li>
      {/each}
    </ul>
    {#snippet foot()}<button class="btn" onclick={() => (rollingBack = null)}>Cancel</button>{/snippet}
  </Modal>
{/if}

{#if adding}
  <Modal title="New object" onclose={() => (adding = false)}>
    <div class="grid2">
      <label class="plain">
        <span>Type</span>
        <Select
          bind:value={newKind}
          label="Type"
          wide
          options={[...objectKinds.map((k) => ({ value: k, label: sentence(k), group: 'Objects' })), ...childKinds.map((k) => ({ value: k, label: sentence(k), group: 'On a table or view' }))]}
        />
      </label>
      {#if isChild}
        <label class="plain">
          <span>Table or view</span>
          <Select bind:value={newOn} label="Table or view" wide options={relations.map((r) => ({ value: r.path, label: `${r.schema}.${r.name}` }))} />
        </label>
      {:else if needsSchema}
        <label class="plain">
          <span>Schema</span>
          <input bind:value={newSchema} list="schemas" spellcheck="false" />
          <datalist id="schemas">{#each schemaNames as s (s)}<option value={s}></option>{/each}</datalist>
        </label>
      {/if}
    </div>
    <label class="plain">
      <span>Name</span>
      <input
        bind:value={newObjName}
        spellcheck="false"
        list={newKind === 'EXTENSION' ? 'extensions' : undefined}
        placeholder={newKind === 'EXTENSION' ? 'e.g. vector, postgis, pg_trgm' : ''}
        onkeydown={(e) => e.key === 'Enter' && newObjName.trim() && addObject()}
      />
      <datalist id="extensions">{#each extensions as [x, about] (x)}<option value={x}>{about}</option>{/each}</datalist>
    </label>
    {#if newKind === 'EXTENSION'}
      <p>The extension must be installed on the database server. Its types, operators and index methods (such as <code>vector(1536)</code> with <code>hnsw</code>) can then be used in any object.</p>
    {/if}
    <p>{isChild ? 'Adds the template to the end of the table’s file and opens it.' : 'Creates the file from a template at its place in the project and opens it.'}</p>
    {#snippet foot()}
      <button class="btn" onclick={() => (adding = false)}>Cancel</button>
      <button class="btn primary" disabled={!newObjName.trim() || (needsSchema && !newSchema.trim()) || (isChild && !newOn)} onclick={addObject}>Create</button>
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
  .proj strong { font-size: 14.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .proj span { font: 11px var(--mono); color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 40vw; }
  .grow { flex: 1; }
  .target { display: flex; align-items: center; gap: 6px; height: 30px; padding: 0 4px 0 10px; border: 1px solid var(--border); border-radius: 7px; color: var(--accent); }
  .target :global(.trigger) { max-width: 180px; font-weight: 500; }
  .link { border: 0; background: none; color: var(--accent); font-size: 12.5px; padding: 0 6px; }

  .body { display: grid; grid-template-columns: 44px clamp(240px, 24vw, 300px) minmax(0, 1fr); flex: 1; min-height: 0; }
  .body.with-assistant { grid-template-columns: 44px clamp(200px, 20vw, 300px) minmax(0, 1fr) clamp(290px, 28vw, 400px); }
  .assistant { min-width: 0; min-height: 0; background: var(--surface); border-left: 1px solid var(--border); }
  .assistant[hidden] { display: none; }
  .activity { display: flex; flex-direction: column; gap: 2px; padding: 6px 4px; background: var(--surface-2); border-right: 1px solid var(--border); }
  .activity button { width: 36px; height: 36px; display: grid; place-items: center; border: 0; border-radius: 8px; background: none; color: var(--muted); position: relative; }
  .activity button:hover { color: var(--text); background: var(--hover); }
  .activity button.on { color: var(--accent); background: var(--accent-soft); }
  .activity svg { width: 20px; height: 20px; fill: none; stroke: currentColor; stroke-width: 1.5; stroke-linecap: round; stroke-linejoin: round; }
  .side { display: flex; flex-direction: column; min-height: 0; min-width: 0; background: var(--surface); border-right: 1px solid var(--border); }
  .side-head { display: flex; align-items: center; gap: 6px; padding: 8px 8px 4px 12px; font-size: 11px; font-weight: 600; letter-spacing: 0.06em; text-transform: uppercase; color: var(--muted); flex: none; }
  .side-head em { font-style: normal; color: var(--faint); }
  .tiny { height: 22px; padding: 0 7px; font-size: 11.5px; text-transform: none; letter-spacing: 0; font-weight: 500; }
  .live { display: flex; flex-wrap: wrap; align-items: center; gap: 0 6px; padding: 2px 12px 0; font-size: 12.5px; font-weight: 600; min-width: 0; white-space: nowrap; }
  .live span:last-child { max-width: 100%; font: 400 11px var(--mono); color: var(--faint); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dot-live { width: 7px; height: 7px; border-radius: 50%; background: var(--added); flex: none; }
  .dot-live.bad { background: var(--danger); }
  .pg-hint { padding: 0 12px 8px; }
  .err-text { color: var(--danger) !important; white-space: pre-wrap; overflow-wrap: anywhere; font-family: var(--mono); }
  .empty { padding: 24px 16px; color: var(--muted); display: grid; gap: 10px; justify-items: start; }
  .empty p { margin: 0; }
  .history-list { overflow: auto; padding-bottom: 8px; flex: 1; min-height: 0; }
  .hrow { display: grid; gap: 1px; width: 100%; padding: 5px 12px; border: 0; background: none; text-align: left; }
  .hrow:hover { background: var(--hover); }
  .hrow.on { background: var(--accent-soft); }
  .hrow .sql { font: 12px var(--mono); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .hrow .meta { font-size: 11px; color: var(--faint); }
  .hrow b { color: var(--added); }
  .hrow b.bad { color: var(--danger); }
  .hint { margin: 0; padding: 4px 12px 8px; font-size: 12px; color: var(--faint); }
  .hint code { font: 11px var(--mono); }
  .section-head { display: flex; align-items: center; gap: 8px; padding: 8px 12px; font-size: 11px; font-weight: 600; letter-spacing: 0.06em; text-transform: uppercase; color: var(--muted); }
  .section-head em { font-style: normal; color: var(--faint); }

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
  .file-bar { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 8px; padding: 6px 12px; border-bottom: 1px solid var(--border); background: var(--surface); }
  .path { font: 12px var(--mono); color: var(--muted); min-width: 0; overflow-wrap: anywhere; }
  .file-bar svg { width: 15px; height: 15px; fill: none; stroke: currentColor; stroke-width: 1.5; stroke-linecap: round; stroke-linejoin: round; }
  .muted { color: var(--muted); }
  .small { font-size: 12px; white-space: nowrap; }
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
  .status-strip > * { flex: none; }
  .status-strip > .grow { flex: 1; }
  .status-strip > .where { flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; }
  .status-strip { white-space: nowrap; display: flex; gap: 16px; align-items: center; height: 24px; padding: 0 12px; font-size: 11.5px; color: var(--muted); background: var(--surface-2); border-top: 1px solid var(--border); }
  .link-plain { border: 0; background: none; padding: 0; font-size: 11.5px; color: var(--added); }
  .link-plain.bad { color: var(--danger); }

  .terminal { position: relative; display: flex; flex-direction: column; flex: none; min-height: 100px; border-top: 1px solid var(--border); background: var(--surface); }
  .terminal .section-head { padding: 4px 8px 2px 12px; }
  .terminal .section-head em { font: 400 11px var(--mono); text-transform: none; letter-spacing: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
  .terminal .section-head .btn { height: 22px; padding: 0 8px; font-size: 11.5px; text-transform: none; letter-spacing: 0; font-weight: 500; }
  .exit { font-weight: 400; text-transform: none; letter-spacing: 0; color: var(--faint); }
  .term-grip { position: absolute; top: -3px; left: 0; right: 0; height: 6px; cursor: row-resize; z-index: 3; }
  .term-grip:hover { background: color-mix(in srgb, var(--accent) 40%, transparent); }
  .term-toggle { display: inline-flex; align-items: center; gap: 5px; color: var(--muted); }
  .term-toggle:hover, .term-toggle.on { color: var(--accent); }
  .term-toggle svg { width: 13px; height: 13px; fill: none; stroke: currentColor; stroke-width: 1.4; stroke-linecap: round; stroke-linejoin: round; }

  .plain { display: grid; gap: 4px; }
  .plain span { font-size: 11px; font-weight: 600; letter-spacing: 0.06em; text-transform: uppercase; color: var(--muted); }
  .plain :global(.trigger) { --h: 34px; font-weight: 400; }
  .plain input { height: 34px; padding: 0 10px; border: 1px solid var(--border); border-radius: 8px; background: var(--surface); font: 12.5px var(--mono); outline: 0; }
  .plain input:focus { border-color: var(--accent); }
  .grid2 { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }
  code { font: 12px var(--mono); color: var(--text); }
  .job { display: inline-flex; align-items: center; gap: 8px; color: var(--accent-strong); font-weight: 600; }
  .job .link-plain { text-decoration: underline; }
  .pipeline { display: grid; gap: 2px; padding: 4px 10px 12px; overflow: auto; }
  .env { display: grid; gap: 3px; padding: 9px 10px; border: 1px solid var(--border); border-radius: 10px; background: var(--surface); }
  .env.on { background: var(--accent-soft); border-color: color-mix(in srgb, var(--accent) 35%, var(--border)); }
  .env-name { border: 0; background: none; padding: 0; text-align: left; font-weight: 700; font-size: 13px; color: var(--text); display: flex; align-items: center; gap: 6px; }
  .env-name:disabled { color: var(--muted); }
  .cur { font: 600 10px var(--sans, inherit); padding: 1px 6px; border-radius: 9px; background: var(--accent-soft); color: var(--accent-strong); }
  .env-url { font: 11px var(--mono); color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .env-set { justify-self: start; padding: 0; }
  .env-last { justify-self: start; text-align: left; color: var(--muted); }
  .env-last.none { font-size: 11.5px; color: var(--faint); }
  .env-actions { display: flex; gap: 4px; margin-top: 4px; flex-wrap: wrap; }
  .env-track { font-size: 11.5px; color: var(--muted); display: flex; flex-wrap: wrap; gap: 4px; align-items: baseline; }
  .env-track em { font-style: normal; }
  .env-track .behind, .env-track .drift { color: var(--changed); font-weight: 600; }
  .env-track .ok { color: var(--accent-strong); }
  .env-track .link-plain { text-decoration: underline; font-size: 11.5px; }
  .rollbacks { list-style: none; margin: 0; padding: 0; display: grid; gap: 4px; }
  .rollbacks li { display: flex; align-items: center; gap: 8px; padding: 6px 8px; border: 1px solid var(--border); border-radius: 8px; }
  .promote { display: flex; align-items: center; justify-content: center; gap: 6px; margin: 2px 0; padding: 5px; border: 1px dashed var(--border-strong); border-radius: 8px; background: none; color: var(--accent); font-size: 12px; font-weight: 600; }
  .promote:hover:not(:disabled) { background: var(--accent-soft); }
  .promote:disabled { color: var(--faint); }
  .promote svg { width: 13px; height: 13px; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; }
  .err { color: var(--danger); font-size: 12.5px; margin-right: auto; align-self: center; }
</style>
