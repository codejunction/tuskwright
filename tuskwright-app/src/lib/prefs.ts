// Per-viewer settings in localStorage (desktop: the app's own storage).
import type { Options } from './api';

export function load<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(key);
    return v ? (JSON.parse(v) as T) : fallback;
  } catch {
    return fallback;
  }
}

export function store(key: string, v: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {
    /* private mode */
  }
}

/** Most recent first, without duplicates. */
export function pushRecent(key: string, item: string, max = 12): string[] {
  const list = [item, ...load<string[]>(key, []).filter((r) => r !== item)].slice(0, max);
  store(key, list);
  return list;
}

export const defaultOptions: Options = {
  transaction: true,
  ifExists: false,
  concurrently: false,
  dropBeforeCreate: false,
  commentsToEnd: false,
  notValid: false,
  noCheckBodies: false,
  ignoreColumnOrder: false,
  ignorePrivileges: false
};

export const optionLabels: [keyof Options, string, string][] = [
  ['transaction', 'Wrap in a transaction', 'START TRANSACTION … COMMIT'],
  ['ifExists', 'IF EXISTS / IF NOT EXISTS', 'Tolerate objects that are already there'],
  ['concurrently', 'Build indexes concurrently', 'CREATE INDEX CONCURRENTLY, after the transaction'],
  ['dropBeforeCreate', 'Drop before create', 'For functions, views and triggers'],
  ['notValid', 'Add constraints NOT VALID', 'Then VALIDATE them separately'],
  ['commentsToEnd', 'Comments at the end', ''],
  ['noCheckBodies', 'Skip function body checks', 'SET check_function_bodies = false'],
  ['ignoreColumnOrder', 'Ignore column order', ''],
  ['ignorePrivileges', 'Ignore owners and privileges', '']
];

/** A URL with its password masked, for display. */
export const mask = (s: string) => s.replace(/^(postgres(?:ql)?:\/\/[^:@/]+):[^@]+@/i, '$1:•••@');

export const baseName = (p: string) => p.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || p;

export const isUrl = (s: string) => /^postgres(ql)?:\/\//i.test(s.trim());

/** A query that ran, newest first in `tw.queryHistory` (this computer only). */
export type QueryEntry = { sql: string; target: string; at: string; ok: boolean; millis: number; rows: number };
const HISTORY = 'tw.queryHistory';
export const queryHistory = () => load<QueryEntry[]>(HISTORY, []);
export function pushQuery(e: QueryEntry) {
  store(HISTORY, [e, ...queryHistory().filter((x) => !(x.sql === e.sql && x.target === e.target))].slice(0, 300));
  dispatchEvent(new Event('tw-query-history'));
}
export function clearQueryHistory() {
  store(HISTORY, []);
  dispatchEvent(new Event('tw-query-history'));
}
