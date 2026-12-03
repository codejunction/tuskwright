//! `PgAbstractTable`, `PgAbstractRegularTable`, `PgSimpleTable`, `PgPartitionTable`,
//! `PgTypedTable` and the foreign tables.

use super::{Body, State, column, map_eq, map_get, object_state};
use crate::model::{Kind, St, quote};
use crate::script::{Phase, Script};
use crate::settings::PgVersion;

#[derive(Debug, Clone, PartialEq)]
pub enum TableKind {
    Simple,
    Partition { bounds: String },
    Typed { of_type: String },
    ForeignSimple { server: String },
    ForeignPartition { server: String, bounds: String },
}

/// `Inherits(key, value)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inherits {
    pub schema: Option<String>,
    pub table: String,
}

impl Inherits {
    pub fn qualified_name(&self) -> String {
        match &self.schema {
            Some(s) => format!("{}.{}", quote(s), quote(&self.table)),
            None => quote(&self.table),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub tkind: TableKind,
    pub inherits: Vec<Inherits>,
    pub options: Vec<(String, String)>,
    pub has_oids: bool,
    /// `HashMap<String, String>` trigger name → state.
    pub trigger_states: Vec<(String, String)>,
    pub logged: bool,
    pub tablespace: Option<String>,
    pub row_security: bool,
    pub force_security: bool,
    pub partition_by: Option<String>,
    pub distribution: Option<String>,
    pub method: String,
}

impl Table {
    pub fn new(tkind: TableKind) -> Self {
        Self {
            tkind,
            inherits: Vec::new(),
            options: Vec::new(),
            has_oids: false,
            trigger_states: Vec::new(),
            logged: true,
            tablespace: None,
            row_security: false,
            force_security: false,
            partition_by: None,
            distribution: None,
            method: "heap".to_owned(),
        }
    }
    pub fn is_foreign(&self) -> bool {
        matches!(
            self.tkind,
            TableKind::ForeignSimple { .. } | TableKind::ForeignPartition { .. }
        )
    }
    pub fn is_partition(&self) -> bool {
        matches!(self.tkind, TableKind::Partition { .. })
    }
    pub fn is_regular(&self) -> bool {
        !self.is_foreign()
    }
    fn class(&self) -> u8 {
        match self.tkind {
            TableKind::Simple => 0,
            TableKind::Partition { .. } => 1,
            TableKind::Typed { .. } => 2,
            TableKind::ForeignSimple { .. } => 3,
            TableKind::ForeignPartition { .. } => 4,
        }
    }
}

pub fn tbl(st: St<'_>) -> &Table {
    match st.body() {
        Body::Table(t) => t,
        _ => panic!("not a table: {st:?}"),
    }
}

/// `getAlterTable(only)`.
pub fn alter_table(st: St, only: bool) -> String {
    let t = tbl(st);
    let head = if t.is_foreign() {
        "ALTER FOREIGN TABLE "
    } else {
        "ALTER TABLE "
    };
    format!(
        "{head}{}{}",
        if only { "ONLY " } else { "" },
        st.qualified_name()
    )
}

fn parent_table(t: &Table) -> String {
    t.inherits
        .first()
        .map(Inherits::qualified_name)
        .unwrap_or_default()
}

pub fn creation_sql(st: St, script: &mut Script) {
    let t = tbl(st);
    let mut sb = String::new();
    let mut temp = script.sibling();
    // appendName
    if t.is_foreign() {
        sb.push_str("CREATE FOREIGN TABLE ");
    } else {
        sb.push_str("CREATE ");
        if !t.logged {
            sb.push_str("UNLOGGED ");
        }
        sb.push_str("TABLE ");
    }
    sb.push_str(super::if_not_exists(script));
    sb.push_str(&st.qualified_name());
    append_columns(st, &mut sb, &mut temp);
    // appendInherit
    if !matches!(
        t.tkind,
        TableKind::Partition { .. } | TableKind::ForeignPartition { .. }
    ) && !t.inherits.is_empty()
    {
        sb.push_str("\nINHERITS (");
        sb.push_str(
            &t.inherits
                .iter()
                .map(Inherits::qualified_name)
                .collect::<Vec<_>>()
                .join(", "),
        );
        sb.push(')');
    }
    append_options(st, &mut sb);
    script.add_statement(sb);
    script.add_all(&temp);
    // appendNotNullTableConstraints
    for col in st.columns() {
        if let Some(nn) = super::not_null_of(col) {
            let c = super::constraint::con(nn);
            if c.not_valid {
                super::constraint::creation_sql(nn, script);
            } else if super::constraint::is_complex_not_null(nn) {
                super::constraint::append_options(nn, script, String::new(), false);
            }
        }
    }
    // appendAlterOptions
    if t.is_foreign() {
        if t.has_oids {
            script.add_statement(alter_table(st, true) + " SET WITH OIDS");
        }
    } else {
        if t.row_security {
            script.add_statement(alter_table(st, false) + " ENABLE ROW LEVEL SECURITY");
        }
        if t.force_security {
            script.add_statement(alter_table(st, true) + " FORCE ROW LEVEL SECURITY");
        }
    }
    super::owner_sql(st, script);
    super::append_privileges(st, script);
    for col in st.columns() {
        super::append_privileges(col, script);
    }
    for col in st.columns() {
        if let Some(s) = column::col(col).statistics {
            script.add_statement(format!(
                "{} ALTER COLUMN {} SET STATISTICS {s}",
                alter_table(st, true),
                col.quoted_name()
            ));
        }
    }
    for (name, state) in crate::java::hash_order(&t.trigger_states) {
        script.add_statement_in(
            format!("ALTER TABLE {} {state} TRIGGER {name}", st.qualified_name()),
            Phase::End,
        );
    }
    super::append_comments(st, script);
    for col in st.columns() {
        super::append_comments(col, script);
    }
}

fn write_columns(st: St, sb: &mut String, script: &mut Script) {
    for col in st.columns() {
        column::write_column(st, col, sb, script);
    }
}

fn append_columns(st: St, sb: &mut String, script: &mut Script) {
    let t = tbl(st);
    match &t.tkind {
        TableKind::Simple | TableKind::ForeignSimple { .. } => {
            sb.push_str(" (\n");
            let start = sb.len();
            write_columns(st, sb, script);
            if start != sb.len() {
                sb.truncate(sb.len() - 2);
                sb.push('\n');
            }
            sb.push(')');
        }
        TableKind::Partition { bounds } | TableKind::ForeignPartition { bounds, .. } => {
            sb.push_str(" PARTITION OF ");
            sb.push_str(&parent_table(t));
            if st.columns().next().is_some() {
                sb.push_str(" (\n");
                let start = sb.len();
                write_columns(st, sb, script);
                if start != sb.len() {
                    sb.truncate(sb.len() - 2);
                    sb.push_str("\n)");
                } else {
                    sb.truncate(sb.len() - 3);
                }
            }
            sb.push('\n');
            sb.push_str(bounds);
        }
        TableKind::Typed { of_type } => {
            sb.push_str(" OF ");
            sb.push_str(of_type);
            if st.columns().next().is_some() {
                sb.push_str(" (\n");
                let start = sb.len();
                write_columns(st, sb, script);
                if start != sb.len() {
                    sb.truncate(sb.len() - 2);
                    sb.push_str("\n)");
                }
            }
        }
    }
}

fn append_options(st: St, sql: &mut String) {
    let t = tbl(st);
    match &t.tkind {
        TableKind::ForeignSimple { server } | TableKind::ForeignPartition { server, .. } => {
            sql.push_str("\nSERVER ");
            sql.push_str(&quote(server));
            if !t.options.is_empty() {
                sql.push('\n');
            }
            foreign_options(&t.options, sql);
        }
        _ => {
            if let Some(p) = &t.partition_by {
                sql.push_str("\nPARTITION BY ");
                sql.push_str(p);
            }
            if t.method != "heap" {
                sql.push_str("\nUSING ");
                sql.push_str(&quote(&t.method));
            }
            let mut sb = String::new();
            for (k, v) in &t.options {
                sb.push_str(k);
                if !v.is_empty() {
                    sb.push('=');
                    sb.push_str(v);
                }
                sb.push_str(", ");
            }
            if t.has_oids {
                sb.push_str("OIDS=true, ");
            }
            if !sb.is_empty() {
                sb.truncate(sb.len() - 2);
                sql.push_str("\nWITH (");
                sql.push_str(&sb);
                sql.push(')');
            }
            if let Some(ts) = t.tablespace.as_deref().filter(|s| !s.is_empty()) {
                sql.push_str("\nTABLESPACE ");
                sql.push_str(ts);
            }
            if let Some(d) = &t.distribution {
                sql.push('\n');
                sql.push_str(d);
            }
        }
    }
}

/// `PgForeignOptionContainer.appendOptions`.
pub fn foreign_options(opts: &[(String, String)], sb: &mut String) {
    if opts.is_empty() {
        return;
    }
    sb.push_str("OPTIONS (\n    ");
    sb.push_str(
        &opts
            .iter()
            .map(|(k, v)| format!("{k} {v}"))
            .collect::<Vec<_>>()
            .join(",\n    "),
    );
    sb.push_str("\n)");
}

/// `PgForeignOptionContainer.compareOptions`.
pub fn compare_foreign_options(
    header: &str,
    old: &[(String, String)],
    new: &[(String, String)],
    script: &mut Script,
) {
    if map_eq(old, new) {
        return;
    }
    for (k, v) in old {
        match map_get(new, k) {
            Some(nv) if nv != v => script.add_statement(format!("{header} OPTIONS (SET {k} {nv})")),
            Some(_) => {}
            None => script.add_statement(format!("{header} OPTIONS (DROP {k} )")),
        }
    }
    for (k, v) in new {
        if map_get(old, k).is_none() {
            script.add_statement(format!("{header} OPTIONS (ADD {k} {v})"));
        }
    }
}

const GP_OPTIONS: [&str; 8] = [
    "appendonly",
    "appendoptimized",
    "blocksize",
    "orientation",
    "checksum",
    "compresstype",
    "compresslevel",
    "analyze_hll_non_part_table",
];

fn is_need_recreate(old: &Table, new: &Table, script: &Script) -> bool {
    let base = !map_eq(&old.options, &new.options)
        && GP_OPTIONS
            .iter()
            .any(|o| map_get(&old.options, o) != map_get(&new.options, o));
    if base {
        return true;
    }
    if old.is_foreign() {
        if old.class() != new.class() {
            return true;
        }
        let server = |t: &Table| match &t.tkind {
            TableKind::ForeignSimple { server } | TableKind::ForeignPartition { server, .. } => {
                server.clone()
            }
            _ => String::new(),
        };
        if server(old) != server(new) {
            return true;
        }
        if let (
            TableKind::ForeignPartition { bounds: b1, .. },
            TableKind::ForeignPartition { bounds: b2, .. },
        ) = (&old.tkind, &new.tkind)
        {
            return b1 != b2 || old.inherits != new.inherits;
        }
        return false;
    }
    if !new.is_regular() {
        return true;
    }
    let method_ok = script.settings.syntax_at_least(PgVersion::V15) || old.method == new.method;
    !method_ok || old.partition_by != new.partition_by
}

fn is_columns_order_changed(old: St, new: St, script: &Script) -> bool {
    let (o, n) = (tbl(old), tbl(new));
    if matches!(n.tkind, TableKind::Typed { .. }) || matches!(o.tkind, TableKind::Typed { .. }) {
        return false;
    }
    if o.inherits.is_empty() && n.inherits.is_empty() {
        if script.settings.ignore_column_order {
            return false;
        }
        let old_cols: Vec<&str> = old.columns().map(|c| c.name()).collect();
        let mut i: i64 = -1;
        for c in new.columns() {
            match old_cols.iter().position(|n| *n == c.name()) {
                None => i = i64::MAX,
                Some(idx) if (idx as i64) < i => return true,
                Some(idx) => i = idx as i64,
            }
        }
    }
    false
}

fn partition_sql(st: St, table_name: &str, state: &str) -> String {
    format!(
        "ALTER TABLE {table_name}\n\t{state} PARTITION {}.{}",
        st.up().quoted_name(),
        st.quoted_name()
    )
}

/// `convertTable` of the new table.
fn convert_table(new: St, script: &mut Script) {
    match &tbl(new).tkind {
        TableKind::Partition { bounds } => {
            let mut sql = partition_sql(new, &parent_table(tbl(new)), "ATTACH");
            sql.push(' ');
            sql.push_str(bounds);
            script.add_statement(sql);
        }
        TableKind::Typed { of_type } => {
            script.add_statement(format!("{} OF {of_type}", alter_table(new, false)));
        }
        _ => {}
    }
}

fn compare_table_types(old: St, new: St, script: &mut Script) {
    let (o, n) = (tbl(old), tbl(new));
    match &o.tkind {
        TableKind::Simple => {
            if n.is_regular() {
                convert_table(new, script);
            }
        }
        TableKind::Partition { .. } => {
            if !n.is_partition() {
                script.add_statement(partition_sql(old, &parent_table(o), "DETACH"));
                if n.is_regular() {
                    convert_table(new, script);
                }
            }
        }
        TableKind::Typed { of_type } => {
            if let TableKind::Typed { of_type: nt } = &n.tkind {
                if of_type != nt {
                    script.add_statement(format!("{} OF {nt}", alter_table(old, false)));
                }
                return;
            }
            script.add_statement(alter_table(old, false) + " NOT OF");
            if n.is_regular() {
                convert_table(new, script);
            }
        }
        _ => {}
    }
}

fn compare_inherits(old: St, new: St, script: &mut Script) {
    let (o, n) = (tbl(old), tbl(new));
    if o.is_partition() || matches!(n.tkind, TableKind::Partition { .. }) {
        if o.is_partition() {
            return;
        }
        if n.is_partition() {
            return;
        }
    }
    for e in o.inherits.iter().filter(|e| !n.inherits.contains(e)) {
        script.add_statement(format!(
            "{}\n\tNO INHERIT {}",
            alter_table(old, false),
            e.qualified_name()
        ));
    }
    for e in n.inherits.iter().filter(|e| !o.inherits.contains(e)) {
        script.add_statement(format!(
            "{}\n\tINHERIT {}",
            alter_table(old, false),
            e.qualified_name()
        ));
    }
}

fn compare_table_options(old: St, new: St, script: &mut Script) {
    let (o, n) = (tbl(old), tbl(new));
    if o.has_oids != n.has_oids {
        script.add_statement(format!(
            "{} SET {} OIDS",
            alter_table(old, true),
            if n.has_oids { "WITH" } else { "WITHOUT" }
        ));
    }
    if o.is_foreign() || !n.is_regular() {
        return;
    }
    if o.tablespace != n.tablespace {
        script.add_statement(format!(
            "{}\n\tSET TABLESPACE {}",
            alter_table(old, false),
            n.tablespace.as_deref().unwrap_or("pg_default")
        ));
    }
    if o.logged != n.logged {
        script.add_statement(format!(
            "{}\n\tSET {}",
            alter_table(old, false),
            if n.logged { "LOGGED" } else { "UNLOGGED" }
        ));
    }
    if o.row_security != n.row_security {
        script.add_statement(format!(
            "{}{} ROW LEVEL SECURITY",
            alter_table(old, false),
            if n.row_security {
                " ENABLE"
            } else {
                " DISABLE"
            }
        ));
    }
    if o.force_security != n.force_security {
        script.add_statement(format!(
            "{}{} FORCE ROW LEVEL SECURITY",
            alter_table(old, true),
            if n.force_security { "" } else { " NO" }
        ));
    }
    if o.distribution != n.distribution {
        let mut sql = alter_table(old, false) + " SET ";
        if o.distribution
            .as_deref()
            .is_some_and(|d| d.starts_with("DISTRIBUTED BY"))
            && !n
                .distribution
                .as_deref()
                .is_some_and(|d| d.starts_with("DISTRIBUTED REPLICATED"))
        {
            sql.push_str("WITH (REORGANIZE=true) ");
        }
        if let Some(d) = &n.distribution {
            sql.push_str(d);
        }
        script.add_statement_in(sql, Phase::End);
    }
    if script.settings.syntax_at_least(PgVersion::V15) && o.method != n.method {
        script.add_statement(format!(
            "{} SET ACCESS METHOD {}",
            alter_table(old, false),
            n.method
        ));
    }
    if let (TableKind::Partition { bounds: b1 }, TableKind::Partition { bounds: b2 }) =
        (&o.tkind, &n.tkind)
    {
        let (oi, ni) = (&o.inherits[0], &n.inherits[0]);
        if b1 != b2 || oi != ni {
            script.add_statement(partition_sql(old, &oi.qualified_name(), "DETACH"));
            let mut sql = partition_sql(old, &ni.qualified_name(), "ATTACH");
            sql.push(' ');
            sql.push_str(b2);
            script.add_statement(sql);
        }
    }
}

pub fn alter_sql(old: St, new: St, script: &mut Script) -> State {
    let start = script.size();
    let (o, n) = (tbl(old), tbl(new));
    if is_need_recreate(o, n, script) || is_columns_order_changed(old, new, script) {
        return State::Recreate;
    }
    compare_table_types(old, new, script);
    compare_inherits(old, new, script);
    // compareOptions
    if o.is_foreign() {
        compare_foreign_options(&alter_table(old, false), &o.options, &n.options, script);
    } else {
        super::compare_options(old, new, &o.options, &n.options, script);
    }
    super::append_alter_owner(old, new, script);
    compare_table_options(old, new, script);
    super::alter_privileges(old, new, script);
    // compareTriggerStates
    if !map_eq(&o.trigger_states, &n.trigger_states) {
        for (name, state) in crate::java::hash_order(&n.trigger_states) {
            if map_get(&o.trigger_states, name) != Some(state) {
                script.add_statement_in(
                    format!(
                        "ALTER TABLE {} {state} TRIGGER {name}",
                        old.qualified_name()
                    ),
                    Phase::End,
                );
            }
        }
    }
    super::append_alter_comments(old, new, script);
    object_state(false, script, start)
}

/// `PgAbstractTable.compare(obj, checkColumnOrder)`.
pub fn compare(a: St, b: St, check_order: bool) -> bool {
    let (x, y) = (tbl(a), tbl(b));
    let ac: Vec<St> = a.columns().collect();
    let bc: Vec<St> = b.columns().collect();
    let cols = if check_order {
        ac.len() == bc.len() && ac.iter().zip(&bc).all(|(p, q)| super::equals(*p, *q))
    } else {
        ac.len() == bc.len() && ac.iter().all(|p| bc.iter().any(|q| super::equals(*p, *q)))
    };
    cols && x.class() == y.class()
        && map_eq(&x.options, &y.options)
        && x.has_oids == y.has_oids
        && x.inherits == y.inherits
        && map_eq(&x.trigger_states, &y.trigger_states)
        && (x.is_foreign()
            || (x.logged == y.logged
                && x.tablespace == y.tablespace
                && x.row_security == y.row_security
                && x.force_security == y.force_security
                && x.partition_by == y.partition_by
                && x.distribution == y.distribution
                && x.method == y.method))
        && x.tkind == y.tkind
}

/// `PgAbstractTable.sortColumns`: inherited columns first, by name.
pub fn sort_columns(db: &mut crate::model::Db, id: crate::model::Id) {
    let Body::Table(t) = &db.objs[id].body else {
        return;
    };
    if t.inherits.is_empty() {
        return;
    }
    let mut cols = db.objs[id].columns.clone();
    cols.sort_by(|&a, &b| {
        let ia = column::is_inherit(db, a);
        let ib = column::is_inherit(db, b);
        match (ia, ib) {
            (true, true) => crate::java::compare_strings(&db.objs[a].name, &db.objs[b].name),
            _ => ib.cmp(&ia),
        }
    });
    db.objs[id].columns = cols;
}

pub fn kind_is_table(st: St) -> bool {
    st.kind() == Kind::Table
}
