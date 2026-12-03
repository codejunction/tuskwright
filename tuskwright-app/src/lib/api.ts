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
  info: () => call<{ mode: string; version: string }>('info'),
  compare: (a: string, b: string, options: Options) => call<Compared>('compare', { a, b, options }),
  objectSql: (id: number) => call<{ a: string | null; b: string | null }>('objectSql', { id }),
  script: (ids: number[], options: Options) => call<Script>('script', { ids, options }),
  deploy: (sql: string) => call<unknown>('deploy', { sql }),
  updateProject: (ids: number[]) => call<{ files: number }>('updateProject', { ids }),
  exportProject: (source: string, dir: string) => call<{ files: number }>('exportProject', { source, dir })
};

/** Project management (`tuskwright::workspace`). */
const ws = <T,>(cmd: string, args: Record<string, string>) => call<T>(cmd, args, true);
export const project = {
  isProject: (dir: string) => ws<boolean>('isProject', { dir }),
  create: (dir: string) => ws<object>('createProject', { dir }),
  files: (dir: string) => ws<ProjectFile[]>('projectFiles', { dir }),
  read: (dir: string, path: string) => ws<{ text: string }>('readFile', { dir, path }).then((r) => r.text),
  write: (dir: string, path: string, text: string) => ws<object>('writeFile', { dir, path, text }),
  remove: (dir: string, path: string) => ws<object>('deleteFile', { dir, path }),
  newObject: (dir: string, kind: string, schema: string, name: string) =>
    ws<{ path: string }>('newObject', { dir, kind, schema, name }).then((r) => r.path),
  build: (dir: string) => ws<Build>('buildProject', { dir }),
  recordDeployment: (dir: string, stamp: string, target: string, text: string) =>
    ws<{ path: string }>('recordDeployment', { dir, stamp, target, text }).then((r) => r.path),
  deployments: (dir: string) => ws<string[]>('deployments', { dir })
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
    const path = await save({ defaultPath: name, filters: [{ name: 'SQL', extensions: ['sql'] }] });
    if (!path) return false;
    await call('saveText', { path, text });
    return true;
  }
  const url = URL.createObjectURL(new Blob([text], { type: 'text/sql' }));
  const a = Object.assign(document.createElement('a'), { href: url, download: name });
  a.click();
  URL.revokeObjectURL(url);
  return true;
}
