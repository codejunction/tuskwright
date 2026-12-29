<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/workflow-dark.gif">
  <img alt="Tuskwright's workflow as a loop: import a database as one file per object, edit, build and commit, compare, publish to develop, promote to staging and prod, check for drift, and pull changes made in the database back into the project" src="docs/images/workflow-light.gif" width="700">
</picture>

# Tuskwright

**PostgreSQL schema-as-code. Keep your database as a project, review every change, publish with confidence.**

[![CI](https://github.com/codejunction/tuskwright/actions/workflows/ci.yml/badge.svg)](https://github.com/codejunction/tuskwright/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/codejunction/tuskwright?sort=semver)](https://github.com/codejunction/tuskwright/releases/latest)
[![License](https://img.shields.io/github/license/codejunction/tuskwright)](LICENSE)

[Install](#install) · [Quick start](#quick-start) · [Features](#features) · [CLI](#command-line) · [Building](#building-from-source) · [Docs](docs/)

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/publish-dark.png">
  <img alt="Publishing a project to a database: the object diff between the database and the project" src="docs/screenshots/publish-light.png" width="900">
</picture>

</div>

<br>

Tuskwright keeps every table, view, function and type as its own SQL file. You build the project,
compare it with a live database, a dump or another project, and get the migration script that turns
one into the other. Changes made directly in a database can be pulled back into the project.

On top of that it combines what you would otherwise use three tools for. It manages database projects
the way SQL Database Projects does in VS Code. It browses a live database and runs queries, as SSMS
does. And it handles git: changes, diffs, commits, pull and push.

Tuskwright is a Rust port of [pgCodeKeeper](https://github.com/pgcodekeeper/pgcodekeeper-core). It
reads and writes the pgCodeKeeper project format, so existing projects open unchanged (ignore lists
are [not read yet](#compatibility)), and it produces the same migration scripts, byte for byte, on
pgCodeKeeper's own test fixtures.

## Install

**Linux** (x86_64 and arm64) **and macOS** (Apple silicon, M1 or later; not Intel Macs):

```sh
curl -fsSL https://raw.githubusercontent.com/codejunction/tuskwright/main/install.sh | sh
```

**Windows** (PowerShell):

```powershell
irm https://raw.githubusercontent.com/codejunction/tuskwright/main/install.ps1 | iex
```

The scripts download the latest [release](https://github.com/codejunction/tuskwright/releases/latest) and verify
its SHA-256 checksum. They install the single `tuskwright` binary, which includes the web UI, into
`~/.local/bin`; on Windows they use `%LOCALAPPDATA%\Programs\tuskwright` and add it to your PATH.

**`tw` is short for `tuskwright`**: `tw serve`, `tw diff a.sql b.sql`. The scripts put it next to
`tuskwright`, unless you have another program called `tw`, which they leave alone.

**Run the same command again to upgrade.** It replaces the installed copy in place, even while it
is running, and does nothing when you already have the latest version. When `pg_dump` is missing,
the scripts offer to download the PostgreSQL client tools for Tuskwright (see
[Requirements](#requirements)).

| Variable | Effect |
|---|---|
| `TUSKWRIGHT_VERSION` | Install a given release, e.g. `v0.1.8` (default: latest) |
| `TUSKWRIGHT_INSTALL` | Install into another folder (default: where it is already installed) |
| `TUSKWRIGHT_PG_TOOLS` | `1` downloads the PostgreSQL client tools when `pg_dump` is missing, `0` skips them (default: ask) |
| `TUSKWRIGHT_FORCE` | `1` reinstalls when that version is already installed |
| `TUSKWRIGHT_RELEASES` | Download from `<URL>/<version>/` instead of GitHub: a mirror of the releases. Also for `install plugin` |

**Desktop app.** Installers for Windows (`.msi`, `.exe`), macOS (`.dmg`, Apple silicon) and Linux (`.AppImage`,
`.deb`, `.rpm`) are attached to each [release](https://github.com/codejunction/tuskwright/releases/latest).

### Requirements

Reading a live database uses `pg_dump` from the PostgreSQL client tools. Files and dumps need
nothing extra. Tuskwright looks for `pg_dump` in this order:

1. `TUSKWRIGHT_PG_DUMP`, the path of a `pg_dump` you choose;
2. its own copy of the client tools, from `tuskwright pg-tools --install`, the installer, or the
   **Download client tools** button the app shows when `pg_dump` is missing;
3. `pg_dump` on your PATH.

Its own copy is a portable PostgreSQL 18 build from
[theseus-rs/postgresql-binaries](https://github.com/theseus-rs/postgresql-binaries) (40–90 MB),
checked against its SHA-256 and kept in Tuskwright's data folder: `%LOCALAPPDATA%\tuskwright\pg`,
`~/Library/Application Support/tuskwright/pg` or `~/.local/share/tuskwright/pg`. It also includes
`psql`, `pg_restore` and `pg_dumpall`, and the built-in terminal has them on its PATH.
`tuskwright pg-tools` shows which `pg_dump` is in use.

## Quick start

```sh
# Turn an existing database into a project
tuskwright export postgres://user@localhost/shop ./shop

# Open the UI in your browser
tuskwright serve
```

Open the project from the home screen and set up its **environments**, for example develop,
staging and prod, each with its own database. From there:

1. **Build** (`Ctrl+Shift+B`) checks every file and loads the whole project.
2. **Publish** compares the project with the current environment and shows each difference with
   its script.
3. **Pull** writes changes made in that database back into the project files.
4. **Promote** moves the schema, the data or both from one environment to the next.

## Features

### Database projects

<img alt="Project explorer, the SQL editor with undo and redo, and the terminal in the project folder" src="docs/screenshots/editor.png" width="100%">

- One SQL file per object, grouped by schema and kind, in pgCodeKeeper's layout
  (`SCHEMA/<schema>/<KIND>/<name>.sql`).
- Start a project from an existing database or dump, start an empty one, or open an existing
  pgCodeKeeper project.
- **New object** writes a template at the right path for:
  - tables, views, materialized views, functions, trigger functions, procedures and aggregates;
  - sequences, enum and composite types, domains, collations, extensions and foreign servers;
  - indexes, constraints, triggers and row-level security policies on a table.
- **Extensions work everywhere.** Their types, operator classes, operators and index methods
  compare, deploy and round-trip like built-in ones, for example:
  - pgvector: `vector(1536)`, `halfvec`, `sparsevec`, `hnsw` and `ivfflat` indexes, `<=>`;
  - PostGIS: `geometry(Point,4326)`;
  - also pg_trgm, citext, hstore, ltree, uuid-ossp and pgcrypto.
- A CodeMirror 6 editor with PostgreSQL syntax highlighting, undo, redo and revert to the saved
  file. Build lists each problem with its file, one click away.
- **Docs** shows the project as an ER diagram of its tables and their foreign keys (see the picture
  below). Zoom, pan and drag tables; they stay where you put them until **Arrange**. Find a table by
  part of its name. Click one to see only what it is related to, and to open its SQL or its details.
  **Keys only** leaves out the other columns of a large schema.
- **Details**, next to it, lists every table, column, key, index, view and function with its comment.
  Save it as `SCHEMA.md` in the project, or anywhere; the Markdown includes the diagram as Mermaid,
  which GitHub and GitLab draw.
- A terminal in the project folder (`` Ctrl+` ``): PowerShell on Windows (PowerShell 7 when
  installed), your `$SHELL` elsewhere, or `TUSKWRIGHT_SHELL`.

<img alt="Schema docs: an ER diagram with one table selected, the tables it is related to and the lines between them highlighted" src="docs/screenshots/docs.png" width="100%">

### Compare and publish

<img alt="Publish: the migration script for the selected differences" src="docs/screenshots/script.png" width="100%">

- Compare any two sources: a project, a live database or a `.sql` dump.
- Pick the objects to deploy. The script follows dependency order and is regenerated as you pick.
- Script options:
  - transaction wrapping, `IF EXISTS` / `IF NOT EXISTS` and drop-before-create;
  - `CREATE INDEX CONCURRENTLY`, one index at a time after the rest of the script and outside its
    transaction, as PostgreSQL requires;
  - `NOT VALID` constraints and skipping function body checks;
  - ignoring column order, owners and privileges.
- **Safe by default.** Statements that can lose data are listed with the table or column they hit and
  how many rows hold data there, and need explicit confirmation, for example
  `DROP TABLE`, `DROP COLUMN`, column type changes, `ALTER SEQUENCE … RESTART` and `UPDATE`.
- Every deployed script is kept in the project under `.tuskwright/deployments/`. That is the
  migration history of each environment.

### Environments and promotion

<img alt="The environments of a project, develop, staging and prod, with their connections in the editor" src="docs/screenshots/environments.png" width="100%">

A project moves through its **environments** in order, for example develop → staging → prod.
You name them when you create the project, and you can change them later with **Edit**.

- **Shared with the project.** The environments and their connections are saved in
  `.tuskwright/environments.json`, so the whole team gets them through git. Passwords are kept
  out of the file and stay on each computer.
- **Tracked one by one.** The **Environments** view shows each environment's connection, when it
  was last deployed and how many deployments it has had. Click one to make it the current
  environment for Publish, Pull and queries.
- **Promote.** **Promote to staging** compares staging with develop and deploys the difference.
  Choose what to promote:
  - **Schema:** the migration script, as in Publish;
  - **Data:** develop's rows copied into staging's tables as they are now;
  - **Schema and data:** the script, the rows, then the new indexes, keys and triggers.
- Every promotion is recorded in staging's history, with where it came from.
<img alt="Environments with each one's commit and drift check, and the rollback choices for staging" src="docs/screenshots/rollback.png" width="100%">

- **What each environment has.** Every deployment records the git commit it came from, so each
  environment shows its commit and how many commits the project has moved on since.
- **Changes made by hand.** After each deployment Tuskwright keeps a snapshot of the
  environment's schema in `.tuskwright/snapshots`. **Check for changes made by hand** compares
  the database with it: **Undo** puts the database back, **Pull** brings the changes into the
  project.
- **Roll back.** **Roll back…** lists an environment's deployments: pick one, and the environment
  gets back the schema it had just before it. You see the script and confirm it like any deploy,
  and the rollback is recorded too. It restores the schema, not the rows a deployment removed.

### Data migration

<img alt="Publish with data: the plan of tables, levels and batches, and a run's progress per table" src="docs/screenshots/data.png" width="100%">

Publish and Promote can bring the rows along: pick a database to copy them from in the **Data**
tab, for example to move a database to a new server or to fill a new environment.

- **Schema, data, then the rest.** The schema script runs first, without the new indexes,
  triggers and foreign keys. Then the rows are copied, and those objects are created afterwards,
  the way `pg_restore` orders a restore. Sequences get the source's values, and the tables are
  analyzed.
- **Batched and parallel.** Each table is split into batches of physical pages sized from its
  statistics, so no key or extra pass is needed. Batches run on several connections at once
  (**Workers**), and every worker reads the same consistent snapshot of the source. Each batch
  commits on its own.
- **In the right order.** Tables are grouped into levels by the foreign keys that already exist
  in the target, so referenced rows arrive first. **Skip triggers and foreign key checks**
  (`session_replication_role = replica`, for a superuser) lets everything run at once.
- **A plan first.** You see every table with its estimated rows, batches, level and notes, such
  as a target table that already has rows. **Empty the target tables first** replaces them; it
  asks for confirmation like any data-losing statement.
- **Run it here or anywhere.** **Run migration** shows progress per table and can be stopped.
  **Save script** writes the same plan as a bash script for `psql`, with parallel batches
  through `xargs -P`.
- **In the background.** A run keeps going while you work in other tabs or reload the page; the
  status bar shows its progress, with **View** and **Stop**. One migration runs at a time, and
  deploys wait until it finishes or is stopped.

The copy uses the columns that both sides have, leaves out generated columns, copies partitions
as their leaf tables and skips tables that belong to extensions.

### Live database and queries

<img alt="Query runner with a result grid sorted by a column, one cell picked" src="docs/screenshots/query.png" width="100%">

- Browse a target database's objects as the files they would be in a project, and open their
  definitions.
- **Top 100** opens the first rows of any table or view.
- Run the selection or the whole editor with `Ctrl+Enter` or `F5`, and **Stop** a long query: the
  server cancels it. Each statement gets its own result grid, and errors point to the failing line.
- Sort any column, drag a header's edge to resize it, click a cell to copy its value, and export
  results to CSV.
- Every query you run is kept in **History** on this computer, so you can run it again.
<img alt="Explain analyze: the plan as a tree with each step's share of the time, slowest steps first" src="docs/screenshots/explain.png" width="100%">

- **Explain** shows the query plan as a tree; **Explain analyze** runs the query (inside a
  transaction that is rolled back, so an `UPDATE` or `DELETE` changes nothing) and shows real
  times. The slowest steps are listed first, each step shows its own share of the time, and row
  estimates off by 10× or more are flagged.

### Connections and TLS

A connection is a `postgres://` URL. TLS works as in `psql`, for reading and for deploying:

- By default the connection is encrypted when the server offers it, and the server's certificate
  is not checked.
- To check it, add `sslmode=verify-full` and the certificate to trust, for example for Amazon RDS
  `?sslmode=verify-full&sslrootcert=/path/to/global-bundle.pem`. `sslrootcert=system` trusts the
  authorities your computer trusts.
- `sslmode=disable` turns TLS off. `PGSSLMODE` and `PGSSLROOTCERT` set either for every
  connection that does not say.

### Source control

<img alt="Source control: the branch picker, changed files with a discard button, and a diff against the last commit" src="docs/screenshots/git.png" width="100%">

- See the project's changed files and open a side-by-side diff against the last commit. Discard
  the changes to one file, or to the whole project, after a confirmation.
- Switch branches, check out a remote branch, or create a new one.
- Commit, pull and push from the app. It uses your own `git`, configuration and credentials.
- Browse the commit history and open any commit as a patch.
- Projects inside a larger repository work: only the project folder is staged and shown.

### Desktop and web

The same Svelte UI runs in two shells over the same Rust engine:

- **Desktop:** a native Tauri 2 app for Windows, macOS and Linux.
- **Web:** `tuskwright serve` serves the UI from the CLI binary and prints a URL with a one-time
  token. It listens on loopback by default.

> [!WARNING]
> If you bind `serve` to another address (`--host 0.0.0.0`), anyone with the token can read and
> deploy to every database the server can reach. Put it behind TLS and your own access control.
> The terminal is turned off in that case: it is only offered when `serve` listens on loopback.

Environment connections are saved in the project without passwords. Passwords are stored on the
local machine only.

## Command line

`FROM` and `TO` can be a `postgres://` URL, a project directory or a `.sql` dump.

```sh
tuskwright diff   postgres://user@host/db ./my-project -o migrate.sql   # write a migration script
tuskwright export postgres://user@host/db ./my-project                  # database or dump -> project
tuskwright init   ./my-project                                          # empty project
tuskwright deploy ./my-project --db postgres://user@host/db --dry-run   # diff, check, then run
tuskwright deploy ./my-project --db postgres://user@new/db                   --data-from postgres://user@old/db --workers 8         # schema, then the rows
tuskwright deploy ./my-project --db postgres://user@new/db                   --data-from postgres://user@old/db --script migrate.sh # the same, as a bash script
tuskwright apply  --db postgres://user@host/db migrate.sql              # run a script
tuskwright check-danger migrate.sql                                     # list data-losing statements
tuskwright docs   ./my-project > SCHEMA.md                              # schema docs with an ER diagram
tuskwright serve  [--host 127.0.0.1] [--port 7070]                      # the UI in a browser
tuskwright mcp    ./my-project                                          # the project as tools for an AI agent
tuskwright pg-tools [--install]                     # which pg_dump is used; download the client tools
tuskwright list plugins                             # for Neon, Supabase, ...: see below
tuskwright install plugin supabase
```

With `--data-from`, `deploy` copies the rows too (see [Data migration](#data-migration)):
`--tables`, `--workers`, `--batch-rows`, `--truncate` and `--skip-triggers` set the plan, and
`--dry-run` prints it without running anything.

`deploy` refuses scripts with data-losing statements unless you pass `--allow`, and
`check-danger` exits with status 1 when it finds any, which makes it easy to use as a CI gate.
Run `tuskwright <command> --help` for every option.

### Environments from the command line

`tuskwright env` works with a project's environments the way the app does, and writes the same
deployment history and schema snapshots, so the app shows what CI did and the other way round.

```sh
tuskwright env list     ./my-project                       # each environment's last deployment and commit
tuskwright env deploy   ./my-project staging --dry-run     # the script and what it would lose
tuskwright env deploy   ./my-project staging               # deploy the project, record it, snapshot
tuskwright env promote  ./my-project develop staging       # staging gets develop's schema
tuskwright env promote  ./my-project develop staging --data --truncate   # ... and its rows
tuskwright env promote  ./my-project develop staging --data-only         # only the rows
tuskwright env drift    ./my-project prod                  # changes made by hand? exits 1 if any
tuskwright env rollback ./my-project prod                  # back to before the latest deployment
tuskwright env rollback ./my-project prod --before now     # undo changes made by hand
```

The project keeps connections without passwords. Give them with `TUSKWRIGHT_<ENV>_PASSWORD`
(or `PGPASSWORD`), or a whole URL with `TUSKWRIGHT_<ENV>_URL`; `<ENV>` is the name in capitals
with other characters as `_`, for example `TUSKWRIGHT_STAGING_PASSWORD`. Like `deploy`, these
refuse to lose data unless you pass `--allow`, and they list each table or column with the rows
that hold data there.

In GitHub Actions, deploy to staging on every push to `main`:

```yaml
on: { push: { branches: [main] } }
jobs:
  deploy:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: curl -fsSL https://raw.githubusercontent.com/codejunction/tuskwright/main/install.sh | sh
      - run: ~/.local/bin/tuskwright env deploy . staging
        env: { TUSKWRIGHT_STAGING_PASSWORD: "${{ secrets.STAGING_DB_PASSWORD }}" }
      - run: |   # keep the deployment record and snapshot in the repository
          git config user.name ci && git config user.email ci@users.noreply.github.com
          git add .tuskwright && git commit -m "Deployed to staging" && git push
```

### Hosted PostgreSQL (plugins)

A plugin knows a provider: where a database is, what in it belongs to the provider, and how to
branch it. There are ten. Install the ones you need:

```sh
tuskwright list plugins                 # the ten, and which are installed
tuskwright install plugin supabase      # or several: tuskwright install plugin supabase neon
tuskwright uninstall plugin supabase
```

They are built with every [release](https://github.com/codejunction/tuskwright/releases/latest);
`install plugin` downloads the ones for your system and version and verifies the SHA-256 checksum.
After an upgrade of Tuskwright, `list plugins` says which to install again.

| Provider | Name | Sign in with | Database password | Branches for `test-migrate` | Backups | A resource |
|---|---|---|---|---|---|---|
| Neon | `neon` | `NEON_API_KEY` | not needed | yes | | `<project>/<branch>[/<database>]` |
| Supabase | `supabase` | `SUPABASE_ACCESS_TOKEN` | **needed** | preview branches | | `<project>[/<branch>]` |
| Prisma Postgres | `prisma` | `PRISMA_TOKEN` | not needed | a copy | | `<database id>` |
| PlanetScale | `planetscale` | `PLANETSCALE_TOKEN` (`<id>:<token>`) | **needed** to deploy | yes | yes | `<organization>/<database>/<branch>` |
| Railway | `railway` | `RAILWAY_API_TOKEN`, or a project's `RAILWAY_TOKEN` | not needed | | of the volume | `<project>/<environment>/<service>` |
| Render | `render` | `RENDER_API_KEY` | not needed | | an export | `<database id>[/<database>]` |
| DigitalOcean | `digitalocean` | `DIGITALOCEAN_TOKEN` | not needed | a fork (1) | | `<cluster id>[/<database>]` |
| Amazon RDS, Aurora | `aws-rds` | the `aws` program's sign-in | not with IAM sign-in (2) | an Aurora clone (1) | a snapshot | `<region>/db:<instance>` or `<region>/cluster:<cluster>`, `[/<database>]` |
| Google Cloud SQL, AlloyDB | `gcp-sql` | the `gcloud` program's sign-in | not with IAM sign-in (2) | a Cloud SQL clone (1) | yes | `<project>/sql:<instance>` or `<project>/alloydb:<region>:<cluster>`, `[/<database>]` |
| Aiven | `aiven` | `AIVEN_TOKEN` | not needed | a fork (1) | | `<project>/<service>[/<database>]` |

(1) A server of its own: it takes minutes to start and is paid for until the test deletes it.<br>
(2) IAM sign-in is used where the database has it on. The user it signs in as needs the rights to
deploy; with `TUSKWRIGHT_PLUGIN_AWS_RDS_DB_USER` it is another. For a password instead, set
`TUSKWRIGHT_PLUGIN_AWS_RDS_DB_AUTH=password` or `TUSKWRIGHT_PLUGIN_GCP_SQL_DB_USER=<user>`.

A password goes in `TUSKWRIGHT_<ENV>_PASSWORD`, as with any environment. Your address has to be let
in by the provider's firewall, and Railway's service needs its TCP proxy. To write another plugin, in
any language, see [`plugins/sdk`](plugins/sdk/src/lib.rs); Tuskwright finds it in your PATH or in a
folder of `TUSKWRIGHT_PLUGIN_PATH`.

```sh
export NEON_API_KEY=...
tuskwright plugin status                                   # is the key good?
tuskwright plugin discover neon                            # your projects and branches
tuskwright plugin discover neon --import-as staging --resource my-project/br-main-123 --project ./my-project
tuskwright env deploy ./my-project staging                 # as with any environment
tuskwright env drift ./my-project --all                    # every environment at once
tuskwright env test-migrate ./my-project --target prod --sandbox staging --assert checks.sql
```

The project keeps the provider and the resource, never a password. In
`.tuskwright/environments.json` such an environment can also have:

- `"hooks": { "pre_deploy_backup": true, "pre_deploy": true, "post_deploy": true }`, for providers
  that have them (Supabase's `post_deploy` has its API reload the schema). Without its backup, a
  deployment does not start;
- `"schema_rules_override": { "exclude_schemas": ["auth", "scratch_*"] }`, in place of the provider's
  own list of schemas to leave alone. Also `exclude_tables`, `exclude_extensions` and
  `exclude_roles`.

`test-migrate` tries the deployment on a copy of the target's schema, in a database that is dropped
again: on a new branch if the sandbox's provider has them (a password for one:
`TUSKWRIGHT_SANDBOX_PASSWORD`), else on the sandbox's server, which can
be one on your computer. It reads the target and changes nothing there.

The app shows these environments and keeps their settings; deploy to them from the command line.

### Assistant (Claude Code and Devin)

**Assistant** in a project's header opens a chat with Claude Code or Devin, run from the
`claude` or `devin` command on your computer with your own sign-in. The agent works in the
project folder and gets Tuskwright's tools (below) without any setup:

<img alt="The assistant: Claude Code answers what publishing to develop would change, using Tuskwright's compare" src="docs/screenshots/assistant.png" width="100%">

- Tuskwright's tools run without asking: they carry their own guardrails.
- Anything else the agent wants to do (a shell command, a file outside the project's SQL
  files) is asked in the chat first: **Allow**, allow for this session, or **Reject**. Options
  that would stop the agent asking for good are not offered. What the agent's own settings
  already allow is not asked: Claude Code, for one, runs read-only commands such as `git diff`
  by itself.
- Answers render as Markdown (tables, lists, links that open in your browser); click a code
  block to copy it. Raw HTML in an answer shows as text, and images are not loaded.
- When a turn ends, the project's files and git changes reload, so you can review what changed.
- **Stop** ends the current turn; **New chat** starts over.

The assistant runs programs on your computer, so like the terminal it is only offered in the
desktop app and when `tuskwright serve` listens on this machine only.

### AI agents (MCP)

`tuskwright mcp` serves a project to an AI agent over MCP: Devin CLI, Claude Code, Codex,
Cursor or any other MCP client. The agent can find things and make changes in the project,
within guardrails Tuskwright enforces itself, whatever the agent's own settings are:

- It reads the project, builds it, writes schema docs, shows the migration script an
  environment would get (with the rows each data-losing statement would lose), and checks an
  environment for changes made by hand.
- It runs one `SELECT`, `EXPLAIN` or `SHOW` at a time, in a read-only transaction, with a
  10 second limit and the first 200 rows.
- It changes only the project's `.sql` files, so every change is a git change you review.
  `--read-only` takes that away too.
- It never deploys, promotes or rolls back. You do that, in the app or with `tuskwright env`.
- It connects only to the environments you give it with `--env` (default: all but the last,
  so not prod) and never sees a password; connections come from the project and the variables
  of [`tuskwright env`](#environments-from-the-command-line).
- Every call is logged in `.tuskwright/agent-log.jsonl`.

```sh
devin mcp add tuskwright -- tuskwright mcp ./my-project            # Devin CLI
claude mcp add tuskwright -- tuskwright mcp ./my-project           # Claude Code
tuskwright mcp ./my-project --env develop --read-only              # only develop, no edits
```

Devin asks before every MCP call; to let it use Tuskwright's tools without asking, add
`{"permissions": {"allow": ["mcp__tuskwright__*"]}}` to the project's `.devin/config.json`.
Read-only transactions stop writes in that database, but not functions that reach outside it
(`dblink`, `pg_terminate_backend`); for those, give the agent a read-only role with
`TUSKWRIGHT_<ENV>_URL`.

## Compatibility

| Area | Status |
|---|---|
| Compare engine (model, diff, dependency ordering, script) | All of pgCodeKeeper's PostgreSQL diff fixtures pass: 312/312, plus 84/84 selected-object fixtures |
| Project format | Export, load and partial update; 635/635 fixture inputs round-trip losslessly |
| Ignore lists | `.pgcodekeeperignore` is not read yet: deploying a project that has one takes `--allow IGNORE_LIST`, or a confirmation in the app |
| Live databases | Schemas read through `pg_dump`; scripts run with tokio-postgres, TLS through rustls with `psql`'s `sslmode` and `sslrootcert` |
| SQL parsing | PostgreSQL's own parser through `pg_query` |

The [decision records](docs/DECISIONS.md) explain where and why Tuskwright differs from pgCodeKeeper.

## Building from source

You need:

- Rust 1.85 or newer;
- Node.js 22;
- a C toolchain with libclang, because `pg_query` compiles PostgreSQL's parser. On Windows, install
  LLVM and set `LIBCLANG_PATH=C:\Program Files\LLVM\bin`.

```sh
git clone https://github.com/codejunction/tuskwright && cd tuskwright

# The web UI is embedded in the CLI at compile time, so build it first
(cd tuskwright-app && npm ci && npm run build)

# CLI
(cd tuskwright && cargo build --release && cargo test)

# Desktop app
(cd tuskwright-app && npm run tauri build)
```

Pushing a `v*` tag runs the [release workflow](.github/workflows/release.yml), which builds every
platform's binaries and installers and attaches them to a GitHub release. Every release updates
this README and its screenshots; [docs/RELEASING.md](docs/RELEASING.md) has the checklist and
the script that captures the images, and the workflow refuses a tag without them.

## Repository layout

| Path | Contents |
|---|---|
| [`tuskwright/`](tuskwright/) | Engine library and the `tuskwright` CLI |
| [`tuskwright-app/`](tuskwright-app/) | Svelte UI and the Tauri desktop shell (`src-tauri/`) |
| [`fixtures/`](fixtures/) | pgCodeKeeper's PostgreSQL test fixtures, the acceptance suite |
| [`utils-rs/`](utils-rs/) | The first unit ported with rust-anything, recorded against the Java original |
| [`docs/`](docs/) | Decision records, port map, glossary, handoff notes and the release checklist |

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE). Tuskwright is derived from
pgCodeKeeper, which is also Apache-2.0 licensed.
