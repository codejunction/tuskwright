# Tuskwright port map

Goal: a pure Rust PostgreSQL schema-as-code tool with pgCodeKeeper's project format, diff and
deploy, and a modern Tauri UI. Decisions: [DECISIONS.md](DECISIONS.md) (ADR-001…016).
Terms: [GLOSSARY.md](GLOSSARY.md). Measured state: `rust-anything map --write` → PORT_MAP.md.

Acceptance: the `it/diff/pg` fixtures byte for byte (ADR-005), plus `it/depcies/pg`.

## Units

| Wave | Unit (src/main/java/org/pgcodekeeper/core/…) | How | State |
|---:|---|---|---|
| 0 | `hasher/` | rust-anything bridge + record + gate | open |
| 0 | `pg/utils/` (`PgDiffUtils`, quoting, keywords) | rust-anything bridge + record + gate | ported in `utils-rs` (2,343 cases recorded; fmt/clippy/tests pass); diff blocked by rust-anything bug B-2 |
| 0 | `utils/` (string/file helpers used by the pg engine) | rust-anything bridge + record + gate | open |
| 0 | `ignorelist/`, `dependencieslist/` (own small grammars) | hand-written parser, recorded cases | open; until then deploys ask first (ADR-030) |
| 1 | Engine core: `api/schema`, `base/schema`, `pg/schema` (all 60 PG object classes), `pg/parser/**` rewritten on pg_query (ADR-003, ADR-014), dump loader, dependency analysis (ADR-015), `model/difftree`, `model/graph`, `script/` | rewrite, held to fixtures | **done 2026-12-03. `it/diff/pg`: 312/312 (22 skipped, ADR-010). `it/depcies/pg`: 84/84 (1 skipped, ADR-010).** fmt + clippy `-D warnings` clean. Project loader/exporter (`pg/project`, ADR-007) moves to wave 4 with the CLI |
| 2 | Live databases: read via `pg_dump` (ADR-016), run scripts via tokio-postgres + rustls (ADR-008) | new | **done 2026-12-03**, checked end to end on PostgreSQL 16. Later: port `pg/jdbc` catalog readers, recorded against test servers |
| 3 | `pg/formatter/`, `base/formatter/` | rewrite on pg_query tokens, held to `pg/formatter` fixtures | open |
| 4 | CLI `tuskwright` (diff, export, init, deploy, apply, check-danger) + project format (ADR-007) | new, mirrors `PgCodeKeeperApi` | **done 2026-12-03**. Project round trip 635/635 lossless (6 inputs lossy in the original too, listed in `tests/project.rs`) |
| 5 | Tauri 2 + Svelte UI (ADR-006), also served by `tuskwright serve` (ADR-017) | new | **done 2026-12-03**. Desktop and web share `session.rs`; project-first workspace (ADR-018) |

Out of scope: `database/ms/**`, `database/ch/**` (ADR-002); the Eclipse UI repo (ADR-006).

## Findings (2026-12-03)
- pg_query 18.1 (PostgreSQL 18 parser) parses 748/785 PG fixture inputs. Of the 37 it rejects, 27 are Greenplum syntax (`DISTRIBUTED BY`, `EXTERNAL TABLE`, column `ENCODING`, `EXECUTE ON`); 10 are SQL that PostgreSQL itself rejects (`WITH OIDS`, removed in PG 12, and similar). Probe: scratchpad `pgq-probe`.
- Building pg_query on Windows needs LLVM (`LIBCLANG_PATH=C:\Program Files\LLVM\bin`, set for the user).
- `rust-anything record` on Windows passes all 553 Java sources to javac on one command line (about 65k characters; Windows allows 32,767): os error 206. A drive alias (`subst`) still gives about 45k.

## rust-anything 5.1.1 bugs hit
- B-1 (Windows): `record` passes every Java source to javac on one command line → os error 206. Worked around by running in WSL (ADR-011, `tools/ra.sh`).
- B-2: Java results holding a lone UTF-16 surrogate are written as `\udXXX` escapes that rust-anything's own reader (serde_json) rejects ("unexpected end of hex escape"). `record` writes the cases, then `diff`/`gate` fail. In `utils-rs` this hits 11 `unquoteQuotedName` cases, where the generated input ends in an emoji and Java's `substring` splits the pair. Rust cannot hold those values either, so once B-2 is fixed they belong in `known-diffs.jsonl`, but only with the user's yes.
- B-3 (WSL on /mnt drives): `build` rewrites `Cargo.lock` after linking, and drvfs stores times to the second, so `diff` thinks the `.so` is stale. Work-around: `touch -r src/port.rs Cargo.lock` after `build`.

Filed 2026-12-03: B-1 → erkamyaman/rust-anything#1292, B-2 → #1291, B-3 → #1293. Re-run `utils-rs` diff/gate once #1291 ships.

## Open questions
- None blocking. Per ADR-013 the waves continue without stops; decisions made on the user's behalf are ADR-013…, listed in HANDOFF.md for review.
