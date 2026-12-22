// One API for both shells: Tauri commands on the desktop, `/api/<command>` over HTTP when
// the UI is served by `tuskwright serve`.

export type Change = 'added' | 'removed' | 'changed';
export interface Node {
  id: number;
  parent: number | null;
  name: string;
  kind: string;
  change: Change;
  schema: string | null;
}
export interface Compared {
  nodes: Node[];
  aKind: SourceKind;
  bKind: SourceKind;
  millis: number;
}
export type SourceKind = 'database' | 'project' | 'dump';
export interface Script {
  sql: string;
  dangers: string[];
  /** Indexes built concurrently, on their own after the rest. */
  builds: number;
}
export interface Options {
  transaction: boolean;
  ifExists: boolean;
  concurrently: boolean;
  dropBeforeCreate: boolean;
  commentsToEnd: boolean;
  notValid: boolean;
  noCheckBodies: boolean;
  ignoreColumnOrder: boolean;
  ignorePrivileges: boolean;
  /** A data copy follows: new indexes, triggers and foreign keys go after it. */
  data?: boolean;
}

export interface ProjectFile {
  path: string;
  schema: string | null;
  kind: string;
  name: string;
}
export interface Problem {
  path: string | null;
  message: string;
}
export interface Build {
  problems: Problem[];
  objects: number;
  millis: number;
}

export const isDesktop = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

const snake = (s: string) => s.replace(/[A-Z]/g, (c) => '_' + c.toLowerCase());

function token(): string {
  const fromUrl = new URLSearchParams(location.search).get('token');
  if (fromUrl) {
    sessionStorage.setItem('tuskwright-token', fromUrl);
    history.replaceState(null, '', location.pathname);
    return fromUrl;
  }
  return sessionStorage.getItem('tuskwright-token') ?? '';
}

async function call<T>(cmd: string, args: Record<string, unknown> = {}, workspace = false): Promise<T> {
  if (isDesktop) {
    const { invoke } = await import('@tauri-apps/api/core');
    return workspace ? invoke<T>('workspace', { cmd, args }) : invoke<T>(snake(cmd), args);
  }
  const res = await fetch(`/api/${cmd}`, {
    method: 'POST',
    headers: { 'content-type': 'application/json', 'x-tuskwright-token': token() },
    body: JSON.stringify(args)
  });
  const body = await res.json().catch(() => ({ error: res.statusText }));
  if (!res.ok) throw new Error(body.error ?? res.statusText);
  return body as T;
}

export const api = {
  info: () => call<{ mode: string; version: string; terminal?: boolean }>('info'),
  compare: (a: string, b: string, options: Options) => call<Compared>('compare', { a, b, options }),
  objectSql: (id: number) => call<{ a: string | null; b: string | null }>('objectSql', { id }),
  script: (ids: number[], options: Options) => call<Script>('script', { ids, options }),
  /** `unfinished`: why it stopped, when only the part before that is deployed. */
  deploy: (sql: string) => call<{ unfinished: string | null }>('deploy', { sql }),
  /** Plans copying a database's rows into A (the session's target), whose schema becomes B's. */
  dataPlan: (source: string, options: DataOptions) => call<DataPlan>('dataPlan', { source, options }),
  updateProject: (ids: number[]) => call<{ files: number }>('updateProject', { ids }),
  exportProject: (source: string, dir: string) => call<{ files: number }>('exportProject', { source, dir }),
  /** Which pg_dump is used, and the download of the PostgreSQL client tools. */
  pgTools: () => call<PgTools>('pgTools', {}, true),
  pgToolsInstall: () => call<PgTools>('pgToolsInstall', {}, true)
};
export type PgTools = { pgDump: string; version: string | null; downloaded: boolean; available: string; canInstall: boolean };

/** Project management (`tuskwright::workspace`). */
const ws = <T,>(cmd: string, args: Record<string, unknown>) => call<T>(cmd, args, true);
export const project = {
  /** pgCodeKeeper's ignore list, which Tuskwright does not read yet (ADR-030). */
  hasIgnoreList: (dir: string) => ws<boolean>('hasIgnoreList', { dir }),
  isProject: (dir: string) => ws<boolean>('isProject', { dir }),
  create: (dir: string) => ws<object>('createProject', { dir }),
  files: (dir: string) => ws<ProjectFile[]>('projectFiles', { dir }),
  read: (dir: string, path: string) => ws<{ text: string }>('readFile', { dir, path }).then((r) => r.text),
  write: (dir: string, path: string, text: string) => ws<object>('writeFile', { dir, path, text }),
  remove: (dir: string, path: string) => ws<object>('deleteFile', { dir, path }),
  /** `on`: the table or view file a child object (index, constraint, trigger, policy) goes into. */
  newObject: (dir: string, kind: string, schema: string, name: string, on = '') =>
    ws<{ path: string }>('newObject', { dir, kind, schema, name, path: on }).then((r) => r.path),
  build: (dir: string) => ws<Build>('buildProject', { dir }),
  recordDeployment: (dir: string, stamp: string, target: string, text: string) =>
    ws<{ path: string }>('recordDeployment', { dir, stamp, target, text }).then((r) => r.path),
  deployments: (dir: string) => ws<string[]>('deployments', { dir })
};

/** A statement that loses data, and how many rows hold data there (`null`: not counted). */
export type Loss = { danger: string; object: string; rows: number | null };
/** Environment tracking (ADR-023): schema snapshots, drift, rollback, commits. */
export const envApi = {
  snapshots: (dir: string) => ws<string[]>('snapshots', { dir }),
  snapshot: (dir: string, name: string, url: string) => ws<{ path: string }>('snapshot', { dir, name, target: url }).then((r) => r.path),
  drift: (dir: string, path: string, url: string) => ws<{ differences: number }>('drift', { dir, path, target: url }).then((r) => r.differences),
  losses: (sql: string, url = '') => ws<Loss[]>('losses', { text: sql, target: url }),
  head: (dir: string) => ws<{ hash: string; dirty: boolean } | null>('gitHeadCommit', { dir }),
  behind: (dir: string, from: string, to: string) => ws<number | null>('gitBehind', { dir, from, to })
};

/** A live database object, as the project file it would be. */
export type DbObject = ProjectFile & { sql: string };
export type ResultSet = { columns: string[]; rows: (string | null)[][]; count: number; truncated: boolean };
export type QueryRun = { sets: ResultSet[]; error: string | null; position: number | null; millis: number };

/** The live database view (`tuskwright::dbtools`). */
export const db = {
  objects: (url: string) => ws<DbObject[]>('dbObjects', { target: url }),
  /** `id` names the run for `cancel`. */
  query: (url: string, sql: string, id = '') => ws<QueryRun>('runQuery', { target: url, text: sql, id }),
  cancel: (id: string) => ws<object>('cancelQuery', { id })
};

export type GitChange = { path: string; status: string };
export type GitStatus = { repo: boolean; branch: string; sync: string; changes: GitChange[] };
export type Commit = { hash: string; author: string; date: string; subject: string };
export type Branches = { current: string; local: string[]; remote: string[] };

/** Source control of a project (`tuskwright::git`). */
const text = (p: Promise<{ text: string }>) => p.then((r) => r.text);
export const git = {
  status: (dir: string) => ws<GitStatus>('gitStatus', { dir }),
  head: (dir: string, path: string) => text(ws('gitHead', { dir, path })),
  commit: (dir: string, message: string) => text(ws('gitCommit', { dir, text: message })),
  log: (dir: string, path = '') => ws<Commit[]>('gitLog', { dir, path }),
  show: (dir: string, hash: string) => text(ws('gitShow', { dir, stamp: hash })),
  init: (dir: string) => text(ws('gitInit', { dir })),
  pull: (dir: string) => text(ws('gitPull', { dir })),
  push: (dir: string) => text(ws('gitPush', { dir })),
  branches: (dir: string) => ws<Branches>('gitBranches', { dir }),
  switch: (dir: string, name: string) => text(ws('gitSwitch', { dir, name })),
  newBranch: (dir: string, name: string) => text(ws('gitNewBranch', { dir, name })),
  /** Back to the last commit; `path` empty: every change in the project. */
  discard: (dir: string, path = '') => text(ws('gitDiscard', { dir, path }))
};

export type DataOptions = { tables: string[]; workers: number; batchRows: number; truncate: boolean; skipTriggers: boolean; asIs?: boolean };
/** Pages `from..to`; `to` null: to the end. */
export type Batch = { from: number; to: number | null };
export type TablePlan = {
  schema: string;
  name: string;
  columns: string[];
  /** Estimated; -1: no statistics. */
  rows: number;
  pages: number;
  level: number;
  batches: Batch[];
  sequences: string[];
  targetRows: boolean;
  notes: string[];
};
export type DataPlan = { options: DataOptions; tables: TablePlan[]; skipped: string[]; warnings: string[]; sourceVersion: number };
export type DataProgress = {
  phase: string;
  tables: { table: string; rows: number; batches: number; done: number }[];
  finished: boolean;
  error: string | null;
  millis: number;
};

/** Data migration with the schema (`tuskwright::datamove`). `sql`: the script made with `data: true`. */
export const data = {
  script: (plan: DataPlan, sql: string) => ws<{ text: string }>('dataScript', { data: { plan, sql } }).then((r) => r.text),
  run: (source: string, target: string, plan: DataPlan, sql: string, meta: unknown) =>
    ws<{ id: string }>('dataRun', { data: { source, target, plan, sql, meta } }).then((r) => r.id),
  /** The latest run, running or finished (ADR-021). */
  current: <M>() =>
    ws<{ run: { id: string; source: string; target: string; plan: DataPlan; meta: M; progress: DataProgress } | null }>('dataCurrent', {}).then(
      (r) => r.run
    ),
  progress: (id: string) => ws<DataProgress>('dataProgress', { id }),
  stop: (id: string) => ws<object>('dataStop', { id })
};

export type AgentOption = { optionId: string; name: string; kind: string };
export type AgentEvent = {
  type: 'ready' | 'text' | 'tool' | 'ask' | 'done' | 'exit';
  text?: string | null;
  id?: string;
  title?: string | null;
  status?: string | null;
  key?: string;
  options?: AgentOption[];
  error?: string | null;
};
/** An AI assistant (Devin or Claude Code) in a project folder (`tuskwright::agent`), read by long polling. */
export const agent = {
  start: (dir: string, kind: string) => ws<{ id: string }>('agentStart', { dir, kind }).then((r) => r.id),
  send: (id: string, text: string) => ws<object>('agentSend', { id, text }),
  read: (id: string) => ws<{ events: AgentEvent[]; closed: boolean }>('agentRead', { id }),
  answer: (id: string, key: string, option: string) => ws<object>('agentAnswer', { id, key, option }),
  cancel: (id: string) => ws<object>('agentCancel', { id }),
  close: (id: string) => ws<object>('agentClose', { id })
};

/** A shell in a folder (`tuskwright::terminal`), read by long polling. */
export const term = {
  open: (dir: string, cols: number, rows: number) => ws<{ id: string }>('termOpen', { dir, cols, rows }).then((r) => r.id),
  write: (id: string, text: string) => ws<object>('termWrite', { id, text }),
  read: (id: string) => ws<{ text: string; closed: boolean }>('termRead', { id }),
  resize: (id: string, cols: number, rows: number) => ws<object>('termResize', { id, cols, rows }),
  close: (id: string) => ws<object>('termClose', { id })
};

/** Native pickers on the desktop; the web UI takes typed paths instead. */
export async function pick(kind: 'project' | 'dump'): Promise<string | null> {
  if (!isDesktop) return null;
  const { open } = await import('@tauri-apps/plugin-dialog');
  const r = await open(
    kind === 'project'
      ? { directory: true, title: 'Choose a project folder' }
      : { filters: [{ name: 'SQL', extensions: ['sql'] }], title: 'Choose a SQL dump' }
  );
  return typeof r === 'string' ? r : null;
}

/** Saves text: a native save dialog on the desktop, a download in the browser. */
export async function saveText(name: string, text: string): Promise<boolean> {
  if (isDesktop) {
    const { save } = await import('@tauri-apps/plugin-dialog');
    const ext = name.split('.').pop() ?? 'sql';
    const path = await save({ defaultPath: name, filters: [{ name: ext.toUpperCase(), extensions: [ext] }] });
    if (!path) return false;
    await call('saveText', { path, text });
    return true;
  }
  const url = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
  const a = Object.assign(document.createElement('a'), { href: url, download: name });
  a.click();
  URL.revokeObjectURL(url);
  return true;
}

export type ColumnDoc = { name: string; type: string; nullable: boolean; default: string | null; comment: string | null; pk: boolean; references: string | null };
export type TableDoc = { name: string; comment: string | null; columns: ColumnDoc[]; foreign_keys: { name: string; columns: string[]; table: string; refs: string[] }[]; other: string[] };
export type SchemaDoc = {
  name: string;
  comment: string | null;
  tables: TableDoc[];
  views: { name: string; comment: string | null; materialized: boolean; columns: string[] }[];
  functions: { name: string; kind: string; comment: string | null }[];
};
/** Schema docs of a project, database or dump (ADR-024), with the same as Markdown. */
export const schemaDocs = (source: string, title: string) =>
  ws<{ docs: { schemas: SchemaDoc[] }; markdown: string }>('schemaDocs', { target: source, name: title });
