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

Pick A (current) and B (desired): a `postgres://` URL, a project folder or a `.sql` dump. The
UI lists the differences, shows each object side by side and builds the script for the
selected ones. It deploys to A when A is a database and writes B's objects into A when A is a
project. Scripts that can lose data need an explicit confirmation.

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
