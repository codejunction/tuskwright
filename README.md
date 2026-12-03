# Tuskwright

PostgreSQL schema-as-code: keep your database as a project of SQL files, compare it with a
live database or a dump, and get a migration script that changes one into the other.

Tuskwright is a Rust port of [pgCodeKeeper](https://github.com/pgcodekeeper/pgcodekeeper-core)
and reads and writes pgCodeKeeper's project format, so existing projects open as they are.

## Status

| Part | State |
|---|---|
| Engine (model, compare, dependency ordering, script) | done: every pgCodeKeeper PostgreSQL diff fixture passes (312/312, plus 84/84 selected-object fixtures) |
| Project format (`SCHEMA/<schema>/<TYPE>/<name>.sql`) | done: export, load, partial update; 635/635 fixture inputs round-trip losslessly |
| Live databases | done: schema read through `pg_dump`, scripts run with tokio-postgres (TLS by rustls) |
| CLI | done |
| Desktop app (Tauri 2 + Svelte + CodeMirror 6) | done |
| Web UI (`tuskwright serve`) | done: the same UI, embedded in the CLI binary |

## CLI

```sh
cd tuskwright
cargo build --release
# FROM / TO: a .sql dump, a project directory or a postgres:// URL
tuskwright diff  postgres://user@host/db ./my-project -o migrate.sql
tuskwright export postgres://user@host/db ./my-project
tuskwright deploy ./my-project --db postgres://user@host/db --dry-run
tuskwright check-danger migrate.sql
```

`deploy` refuses scripts that drop tables or columns, change column types, restart sequences
or update rows unless you pass `--allow`. Reading a live database needs `pg_dump` on PATH (or
`TUSKWRIGHT_PG_DUMP`).

## Desktop and web

One Svelte UI runs in two shells over the same compare session (`tuskwright::session`):

- **Desktop:** `cd tuskwright-app && npm install && npm run tauri build` (or `npm run tauri dev`).
- **Web:** `tuskwright serve [--host 127.0.0.1] [--port 7070]` serves the UI from the CLI binary
  and prints a URL with a one-time token. Every API call needs that token. It listens on
  loopback by default; on another address anyone with the token can read and deploy to the
  databases the server can reach, so put it behind TLS and your own access control.

The UI is built around a **database project**, a folder with one SQL file per object:

- **Create** a project from an existing database (or a dump), start an empty one, or open an
  existing pgCodeKeeper project.
- **Edit** objects in the explorer and editor; *New object* writes a template at the right place.
- **Build** (Ctrl+Shift+B) checks every file's syntax and loads the whole project.
- **Publish** compares the project with a target database and deploys the differences you pick.
  Scripts that can lose data need an explicit confirmation, and every deployed script is kept
  in the project under `.tuskwright/deployments/`.
- **Pull** compares the target with the project and writes the database's changes into the
  project files.
- **New object** has templates for tables, views, materialized views, functions, trigger functions,
  procedures, aggregates, sequences, enum and composite types, domains, collations, extensions and
  foreign servers, and adds indexes, constraints, triggers and policies to a table's file.
- **Database** browses the target database's objects (as the files they would be in a project),
  shows their definitions and the first rows of a table, and runs queries: Ctrl+Enter or F5 runs the
  selection or the whole editor, each statement gets its own result grid, and results export to CSV.
- **Source control** shows the project's git changes (with a diff against the last commit), commits,
  pulls and pushes, and lists the commit history.
- **History** keeps every query you ran (on this computer) and every script you deployed (in the
  project): the migration history of each target.
- **Compare schemas** (from the home screen) compares any two databases, projects or dumps.

Target databases are remembered per project on the local machine only, never in the project.

The web UI is embedded at compile time: run `npm run build` in `tuskwright-app` before
`cargo build`, or `serve` answers with the API only.

## Building

Rust 1.85+ and a C toolchain with libclang (pg_query builds PostgreSQL's parser). On Windows
install LLVM and set `LIBCLANG_PATH=C:\Program Files\LLVM\bin`.

```sh
cd tuskwright && cargo test
```

## Layout

- `tuskwright/`: engine library and CLI
- `tuskwright-app/`: the UI (Svelte) and the desktop shell (`src-tauri`)
- `fixtures/`: pgCodeKeeper's PostgreSQL test fixtures (acceptance suite)
- `utils-rs/`: the first unit ported with rust-anything (recorded against the Java original)
- `docs/`: decisions (ADRs), port map, glossary, handoff notes

## License

Apache-2.0. See `LICENSE` and `NOTICE`.
