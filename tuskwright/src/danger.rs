//! `DangerStatement` and `PgCodeKeeperApi.checkDangerousStatements`: statements in a script
//! that can lose data.

use pg_query::NodeEnum;
use pg_query::protobuf::{AlterTableType, ObjectType};

/// `DangerStatement`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Danger {
    DropTable,
    AlterColumn,
    DropColumn,
    RestartWith,
    Update,
}

impl Danger {
    pub fn name(self) -> &'static str {
        match self {
            Danger::DropTable => "DROP_TABLE",
            Danger::AlterColumn => "ALTER_COLUMN",
            Danger::DropColumn => "DROP_COLUMN",
            Danger::RestartWith => "RESTART_WITH",
            Danger::Update => "UPDATE",
        }
    }

    pub fn from_name(s: &str) -> Option<Danger> {
        [
            Danger::DropTable,
            Danger::AlterColumn,
            Danger::DropColumn,
            Danger::RestartWith,
            Danger::Update,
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
