# Tuskwright — port decisions

Tuskwright is a Rust port of pgCodeKeeper (Apache-2.0, TAXTELECOM LLC). It was built in
`pgcodekeeper-core/rust/` and now lives in github.com/codejunction/tuskwright. The original stays the reference.

## ADR-001: Name the project Tuskwright
Status: accepted (2026-12-03)
Context: The user asked for a name not already used by an open-source project. On 2026-12-03, `tuskwright` was free on crates.io and npm and matched no GitHub repository name.
Decision: Product, crate and binary are named `tuskwright`. The name "pgCodeKeeper" appears only in attribution.
Consequences: Apache-2.0 NOTICE and attribution to pgCodeKeeper ship with the source.

## ADR-002: PostgreSQL only
Status: accepted (2026-12-03)
Context: The core supports PostgreSQL, MS SQL and ClickHouse. The user needs PostgreSQL.
Decision: Port only the `pg`, `base`, `api` and shared packages. Leave out `database/ms/**` and `database/ch/**`.
Consequences: Units under `ms/` and `ch/` are out of scope, and so are the TSQL and CH grammars. Adding them later needs a new ADR.

## ADR-003: Parse with pg_query.rs instead of porting the ANTLR grammar
Status: accepted (2026-12-03)
Context: `SQLParser.g4` and `SQLLexer.g4` (about 4.7k lines) feed `pg/parser/**`. Rust's ANTLR runtime is unmaintained. pg_query.rs wraps libpg_query, which is the PostgreSQL server's own parser.
Decision: Parse SQL with the `pg_query` crate and build the schema model from its protobuf AST. Do not port the ANTLR grammars or the parse-tree listeners.
Consequences: Parsing is not held to the original. Its output (the schema model) and everything after it are (ADR-005). Units that take ANTLR contexts are rewritten, not bridged. Building needs a C compiler for libpg_query.

## ADR-004: Record ground truth with JDK 21 and Maven
Status: accepted (2026-12-03)
Context: rust-anything records the original's behavior by running it.
Decision: Temurin JDK 21 and Maven 3.9.9 are installed for the user, and the core is built with `mvn -DskipTests install`.
Consequences: Units with plain inputs (strings, numbers) are recorded and gated with rust-anything.

## ADR-005: Byte-for-byte migration scripts on the original's fixtures
Status: accepted (2026-12-03)
Context: `src/test/resources/.../it/diff/pg` holds about 346 `<name>_original.sql` / `_new.sql` / `_diff.sql` triples. `it/depcies/pg` holds the dependency-ordering cases.
Decision: For every PostgreSQL fixture, `tuskwright diff original new` must equal `_diff.sql` byte for byte, with no whitespace normalization.
Consequences: A Rust test runner over the fixtures is the engine's acceptance suite. Any accepted difference needs the user's yes and a new ADR.

## ADR-006: UI is Tauri 2 + Svelte + CodeMirror 6
Status: accepted (2026-12-03)
Context: The Eclipse SWT/JFace UI (about 33k lines) cannot be ported to Rust. The user wants a fast, modern, classy and simple UI.
Decision: A new Tauri 2 desktop app with a Svelte frontend and CodeMirror 6 for SQL editing and diffs. It calls the Rust engine in-process through Tauri commands.
Consequences: The UI is new code, held to the engine's behavior rather than the Eclipse UI's. It is built after the engine milestone (ADR-009).

## ADR-007: Keep pgCodeKeeper's project format
Status: accepted (2026-12-03)
Decision: Read and write the original's on-disk project layout (`.pgcodekeeper`, the `SCHEMA/<schema>/<TYPE>/<name>.sql` layout, ignore lists and dependency lists) unchanged.
Consequences: Existing pgCodeKeeper projects open in Tuskwright and the other way round. `PgModelExporter` output is held to the original.

## ADR-008: Connect with tokio-postgres
Status: accepted (2026-12-03)
Decision: Replace JDBC (`pg/jdbc`, `base/jdbc`) with `tokio-postgres`, using TLS through `rustls`.
Consequences: Loading from a live database (`PgJdbcLoader`) is held to the original through `it/jdbc/pg` and recorded runs against a test database.

## ADR-010: Drop Greenplum and SQL that PostgreSQL rejects
Status: accepted (2026-12-03)
Context: pg_query (PostgreSQL 18 parser) rejects 37 of 785 PG fixture inputs. 27 are Greenplum syntax (`DISTRIBUTED BY`, `EXTERNAL TABLE`, column `ENCODING`, `EXECUTE ON`). The other 10 are SQL that PostgreSQL itself refuses (`WITH OIDS`, removed in PG 12, and similar).
Decision: Tuskwright does not support the Greenplum dialect. Fixtures whose input pg_query rejects are skipped in the acceptance suite, each listed by name with its reason.
Consequences: About 20 fixture triples leave the ADR-005 bar. Input that PostgreSQL rejects gets a parse error with its location, instead of pgCodeKeeper's lenient result.

## ADR-011: Record ground truth in WSL
Status: accepted (2026-12-03)
Context: On Windows, `rust-anything record` passes all 553 Java sources to javac on one command line (about 65k characters; the limit is 32,767).
Decision: rust-anything's record/diff/bench/gate run in WSL Ubuntu 24.04, with user-level JDK 21, Maven and rustup. Tuskwright itself builds and ships on Windows.
Consequences: Unit crates must build on both Linux (for the bridge) and Windows (for the app).

## ADR-012: Compare fixture scripts the way the original's own test does (refines ADR-005)
Status: accepted (2026-12-03)
Context: `IntegrationTestUtils.assertResult` compares `expected.trim()` with `actual.trim()` through `assertIgnoreNewLines`. `getScript` also requires each dump to diff empty against itself.
Decision: `tuskwright/tests/fixtures.rs` applies exactly that: trim both, normalize CRLF to LF, compare exactly, and require both self-diffs to be empty. Fixture lists and settings come from `PgDiffTest.java` (`tests/manifest.txt`).
Consequences: Beyond trimming and line endings, output must match byte for byte. `tests/passing.txt` is a ratchet: a fixture that passed once must keep passing.

## ADR-013: Carry on through every wave without stopping (overrides ADR-009's check-ins)
Status: accepted (2026-12-03)
Context: The user said "Don't stop until complete. Do everything".
Decision: The waves in MAP.md run back to back. Decisions that would have waited for the user's answer are made on the evidence, recorded as ADRs and listed in HANDOFF.md for review.
Consequences: Waivers, attestations, bindings, known-diffs and any loosened verdict still need the user's yes (rust-anything rules). They stay listed as open, not acted on.

## ADR-014: Read statements from PostgreSQL's token stream (refines ADR-003)
Status: accepted (2026-12-03)
Context: pgCodeKeeper keeps source text for types, defaults, bodies and queries (`getFullCtxText`) and token text for names and options (`getText`). pg_query's protobuf AST has start locations but no end locations.
Decision: pg_query parses each script (validation, statement boundaries, statement kind). The statement readers in `loader/stmt.rs` work on `pg_query::scan` tokens, which come from PostgreSQL's own lexer, and reproduce `getText` / `getFullCtxText` over token ranges. Dependency analysis walks pg_query's parse trees, and PL/pgSQL bodies go through `parse_plpgsql`.
Consequences: Lexing and parsing stay PostgreSQL's own. The readers are about 3.5k lines of Rust instead of a ported ANTLR grammar.

## ADR-015: Dependency analysis without the system catalog model
Status: accepted (2026-12-03)
Context: The original resolves every name against a serialized catalog of PostgreSQL's system objects, with full type inference (`parser/expr`, about 3.6k lines, plus `MetaContainer`).
Decision: `loader/analysis.rs` resolves what reaches the dependency graph: relations, columns, casts to user types, `'x'::reg*` literals, user functions (overloads chosen by argument count and the argument types it can infer), primary keys behind GROUP BY, and PL/pgSQL FOR-loop records. It does not model system functions or implicit casts.
Consequences: Every fixture passes (ADR-005). Overloaded user functions called with arguments whose types need system catalog inference can resolve differently from the original. Such a case would be a new fixture first.

## ADR-016: Read live databases with pg_dump for now (amends ADR-008)
Status: accepted (2026-12-03)
Context: pgCodeKeeper reads live databases with about 5.5k lines of catalog queries (`pg/jdbc`). Porting them faithfully needs PostgreSQL servers of every supported version to record against. `pg_dump --schema-only` writes the same normalized definitions (it uses the same `pg_get_*def` functions), and the dump loader already passes every fixture.
Decision: `live::load` runs `pg_dump --schema-only` (or `TUSKWRIGHT_PG_DUMP`) and feeds its output to the dump loader. Scripts run through tokio-postgres with rustls (ring), as ADR-008 says. A port of the catalog readers stays on the map as a later unit, recorded against test servers.
Consequences: Comparing against a live database needs `pg_dump` installed. It is checked end to end against PostgreSQL 16 (`apply` → `export` → edit → `deploy` → empty `diff`, and the danger guard).

## ADR-017: One UI, two shells: desktop (Tauri) and web (`tuskwright serve`)
Status: accepted (2026-12-03), at the user's request ("Do both. Web and desktop")
Context: The user wants a lightweight desktop app and a web interface started from the CLI.
Decision: The compare session lives in the library (`session.rs`). The Tauri app calls it through commands; the CLI's `serve` subcommand (feature `server`, on by default through `cli`) exposes the same calls as `POST /api/<command>` with axum and serves the Svelte build embedded by rust-embed, so the web UI ships in one binary. `api.ts` picks the transport at runtime. The server binds to 127.0.0.1 by default and checks a per-run random token (or `TUSKWRIGHT_TOKEN`) on every API call, and warns when bound elsewhere. Web mode has no native file pickers (paths are typed) and saves scripts as downloads.
Consequences: Both shells behave the same and share the session tests. The server holds one session at a time behind a global lock, which fits one user; hosting for many users would need per-client sessions and real authentication.

## ADR-019: One-stop workspace: live database, queries, git
Status: accepted (2026-12-04), at the user's request ("a one stop shop for database project management, git change support as well as live query run features like sql-database-project + ssms")
Decision: The project workspace gets an activity bar: Project (files), Database, Source control, History.
- Database objects are read with the same `pg_dump` + loader path as compare and shown as the project files they would be (`dbtools::objects`, `project::file_texts`), so the tree and the definitions match the project's format.
- Queries run with tokio-postgres's simple query protocol on a new connection per run (`dbtools::query`): text values, one result per statement, at most 2000 rows kept per result. Session state does not carry between runs.
- Query history is per computer (local storage), not in the project. The migration history is the deployment scripts already recorded in the project (ADR-018), so it travels with git.
- Git is the user's own `git` command line (`git.rs`), scoped to the project folder (`-- .`), so a project inside a larger repository works and the user's config and credentials apply.
- New-object templates are placed by loading them and asking the project's folder rules (`structure.properties` included); child objects are appended to the table's file.
Consequences: everything goes through `workspace::call`, so both shells get it with no shell changes. No DB-side migration table: it would show up as a difference on every compare.

## ADR-037: An index without USING is btree (departs from pgCodeKeeper)

**Context.** PostgreSQL always writes the method back (`pg_get_indexdef`, `pg_get_constraintdef`,
pg_dump: `USING btree`), but pgCodeKeeper compares a left-out method as different from `btree`. A
project written by hand with `CREATE INDEX i ON t (c)` never matched the database it was deployed
to: every deploy dropped and rebuilt those indexes, which blocks writes on a big table. Found on
2026-12-31 by re-comparing after a deploy.

**Decision.** With the user's yes, a missing method compares equal to `btree`, case-insensitively,
for indexes and EXCLUDE constraints (`kinds::index::same_method`). Scripts still write what the
source says. The `compare_indices` fixture's expected diff loses the rebuild of `i5` and `i6`.

**Consequences.** One of the 312 parity fixtures now carries a Tuskwright expectation instead of
pgCodeKeeper's. Changing `(c)` to `USING btree (c)` is no longer a change.

## ADR-036: No Intel Macs

**Context.** The user wants Windows, Linux and Macs with Apple silicon only.

**Decision.** Releases have no Intel Mac files. `install.sh` says so on an Intel Mac; on Apple silicon
in a terminal under Rosetta, which also says x86_64, it installs the Apple silicon build. A build
from source on an Intel Mac gets no downloads of client tools or plugins.

**Consequences.** A release has 22 files. v0.1.8 is the last one with files for Intel Macs.

## ADR-035: Prebuilt plugins, and `tw`

**Context.** The ten provider plugins needed Rust and a `cargo install` with a long URL. The user
wants `tuskwright list plugins`, `install plugin supabase` and `uninstall plugin supabase`, prebuilt
plugins, and a short name for the program.

**Decision.** Every release has, for each system, `tuskwright-plugins-<target>.tar.gz` with the ten
programs and its SHA-256.
- They are files of the release, not of the git repository: ten programs for five systems are 50 MB
  a release, which every clone would keep forever.
- `install plugin` downloads the archive of its own version with the system's `curl`, checks it,
  unpacks only the plugins asked for, starts each once, and only then puts them in Tuskwright's data
  folder. A wrong name or a damaged file changes nothing.
- One archive of 10 MB, not ten: a release has 10 more files instead of 100.
- The plugins have Tuskwright's version, so `list plugins` can say which are from another one.
- `uninstall plugin` removes what `install plugin` put there, never a plugin from elsewhere.
- `tw` is a link (on Windows a hard link: a `.cmd` file would break arguments with `&`) that the
  installers make next to `tuskwright`. They leave another program called `tw` alone.

**Consequences.** Upgrading Tuskwright does not upgrade the plugins: `install plugin` again does.
`tuskwright plugin list` stays, and says what each installed plugin can do.

## ADR-034: The ER diagram on Svelte Flow and dagre

**Context.** The diagram of ADR-024 was a fixed picture: no zoom, no dragging, and one long column
when many tables reference the same one. dbdiagram.io is not open source (only its language, DBML,
is); ChartDB and drawDB are AGPL-3.0 and whole React applications.

**Decision.** The Docs tab draws with Svelte Flow (`@xyflow/svelte`, MIT), and dagre
(`@dagrejs/dagre`, MIT) places the tables. It still reads the project and never changes it.
- `erd.ts` has the geometry and no Svelte, so `npm test` checks it: a table is right of those it
  references, none overlap, the same tables give the same diagram.
- dagre lays out each group of related tables by itself; the groups go on shelves. A rank that makes
  a group higher than wide is folded into columns, in dagre's order.
- A line runs between the rows of its columns, out of the sides that face each other, and behind the
  tables: above them, a table with a hundred references hides everything next to it.
- Tables that were dragged are remembered per project in the viewer's `localStorage`, not in the
  project: a place in a picture is no change to the schema.
- The details of each table have a view of their own, so scrolling there and zooming here do not
  compete for the wheel.

**Consequences.** About 270 kB more in the app before compression. The Mermaid diagram in `SCHEMA.md`
is as before. Lines do not go around tables.

## ADR-033: The ten providers

**Context.** The specification behind ADR-031 names ten providers; the user asked for all of them.

**Decision.** `plugins/providers` has one program for each and one library under them: requests, waiting,
URLs, and the rule that only a branch named `tw-test-…` is ever deleted, which each plugin checks
against the provider's own answer. Replies in the tests are shaped as the provider's API description or
client library has them. A manifest names only what the provider can do. Where the specification
does not work out:
- **Amazon and Google** go through their own programs, `aws` and `gcloud`: they know profiles, single
  sign-on, roles and refreshes, which a plugin would have to repeat. Names from a project's file are
  checked before they become arguments.
- **PlanetScale** makes roles for an hour to read with. Deploying as one would leave tables owned by
  a role that ends, so that goes as `postgres`, whose password the user gives.
- **Prisma** shows a password only for a new connection. Each use makes one, and removes ours from
  more than a day before.
- **Supabase** is reached through its pooler by session (5432) for everything: the direct address is
  IPv6 only unless paid for, and the pooler by transaction breaks `pg_dump`.
- **Railway's** redeploy hook is left out: nothing says which of the user's services to restart.
- **RDS instances** and **AlloyDB** have no quick copy, so no branches. DigitalOcean's, Aiven's,
  Aurora's and Cloud SQL's are servers; they get the original's network and firewall rules.
- **On-demand backups** do not exist at Neon, Supabase, Prisma, DigitalOcean and Aiven.
- **Rules** gained `exclude_tables` (for `_prisma_migrations`), and `exclude_roles` counts for owners
  too: `doadmin` or `avnadmin` as an owner says nothing about the project.

**Consequences.** None has been run against the real service, for want of accounts: a first
`plugin status` and `plugin discover` with a real key, and a `--dry-run`, come before relying on one.

## ADR-032: `test-migrate` tries a deployment on a copy of the schema

**Context.** The plugin specification asks for a migration to be tried on a branch at one provider
before it goes to a database at another.

**Decision.** `tuskwright env test-migrate` reads the target's schema, makes it again in a new
database in the sandbox, runs the script there, checks that nothing is left to deploy, and runs the
statements of `--assert`: none may fail or return false. The sandbox is any environment, or
`<provider>:<resource>`; a provider with branches gets a new branch for it. The database and the
branch go afterwards, however the test ends short of the program being killed.

**Consequences.** Without a provider any local server will do. Rows, owners and privileges are not
copied, so it says nothing about how long the script takes or whether existing rows break it. An
object that needs one of the provider's own schemas (a foreign key to Supabase's `auth.users`)
cannot be copied, and the test says so.

## ADR-031: Provider plugins

**Context.** The user's specification for hosted PostgreSQL ("Multi-Provider Plugin System"):
programs named `tuskwright-plugin-<provider>` that know a provider's API, spoken to in JSON-RPC over
standard input and output, for ten providers, on the command line, in the app and over MCP.

**Decision.** The protocol is the specification's, in `plugins/sdk`, which plugins in Rust use too.
`plugins.rs` finds, runs and calls them; `envs::link` turns an environment into a URL, rules and a
plugin for every command and for MCP. Built so far: `plugin list|status|discover`, environments with
a `provider`, schema rules and their overrides, backup and deploy hooks, `env drift --all`,
`env test-migrate` (ADR-032), and the plugin for Neon. Where the specification leaves room or
does not work out:
- **Neon's resources** are `<project>/<branch>`: its API takes no branch without the project.
- **Rules are applied to both sides** of every comparison, before it: what they name is not shown,
  not dropped and no drift. `TUSKWRIGHT_<ENV>_URL` replaces the connection and not the rules.
- **Programs** are taken from absolute folders only, and the name from a project's file has to be a
  plain word, so a cloned project cannot bring its own. They do not see `TUSKWRIGHT_*` or
  `PGPASSWORD`. A plugin is still a program with the user's rights: install ones you trust.
- **Credentials** come from the environment. There is no `plugin login` yet: it needs the systems'
  keychains, not a file with its key beside it.
- **Secrets** a plugin was given or gave are blanked out of errors, deployment records and the
  agent log (`plugins::redact`).

**Consequences.** The other nine providers are ADR-033. Open: `sync-data`, `portability-check`,
`plugin login`, the app (it shows such environments and keeps their settings) and the MCP tools for
plugins.

## ADR-030: A project with an ignore list is not deployed unasked

**Context.** pgCodeKeeper leaves what `.pgcodekeeperignore` names out of its comparisons (ADR-007
keeps the file). Tuskwright does not read it yet (MAP.md, `ignorelist/`), so a deploy dropped
views and functions that a team had hidden on purpose, without a warning.

**Decision.** Until it is read, such a project counts as something to allow, like losing data:
`deploy` and `env deploy|promote|rollback` refuse without `--allow IGNORE_LIST`, and the app says
what the comparison holds and asks for confirmation. `danger::refuse` decides for every command.

**Consequences.** A pipeline for such a project stops until someone has gone through the script and
allowed it. This goes when the list is read.

## ADR-029: Concurrent index builds follow the script

**Context.** "Build indexes concurrently" never did. With the script in a transaction (the app's
default) `CONCURRENTLY` was left out without a word, as in the original; without one PostgreSQL
refused it, because `run_sql` sends the script in one message and that is a transaction too.

**Decision.**
- **Script.** Concurrent builds come after the rest, outside its transaction (`convert::Concurrent`,
  `Phase::Post`). A changed index is built as `tw_new_<name>` and then swapped in, so the table
  always has one. Built in the script as ever: an index on a table the script creates or on a
  partitioned one, one that a foreign key in the script needs, and a changed one whose columns or
  functions change too.
- **Running.** `live::execute` sends the statements that need it on their own and the rest in one
  batch as before. A failed build leaves an index that is not valid, which `pg_dump` does not show
  and which stops the next try: a build's own is dropped, an older one is named in the error.
- **In part.** A script that stops after its first batch is `Error::Unfinished`. The deployment is
  recorded with the reason, because the database did change, and the command fails.

**Consequences.** With concurrent builds a deploy is no longer all or nothing; the confirmation says
so. The scripts differ from the original's for this option, which no fixture covers (ADR-005).

## ADR-028: Connections follow libpq's rules for TLS

**Context.** Tuskwright reads a database with `pg_dump`, which is libpq, and runs scripts, queries
and data copies on it with tokio-postgres and rustls (ADR-008, ADR-016). libpq checks no
certificate unless told to; rustls checked every one against those the computer trusts. So on a
server with a certificate of its own (Amazon RDS, Ubuntu's PostgreSQL package, any self-signed
one) comparing worked and deploying failed, with "error performing TLS handshake" and no reason.

**Decision.** `conn.rs` makes every connection. `sslmode` and `sslrootcert` mean what they mean to
libpq, and come from the URL, else from `PGSSLMODE` and `PGSSLROOTCERT`:

| `sslmode` | TLS | The server's certificate |
|---|---|---|
| `disable` | no | |
| `prefer` (the default), `allow` | when the server has it | checked when `sslrootcert` is given |
| `require` | yes | checked when `sslrootcert` is given or `~/.postgresql/root.crt` is there |
| `verify-ca` | yes | signed by a root certificate |
| `verify-full` | yes | signed by a root certificate, and for this host |

`sslrootcert=system` means the authorities the computer trusts, and `verify-full`. A connection
that fails says why: `live::describe` adds the errors behind tokio-postgres's own. The tests in
`conn.rs` connect to a TLS server of their own, with the certificates in `tests/tls`.

**Consequences.** By default an impostor in the server's place goes unnoticed, as with `psql`;
`verify-full` rules it out, and the README says how. Where libpq's `prefer` goes on without TLS
after a failed handshake, Tuskwright stops and gives the reason. rustls checks only version 3
certificates that name the host in `subjectAltName`. Version 1 ones, which the commands in
PostgreSQL's manual make with OpenSSL 3.0, work unchecked and with TLS 1.3. No client certificates.

## ADR-027: The assistant chat: Claude Code and Devin in the app

**Context.** The user asked for a chat panel in the app, with Claude Code as well as Devin.

**Decision.** `agent.rs` runs the user's own `devin acp` (ACP, JSON-RPC over stdio) or
`claude -p --input-format stream-json --output-format stream-json --permission-prompt-tool
stdio` (Claude Code's SDK protocol: `can_use_tool` control requests answered by the host) in
the project folder. Both hand the agent `tuskwright mcp <project>` (ACP's `session/new`
`mcpServers`, Claude's `--mcp-config`); the desktop app answers `<app> mcp <project>` itself.
Both protocols become one event stream (`ready`, `text`, `tool`, `ask`, `done`, `exit`) read by
long polling, like the terminal, through `agentStart/Send/Read/Answer/Cancel/Close`.
Permission requests for `mcp__tuskwright__*` tools are allowed by the client (the server has
the guardrails); every other request goes to the user. ACP options are cut to allow once,
allow for the session and reject, so the chat never writes "always" rules into the agent's
settings or switches it to a mode that stops asking. The web server offers the assistant only
when it offers the terminal (listening on loopback).

**Consequences.** Two protocols for two agents, no npm adapter to install. Other ACP agents
(Gemini CLI, Zed's adapters) would need one more `Kind::Acp` command. Devin's default mode
edits files in the workspace without asking; edits show as git changes. The agent sees the
user's other MCP servers and settings, as in its own terminal.

## ADR-026: An AI agent through MCP, with guardrails

**Context.** The user asked for Devin CLI as an assistant "for helping in finding and doing
things, of course with guardrails", and to build it with the proposed guardrails.

**Decision.** `tuskwright mcp <project>` is an MCP server on stdio (JSON-RPC by hand on
`serde_json`, no SDK), so any agent can use it. The guardrails are in the server, not in the
agent's settings: tools read, build, compare (script plus row counts of what it would lose),
check drift, write docs and run one SELECT/EXPLAIN/SHOW (checked with `pg_query`) in a
`BEGIN READ ONLY` transaction with a 10 s statement timeout. Writes are limited to the project's
`.sql` files outside dot folders, followed by a build, so every change is a git change a person
reviews; `--read-only` removes them. There is no deploy, promote or rollback tool: a person
does those. The agent may connect to the environments given with `--env`, by default all but
the last. Connections come from `envs::connect_url`, and any URL in a reply is masked. Every
call is appended to `.tuskwright/agent-log.jsonl`.

**Consequences.** An in-app chat (ACP, as Zed hosts Devin) can come later on the same tools.
A read-only transaction does not stop functions that act outside the database (`dblink`,
`pg_terminate_backend`); the README says to use a read-only role for that.

## ADR-025: Environments on the command line

**Context.** The user asked for the CLI support proposed earlier: deploy and promote by
environment name, with passwords from the CI's secrets.

**Decision.** `tuskwright env list|deploy|promote|drift|rollback <project> …` reads
`.tuskwright/environments.json` and writes the same deployment records (with `-- Commit:` and
`-- Lost:` lines), baseline and snapshots as the app (`envs.rs`), so CI and the UI share one
history. A password comes from `TUSKWRIGHT_<ENV>_PASSWORD` or `PGPASSWORD`, a whole URL from
`TUSKWRIGHT_<ENV>_URL`. Data loss is refused unless `--allow` names it, as in `deploy`, and
each loss is printed with the rows that hold data there. `drift` exits 1 when the environment
changed outside Tuskwright; `rollback --before now` undoes that. `drift` now lists an object
only when its own SQL differs, so a table with a column added by hand is listed along with a
new index on it.

**Consequences.** CI that deploys should commit `.tuskwright/` back (the README's GitHub Actions
example does), or the next run has no snapshot to roll back to or check drift against. No
packaged GitHub Action: the install script and one command cover it.

## ADR-024: Query plans and schema docs

**Context.** The user asked for an EXPLAIN view in the query editor (plan tree, slowest steps)
and for schema docs with an ER diagram generated from the project.

**Decision.**
- **Explain** runs `EXPLAIN (FORMAT JSON)` through the existing query path; **Explain analyze**
  runs `BEGIN; EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) …; ROLLBACK;`, so data changes are undone.
  The app draws the plan itself: a step's own share is its total (time × loops, or cost) minus its
  children's; the three largest are listed first, and row estimates 10× off are flagged. No
  server code: the plan is the result of a query.
- **Docs.** `docs.rs` reads the model of any source (project, database, dump) into tables,
  columns (type, null, default, comment, PK, referenced table), foreign keys, other keys and
  indexes, views and functions. `markdown` writes it with a Mermaid `erDiagram`, so the file reads
  well on GitHub and GitLab; `tuskwright docs <source>` prints it, and the app's **Docs** tab
  draws the diagram as SVG (a table sits one column right of the tables it references) and can
  write `SCHEMA.md` into the project.

**Consequences.** No diagram library. The layout is simple: large schemas give tall columns,
and the diagram scrolls. Parallel plans sum worker time, so a step can show more time than the
whole query took.

## ADR-023: Tracking environments: commits, schema snapshots, drift and rollback

**Context.** Environments (ADR-022) showed only when each was last deployed. The user asked for
each environment to be tracked properly, for a rollback per environment, and for clear warnings
when a migration destroys data ("For destructive migrations like delete columns notify
accordingly").

**Decision.**
- **Commit.** Each deployment record gets `-- Commit: <hash>`: the project's HEAD for Publish
  (marked "with changes not committed" when project files outside `.tuskwright/` differ), the
  source environment's commit for Promote, and the snapshot's commit for a rollback. The
  Environments view shows it and how many commits the project is ahead (`git rev-list --count`).
- **Snapshots.** After every deployment the environment's schema (`pg_dump --schema-only`) is kept
  in `.tuskwright/snapshots/<stamp>_<env>.sql`, the same stamp as its deployment record. Before an
  environment's first deployment a `<stamp>_<env>.baseline.sql` keeps where it started. They sit
  in the project, so they travel with git like the deployment history.
- **Drift.** "Check for changes made by hand" compares the newest snapshot with the live database
  and counts the differences. Undo returns the database to the snapshot; Pull keeps the changes.
- **Rollback.** Rolling back deployment D opens a normal compare: A is the environment, B is the
  snapshot from just before D (the previous deployment's, or the baseline). The script, its
  warnings and the confirmation are the same as for Publish, and the rollback is recorded as a
  deployment. It restores the schema, not rows: data that D or the rollback drops is gone.
- **Data loss.** `danger::losses` names the object behind every data-losing statement, and
  `danger::count_rows` counts the rows that hold data there in the target (non-null values for a
  column), capped at 1,000,001 rows and 3 seconds per count. The script tab, the confirmation and
  the deployment record list them; the confirmation box names the row total.

**Consequences.** No table in the target database: tracking stays in the project. Rollback cannot
go further back than the first deployment Tuskwright snapshotted. Drift is checked on request,
because it runs `pg_dump`.

## ADR-022: Environments in the project, and promotion between them

**Context.** A project had loose "targets" kept in the browser only: nothing said which database
was develop or prod, teammates did not share them, and moving a change on meant publishing the
project again to each database. Teams work with an ordered set of environments and promote
what works in one to the next, sometimes with its data.

**Decision.**
- Environments are an ordered list of `{ name, url }` in `.tuskwright/environments.json`, in the
  project and so in git. The URL may be empty (not connected yet). Passwords are split out of the
  URL on save and kept on this computer (`tw.secrets:<dir>`); the file never holds one.
- New project asks for them (develop, staging, prod by default; the first one gets the database
  the project is imported from). Old targets on this computer become the environments the first
  time the project opens.
- The current environment replaces the target for Publish, Pull and queries. The Environments
  view shows each one with its last deployment (from `.tuskwright/deployments/`, by name) and a
  **Promote to <next>** step between neighbours.
- Promotion is a comparison of the next environment (A) with the previous one (B), deployed like
  Publish, in one of three modes: **Schema** (the script), **Data** (rows only, planned against
  A's own tables: `DataOptions::as_is`) or **Schema and data** (ADR-020's run). Deployments record
  `-- Promoted from <env>`.
- Dialogs do not scroll sideways: their single column is `minmax(0, 1fr)` and long text such as a
  connection wraps.

**Consequences.** Promotion is between neighbours only, and the CLI has no promotion command yet.
"In sync" is not tracked per environment beyond its deployment history: a database changed by
hand shows up when the next promotion or publish compares it.

## ADR-021: A data migration is a background job, and blocks deploys until it ends

**Context.** The run lived in the Data tab: opening another tab unmounted it, its progress was
lost and the user had to start again, while the copy went on in the server. Nothing stopped a
deploy or a second run into a database that was being filled.

**Decision.**
- The run is a job outside the tabs (`job.svelte.ts`): it polls the server, records the
  deployment when the run succeeds, and the Data tab and the status bar only show it. The status
  bar shows the phase and batches with **View** (opens the publish tab on the Data tab) and
  **Stop**.
- The server keeps what the run is (source, target, plan and the caller's notes) and returns the
  latest run from `dataCurrent`, so a reloaded page attaches to a run that is still going.
- One run at a time. `datamove::ensure_idle` refuses, while a run is going, new runs, plans and
  every deploy: `Session::deploy_target` calls it, so the web server and the desktop app both
  refuse. The UI disables **Deploy** and says why. Queries in the query editor are not blocked.

**Consequences.** A run that ends while no page is open is not recorded in the project's
deployments. In the desktop app the run belongs to the app's process: closing the app stops it.

## ADR-020: Data migration with the schema: a plan, batched parallel copy, and a script
Status: accepted (2026-12-07), at the user's request ("Plan and script for batched and parallel data migration as well along with schema")
Context: Publishing changes the target's schema only. Moving a database to a new server, or filling a new environment from an existing one, also needs the rows, and big tables need batches and parallel workers.
Decision: A publish can copy data from a source database (`datamove.rs`). It runs in four phases:
1. **Schema:** the migration script, with the creation of new indexes, triggers and foreign keys held back (`Settings.defer_post_data`, a Tuskwright setting). They are created after the data, the way `pg_restore` orders pre-data and post-data, so new tables load without index upkeep, trigger side effects or foreign key order. The full script keeps both parts, separated by the line `DATA_MARKER`.
2. **Data:** every table that is in both the source and the desired schema (or the ones picked), read from one consistent snapshot of the source (`pg_export_snapshot`, shared by every worker as `pg_dump -j` does) and written with `COPY`. A table is split into batches of physical page ranges (`ctid >= '(a,0)' AND ctid < '(b,0)'`), sized from `reltuples` and the table's pages, which PostgreSQL 14+ reads with a TID range scan, so batches need no key and no extra pass. Older sources copy a table in one batch. Each batch commits on its own. Tables are grouped in levels by the foreign keys that already exist in the target (the only ones in force during the copy); a level's batches run on `workers` connections in parallel, and levels run in order. Partitions are copied as their leaf tables; extension member tables are left out.
3. **Post-data:** the held-back statements.
4. **Finish:** sequences owned by the copied tables get the source's values; the tables are analyzed.
Options: tables, workers, batch rows, empty the target tables first (`TRUNCATE`, shown as a data-losing step), and skip triggers and foreign key checks (`session_replication_role = replica`, which needs a superuser or the grant). The plan names what it cannot order safely (a table that references itself, a cycle, triggers already on a target table, a target table that already has rows).
The same plan writes a POSIX shell script that runs it with `psql` (`xargs -P` for the workers, the script calling itself per batch). Separate `psql` processes cannot share a snapshot, so the script says to stop writes to the source first.
Consequences: Column lists are the source's non-generated columns that the desired schema has (all of them for partitions and inheritance children, whose columns the model does not list). A failed run leaves the batches that committed; the target is not rolled back, and running again needs "empty first" or a clean target. No resume of a half-done table, no upsert, no row filters or transforms: later units if needed.

## ADR-018: Project-first UI (database project and change management)
Status: accepted (2026-12-03), at the user's request ("db project management and change management as the primary feature just like how sql database projects is in vscode")
Context: The first UI was a free A/B compare. The user works project-first.
Decision: The UI opens on projects: create (empty or from a database), open, recent. A project workspace has an explorer of object files, editor tabs (CodeMirror, Ctrl+S), New object templates, Build (syntax per file, then the full load), and per-project target databases (stored in local storage, not in the project, because URLs can carry passwords). Publish compares target → project and deploys; Pull compares project → target and writes into the project (`project::update`). Deployed scripts are recorded in `.tuskwright/deployments/` inside the project, which the project loader ignores. The free compare stays as a secondary tool. File access goes through `workspace.rs`, which only touches paths inside a folder holding the project marker and rejects `..` and absolute paths.
Consequences: Both shells share `workspace::call`. Build reports a syntax error per file without a line number (pg_query's Rust error carries no position) and one load error at a time.

## ADR-009: Windows first; check in after each wave
Status: accepted (2026-12-03)
Decision: Windows is the first target, with Linux and macOS later through Tauri. Milestone 1 is a `tuskwright` CLI (init, export, diff, check-danger) passing the fixtures. Milestone 2 is the UI. Stop for the user's go-ahead after each wave in MAP.md.
