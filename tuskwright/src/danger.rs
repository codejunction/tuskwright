//! `DangerStatement` and `PgCodeKeeperApi.checkDangerousStatements`: statements in a script
//! that can lose data.

use pg_query::NodeEnum;
use pg_query::protobuf::{AlterTableType, ObjectType};
use std::path::Path;

/// `DangerStatement`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Danger {
    DropTable,
    AlterColumn,
    DropColumn,
    RestartWith,
    Update,
    /// Not a statement: the project has an ignore list, which nothing here reads yet (ADR-030).
    IgnoreList,
}

impl Danger {
    pub fn name(self) -> &'static str {
        match self {
            Danger::DropTable => "DROP_TABLE",
            Danger::AlterColumn => "ALTER_COLUMN",
            Danger::DropColumn => "DROP_COLUMN",
            Danger::RestartWith => "RESTART_WITH",
            Danger::Update => "UPDATE",
            Danger::IgnoreList => "IGNORE_LIST",
        }
    }

    pub fn from_name(s: &str) -> Option<Danger> {
        [
            Danger::DropTable,
            Danger::AlterColumn,
            Danger::DropColumn,
            Danger::RestartWith,
            Danger::Update,
            Danger::IgnoreList,
        ]
        .into_iter()
        .find(|d| d.name().eq_ignore_ascii_case(s))
    }
}

/// The dangers in `sql`, minus `allowed`, in `DangerStatement` order.
pub fn check(sql: &str, allowed: &[Danger]) -> Result<Vec<Danger>, String> {
    let parsed = pg_query::parse(sql, 0).map_err(|e| e.to_string())?;
    let mut found = Vec::new();
    for raw in &parsed.protobuf.stmts {
        let Some(node) = raw.stmt.as_ref().and_then(|n| n.node.as_ref()) else {
            continue;
        };
        match node {
            NodeEnum::DropStmt(d) if d.remove_type == ObjectType::ObjectTable as i32 => {
                found.push(Danger::DropTable)
            }
            NodeEnum::AlterTableStmt(a) => {
                for c in &a.cmds {
                    if let Some(NodeEnum::AlterTableCmd(cmd)) = c.node.as_ref() {
                        if cmd.subtype == AlterTableType::AtDropColumn as i32 {
                            found.push(Danger::DropColumn);
                        } else if cmd.subtype == AlterTableType::AtAlterColumnType as i32 {
                            found.push(Danger::AlterColumn);
                        }
                    }
                }
            }
            NodeEnum::AlterSeqStmt(s) => {
                let restart = s.options.iter().any(|o| {
                    matches!(o.node.as_ref(), Some(NodeEnum::DefElem(d)) if d.defname == "restart")
                });
                if restart {
                    found.push(Danger::RestartWith);
                }
            }
            NodeEnum::UpdateStmt(_) => found.push(Danger::Update),
            _ => {}
        }
    }
    found.sort();
    found.dedup();
    found.retain(|d| !allowed.contains(d));
    Ok(found)
}

/// The tables, views, functions and so on that `script` names as it changes them.
pub fn objects(script: &str) -> Vec<String> {
    let Ok(parsed) = pg_query::parse(script, 0) else {
        return Vec::new();
    };
    let mut all = parsed.ddl_tables();
    all.extend(parsed.ddl_functions());
    all.sort();
    all.dedup();
    all
}

/// Why `script`, made for the project (or other source) `project`, does not run: what `allow` does
/// not name.
pub fn refuse(script: &str, project: &str, allow: &[Danger]) -> Result<(), String> {
    if script.trim().is_empty() {
        return Ok(());
    }
    if crate::project::has_ignore_list(Path::new(project)) && !allow.contains(&Danger::IgnoreList) {
        return Err(format!(
            "not deployed: the project has an ignore list ({}), which Tuskwright does not read \
             yet, so this script can change or drop what the list hides. Go through it, then \
             allow it with --allow IGNORE_LIST",
            crate::project::IGNORE_LIST
        ));
    }
    let dangers = check(script, allow)?;
    if dangers.is_empty() {
        return Ok(());
    }
    let names: Vec<&str> = dangers.iter().map(|d| d.name()).collect();
    Err(format!(
        "not deployed: the script has {} (allow with --allow)",
        names.join(", ")
    ))
}

/// What a statement that loses data touches, and how many rows hold data there (ADR-023).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Loss {
    pub danger: &'static str,
    /// `schema.table`, `schema.table.column` or `schema.sequence`.
    pub object: String,
    /// Rows that hold data there, counted up to `COUNT_LIMIT` + 1; `None`: not counted.
    pub rows: Option<u64>,
    #[serde(skip)]
    table: Option<(String, String)>,
    #[serde(skip)]
    column: Option<String>,
}

impl std::fmt::Display for Loss {
    /// `DROP COLUMN s.t.c: 3 row(s) hold data`
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.danger.replacen('_', " ", 1), self.object)?;
        match self.rows {
            Some(n) if n > COUNT_LIMIT => write!(f, ": over {COUNT_LIMIT} rows hold data"),
            Some(n) => write!(f, ": {n} row(s) hold data"),
            None => Ok(()),
        }
    }
}

/// Rows are counted up to this many (and one more, meaning "more than").
pub const COUNT_LIMIT: u64 = 1_000_000;

/// Every statement in `sql` that loses data, with the object it touches.
pub fn losses(sql: &str) -> Result<Vec<Loss>, String> {
    let parsed = pg_query::parse(sql, 0).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut add = |d: Danger, schema: &str, rel: &str, column: Option<String>, table: bool| {
        let object = [schema, rel, column.as_deref().unwrap_or_default()]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(".");
        out.push(Loss {
            danger: d.name(),
            object,
            rows: None,
            table: table.then(|| (schema.to_owned(), rel.to_owned())),
            column,
        });
    };
    for raw in &parsed.protobuf.stmts {
        let Some(node) = raw.stmt.as_ref().and_then(|n| n.node.as_ref()) else {
            continue;
        };
        match node {
            NodeEnum::DropStmt(d) if d.remove_type == ObjectType::ObjectTable as i32 => {
                for o in &d.objects {
                    let Some(NodeEnum::List(l)) = o.node.as_ref() else {
                        continue;
                    };
                    let names: Vec<&str> = l
                        .items
                        .iter()
                        .filter_map(|i| match i.node.as_ref() {
                            Some(NodeEnum::String(s)) => Some(s.sval.as_str()),
                            _ => None,
                        })
                        .collect();
                    let (schema, rel) = match names.as_slice() {
                        [.., s, r] => (*s, *r),
                        [r] => ("", *r),
                        [] => continue,
                    };
                    add(Danger::DropTable, schema, rel, None, true);
                }
            }
            NodeEnum::AlterTableStmt(a) => {
                let Some(r) = &a.relation else { continue };
                for c in &a.cmds {
                    if let Some(NodeEnum::AlterTableCmd(cmd)) = c.node.as_ref() {
                        let d = if cmd.subtype == AlterTableType::AtDropColumn as i32 {
                            Danger::DropColumn
                        } else if cmd.subtype == AlterTableType::AtAlterColumnType as i32 {
                            Danger::AlterColumn
                        } else {
                            continue;
                        };
                        add(d, &r.schemaname, &r.relname, Some(cmd.name.clone()), true);
                    }
                }
            }
            NodeEnum::AlterSeqStmt(s) => {
                let restart = s.options.iter().any(|o| {
                    matches!(o.node.as_ref(), Some(NodeEnum::DefElem(d)) if d.defname == "restart")
                });
                if let (true, Some(r)) = (restart, &s.sequence) {
                    add(Danger::RestartWith, &r.schemaname, &r.relname, None, false);
                }
            }
            NodeEnum::UpdateStmt(u) => {
                if let Some(r) = &u.relation {
                    add(Danger::Update, &r.schemaname, &r.relname, None, true);
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Counts, in database `url`, the rows that hold data where each loss happens: a dropped
/// table's rows, a dropped or retyped column's non-null values, an `UPDATE`'s table. Each
/// count stops after `COUNT_LIMIT` + 1 rows or 3 seconds (then it stays `None`).
pub fn count_rows(url: &str, losses: &mut [Loss]) {
    let qi = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    for l in losses.iter_mut() {
        let Some((schema, rel)) = &l.table else {
            continue;
        };
        let table = if schema.is_empty() {
            qi(rel)
        } else {
            format!("{}.{}", qi(schema), qi(rel))
        };
        let filter = match (&l.column, l.danger) {
            (Some(c), "DROP_COLUMN" | "ALTER_COLUMN") => format!(" WHERE {} IS NOT NULL", qi(c)),
            _ => String::new(),
        };
        let sql = format!(
            "SET statement_timeout = '3s'; SELECT count(*) FROM (SELECT 1 FROM {table}{filter} LIMIT {}) x",
            COUNT_LIMIT + 1
        );
        l.rows = crate::dbtools::query(url, &sql, "")
            .ok()
            .filter(|r| r.error.is_none())
            .and_then(|r| r.sets.last()?.rows.first()?.first()?.clone())
            .and_then(|n| n.parse().ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_what_each_loss_touches() {
        let sql = "DROP TABLE s.t, u; ALTER TABLE s.t DROP COLUMN c, ALTER COLUMN d TYPE int,                    ADD COLUMN e int; ALTER SEQUENCE s.q RESTART WITH 5; UPDATE s.t SET a = 1;                    CREATE TABLE x (a int);";
        let found: Vec<(&str, String)> = losses(sql)
            .unwrap()
            .into_iter()
            .map(|l| (l.danger, l.object))
            .collect();
        assert_eq!(
            found,
            [
                ("DROP_TABLE", "s.t".to_owned()),
                ("DROP_TABLE", "u".to_owned()),
                ("DROP_COLUMN", "s.t.c".to_owned()),
                ("ALTER_COLUMN", "s.t.d".to_owned()),
                ("RESTART_WITH", "s.q".to_owned()),
                ("UPDATE", "s.t".to_owned()),
            ]
        );
    }

    #[test]
    fn refuses_what_is_not_allowed() {
        let dir = std::env::temp_dir().join(format!("tw-ignore-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = dir.to_str().unwrap();
        let (view, table) = ("DROP VIEW s.v;", "DROP TABLE s.t;");
        assert_eq!(refuse(view, project, &[]), Ok(()));
        let e = refuse(table, project, &[]).unwrap_err();
        assert!(e.contains("DROP_TABLE"), "{e}");
        assert_eq!(refuse(table, project, &[Danger::DropTable]), Ok(()));

        // An ignore list may hide any of it, and allowing one thing does not allow the other.
        std::fs::write(dir.join(".pgcodekeeperignore"), "SHOW ALL\n").unwrap();
        let ignore = Danger::from_name("IGNORE_LIST").expect("a name for --allow");
        for (sql, allow) in [(view, vec![]), (table, vec![Danger::DropTable])] {
            let e = refuse(sql, project, &allow).unwrap_err();
            assert!(
                e.contains(".pgcodekeeperignore") && e.contains("IGNORE_LIST"),
                "{e}"
            );
        }
        assert!(
            refuse(table, project, &[ignore])
                .unwrap_err()
                .contains("DROP_TABLE")
        );
        assert_eq!(refuse(table, project, &[ignore, Danger::DropTable]), Ok(()));
        // Nothing to deploy, as in a promotion of rows only.
        assert_eq!(refuse("", project, &[]), Ok(()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finds_each_danger() {
        let sql = "DROP TABLE t; ALTER TABLE t DROP COLUMN c, ALTER COLUMN d TYPE int; \
                   ALTER SEQUENCE s RESTART WITH 5; UPDATE t SET a = 1;";
        assert_eq!(
            check(sql, &[]).unwrap(),
            [
                Danger::DropTable,
                Danger::AlterColumn,
                Danger::DropColumn,
                Danger::RestartWith,
                Danger::Update
            ]
        );
        assert_eq!(
            check(sql, &[Danger::Update, Danger::DropTable])
                .unwrap()
                .len(),
            3
        );
        assert!(check("CREATE TABLE t (a int);", &[]).unwrap().is_empty());
    }

    /// `TUSKWRIGHT_TEST_DB=postgres://… cargo test -- --ignored counts_rows`
    #[test]
    #[ignore = "needs a PostgreSQL server"]
    fn counts_rows_that_would_be_lost() {
        let db = std::env::var("TUSKWRIGHT_TEST_DB").expect("TUSKWRIGHT_TEST_DB");
        let run = |sql: &str| assert_eq!(crate::dbtools::query(&db, sql, "").unwrap().error, None);
        run(
            "DROP SCHEMA IF EXISTS tw_loss CASCADE; CREATE SCHEMA tw_loss;              CREATE TABLE tw_loss.t (a int, c text);              INSERT INTO tw_loss.t VALUES (1, 'x'), (2, NULL), (3, 'z');",
        );
        let mut l = losses(
            "ALTER TABLE tw_loss.t DROP COLUMN c; DROP TABLE tw_loss.t; DROP TABLE tw_loss.gone;",
        )
        .unwrap();
        count_rows(&db, &mut l);
        run("DROP SCHEMA tw_loss CASCADE");
        assert_eq!(
            l.iter().map(|l| l.rows).collect::<Vec<_>>(),
            [Some(2), Some(3), None]
        );
    }
}
