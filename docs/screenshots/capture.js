// Captures the README screenshots (docs/screenshots/*.png) from a running `tuskwright serve`.
// It builds the demo itself: the `shop` database, the project exported from it, its first commit and
// the edits that Publish shows. See docs/RELEASING.md for how to run it.
//
//   playwright-cli open && playwright-cli resize 1440 900
//   playwright-cli run-code --filename=docs/screenshots/capture.js
async (page) => {
  const BASE = 'http://localhost:7070';
  const TOKEN = 'devtoken';
  const SERVER = 'postgres://postgres@127.0.0.1:54329';
  const DB = `${SERVER}/shop`;
  const DIR = 'D:\\demo\\shop'; // must not exist yet
  const DIAGRAM_DIR = 'D:\\demo\\store'; // nor this one
  const OUT = 'docs/screenshots';

  const api = async (cmd, args) => {
    const r = await page.request.post(`${BASE}/api/${cmd}`, { headers: { 'x-tuskwright-token': TOKEN }, data: args });
    const body = await r.json();
    if (!r.ok()) throw new Error(`${cmd}: ${body.error}`);
    return body;
  };
  const shot = async (name) => {
    await page.waitForTimeout(400);
    await page.screenshot({ path: `${OUT}/${name}.png` });
  };

  // ---- the demo database, project, history and pending edits
  const seed = await api('runQuery', {
    target: DB,
    text: `
DROP SCHEMA IF EXISTS sales CASCADE;
CREATE SCHEMA sales;
CREATE TABLE sales.customer (id serial PRIMARY KEY, name text NOT NULL, email text, phone text);
COMMENT ON TABLE sales.customer IS 'People who buy things';
CREATE TABLE sales.product (id serial PRIMARY KEY, sku text NOT NULL UNIQUE, title text NOT NULL,
  price numeric(10,2) NOT NULL CHECK (price >= 0));
CREATE TABLE sales.orders (id serial PRIMARY KEY, customer_id integer NOT NULL REFERENCES sales.customer (id),
  total numeric(10,2) DEFAULT 0, created timestamptz DEFAULT now());
CREATE INDEX orders_customer_idx ON sales.orders USING btree (customer_id);
CREATE VIEW sales.customer_totals AS
  SELECT c.id, c.name, count(o.id) AS orders, coalesce(sum(o.total), 0) AS lifetime_value
  FROM sales.customer c LEFT JOIN sales.orders o ON o.customer_id = c.id GROUP BY c.id, c.name;
CREATE FUNCTION sales.order_count(cust integer) RETURNS bigint LANGUAGE sql STABLE
  AS $$ SELECT count(*) FROM sales.orders WHERE customer_id = cust $$;
INSERT INTO sales.customer (name, email) VALUES
  ('Ada Lovelace', 'ada@example.com'), ('Grace Hopper', 'grace@example.com'), ('Edgar Codd', 'ted@example.com'),
  ('Barbara Liskov', 'barbara@example.com'), ('Donald Knuth', 'don@example.com'),
  ('Margaret Hamilton', 'margaret@example.com'), ('Linus Torvalds', 'linus@example.com');
INSERT INTO sales.orders (customer_id, total, created)
  SELECT c.id, ((c.id * 137 + g * 59) % 380 + 20.45)::numeric(10,2), now() - (g * 9 + c.id) * interval '1 day'
  FROM sales.customer c, generate_series(1, 3) g;
INSERT INTO sales.product (sku, title, price) VALUES
  ('TW-001', 'Tusk polish', 12.50), ('TW-002', 'Ivory-free mug', 18.00), ('TW-003', 'Schema poster', 25.00);`
  });
  if (seed.error) throw new Error(seed.error);
  await api('exportProject', { source: DB, dir: DIR });
  // Environments: develop is the demo database, staging gets a new one in the data scene, prod
  // has no connection yet.
  await api('writeFile', {
    dir: DIR,
    path: '.tuskwright/environments.json',
    text: JSON.stringify({ environments: [{ name: 'develop', url: DB }, { name: 'staging', url: `${DB}_new` }, { name: 'prod', url: '' }] }, null, 2) + String.fromCharCode(10)
  });
  await api('gitInit', { dir: DIR });
  await api('gitCommit', { dir: DIR, text: 'Import schema from the shop database' });
  const table = 'SCHEMA/sales/TABLE/customer.sql';
  const { text } = await api('readFile', { dir: DIR, path: table });
  await api('writeFile', {
    dir: DIR,
    path: table,
    text: text.replace('phone text\n', "phone text,\n\tloyalty_tier text DEFAULT 'standard'::text NOT NULL\n")
  });
  await api('writeFile', {
    dir: DIR,
    path: 'SCHEMA/sales/VIEW/top_customers.sql',
    text: `CREATE VIEW sales.top_customers AS
\tSELECT c.id,
    c.name,
    sum(o.total) AS lifetime_value,
    count(*) AS orders
   FROM (sales.customer c
     JOIN sales.orders o ON ((o.customer_id = c.id)))
  GROUP BY c.id, c.name
  ORDER BY (sum(o.total)) DESC
 LIMIT 10;

ALTER VIEW sales.top_customers OWNER TO postgres;
`
  });

  // ---- a clean browser: light theme, the project in Recent, its staging target
  await page.goto(`${BASE}/?token=${TOKEN}`);
  await page.evaluate(
    ([dir, db]) => {
      const token = sessionStorage.getItem('tuskwright-token');
      localStorage.clear();
      const set = (k, v) => localStorage.setItem(k, JSON.stringify(v));
      set('tw.theme', 'light');
      set('tw.projects', [dir]);
      set('tw.lastProject', null);
      set('tw.activity', 'explorer');
      if (token) sessionStorage.setItem('tuskwright-token', token);
    },
    [DIR, DB]
  );
  await page.reload();
  await page.getByText('Recent projects').waitFor();
  await shot('home');

  // ---- editor, with a build and the terminal
  await page.getByRole('button', { name: /^shop/ }).first().click();
  await page.getByRole('button', { name: 'Build' }).click();
  await page.getByText(/Build OK/).waitFor();
  await page.getByRole('button', { name: 'customer', exact: true }).first().click();
  await page.keyboard.press('Control+`');
  await page.locator('.xterm').waitFor();
  await page.waitForTimeout(1500);
  await page.locator('.xterm').click();
  await page.keyboard.type('git log --oneline\r');
  await page.waitForTimeout(1500);
  await shot('editor');
  await page.getByRole('button', { name: 'Close', exact: true }).click();

  // ---- publish: the object diff (light and dark) and the script
  await page.getByRole('button', { name: 'Publish', exact: true }).click();
  await page.getByRole('treeitem', { name: /Include customer/ }).waitFor({ timeout: 30000 });
  await page.getByRole('treeitem', { name: /Include customer/ }).locator('text=customer').first().click();
  await page.getByRole('button', { name: 'Object', exact: true }).click();
  await shot('publish-light');
  await page.getByRole('radio', { name: 'dark' }).click();
  await shot('publish-dark');
  await page.getByRole('radio', { name: 'light' }).click();
  await page.getByRole('button', { name: 'Script', exact: true }).click();
  await shot('script');

  // ---- a query: results sorted by lifetime value, one cell picked
  await page.getByRole('button', { name: 'Database', exact: true }).click();
  await page.getByRole('button', { name: 'New query' }).click();
  await page.locator('.qp .cm-content').click();
  await page.keyboard.insertText(`SELECT c.name,
       count(o.id)            AS orders,
       sum(o.total)           AS lifetime_value,
       max(o.created)::date   AS last_order
FROM sales.customer c
JOIN sales.orders o ON o.customer_id = c.id
GROUP BY c.name;`);
  await page.keyboard.press('Control+Enter');
  await page.locator('tbody tr').first().waitFor();
  const head = page.locator('th .head', { hasText: 'lifetime_value' });
  await head.click();
  await head.click();
  await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.locator('tbody tr').nth(1).locator('td').nth(1).click();
  await page.waitForTimeout(3800); // let the "Copied" toast go
  await shot('query');

  // ---- source control: the branch, the changes and a diff
  await page.getByRole('button', { name: 'Source control' }).click();
  await page.locator('.change .open', { hasText: 'customer.sql' }).click();
  await page.locator('.change', { hasText: 'customer.sql' }).hover();
  await shot('git');

  // ---- environments and promotion: develop's schema and rows into an empty staging
  const sql = async (target, text) => {
    const r = await api('runQuery', { target, text });
    if (r.error) throw new Error(r.error);
  };
  await sql(`${SERVER}/postgres`, 'DROP DATABASE IF EXISTS shop_new');
  await sql(`${SERVER}/postgres`, 'CREATE DATABASE shop_new');
  await sql(DB, `INSERT INTO sales.orders (customer_id, total, created)
    SELECT 1 + g % 7, (g % 500) + 0.99, now() - g * interval '1 minute' FROM generate_series(1, 600000) g;
    ANALYZE sales.orders, sales.customer, sales.product;`);
  await page.getByRole('button', { name: 'Environments', exact: true }).click();
  await page.getByRole('button', { name: 'Edit', exact: true }).click();
  await shot('environments');
  await page.getByRole('dialog').getByRole('button', { name: 'Cancel' }).click();
  await page.getByRole('button', { name: 'Promote to staging' }).click();
  await page.getByRole('radio', { name: 'Schema and data' }).click();
  await page.locator('.summary').waitFor({ timeout: 30000 });
  await page.locator('.knobs input[type=number]').nth(1).fill('20000');
  await page.getByRole('button', { name: 'Plan again' }).click();
  await page.getByRole('button', { name: 'Refresh plan' }).waitFor();
  await page.getByRole('button', { name: 'Run migration…' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Run' }).click();
  // Mid-run: some batches of sales.orders done, some not.
  await page
    .waitForFunction(
      () => {
        const row = [...document.querySelectorAll('.list .row')].find((r) => r.textContent.includes('sales.orders'));
        const m = row?.textContent.match(/(\d+)\/(\d+)/);
        return m && +m[1] > 8 && +m[1] < +m[2] - 6;
      },
      null,
      { timeout: 30000, polling: 50 }
    )
    .catch(() => {});
  await page.screenshot({ path: `${OUT}/data.png` });
  await page.getByText('Back to the plan').waitFor({ timeout: 60000 });

  // ---- tracking: staging's drift check, then its rollback choices
  await page.waitForTimeout(4500); // let the "Migrated" toast go
  await page.getByRole('button', { name: 'Check for changes made by hand' }).last().click();
  await page.getByText('Matches its last deployment').waitFor({ timeout: 30000 });
  await page.getByRole('button', { name: 'Roll back…' }).last().click();
  await shot('rollback');
  await page.getByRole('dialog').getByRole('button', { name: 'Cancel' }).click();

  // ---- the plan of the query, now over 600,000 orders
  await page.getByRole('tab', { name: /Query 1/ }).click();
  await page.getByRole('button', { name: 'Explain analyze' }).click();
  await page.locator('.plan .step').first().waitFor({ timeout: 30000 });
  await shot('explain');

  // ---- the assistant: Claude Code (signed in on this computer) answers with Tuskwright's tools
  await page.getByRole('button', { name: 'Assistant', exact: true }).click();
  await page.getByRole('button', { name: 'Start Claude Code' }).click();
  const ask = page.getByPlaceholder(/Ask Claude Code/);
  await ask.waitFor({ timeout: 60000 });
  await ask.fill('What would publishing to develop change, and could it lose data?');
  await page.keyboard.press('Enter');
  await page.locator('.chat .text').first().waitFor({ timeout: 180000 });
  await page.getByRole('button', { name: 'Send' }).waitFor({ timeout: 180000 });
  await page.locator('.chat .list').evaluate((el) => (el.scrollTop = 0)); // the question and its tool calls
  await shot('assistant');

  // ---- schema docs: the ER diagram of a project with more tables, one of them selected
  await api('exportProject', { source: 'docs/screenshots/diagram.sql', dir: DIAGRAM_DIR });
  await page.evaluate((dir) => {
    localStorage.setItem('tw.projects', JSON.stringify([dir]));
    localStorage.setItem('tw.lastProject', 'null');
  }, DIAGRAM_DIR);
  await page.goto(`${BASE}/?token=${TOKEN}`);
  await page.getByRole('button', { name: /^store/ }).first().click();
  await page.getByRole('button', { name: 'Docs', exact: true }).click();
  await page.locator('.svelte-flow__node[data-id="sales.orders"] .head').click({ timeout: 30000 });
  await page.mouse.move(700, 780);
  await shot('docs');
  return 'captured home, editor, publish-light, publish-dark, script, query, git, environments, data, rollback, explain, assistant, docs';
}
