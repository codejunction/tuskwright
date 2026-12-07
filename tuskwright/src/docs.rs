//! Schema documentation (ADR-024): the tables, columns, keys, views and functions of a source,
//! with their comments, as data for the app's ER diagram and as Markdown with a Mermaid
//! `erDiagram` that GitHub and GitLab draw.

use crate::kinds::Body;
use crate::kinds::constraint::ConKind;
use crate::model::{Db, Kind, ROOT, St};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Docs {
    pub schemas: Vec<SchemaDoc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SchemaDoc {
    pub name: String,
    pub comment: Option<String>,
    pub tables: Vec<TableDoc>,
    pub views: Vec<ViewDoc>,
    pub functions: Vec<FunctionDoc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TableDoc {
    /// `schema.table`.
    pub name: String,
    pub comment: Option<String>,
    pub columns: Vec<ColumnDoc>,
    pub foreign_keys: Vec<ForeignKey>,
    /// Unique keys, checks and indexes, as SQL.
    pub other: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ColumnDoc {
    pub name: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub comment: Option<String>,
    pub pk: bool,
    /// The `schema.table` this column references.
    pub references: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ForeignKey {
    pub name: String,
    pub columns: Vec<String>,
    pub table: String,
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ViewDoc {
    pub name: String,
    pub comment: Option<String>,
    pub materialized: bool,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FunctionDoc {
    pub name: String,
    pub kind: &'static str,
    pub comment: Option<String>,
}

fn sorted<'a>(mut v: Vec<St<'a>>) -> Vec<St<'a>> {
    v.sort_by(|a, b| a.name().cmp(b.name()));
    v
}

fn table(t: St, schema: &str) -> TableDoc {
    let mut pk = Vec::new();
    let mut foreign_keys = Vec::new();
    let mut other = Vec::new();
    for c in sorted(t.children_of_kind(Kind::Constraint).collect()) {
        let Body::Constraint(con) = c.body() else {
            continue;
        };
        match &con.kind {
            ConKind::Pk(p) if p.primary => pk.extend(p.columns.iter().cloned()),
            ConKind::Fk(f) => foreign_keys.push(ForeignKey {
                name: c.name().to_owned(),
                columns: f.columns.clone(),
                table: format!(
                    "{}.{}",
                    f.foreign_schema.as_deref().unwrap_or(schema),
                    f.foreign_table
                ),
                refs: f.refs.clone(),
            }),
            ConKind::NotNull { .. } => {}
            _ => other.push(one_line(&crate::project::object_sql(c))),
        }
    }
    for i in sorted(t.children_of_kind(Kind::Index).collect()) {
        other.push(one_line(&crate::project::object_sql(i)));
    }
    let columns = t
        .columns()
        .map(|c| {
            let (type_, default) = match c.body() {
                Body::Column(b) => (b.type_.clone().unwrap_or_default(), b.default_value.clone()),
                _ => (String::new(), None),
            };
            ColumnDoc {
                name: c.name().to_owned(),
                type_,
                nullable: crate::kinds::not_null_of(c).is_none()
                    && !pk.iter().any(|p| p == c.name()),
                default,
                comment: c.comment().map(unquote),
                pk: pk.iter().any(|p| p == c.name()),
                references: foreign_keys
                    .iter()
                    .find(|f| f.columns.iter().any(|x| x == c.name()))
                    .map(|f| f.table.clone()),
            }
        })
        .collect();
    TableDoc {
        name: format!("{schema}.{}", t.name()),
        comment: t.comment().map(unquote),
        columns,
        foreign_keys,
        other,
    }
}

/// A comment's text: the model keeps it as an SQL string literal (`'it''s'`, `E'a\nb'`).
fn unquote(lit: &str) -> String {
    let (e, body) = match lit.strip_prefix(['E', 'e']) {
        Some(rest) if rest.starts_with('\'') => (true, rest),
        _ => (false, lit),
    };
    let Some(inner) = body.strip_prefix('\'').and_then(|b| b.strip_suffix('\'')) else {
        return lit.to_owned();
    };
    let text = inner.replace("''", "'");
    if e {
        text.replace("\\n", "\n")
            .replace("\\'", "'")
            .replace("\\\\", "\\")
    } else {
        text
    }
}

/// The first line of an object's SQL (without the trailing `;`), with spaces folded.
fn one_line(sql: &str) -> String {
    let s = sql.split(";\n").next().unwrap_or_default();
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(';')
        .to_owned()
}

pub fn docs(db: &Db) -> Docs {
    let root = db.st(ROOT);
    let schemas = sorted(root.children_of_kind(Kind::Schema).collect())
        .into_iter()
        .map(|s| {
            let name = s.name().to_owned();
            let kids = sorted(s.children());
            SchemaDoc {
                comment: s.comment().map(unquote),
                tables: kids
                    .iter()
                    .filter(|c| c.kind() == Kind::Table)
                    .map(|t| table(*t, &name))
                    .collect(),
                views: kids
                    .iter()
                    .filter(|c| c.kind() == Kind::View)
                    .map(|v| {
                        let (materialized, columns) = match v.body() {
                            Body::View(b) => (b.materialized, b.column_names.clone()),
                            _ => (false, Vec::new()),
                        };
                        ViewDoc {
                            name: format!("{name}.{}", v.name()),
                            comment: v.comment().map(unquote),
                            materialized,
                            columns,
                        }
                    })
                    .collect(),
                functions: kids
                    .iter()
                    .filter(|c| c.kind().is_function_like())
                    .map(|f| FunctionDoc {
                        name: format!("{name}.{}", f.name()),
                        kind: f.kind().type_name(),
                        comment: f.comment().map(unquote),
                    })
                    .collect(),
                name,
            }
        })
        .filter(|s| !(s.tables.is_empty() && s.views.is_empty() && s.functions.is_empty()))
        .collect();
    Docs { schemas }
}

/// A Mermaid entity id: letters, digits and `_`.
fn id(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

/// The docs as Markdown: an ER diagram, then every schema's tables, views and functions.
pub fn markdown(d: &Docs, title: &str) -> String {
    let mut md = format!("# {title}\n\nGenerated by Tuskwright from the schema.\n");
    let tables: Vec<&TableDoc> = d.schemas.iter().flat_map(|s| &s.tables).collect();
    if !tables.is_empty() {
        md.push_str("\n```mermaid\nerDiagram\n");
        for t in &tables {
            md.push_str(&format!("    {}[\"{}\"] {{\n", id(&t.name), t.name));
            for c in &t.columns {
                let ty: String = c
                    .type_
                    .chars()
                    .map(|ch| {
                        if ch.is_ascii_alphanumeric() || "()[]_-".contains(ch) {
                            ch
                        } else {
                            '_'
                        }
                    })
                    .collect();
                let key = match (c.pk, c.references.is_some()) {
                    (true, true) => " PK, FK",
                    (true, false) => " PK",
                    (false, true) => " FK",
                    _ => "",
                };
                md.push_str(&format!(
                    "        {} {}{key}\n",
                    if ty.is_empty() { "unknown" } else { &ty },
                    id(&c.name)
                ));
            }
            md.push_str("    }\n");
        }
        for t in &tables {
            for f in &t.foreign_keys {
                md.push_str(&format!(
                    "    {} }}o--|| {} : \"{}\"\n",
                    id(&t.name),
                    id(&f.table),
                    f.columns.join(", ")
                ));
            }
        }
        md.push_str("```\n");
    }
    for s in &d.schemas {
        md.push_str(&format!("\n## Schema {}\n", s.name));
        if let Some(c) = &s.comment {
            md.push_str(&format!("\n{c}\n"));
        }
        for t in &s.tables {
            md.push_str(&format!("\n### Table {}\n\n", t.name));
            if let Some(c) = &t.comment {
                md.push_str(&format!("{c}\n\n"));
            }
            md.push_str(
                "| Column | Type | Null | Default | Description |\n|---|---|---|---|---|\n",
            );
            for c in &t.columns {
                let key = match (c.pk, &c.references) {
                    (true, _) => " (PK)".to_owned(),
                    (_, Some(r)) => format!(" → `{r}`"),
                    _ => String::new(),
                };
                md.push_str(&format!(
                    "| `{}`{key} | `{}` | {} | {} | {} |\n",
                    c.name,
                    cell(&c.type_),
                    if c.nullable { "yes" } else { "no" },
                    c.default
                        .as_deref()
                        .map(|d| format!("`{}`", cell(d)))
                        .unwrap_or_default(),
                    cell(c.comment.as_deref().unwrap_or_default())
                ));
            }
            if !t.other.is_empty() {
                md.push('\n');
                for o in &t.other {
                    md.push_str(&format!("- `{}`\n", cell(o)));
                }
            }
        }
        for v in &s.views {
            let kind = if v.materialized {
                "Materialized view"
            } else {
                "View"
            };
            md.push_str(&format!("\n### {kind} {}\n\n", v.name));
            if let Some(c) = &v.comment {
                md.push_str(&format!("{c}\n\n"));
            }
            if !v.columns.is_empty() {
                md.push_str(&format!(
                    "Columns: {}\n",
                    v.columns
                        .iter()
                        .map(|c| format!("`{c}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
        if !s.functions.is_empty() {
            md.push_str("\n### Functions\n\n");
            for f in &s.functions {
                md.push_str(&format!(
                    "- `{}`{}\n",
                    f.name,
                    f.comment
                        .as_deref()
                        .map(|c| format!(": {}", cell(c)))
                        .unwrap_or_default()
                ));
            }
        }
    }
    md
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_tables_keys_and_comments() {
        let db = crate::loader::load(
            "CREATE SCHEMA s;
             CREATE TABLE s.p (id integer NOT NULL, title text, CONSTRAINT p_pkey PRIMARY KEY (id));
             COMMENT ON TABLE s.p IS 'Products';
             COMMENT ON COLUMN s.p.title IS 'Shown | in shop''s list';
             CREATE TABLE s.o (id integer NOT NULL, p integer, CONSTRAINT o_pkey PRIMARY KEY (id));
             ALTER TABLE s.o ADD CONSTRAINT o_p_fkey FOREIGN KEY (p) REFERENCES s.p (id);
             CREATE INDEX o_p ON s.o USING btree (p);
             CREATE VIEW s.v AS SELECT 1 AS one;",
            &crate::Settings::default(),
        )
        .unwrap();
        let d = docs(&db);
        let s = &d.schemas[0];
        assert_eq!(
            s.tables.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["s.o", "s.p"]
        );
        let o = &s.tables[0];
        assert_eq!(o.foreign_keys[0].table, "s.p");
        assert_eq!(o.columns[1].references.as_deref(), Some("s.p"));
        assert!(o.columns[0].pk && !o.columns[0].nullable && o.columns[1].nullable);
        assert!(o.other[0].starts_with("CREATE INDEX o_p"), "{:?}", o.other);
        let md = markdown(&d, "Shop");
        for want in [
            "erDiagram",
            "s_o }o--|| s_p : \"p\"",
            "### Table s.p\n\nProducts",
            "| `title` | `text` | yes |  | Shown \\| in shop's list |",
            "| `p` → `s.p` |",
            "### View s.v",
        ] {
            assert!(md.contains(want), "{want}\n{md}");
        }
    }
}
