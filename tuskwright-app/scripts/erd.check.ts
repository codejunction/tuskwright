// npm test: where the ER diagram puts tables and lines.
import assert from 'node:assert';
import { arrange, near, route, rowY, rows, type Box } from '../src/lib/erd.ts';
import type { TableDoc } from '../src/lib/api.ts';

/** A table with `cols` plain columns, an id, and a column for each table it references. */
const table = (name: string, refs: string[] = [], cols = 2): TableDoc => {
  const column = (n: string, more = {}) => ({ name: n, type: 'integer', nullable: true, default: null, comment: null, pk: false, references: null, ...more });
  return {
    name, comment: null, other: [],
    columns: [column('id', { pk: true }), ...refs.map((r) => column(r + '_id', { references: r })), ...Array.from({ length: cols }, (_, i) => column('c' + i))],
    foreign_keys: refs.map((r) => ({ name: `${name}_${r}_fkey`, columns: [r + '_id'], table: r, refs: ['id'] }))
  };
};
const overlap = (a: Box, b: Box) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
const tidy = (at: Map<string, Box>) => {
  const all = [...at.entries()];
  for (const [i, [n, a]] of all.entries()) for (const [m, b] of all.slice(i + 1)) assert.ok(!overlap(a, b), `${n} is on ${m}`);
};

// A table is right of what it references.
const shop = [table('customer'), table('orders', ['customer']), table('item', ['orders', 'product']), table('product'), table('log'), table('note')];
const at = arrange(shop, false);
assert.equal(at.size, 6);
tidy(at);
for (const t of shop) for (const f of t.foreign_keys) assert.ok(at.get(t.name)!.x >= at.get(f.table)!.x + at.get(f.table)!.w, `${t.name} is left of ${f.table}`);
assert.deepEqual([...arrange(shop, false)], [...at], 'the same tables give the same diagram');

// What a layout could trip over: a table that references itself, a ring, one that is not there, none at all.
const odd = [table('tree', ['tree']), table('a', ['b']), table('b', ['a']), table('x', ['elsewhere']), table('constructor', ['tree'])];
tidy(arrange(odd, false));
assert.equal(arrange(odd, false).size, 5);
assert.equal(arrange([], false).size, 0);

// Many tables: soon, and about as wide as high, rather than one tall column.
const many = Array.from({ length: 600 }, (_, i) => table('t' + i, i % 3 && i > 3 ? ['t' + Math.floor(i / 4)] : [], i % 25));
const start = performance.now();
const big = arrange(many, false);
const took = performance.now() - start;
assert.ok(took < 10_000, `${took} ms`);
tidy(big);
const w = Math.max(...[...big.values()].map((b) => b.x + b.w)), h = Math.max(...[...big.values()].map((b) => b.y + b.h));
assert.ok(w / h > 0.6 && w / h < 5, `${Math.round(w)} × ${Math.round(h)}`);

// A table that everything references: those are spread over columns.
const star = [table('users'), ...Array.from({ length: 100 }, (_, i) => table('s' + i, ['users'], 6))];
const spread = arrange(star, false);
tidy(spread);
const sw = Math.max(...[...spread.values()].map((b) => b.x + b.w)), sh = Math.max(...[...spread.values()].map((b) => b.y + b.h));
assert.ok(sw / sh > 0.6, `${sw} × ${sh}`);
for (let i = 0; i < 100; i++) assert.ok(spread.get('s' + i)!.x > spread.get('users')!.x);

// Only the keys: the columns that lines go to and from.
const item = shop[2];
assert.deepEqual(rows(item, true, new Set()).map((c) => c.name), ['id', 'orders_id', 'product_id']);
assert.deepEqual(rows(item, true, new Set(['c1'])).map((c) => c.name), ['id', 'orders_id', 'product_id', 'c1'], 'also a column that others reference');
assert.ok(arrange(shop, true).get('item')!.h < at.get('item')!.h);
assert.ok(rowY(rows(item, false, new Set()), 'orders_id') > rowY(rows(item, false, new Set()), 'id'));
assert.ok(rowY([], 'gone') > 0, 'a column that is not shown: the head');

// A line leaves on the side where the other table is, wherever that was dragged.
const box = (x: number): Box => ({ x, y: 0, w: 100, h: 50 });
assert.deepEqual(route(box(300), 10, box(0), 20).ends, { x1: 300, side1: -1, x2: 100, side2: 1 });
assert.deepEqual(route(box(0), 10, box(300), 20).ends, { x1: 100, side1: 1, x2: 300, side2: -1 });
assert.deepEqual(route(box(0), 10, box(50), 20).ends, { x1: 100, side1: 1, x2: 150, side2: 1 }, 'above one another: both on the right');

// What stays bright around a table.
assert.deepEqual([...near(shop, 'orders')].sort(), ['customer', 'item', 'orders']);
assert.deepEqual([...near(shop, 'log')], ['log']);
console.log(`erd ok (600 tables in ${Math.round(took)} ms, ${Math.round(w)} × ${Math.round(h)})`);
