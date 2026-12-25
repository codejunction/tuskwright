// The ER diagram's geometry (ADR-034): what a table's box holds and how big it is, where dagre puts
// the boxes, and the line of a foreign key.
import { Graph, layout } from '@dagrejs/dagre';
import type { ColumnDoc, TableDoc } from './api';

export type Box = { x: number; y: number; w: number; h: number };

export const HEAD = 28, ROW = 20, FOOT = 6;
const MIN_W = 190, MAX_W = 460, NAME_MAX_W = 600, GAP = 40;
// Widths of a monospace character (0.6em at 12, 11.5 and 11 px).
const NAME_CH = 7.2, COL_CH = 6.9, TYPE_CH = 6.6;

/** PostgreSQL's own short names for the long types. */
export const shortType = (t: string) =>
  t.replace(/^timestamp(\(\d+\))? with time zone/, 'timestamptz$1').replace(/^timestamp(\(\d+\))? without time zone/, 'timestamp$1')
    .replace(/^time(\(\d+\))? with time zone/, 'timetz$1').replace(/^time(\(\d+\))? without time zone/, 'time$1')
    .replace(/^character varying/, 'varchar').replace(/^character\b/, 'char').replace(/^double precision/, 'float8');

/** For each table, its columns that a foreign key goes to. */
export function targets(tables: TableDoc[]): Map<string, Set<string>> {
  const to = new Map(tables.map((t) => [t.name, new Set<string>()]));
  for (const t of tables) for (const f of t.foreign_keys) for (const c of f.refs) to.get(f.table)?.add(c);
  return to;
}

/** The columns a box shows: all, or those that lines go from and to. */
export const rows = (t: TableDoc, keysOnly: boolean, target: Set<string>): ColumnDoc[] =>
  keysOnly ? t.columns.filter((c) => c.pk || c.references || target.has(c.name)) : t.columns;

/** The middle of a column's row, from the top of its box; the head's if it is not shown. */
export function rowY(shown: ColumnDoc[], column: string | undefined): number {
  const i = shown.findIndex((c) => c.name === column);
  return i < 0 ? HEAD / 2 : HEAD + ROW * i + ROW / 2;
}

/** Wide enough for the name and the widest row, within reason. */
function size(t: TableDoc, shown: ColumnDoc[]) {
  // The space around them, and "PK FK" at 9 px.
  const marks = (c: ColumnDoc) => 46 + (c.pk || c.references ? 6 + (c.pk && c.references ? 5 : 2) * 5.4 : 0);
  const row = (c: ColumnDoc) => c.name.length * COL_CH + Math.min(24, shortType(c.type).length) * TYPE_CH + marks(c);
  const w = Math.max(MIN_W, Math.min(NAME_MAX_W, t.name.length * NAME_CH + 24), ...shown.map((c) => Math.min(MAX_W, row(c))));
  return { w: Math.round(w), h: HEAD + ROW * shown.length + FOOT };
}

/** The tables in groups that foreign keys hold together. */
function groups(tables: TableDoc[], links: [string, string][]): TableDoc[][] {
  const next = new Map(tables.map((t) => [t.name, [] as string[]]));
  for (const [a, b] of links) {
    next.get(a)!.push(b);
    next.get(b)!.push(a);
  }
  const byName = new Map(tables.map((t) => [t.name, t]));
  const seen = new Set<string>();
  return tables.flatMap((t) => {
    if (seen.has(t.name)) return [];
    seen.add(t.name);
    const group = [t.name];
    for (const n of group)
      for (const m of next.get(n)!)
        if (!seen.has(m)) {
          seen.add(m);
          group.push(m);
        }
    return [group.map((n) => byName.get(n)!)];
  });
}

const RANK_GAP = 110, ROW_GAP = 28;

/** One group by dagre, in ranks from left to right. A rank that makes the group too high (as when
 *  everything references `users`) is folded into columns next to each other, in dagre's order. */
function place(group: TableDoc[], links: [string, string][], boxOf: Map<string, { w: number; h: number }>) {
  const g = new Graph();
  g.setGraph({ rankdir: 'LR', ranksep: RANK_GAP, nodesep: ROW_GAP, edgesep: 14 });
  g.setDefaultEdgeLabel(() => ({}));
  for (const t of group) g.setNode(t.name, { width: boxOf.get(t.name)!.w, height: boxOf.get(t.name)!.h });
  for (const [a, b] of links) g.setEdge(a, b);
  layout(g);
  // The boxes of a rank have the same middle.
  const ranks = new Map<number, [string, Box][]>();
  for (const t of group) {
    const n = g.node(t.name) as { x: number; y: number }, { w, h } = boxOf.get(t.name)!;
    const rank = Math.round(n.x);
    if (!ranks.has(rank)) ranks.set(rank, []);
    ranks.get(rank)!.push([t.name, { x: n.x - w / 2, y: n.y - h / 2, w, h }]);
  }
  const inOrder = [...ranks.entries()].sort(([a], [b]) => a - b).map(([, r]) => r.sort(([, a], [, b]) => a.y - b.y));
  const extent = (r: [string, Box][]) => ({ w: Math.max(...r.map(([, b]) => b.x + b.w)), h: Math.max(...r.map(([, b]) => b.y + b.h)) });

  const plain = inOrder.flat();
  let best = { boxes: plain, ...extent(plain) };
  for (let limit = best.h / 1.4; best.h > best.w && limit > 300; limit /= 1.4) {
    const folded = fold(inOrder, limit);
    best = { boxes: folded, ...extent(folded) };
  }
  return best;
}

/** The ranks with none higher than `limit`, unless one box is, all around one middle. */
function fold(ranks: [string, Box][][], limit: number): [string, Box][] {
  const columns: { boxes: [string, Box][]; h: number; gap: number }[] = [];
  for (const rank of ranks) {
    let column = { boxes: [] as [string, Box][], h: 0, gap: RANK_GAP };
    columns.push(column);
    for (const [name, box] of rank) {
      if (column.h > 0 && column.h + box.h > limit) columns.push((column = { boxes: [], h: 0, gap: GAP }));
      column.boxes.push([name, { ...box, y: column.h }]);
      column.h += box.h + ROW_GAP;
    }
  }
  const high = Math.max(...columns.map((c) => c.h));
  let x = 0;
  return columns.flatMap((c, i) => {
    if (i > 0) x += c.gap;
    const left = x, top = (high - c.h) / 2;
    x += Math.max(...c.boxes.map(([, b]) => b.w));
    return c.boxes.map(([n, b]): [string, Box] => [n, { ...b, x: left, y: top + b.y }]);
  });
}

/** Where every table goes: right of those it references, tables without a relation at the end. */
export function arrange(tables: TableDoc[], keysOnly: boolean): Map<string, Box> {
  const at = new Map<string, Box>();
  const to = targets(tables);
  const links = tables.flatMap((t) =>
    t.foreign_keys.filter((f) => f.table !== t.name && to.has(f.table)).map((f): [string, string] => [f.table, t.name])
  );
  const linksOf = new Map<string, [string, string][]>();
  for (const l of links) (linksOf.get(l[0]) ?? linksOf.set(l[0], []).get(l[0])!).push(l);

  const boxOf = new Map(tables.map((t) => [t.name, size(t, rows(t, keysOnly, to.get(t.name)!))]));

  // dagre lays out each group by itself: in one graph, tables without a relation make one long column.
  const blocks = groups(tables, links).map((group) => place(group, group.flatMap((t) => linksOf.get(t.name) ?? []), boxOf));

  // The groups go on shelves, the largest first, for a diagram a bit wider than high.
  blocks.sort((a, b) => b.boxes.length - a.boxes.length || b.h - a.h);
  const area = blocks.reduce((n, b) => n + (b.w + GAP) * (b.h + GAP), 0);
  const width = Math.max(Math.sqrt(area * 1.8), ...blocks.map((b) => b.w));
  let x = 0, y = 0, shelf = 0;
  for (const b of blocks) {
    if (x > 0 && x + b.w > width) {
      x = 0;
      y += shelf + GAP;
      shelf = 0;
    }
    for (const [n, box] of b.boxes) at.set(n, { ...box, x: Math.round(box.x + x), y: Math.round(box.y + y) });
    x += b.w + GAP;
    shelf = Math.max(shelf, b.h);
  }
  return at;
}

/** A foreign key's line, from `y1` in the box that has it to `y2` in the box it references. */
export function route(from: Box, y1: number, to: Box, y2: number) {
  // Out of the side the other box is on; both out of the right where they are above one another.
  const side1 = to.x + to.w <= from.x ? -1 : 1;
  const side2 = side1 < 0 || to.x < from.x + from.w ? 1 : -1;
  const x1 = side1 < 0 ? from.x : from.x + from.w, x2 = side2 < 0 ? to.x : to.x + to.w;
  const bend = Math.max(40, Math.abs(x1 - x2) / 2);
  const foot = x1 + 10 * side1;
  return {
    ends: { x1, side1, x2, side2 },
    d: `M${foot},${y1} C${x1 + bend * side1},${y1} ${x2 + bend * side2},${y2} ${x2},${y2}`,
    // The crow's foot: many rows here to one there.
    foot: `M${foot},${y1} L${x1},${y1 - 5} M${foot},${y1} L${x1},${y1} M${foot},${y1} L${x1},${y1 + 5}`
  };
}

/** A table, those it references and those that reference it. */
export function near(tables: TableDoc[], name: string): Set<string> {
  const found = new Set([name]);
  for (const t of tables)
    for (const f of t.foreign_keys) {
      if (t.name === name) found.add(f.table);
      if (f.table === name) found.add(t.name);
    }
  return found;
}
