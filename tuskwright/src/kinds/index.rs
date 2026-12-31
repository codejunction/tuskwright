//! `PgIndex`.

use super::constraint::{SimpleColumn, hash_options_with_paren, same_columns};
use super::table::Inherits;
use super::{Body, ConKind, State, append_cols, map_eq, object_state};
use crate::model::{Kind, St, quote};
use crate::script::Script;

#[derive(Debug, Clone, PartialEq)]
pub struct Index {
    pub columns: Vec<SimpleColumn>,
    pub includes: Vec<String>,
    pub options: Vec<(String, String)>,
    pub inherit: Option<Inherits>,
    pub method: Option<String>,
    pub nulls_distinction: bool,
    pub unique: bool,
    pub where_: Option<String>,
    pub clustered: bool,
    pub tablespace: Option<String>,
}

impl Default for Index {
    fn default() -> Self {
        Self {
            columns: Vec::new(),
            includes: Vec::new(),
            options: Vec::new(),
            inherit: None,
            method: None,
            nulls_distinction: true,
            unique: false,
            where_: None,
            clustered: false,
            tablespace: None,
        }
    }
}

pub fn idx(st: St<'_>) -> &Index {
    match st.body() {
        Body::Index(i) => i,
        _ => panic!("not an index: {st:?}"),
    }
}

/// `PgAbstractStatementContainer.isClustered` (tables include clustered PKs).
pub fn is_clustered_container(cont: St) -> bool {
    cont.children().into_iter().any(|c| match c.body() {
        Body::Index(i) => i.clustered,
        Body::Constraint(k) => {
            cont.kind() == Kind::Table && matches!(&k.kind, ConKind::Pk(p) if p.clustered)
        }
        _ => false,
    })
}

fn cluster_sql(st: St) -> String {
    let p = st.up();
    format!(
        "ALTER {} {} CLUSTER ON {}",
        super::type_name(p),
        p.qualified_name(),
        st.name()
    )
}

fn create(st: St, script: &mut Script, name: &str) {
    let i = idx(st);
    let mut sb = String::from("CREATE ");
    if i.unique {
        sb.push_str("UNIQUE ");
    }
    sb.push_str("INDEX ");
    // Not a matter of `add_transaction`, as in the original: `convert.rs` keeps these out of the
    // transaction (ADR-029).
    if script.settings.concurrently_mode {
        sb.push_str("CONCURRENTLY ");
    }
    if i.inherit.is_some() || script.settings.generate_exists {
        sb.push_str("IF NOT EXISTS ");
    }
    sb.push_str(&quote(name));
    sb.push_str(" ON ");
    let parent = st.up();
    if let Body::Table(t) = parent.body()
        && t.is_regular()
        && t.partition_by.is_some()
    {
        sb.push_str("ONLY ");
    }
    sb.push_str(&parent.qualified_name());
    if let Some(m) = &i.method {
        sb.push_str(" USING ");
        sb.push_str(&quote(m));
    }
    sb.push_str(" (");
    let cols: Vec<String> = i
        .columns
        .iter()
        .map(|c| {
            let mut s = c.name.clone();
            if let Some(cl) = &c.collation {
                s.push_str(" COLLATE ");
                s.push_str(cl);
            }
            if let Some(oc) = &c.op_class {
                s.push(' ');
                s.push_str(oc);
                if !c.op_class_params.is_empty() {
                    hash_options_with_paren(&mut s, &c.op_class_params);
                }
            }
            if c.desc {
                s.push_str(" DESC");
            }
            if let Some(n) = &c.nulls_ordering {
                s.push_str(n);
            }
            s
        })
        .collect();
    sb.push_str(&cols.join(", "));
    sb.push(')');
    if !i.includes.is_empty() {
        sb.push_str(" INCLUDE ");
        append_cols(&mut sb, &i.includes);
    }
    if !i.nulls_distinction {
        sb.push_str(" NULLS NOT DISTINCT");
    }
    if !i.options.is_empty() {
        sb.push_str("\nWITH (");
        super::append_options(&mut sb, &i.options, "=");
        sb.push(')');
    }
    if let Some(t) = &i.tablespace {
        sb.push_str("\nTABLESPACE ");
        sb.push_str(t);
    }
    if let Some(w) = &i.where_ {
        sb.push_str("\nWHERE ");
        sb.push_str(w);
    }
    script.add_statement(sb);
    if i.clustered {
        script.add_statement(cluster_sql(st));
    }
    if let Some(inh) = &i.inherit {
        script.add_statement(format!(
            "ALTER INDEX {} ATTACH PARTITION {}",
            inh.qualified_name(),
            st.qualified_name()
        ));
    }
}

pub fn creation_sql(st: St, script: &mut Script) {
    create(st, script, st.name());
    super::append_comments(st, script);
}

/// Builds `new` under another name and then puts it in the place of `old`, so that the table is
/// never without the index (ADR-029).
pub fn replace_sql(old: St, new: St, script: &mut Script) {
    let name = format!("tw_new_{}", old.name());
    create(new, script, &name);
    let mut swap = script.sibling();
    super::drop_sql(old, &mut swap, false);
    swap.add_statement(format!(
        "ALTER INDEX {}.{} RENAME TO {}",
        quote(old.schema_name()),
        quote(&name),
        old.quoted_name()
    ));
    super::append_comments(new, &mut swap);
    // One statement to the script, which keeps only the first of equal ones.
    script.add_statement(format!(
        "START TRANSACTION;\n\n{}\n\nCOMMIT TRANSACTION",
        swap.full_script()
    ));
}

/// `USING btree` is the default, and the server always writes it out (`pg_get_indexdef`,
/// `pg_get_constraintdef`), so a method left out compares equal to `btree`.
pub fn same_method(a: &Option<String>, b: &Option<String>) -> bool {
    let m = |x: &Option<String>| x.as_deref().unwrap_or("btree").to_ascii_lowercase();
    m(a) == m(b)
}

fn compare_unalterable(a: &Index, b: &Index) -> bool {
    same_columns(&a.columns, &b.columns)
        && a.unique == b.unique
        && a.where_ == b.where_
        && a.includes == b.includes
        && same_method(&a.method, &b.method)
        && a.nulls_distinction == b.nulls_distinction
}

pub fn compare(a: &Index, b: &Index) -> bool {
    compare_unalterable(a, b)
        && a.inherit == b.inherit
        && a.clustered == b.clustered
        && a.tablespace == b.tablespace
        && map_eq(&a.options, &b.options)
}

pub fn alter_sql(old: St, new: St, script: &mut Script) -> State {
    let start = script.size();
    let (o, n) = (idx(old), idx(new));
    if !compare_unalterable(o, n) || (o.inherit.is_some() && o.inherit != n.inherit) {
        return State::Recreate;
    }
    if o.inherit.is_none()
        && let Some(inh) = &n.inherit
    {
        script.add_statement(format!(
            "ALTER INDEX {} ATTACH PARTITION {}",
            inh.qualified_name(),
            old.qualified_name()
        ));
    }
    if o.tablespace != n.tablespace {
        script.add_statement(format!(
            "ALTER INDEX {} SET TABLESPACE {}",
            new.qualified_name(),
            n.tablespace.as_deref().unwrap_or("pg_default")
        ));
    }
    if n.clustered != o.clustered {
        if n.clustered {
            script.add_statement(cluster_sql(new));
        } else if !is_clustered_container(new.up()) {
            script.add_statement(format!(
                "ALTER TABLE {} SET WITHOUT CLUSTER",
                new.up().qualified_name()
            ));
        }
    }
    super::compare_options(old, new, &o.options, &n.options, script);
    super::append_alter_comments(old, new, script);
    object_state(false, script, start)
}

/// `IIndex.compareColumns` for FK → unique index edges.
pub fn compare_columns(i: &Index, refs: &[String]) -> bool {
    refs.len() == i.columns.len() && refs.iter().zip(&i.columns).all(|(r, c)| *r == c.name)
}
