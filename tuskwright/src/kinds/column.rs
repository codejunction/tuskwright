//! `PgColumn` and `PgAbstractTable.writeColumn`.

use super::{Body, State, constraint, map_eq, map_get, object_state, sequence, table};
use crate::model::{Db, Id, Kind, ObjRef, St, quote};
use crate::script::Script;
use crate::settings::PgVersion;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Column {
    pub options: Vec<(String, String)>,
    pub f_options: Vec<(String, String)>,
    pub statistics: Option<i32>,
    pub storage: Option<String>,
    /// Identity sequence (parent: the schema, not one of its children).
    pub sequence: Option<Id>,
    pub identity_type: Option<String>,
    pub compression: Option<String>,
    pub is_inherit: bool,
    pub generation_option: Option<String>,
    /// `PgConstraintNotNull` (parent: this column).
    pub not_null: Option<Id>,
    pub type_: Option<String>,
    pub collation: Option<String>,
    pub default_value: Option<String>,
}

pub fn col(st: St<'_>) -> &Column {
    match st.body() {
        Body::Column(c) => c,
        _ => panic!("not a column: {st:?}"),
    }
}

pub fn is_inherit(db: &Db, id: Id) -> bool {
    matches!(&db.objs[id].body, Body::Column(c) if c.is_inherit)
}

/// `getFullDefinition`.
pub fn full_definition(st: St) -> String {
    let c = col(st);
    let mut sb = st.quoted_name();
    match &c.type_ {
        None => sb.push_str(" WITH OPTIONS"),
        Some(t) => {
            sb.push(' ');
            sb.push_str(t);
            if let Some(cm) = &c.compression {
                sb.push_str(" COMPRESSION ");
                sb.push_str(&quote(cm));
            }
            if let Some(cl) = &c.collation {
                sb.push_str(" COLLATE ");
                sb.push_str(cl);
            }
        }
    }
    definition_default_not_null(st, &mut sb);
    generated_always(c, &mut sb);
    sb
}

fn definition_default_not_null(st: St, sb: &mut String) {
    let c = col(st);
    if let (Some(d), None) = (&c.default_value, &c.generation_option) {
        sb.push_str(" DEFAULT ");
        sb.push_str(d);
    }
    if let Some(nn) = super::not_null_of(st)
        && !constraint::con(nn).not_valid
    {
        constraint::not_null_definition_for_column(nn, sb);
    }
}

fn generated_always(c: &Column, sb: &mut String) {
    if let Some(g) = &c.generation_option {
        sb.push_str(" GENERATED ALWAYS AS (");
        sb.push_str(c.default_value.as_deref().unwrap_or("null"));
        sb.push(')');
        if g != "VIRTUAL" {
            sb.push(' ');
            sb.push_str(g);
        }
    }
}

fn alter_table(st: St, only: bool) -> String {
    table::alter_table(st.up(), only)
}

fn alter_table_column(st: St, only: bool, column: &str) -> String {
    format!(
        "{}\n\tALTER COLUMN {}",
        alter_table(st, only),
        quote(column)
    )
}

/// `getParentCol`: the column this one inherits from.
pub fn parent_col<'a>(st: St<'a>, tbl: St<'a>) -> Option<St<'a>> {
    for inh in &table::tbl(tbl).inherits {
        let r = ObjRef::new(inh.schema.as_deref(), Some(&inh.table), None, Kind::Table);
        let Some(pid) = st.db.statement(&r) else {
            continue;
        };
        let parent = st.at(pid);
        if parent.kind() != Kind::Table {
            continue;
        }
        let pc = parent.column(st.name()).or_else(|| parent_col(st, parent));
        if pc.is_some() {
            return pc;
        }
    }
    None
}

fn is_need_only(st: St) -> bool {
    let t = table::tbl(st.up());
    if t.is_regular() {
        t.partition_by.is_none()
    } else {
        true
    }
}

pub fn creation_sql(st: St, script: &mut Script) {
    let c = col(st);
    let mut merge_default_not_null = false;
    if let Some(t) = &c.type_
        && parent_col(st, st.up()).is_none()
    {
        let mut sb = alter_table(st, false);
        sb.push_str("\n\tADD COLUMN ");
        sb.push_str(super::if_not_exists(script));
        sb.push_str(&st.quoted_name());
        sb.push(' ');
        sb.push_str(t);
        if let Some(cm) = &c.compression {
            sb.push_str(" COMPRESSION ");
            sb.push_str(&quote(cm));
        }
        if let Some(cl) = &c.collation {
            sb.push_str(" COLLATE ");
            sb.push_str(cl);
        }
        merge_default_not_null = c.not_null.is_some();
        if merge_default_not_null {
            definition_default_not_null(st, &mut sb);
        }
        generated_always(c, &mut sb);
        script.add_statement(sb);
    }
    if !merge_default_not_null && c.generation_option.is_none() {
        compare_defaults(st, None, c.default_value.as_deref(), &mut false, script);
        compare_not_null(st, None, Some(st), script);
    }
    compare_storages(st, None, c.storage.as_deref(), script);
    super::append_privileges(st, script);
    compare_foreign_options(st, &[], &c.f_options, script);
    write_options(st, true, script);
    compare_stats(st, None, c.statistics, script);
    compare_identity(
        st,
        None,
        c.identity_type.as_deref(),
        None,
        c.sequence.map(|s| st.at(s)),
        script,
    );
    super::append_comments(st, script);
}

pub fn drop_sql(st: St, script: &mut Script, exists: bool) {
    let c = col(st);
    if c.type_.is_some() && parent_col(st, st.up()).is_none() {
        let mut sb = alter_table(st, is_need_only(st));
        sb.push_str("\n\tDROP COLUMN ");
        if exists {
            sb.push_str("IF EXISTS ");
        }
        sb.push_str(&st.quoted_name());
        script.add_statement(sb);
        return;
    }
    compare_defaults(st, c.default_value.as_deref(), None, &mut false, script);
    compare_not_null(st, Some(st), None, script);
    compare_storages(st, c.storage.as_deref(), None, script);
    // alterPrivileges(new PgColumn(name)): revoke every grant
    for p in &st.obj().privileges {
        if !p.is_revoke()
            && let Some(d) = p.drop_sql()
        {
            script.add_statement(d);
        }
    }
    compare_foreign_options(st, &c.f_options, &[], script);
    write_options(st, false, script);
    compare_stats(st, c.statistics, None, script);
    compare_identity(
        st,
        c.identity_type.as_deref(),
        None,
        c.sequence.map(|s| st.at(s)),
        None,
        script,
    );
    super::append_comments(st, script);
}

pub fn alter_sql(old: St, new: St, script: &mut Script) -> State {
    let start = script.size();
    let (o, n) = (col(old), col(new));
    if !compare_generation_option(o, n, script) {
        return State::Recreate;
    }
    let need_drop_default = o.type_ != n.type_ && o.default_value != n.default_value;
    if need_drop_default && o.generation_option.is_none() {
        compare_defaults(old, o.default_value.as_deref(), None, &mut false, script);
    }
    let mut need_deps = false;
    let mut sb = String::new();
    compare_types(old, new, &mut need_deps, &mut sb, true, true, script);
    if !sb.is_empty() {
        script.add_statement(sb);
    }
    let old_default = if need_drop_default {
        None
    } else {
        o.default_value.as_deref()
    };
    if o.generation_option.is_none() {
        compare_defaults(
            old,
            old_default,
            n.default_value.as_deref(),
            &mut need_deps,
            script,
        );
    } else if old_default != n.default_value.as_deref() {
        script.add_statement(format!(
            "{} SET EXPRESSION AS ({})",
            alter_table_column(old, true, old.name()),
            n.default_value.as_deref().unwrap_or("null")
        ));
    }
    compare_not_null(old, Some(old), Some(new), script);
    compare_storages(old, o.storage.as_deref(), n.storage.as_deref(), script);
    compare_compression(
        old,
        o.compression.as_deref(),
        n.compression.as_deref(),
        script,
    );
    super::alter_privileges(old, new, script);
    super::compare_options(old, new, &o.options, &n.options, script);
    compare_foreign_options(old, &o.f_options, &n.f_options, script);
    compare_stats(old, o.statistics, n.statistics, script);
    compare_identity(
        old,
        o.identity_type.as_deref(),
        n.identity_type.as_deref(),
        o.sequence.map(|s| old.at(s)),
        n.sequence.map(|s| new.at(s)),
        script,
    );
    super::append_alter_comments(old, new, script);
    object_state(need_deps, script, start)
}

fn compare_generation_option(o: &Column, n: &Column, script: &Script) -> bool {
    if o.generation_option != n.generation_option {
        return false;
    }
    if o.generation_option.is_none() {
        return true;
    }
    o.type_ == n.type_
        && o.collation == n.collation
        && (o.default_value == n.default_value || script.settings.syntax_at_least(PgVersion::V17))
}

fn write_options(st: St, is_create: bool, script: &mut Script) {
    let c = col(st);
    if c.options.is_empty() {
        return;
    }
    let mut sb = alter_table_column(st, is_need_only(st), st.name());
    sb.push_str(if is_create { " SET (" } else { " RESET (" });
    let parts: Vec<String> = c
        .options
        .iter()
        .map(|(k, v)| {
            if is_create && !v.is_empty() {
                format!("{k}={v}")
            } else {
                k.clone()
            }
        })
        .collect();
    sb.push_str(&parts.join(", "));
    sb.push(')');
    script.add_statement(sb);
}

fn compare_identity(
    st: St,
    old_type: Option<&str>,
    new_type: Option<&str>,
    old_seq: Option<St>,
    new_seq: Option<St>,
    script: &mut Script,
) {
    if old_type != new_type {
        let mut sb = alter_table_column(st, false, st.name());
        match (old_type, new_type) {
            (_, None) => {
                sb.push_str(" DROP IDENTITY");
                if script.settings.generate_exists {
                    sb.push_str(" IF EXISTS");
                }
            }
            (None, Some(nt)) => {
                sb.push_str(" ADD GENERATED ");
                sb.push_str(nt);
                sb.push_str(" AS IDENTITY (\n\tSEQUENCE NAME ");
                if let Some(ns) = new_seq {
                    sb.push_str(&ns.qualified_name());
                    sequence::fill_body(sequence::seq(ns), &mut sb);
                }
                sb.push_str("\n)");
            }
            (Some(_), Some(nt)) => {
                sb.push_str(" SET GENERATED ");
                sb.push_str(nt);
            }
        }
        script.add_statement(sb);
    }
    if let (Some(os), Some(ns)) = (old_seq, new_seq)
        && !super::equals(os, ns)
    {
        if os.name() != ns.name() {
            script.add_statement(super::rename_command(os, ns.name()));
        }
        sequence::alter_sql(os, ns, script);
    }
}

/// `isJoinable`: only a type or collation change, so several can share one ALTER TABLE.
pub fn is_joinable(old: St, new: St) -> bool {
    let (o, n) = (col(old), col(new));
    n.type_.is_some()
        && (o.type_ != n.type_ || o.collation != n.collation)
        && o.default_value == n.default_value
        && o.not_null.is_some() == n.not_null.is_some()
        && compare_col_options(old, new)
        && old.comment() == new.comment()
}

pub fn join_action(
    old: St,
    new: St,
    sb: &mut String,
    need_alter_table: bool,
    last: bool,
    script: &Script,
) {
    compare_types(old, new, &mut false, sb, need_alter_table, last, script);
}

fn compare_types(
    old: St,
    new: St,
    need_deps: &mut bool,
    sb: &mut String,
    need_alter_table: bool,
    last: bool,
    script: &Script,
) {
    let (o, n) = (col(old), col(new));
    let Some(new_type) = &n.type_ else { return };
    let changed_coll = n
        .collation
        .as_ref()
        .is_some_and(|nc| Some(nc) != o.collation.as_ref());
    if o.type_.as_ref() != Some(new_type) || changed_coll {
        *need_deps = true;
        if need_alter_table {
            sb.push_str(&alter_table(old, false));
        }
        sb.push_str("\n\tALTER COLUMN ");
        sb.push_str(&quote(new.name()));
        sb.push_str(" TYPE ");
        sb.push_str(new_type);
        if let Some(nc) = &n.collation {
            sb.push_str(" COLLATE ");
            sb.push_str(nc);
        }
        if script.settings.print_using && !table::tbl(old.up()).is_foreign() {
            sb.push_str(&format!(" USING {}::{new_type}", new.quoted_name()));
        }
        sb.push_str(if last { ";" } else { "," });
        let nt = new.up();
        sb.push_str(&format!(
            " /* TYPE change - table: {}.{} original: {} new: {new_type} */",
            nt.up().name(),
            nt.name(),
            o.type_.as_deref().unwrap_or("null")
        ));
    }
}

fn compare_foreign_options(
    st: St,
    old: &[(String, String)],
    new: &[(String, String)],
    script: &mut Script,
) {
    if old.is_empty() && new.is_empty() {
        return;
    }
    let head = alter_table_column(st, false, st.name());
    for (k, v) in old {
        match map_get(new, k) {
            Some(nv) if nv != v => script.add_statement(format!("{head} OPTIONS (SET {k} {nv})")),
            Some(_) => {}
            None => script.add_statement(format!("{head} OPTIONS (DROP {k} )")),
        }
    }
    for (k, v) in new {
        if map_get(old, k).is_none() {
            script.add_statement(format!("{head} OPTIONS (ADD {k} {v})"));
        }
    }
}

fn compare_not_null(st: St, old: Option<St>, new: Option<St>, script: &mut Script) {
    let old_nn = old.and_then(super::not_null_of);
    let new_nn = new.and_then(super::not_null_of);
    match (old_nn, new_nn) {
        (None, None) => {}
        (Some(_), None) => {
            script.add_statement(format!(
                "{} DROP NOT NULL",
                alter_table_column(st, is_need_only(st), st.name())
            ));
        }
        (None, Some(nn)) => {
            let new = new.unwrap_or(st);
            if col(new).default_value.is_some() {
                script.add_statement(format!(
                    "UPDATE {}\n\tSET {} = DEFAULT WHERE {} IS NULL",
                    st.up().qualified_name(),
                    st.quoted_name(),
                    st.quoted_name()
                ));
            }
            if constraint::is_complex_not_null(nn) {
                constraint::creation_sql(nn, script);
            } else {
                script.add_statement(format!(
                    "{} SET NOT NULL",
                    alter_table_column(st, false, st.name())
                ));
            }
        }
        (Some(onn), Some(nn)) => {
            if onn.name() != nn.name() {
                script.add_statement(super::rename_command(onn, nn.name()));
            }
            constraint::alter_sql(onn, nn, script);
        }
    }
}

fn compare_defaults(
    st: St,
    old: Option<&str>,
    new: Option<&str>,
    need_deps: &mut bool,
    script: &mut Script,
) {
    if old == new {
        return;
    }
    let mut sql = alter_table_column(st, true, st.name());
    match new {
        None => sql.push_str(" DROP DEFAULT"),
        Some(d) => {
            sql.push_str(" SET DEFAULT ");
            sql.push_str(d);
            *need_deps = true;
        }
    }
    script.add_statement(sql);
}

fn compare_stats(st: St, old: Option<i32>, new: Option<i32>, script: &mut Script) {
    let value = match (old, new) {
        (o, Some(n)) if o != Some(n) => Some(n),
        (Some(_), None) => Some(-1),
        _ => None,
    };
    if let Some(v) = value {
        script.add_statement(format!(
            "{} SET STATISTICS {v}",
            alter_table_column(st, true, st.name())
        ));
    }
}

fn compare_storages(st: St, old: Option<&str>, new: Option<&str>, script: &mut Script) {
    match (old, new) {
        (Some(_), None) => script.add_statement(format!(
            "-- WARNING: Column {}.{} in new table has no STORAGE set but in old table storage was set. Unable to determine STORAGE type.",
            st.up().name(),
            st.name()
        )),
        (o, Some(n)) if !o.is_some_and(|o| o.eq_ignore_ascii_case(n)) => {
            script.add_statement(format!("{} SET STORAGE {n}", alter_table_column(st, true, st.name())));
        }
        _ => {}
    }
}

fn compare_compression(st: St, old: Option<&str>, new: Option<&str>, script: &mut Script) {
    match (old, new) {
        (Some(_), None) => {
            script.add_statement(format!(
                "{} SET COMPRESSION DEFAULT",
                alter_table_column(st, true, st.name())
            ));
        }
        (o, Some(n)) if !o.is_some_and(|o| o.eq_ignore_ascii_case(n)) => {
            script.add_statement(format!(
                "{} SET COMPRESSION {}",
                alter_table_column(st, true, st.name()),
                quote(n)
            ));
        }
        _ => {}
    }
}

fn eq_opt_st(a: Option<St>, b: Option<St>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => super::equals(x, y),
        _ => false,
    }
}

fn compare_col_options(a: St, b: St) -> bool {
    let (x, y) = (col(a), col(b));
    x.statistics == y.statistics
        && x.storage == y.storage
        && map_eq(&x.options, &y.options)
        && map_eq(&x.f_options, &y.f_options)
        && eq_opt_st(x.sequence.map(|s| a.at(s)), y.sequence.map(|s| b.at(s)))
        && x.compression == y.compression
        && x.identity_type == y.identity_type
        && x.is_inherit == y.is_inherit
        && x.generation_option == y.generation_option
        && eq_opt_st(super::not_null_of(a), super::not_null_of(b))
}

/// `PgColumn.compare`.
pub fn compare(a: St, b: St) -> bool {
    let (x, y) = (col(a), col(b));
    x.type_ == y.type_
        && x.collation == y.collation
        && x.default_value == y.default_value
        && compare_col_options(a, b)
}

// ---------------------------------------------------------------- table side

/// `PgAbstractTable.writeColumn`.
pub fn write_column(tbl: St, c: St, sb: &mut String, script: &mut Script) {
    let cd = col(c);
    let inherit = cd.is_inherit;
    let at = |only| table::alter_table(tbl, only);
    if inherit {
        if cd.not_null.is_some() {
            script.add_statement(format!(
                "{} ALTER COLUMN {} SET NOT NULL",
                at(true),
                c.quoted_name()
            ));
        }
        if let Some(d) = &cd.default_value {
            script.add_statement(format!(
                "{} ALTER COLUMN {} SET DEFAULT {d}",
                at(true),
                c.quoted_name()
            ));
        }
    } else {
        sb.push('\t');
        sb.push_str(&full_definition(c));
        sb.push_str(",\n");
    }
    if let Some(s) = &cd.storage {
        script.add_statement(format!(
            "{} ALTER COLUMN {} SET STORAGE {s}",
            at(inherit),
            c.quoted_name()
        ));
    }
    // writeOptions
    if !cd.options.is_empty() {
        let mut s = format!("{} ALTER COLUMN {} SET (", at(inherit), c.quoted_name());
        let parts: Vec<String> = cd
            .options
            .iter()
            .map(|(k, v)| {
                if v.is_empty() {
                    k.clone()
                } else {
                    format!("{k}={v}")
                }
            })
            .collect();
        s.push_str(&parts.join(", "));
        s.push(')');
        script.add_statement(s);
    }
    if !cd.f_options.is_empty() {
        let mut s = format!("{} ALTER COLUMN {} OPTIONS (", at(inherit), c.quoted_name());
        let parts: Vec<String> = cd
            .f_options
            .iter()
            .map(|(k, v)| {
                if v.is_empty() {
                    k.clone()
                } else {
                    format!("{k} {v}")
                }
            })
            .collect();
        s.push_str(&parts.join(", "));
        s.push(')');
        script.add_statement(s);
    }
    if let Some(seq_id) = cd.sequence {
        let seq = c.at(seq_id);
        let mut body = String::new();
        write_sequences(tbl, c, seq, &mut body);
        if script.settings.generate_exist_do_block {
            script.add_statement(super::wrap_in_do(&body, "'42P07'"));
        } else {
            body.pop();
            script.add_statement(body);
        }
    }
}

fn write_sequences(tbl: St, c: St, seq: St, sb: &mut String) {
    let t = table::tbl(tbl);
    sb.push_str(&table::alter_table(tbl, false));
    sb.push_str(" ALTER COLUMN ");
    sb.push_str(&c.quoted_name());
    sb.push_str(" ADD GENERATED ");
    sb.push_str(col(c).identity_type.as_deref().unwrap_or(""));
    sb.push_str(" AS IDENTITY (\n\tSEQUENCE NAME ");
    sb.push_str(&seq.qualified_name());
    let s = sequence::seq(seq);
    sequence::fill_body(s, sb);
    sb.push_str("\n);");
    if t.is_foreign() {
        if !s.logged {
            sb.push_str(&format!(
                "\nALTER SEQUENCE {} SET UNLOGGED;",
                seq.qualified_name()
            ));
        }
    } else if t.logged != s.logged {
        sb.push_str(&format!(
            "\nALTER SEQUENCE {} SET {}",
            seq.qualified_name(),
            if s.logged { "LOGGED;" } else { "UNLOGGED;" }
        ));
    }
}
