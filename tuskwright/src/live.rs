//! Live databases (ADR-008, ADR-016): reading a schema through `pg_dump --schema-only` and
//! running scripts through tokio-postgres.

use crate::Error;
use crate::model::{Db, quote, quote_string};
use crate::settings::Settings;
use std::process::Command;
use tokio_postgres::error::SqlState;
use tokio_postgres::{Client, SimpleQueryMessage};

/// Whether a source string names a database rather than a file or directory.
pub fn is_url(s: &str) -> bool {
    s.starts_with("postgres://") || s.starts_with("postgresql://")
}

use crate::pgtools::pg_dump;

/// A command that opens no console window (the desktop app has none to share).
pub(crate) fn command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// The hint the UI looks for to offer the download (`tuskwright pg-tools --install`).
pub const PG_DUMP_MISSING: &str = "Reading a database needs pg_dump: install the PostgreSQL client tools, run `tuskwright pg-tools --install`, or set TUSKWRIGHT_PG_DUMP";

/// The schema of a live database as `pg_dump --schema-only` writes it, without psql
/// meta-commands (`\restrict`, `\unrestrict`).
pub fn dump_schema(url: &str) -> Result<String, Error> {
    let out = command(&pg_dump())
        .args(["--schema-only", "--no-password", "--dbname", url])
        .output()
        .map_err(|e| Error::Load(format!("cannot run {}: {e}. {PG_DUMP_MISSING}", pg_dump())))?;
    if !out.status.success() {
        return Err(Error::Load(format!(
            "pg_dump failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let text = String::from_utf8(out.stdout).map_err(|e| Error::Load(e.to_string()))?;
    let text = text
        .lines()
        .filter(|l| !l.starts_with('\\'))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(fold_view_placeholders(&text))
}

/// pg_dump breaks a view's dependency on a primary key (`GROUP BY` on it) by creating a
/// placeholder view first and `CREATE OR REPLACE VIEW` with the real query after the
/// constraint. The loader, like pgCodeKeeper's, rejects the second as a duplicate, so the real
/// query takes the placeholder's place (before the view's OWNER and COMMENT statements).
fn fold_view_placeholders(sql: &str) -> String {
    if !sql.contains("CREATE OR REPLACE VIEW") {
        return sql.to_owned();
    }
    let Ok(parts) = pg_query::split_with_parser(sql) else {
        return sql.to_owned();
    };
    let mut out: Vec<String> = parts.iter().map(|s| s.to_string()).collect();
    let mut first = std::collections::HashMap::new();
    for i in 0..out.len() {
        let Some((name, replace)) = view_of(&out[i]) else {
            continue;
        };
        match first.get(&name) {
            Some(&j) if replace => out[j] = std::mem::take(&mut out[i]),
            None => {
                first.insert(name, i);
            }
            _ => {}
        }
    }
    let mut text = String::new();
    for s in out.iter().filter(|s| !s.trim().is_empty()) {
        text.push_str(s.trim());
        text.push_str(";\n\n");
    }
    text
}

/// The qualified name of a `CREATE [OR REPLACE] VIEW` statement and whether it replaces.
fn view_of(stmt: &str) -> Option<((String, String), bool)> {
    if !stmt.contains("VIEW") {
        return None;
    }
    let parsed = pg_query::parse(stmt, 0).ok()?;
    let node = parsed
        .protobuf
        .stmts
        .first()?
        .stmt
        .as_ref()?
        .node
        .as_ref()?;
    let pg_query::NodeEnum::ViewStmt(v) = node else {
        return None;
    };
    let rv = v.view.as_ref()?;
    Some(((rv.schemaname.clone(), rv.relname.clone()), v.replace))
}

/// Loads a live database's schema into the model.
pub fn load(url: &str, settings: &Settings) -> Result<Db, Error> {
    crate::loader::load(&dump_schema(url)?, settings)
}

/// A part of a script that goes to the server in one message, and so runs as one transaction.
#[derive(Debug, PartialEq, Eq)]
struct Piece<'a> {
    sql: &'a str,
    /// The index (schema, name) it builds concurrently.
    builds: Option<(String, String)>,
    /// Once it has run, the database is changed for good.
    changes: bool,
}

/// `sql` cut around the statements that PostgreSQL runs only outside a transaction: a message with
/// several statements is one. Other scripts stay in one piece, and go through or not as a whole.
fn pieces(sql: &str) -> Vec<Piece<'_>> {
    use pg_query::NodeEnum;
    use pg_query::protobuf::TransactionStmtKind as Kind;
    let mut out = vec![Piece {
        sql,
        builds: None,
        changes: true,
    }];
    if !sql.to_ascii_uppercase().contains("CONCURRENTLY") {
        return out;
    }
    let Ok(parsed) = pg_query::parse(sql, 0) else {
        return out;
    };
    out.clear();
    let mut starts = Vec::new();
    // Whether there are changes since the last commit, whether the script has a transaction open,
    // and whether the statement before goes on its own.
    let (mut pending, mut open, mut alone) = (false, false, true);
    for raw in &parsed.protobuf.stmts {
        let Some(node) = raw.stmt.as_ref().and_then(|n| n.node.as_ref()) else {
            continue;
        };
        let mut builds = None;
        let was_alone = alone;
        alone = match node {
            NodeEnum::IndexStmt(i) if i.concurrent => {
                let schema = i.relation.as_ref().map(|r| r.schemaname.clone());
                builds = Some((schema.unwrap_or_default(), i.idxname.clone()));
                true
            }
            NodeEnum::DropStmt(d) => d.concurrent,
            _ => false,
        };
        if alone || was_alone {
            starts.push(raw.stmt_location as usize);
            pending &= open; // the piece before is committed
            out.push(Piece {
                sql,
                builds,
                changes: false,
            });
        }
        match node {
            NodeEnum::VariableSetStmt(_) => {}
            NodeEnum::TransactionStmt(t) => {
                match t.kind() {
                    Kind::TransStmtBegin | Kind::TransStmtStart => open = true,
                    Kind::TransStmtCommit => open = false,
                    Kind::TransStmtRollback => (open, pending) = (false, false),
                    _ => {} // savepoints
                }
            }
            _ => pending = true,
        }
        if let Some(p) = out.last_mut() {
            p.changes = pending && !open;
        }
    }
    starts.push(sql.len());
    for (i, p) in out.iter_mut().enumerate() {
        let start = if i == 0 { 0 } else { starts[i] };
        p.sql = &sql[start..starts[i + 1]];
    }
    out
}

/// What the record of a deployment says when it stopped part of the way.
pub fn unfinished_note(why: &str) -> String {
    let lines: Vec<String> = why.lines().map(|l| format!("-- {l}")).collect();
    format!("\n\n-- Not finished:\n{}\n", lines.join("\n"))
}

/// Deploys for the app: the error, when only part of the script is deployed (ADR-029).
pub fn deploy(url: &str, sql: &str) -> Result<Option<String>, String> {
    match run_sql(url, sql) {
        Ok(()) => Ok(None),
        Err(e @ Error::Unfinished(_)) => Ok(Some(e.to_string())),
        Err(e) => Err(e.to_string()),
    }
}

/// How many indexes `sql` builds concurrently, on their own after the rest.
pub fn concurrent_builds(sql: &str) -> usize {
    pieces(sql).iter().filter(|p| p.builds.is_some()).count()
}

/// Runs a script: in one batch, as `PgCodeKeeperApi.runSQL` does, but for the statements that have
/// to go on their own (ADR-029). `Error::Unfinished` when a piece fails after one that counts.
pub(crate) async fn execute(client: &Client, sql: &str) -> Result<(), Error> {
    let mut changed = false;
    for p in pieces(sql) {
        let result = match &p.builds {
            Some(index) => build_index(client, p.sql, index).await,
            None => client.batch_execute(p.sql).await.map_err(|e| describe(&e)),
        };
        match result {
            Ok(()) => changed |= p.changes,
            Err(e) if changed => return Err(Error::Unfinished(e)),
            Err(e) => return Err(Error::Load(e)),
        }
    }
    Ok(())
}

/// Runs a `CREATE INDEX CONCURRENTLY`. One that fails leaves an index that is not valid: unused,
/// missing from every dump, and in the way of the next try.
async fn build_index(client: &Client, sql: &str, index: &(String, String)) -> Result<(), String> {
    let name = format!("{}.{}", quote(&index.0), quote(&index.1));
    let result = client.batch_execute(sql).await;
    let left = client
        .simple_query(&format!(
            "SELECT 1 FROM pg_catalog.pg_index WHERE NOT indisvalid AND indexrelid = \
             pg_catalog.to_regclass({})",
            quote_string(&name)
        ))
        .await
        .is_ok_and(|m| m.iter().any(|m| matches!(m, SimpleQueryMessage::Row(_))));
    let failed = |why: &str| Err(format!("building index {name}: {why}"));
    let in_the_way = format!(
        "it is there already, from a build that failed or is still running. If nothing is \
         building it, drop it and deploy again: DROP INDEX {name};"
    );
    match result {
        Ok(()) if !left => Ok(()),
        // IF NOT EXISTS passes over it.
        Ok(()) => failed(&in_the_way),
        Err(e) if left && e.code() == Some(&SqlState::DUPLICATE_TABLE) => failed(&in_the_way),
        Err(e) => {
            if left {
                // This build's own, so it can go.
                let drop = format!("DROP INDEX CONCURRENTLY {name}");
                if let Err(d) = client.batch_execute(&drop).await {
                    return failed(&format!("{}\n{drop}: {}", describe(&e), describe(&d)));
                }
            }
            failed(&describe(&e))
        }
    }
}

/// Runs a script on a database (`PgCodeKeeperApi.runSQL`).
pub fn run_sql(url: &str, sql: &str) -> Result<(), Error> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::Load(e.to_string()))?;
    rt.block_on(async {
        let (client, conn) = crate::conn::connect(url).await.map_err(Error::Load)?;
        let result = execute(&client, sql).await;
        drop(client);
        let _ = conn.await;
        result
    })
}

/// A server error with its detail and hint, as psql would show it; any other with its causes.
pub(crate) fn describe(e: &tokio_postgres::Error) -> String {
    match e.as_db_error() {
        Some(d) => {
            let mut s = format!("{}: {}", d.severity(), d.message());
            if let Some(detail) = d.detail() {
                s.push_str(&format!("\nDETAIL: {detail}"));
            }
            if let Some(hint) = d.hint() {
                s.push_str(&format!("\nHINT: {hint}"));
            }
            s
        }
        None => {
            // "error performing TLS handshake" and the like: the reason is in the errors behind it.
            let mut s = e.to_string();
            let mut cause = std::error::Error::source(e);
            while let Some(c) = cause {
                s.push_str(&format!(": {c}"));
                cause = c.source();
            }
            s
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pieces of `sql`: the text, the index it builds and whether it changes the database.
    fn cut(sql: &str) -> Vec<(&str, Option<String>, bool)> {
        let name = |(s, n): (String, String)| format!("{s}.{n}");
        pieces(sql)
            .into_iter()
            .map(|p| (p.sql.trim(), p.builds.map(name), p.changes))
            .collect()
    }

    #[test]
    fn a_script_goes_in_one_piece() {
        for sql in [
            "SET search_path = pg_catalog;\n\nCREATE INDEX i ON s.t (a);",
            "SELECT 'CREATE INDEX CONCURRENTLY i ON s.t (a)'; SELECT 2;",
            // Not SQL the parser knows: the server has the last word.
            "CREATE INDEX CONCURRENTLY i ON; SELECT 1;",
        ] {
            assert_eq!(cut(sql), [(sql, None, true)]);
        }
    }

    #[test]
    fn concurrent_builds_go_on_their_own() {
        let sql = "START TRANSACTION; ALTER TABLE s.t ADD é int; COMMIT;\n\
                   CREATE INDEX CONCURRENTLY i ON s.t (a);\n\
                   COMMENT ON INDEX s.i IS 'x';\nDROP INDEX CONCURRENTLY s.j;\nSELECT 1; -- end";
        assert_eq!(
            cut(sql),
            [
                (
                    "START TRANSACTION; ALTER TABLE s.t ADD é int; COMMIT;",
                    None,
                    true
                ),
                (
                    "CREATE INDEX CONCURRENTLY i ON s.t (a);",
                    Some("s.i".to_owned()),
                    true
                ),
                ("COMMENT ON INDEX s.i IS 'x';", None, true),
                ("DROP INDEX CONCURRENTLY s.j;", None, true),
                ("SELECT 1; -- end", None, true),
            ]
        );
    }

    #[test]
    fn only_what_is_committed_counts_as_a_change() {
        let build = "CREATE INDEX CONCURRENTLY i ON s.t (a);";
        for (before, changes) in [
            ("SET search_path = pg_catalog;", false),
            (
                "START TRANSACTION; SET search_path = pg_catalog; COMMIT;",
                false,
            ),
            ("START TRANSACTION; DROP TABLE s.u;", false),
            ("BEGIN; DROP TABLE s.u; SAVEPOINT x;", false),
            ("BEGIN; DROP TABLE s.u; ROLLBACK;", false),
            ("DROP TABLE s.u;", true),
        ] {
            let sql = format!("{before} {build}");
            assert_eq!(cut(&sql)[0], (before, None, changes));
        }
    }

    /// `TUSKWRIGHT_TEST_DB=postgres://… cargo test -- --ignored builds_indexes`
    #[test]
    #[ignore = "needs a PostgreSQL server"]
    fn builds_indexes_concurrently() {
        let db = std::env::var("TUSKWRIGHT_TEST_DB").expect("TUSKWRIGHT_TEST_DB");
        let run = |sql: &str| run_sql(&db, sql).map_err(|e| e.to_string());
        let ask = |sql: &str| {
            let r = crate::dbtools::query(&db, sql, "").unwrap();
            assert_eq!(r.error, None);
            r.sets.last().unwrap().rows[0][0]
                .clone()
                .unwrap_or_default()
        };
        let indexes = || {
            ask(
                "SELECT string_agg(c.relname || CASE WHEN i.indisvalid THEN '' ELSE '!' END, ' ' \
                 ORDER BY c.relname) FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid \
                 WHERE c.relnamespace = 'tw_build'::regnamespace",
            )
        };
        let done = Ok(());
        assert_eq!(
            run(
                "DROP SCHEMA IF EXISTS tw_build CASCADE; CREATE SCHEMA tw_build; \
                 CREATE TABLE tw_build.t (a int, b int); INSERT INTO tw_build.t VALUES (1, 1), (1, 2);"
            ),
            done
        );
        let head = "START TRANSACTION; SET search_path = pg_catalog;";

        // The whole script, with the build outside its transaction.
        let sql = format!(
            "{head} ALTER TABLE tw_build.t ADD c int; COMMIT;
             CREATE INDEX CONCURRENTLY t_b ON tw_build.t (b); CREATE INDEX CONCURRENTLY t_c ON tw_build.t (c);"
        );
        assert_eq!(run(&sql), done);
        assert_eq!(indexes(), "t_b t_c");

        // A build that fails: the part before it stays, and nothing half-built does.
        let unique = "CREATE UNIQUE INDEX CONCURRENTLY t_a ON tw_build.t (a);";
        let sql = format!("{head} ALTER TABLE tw_build.t ADD d int; COMMIT; {unique}");
        let Err(Error::Unfinished(e)) = run_sql(&db, &sql) else {
            panic!("not deployed in part");
        };
        assert!(
            e.contains("tw_build.t_a") && e.contains("duplicated"),
            "{e}"
        );
        assert_eq!(indexes(), "t_b t_c");
        assert_eq!(ask("SELECT count(d) FROM tw_build.t"), "0");

        // With nothing before it, nothing is deployed.
        let e = run(&format!("SET search_path = pg_catalog; {unique}")).unwrap_err();
        assert!(e.contains("duplicated"), "{e}");
        assert_eq!(run("DELETE FROM tw_build.t WHERE b = 2"), done);
        assert_eq!(run(unique), done);
        assert_eq!(indexes(), "t_a t_b t_c");

        // An unfinished build from before is named, not passed over by IF NOT EXISTS.
        run("UPDATE pg_index SET indisvalid = false WHERE indexrelid = 'tw_build.t_a'::regclass")
            .unwrap();
        for sql in [
            unique,
            &unique.replace("CONCURRENTLY", "CONCURRENTLY IF NOT EXISTS"),
        ] {
            let e = run(sql).unwrap_err();
            assert!(e.contains("DROP INDEX tw_build.t_a"), "{e}");
        }
        assert_eq!(indexes(), "t_a! t_b t_c");
        assert_eq!(run("DROP SCHEMA tw_build CASCADE"), done);
    }

    #[test]
    fn folds_pg_dump_view_placeholders() {
        let dump = "CREATE SCHEMA s;\nCREATE TABLE s.t (id integer NOT NULL, n integer);\n\
            CREATE VIEW s.v AS\n SELECT NULL::integer AS id,\n    NULL::bigint AS total;\n\
            ALTER VIEW s.v OWNER TO postgres;\n\
            ALTER TABLE ONLY s.t ADD CONSTRAINT t_pkey PRIMARY KEY (id);\n\
            CREATE OR REPLACE VIEW s.v AS\n SELECT t.id, sum(t.n) AS total FROM s.t GROUP BY t.id;\n";
        let folded = super::fold_view_placeholders(dump);
        assert!(!folded.contains("NULL::integer"), "{folded}");
        assert!(
            folded.find("sum(t.n)") < folded.find("OWNER TO"),
            "{folded}"
        );
        let db = crate::loader::load(&folded, &crate::Settings::default()).expect("loads");
        assert!(db.st(0).descendants().iter().any(|s| s.bare_name() == "v"));
    }
}
