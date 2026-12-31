//! `PgConstraint` and its subclasses: Pk (PRIMARY KEY / UNIQUE), Fk, Check, NotNull, Exclude.

use super::{Body, State, append_cols, append_options as append_opts, map_eq, object_state};
use crate::model::{Kind, St, quote};

use crate::script::Script;
use crate::settings::PgVersion;

/// `SimpleColumn` (index and exclude columns).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SimpleColumn {
    pub name: String,
    /// `HashMap`.
    pub op_class_params: Vec<(String, String)>,
    pub collation: Option<String>,
    pub operator: Option<String>,
    pub op_class: Option<String>,
    pub nulls_ordering: Option<String>,
    pub desc: bool,
}

impl SimpleColumn {
    pub fn same(&self, o: &SimpleColumn) -> bool {
        self.name == o.name
            && map_eq(&self.op_class_params, &o.op_class_params)
            && self.collation == o.collation
            && self.operator == o.operator
            && self.op_class == o.op_class
            && self.nulls_ordering == o.nulls_ordering
            && self.desc == o.desc
    }
}

pub fn same_columns(a: &[SimpleColumn], b: &[SimpleColumn]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.same(y))
}

/// `StatementUtils.appendOptionsWithParen` over a `HashMap`.
pub fn hash_options_with_paren(sb: &mut String, opts: &[(String, String)]) {
    let ordered: Vec<(String, String)> = crate::java::hash_order(opts)
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.clone()))
        .collect();
    sb.push_str(" (");
    append_opts(sb, &ordered, "=");
    sb.push(')');
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pk {
    pub primary: bool,
    pub columns: Vec<String>,
    pub includes: Vec<String>,
    /// `HashMap`.
    pub params: Vec<(String, String)>,
    pub clustered: bool,
    pub distinct: bool,
    pub tablespace: Option<String>,
    pub without_overlaps: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fk {
    pub columns: Vec<String>,
    pub del_act_cols: Vec<String>,
    pub refs: Vec<String>,
    pub foreign_schema: Option<String>,
    pub foreign_table: String,
    pub match_: Option<String>,
    pub del_action: Option<String>,
    pub upd_action: Option<String>,
    pub period_column: Option<String>,
    pub period_ref_column: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Exclude {
    pub params: Vec<(String, String)>,
    pub columns: Vec<SimpleColumn>,
    pub includes: Vec<String>,
    pub index_method: Option<String>,
    pub predicate: Option<String>,
    pub tablespace: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConKind {
    Pk(Pk),
    Fk(Fk),
    Check { inherit: bool, expression: String },
    NotNull { no_inherit: bool },
    Exclude(Exclude),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Constraint {
    pub deferrable: bool,
    pub initially: bool,
    pub not_enforced: bool,
    pub not_valid: bool,
    pub kind: ConKind,
}

impl Constraint {
    pub fn new(kind: ConKind) -> Self {
        Self {
            deferrable: false,
            initially: false,
            not_enforced: false,
            not_valid: false,
            kind,
        }
    }
    pub fn pk(primary: bool) -> Self {
        Self::new(ConKind::Pk(Pk {
            primary,
            columns: Vec::new(),
            includes: Vec::new(),
            params: Vec::new(),
            clustered: false,
            distinct: false,
            tablespace: None,
            without_overlaps: None,
        }))
    }
    fn error_code(&self) -> &'static str {
        match &self.kind {
            ConKind::Pk(p) if p.primary => "'42P16'",
            ConKind::Pk(_) | ConKind::Exclude(_) => "'42P07'",
            _ => "'42710'",
        }
    }
    /// The constrained columns (`getColumns`).
    pub fn columns(&self) -> Vec<String> {
        match &self.kind {
            ConKind::Pk(p) => p.columns.clone(),
            ConKind::Fk(f) => f.columns.clone(),
            ConKind::Exclude(e) => e.columns.iter().map(|c| c.name.clone()).collect(),
            _ => Vec::new(),
        }
    }
}

pub fn con(st: St<'_>) -> &Constraint {
    match st.body() {
        Body::Constraint(c) => c,
        _ => panic!("not a constraint: {st:?}"),
    }
}

fn alter_table_head(st: St) -> String {
    if matches!(con(st).kind, ConKind::NotNull { .. }) {
        return format!("ALTER TABLE {}", st.up().up().qualified_name());
    }
    let p = st.up();
    format!("ALTER {} {}", p.kind().name(), p.qualified_name())
}

/// `getDefinition`.
pub fn definition(st: St) -> String {
    let c = con(st);
    let mut sb = String::new();
    match &c.kind {
        ConKind::Pk(p) => {
            if p.primary {
                sb.push_str("PRIMARY KEY ");
            } else {
                sb.push_str("UNIQUE ");
                if p.distinct {
                    sb.push_str("NULLS NOT DISTINCT ");
                }
            }
            append_cols(&mut sb, &p.columns);
            if let Some(w) = &p.without_overlaps {
                sb.pop();
                sb.push_str(&format!(", {} WITHOUT OVERLAPS)", quote(w)));
            }
            if !p.includes.is_empty() {
                sb.push_str(" INCLUDE ");
                append_cols(&mut sb, &p.includes);
            }
            if !p.params.is_empty() {
                sb.push_str(" WITH");
                hash_options_with_paren(&mut sb, &p.params);
            }
            if let Some(t) = &p.tablespace {
                sb.push_str("\n\tUSING INDEX TABLESPACE ");
                sb.push_str(t);
            }
        }
        ConKind::Fk(f) => {
            sb.push_str("FOREIGN KEY ");
            append_cols(&mut sb, &f.columns);
            append_period(&mut sb, f.period_column.as_deref());
            sb.push_str(" REFERENCES ");
            sb.push_str(&quote(f.foreign_schema.as_deref().unwrap_or("null")));
            sb.push('.');
            sb.push_str(&quote(&f.foreign_table));
            if !f.refs.is_empty() {
                append_cols(&mut sb, &f.refs);
                append_period(&mut sb, f.period_ref_column.as_deref());
            }
            if let Some(m) = &f.match_ {
                sb.push_str(" MATCH ");
                sb.push_str(m);
            }
            if let Some(u) = &f.upd_action {
                sb.push_str(" ON UPDATE ");
                sb.push_str(u);
            }
            if let Some(d) = &f.del_action {
                sb.push_str(" ON DELETE ");
                sb.push_str(d);
                if !f.del_act_cols.is_empty() {
                    append_cols(&mut sb, &f.del_act_cols);
                }
            }
        }
        ConKind::Check {
            inherit,
            expression,
        } => {
            sb.push_str("CHECK (");
            sb.push_str(expression);
            sb.push(')');
            if !inherit {
                sb.push_str(" NO INHERIT");
            }
        }
        ConKind::NotNull { no_inherit } => {
            sb.push_str("NOT NULL ");
            sb.push_str(&st.up().quoted_name());
            if *no_inherit {
                sb.push_str(" NO INHERIT");
            }
        }
        ConKind::Exclude(e) => {
            sb.push_str("EXCLUDE");
            if let Some(m) = &e.index_method {
                sb.push_str(" USING ");
                sb.push_str(m);
            }
            sb.push_str(" (");
            let cols: Vec<String> = e
                .columns
                .iter()
                .map(|c| {
                    let mut s = c.name.clone();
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
                    if let Some(op) = &c.operator {
                        s.push_str(" WITH ");
                        s.push_str(op);
                    }
                    s
                })
                .collect();
            sb.push_str(&cols.join(", "));
            sb.push(')');
            if !e.includes.is_empty() {
                sb.push_str(" INCLUDE ");
                append_cols(&mut sb, &e.includes);
            }
            if !e.params.is_empty() {
                sb.push_str(" WITH");
                hash_options_with_paren(&mut sb, &e.params);
            }
            if let Some(t) = &e.tablespace {
                sb.push_str("\n\tUSING INDEX TABLESPACE ");
                sb.push_str(t);
            }
            if let Some(p) = &e.predicate {
                sb.push_str(" WHERE ");
                sb.push_str(p);
            }
        }
    }
    sb
}

fn append_period(sb: &mut String, col: Option<&str>) {
    if let Some(c) = col {
        sb.pop();
        sb.push_str(&format!(", PERIOD {})", quote(c)));
    }
}

pub fn creation_sql(st: St, script: &mut Script) {
    let c = con(st);
    let mut sb = alter_table_head(st);
    sb.push_str("\n\tADD");
    if !st.name().is_empty() {
        sb.push_str(" CONSTRAINT ");
        sb.push_str(&st.quoted_name());
    }
    sb.push(' ');
    sb.push_str(&definition(st));
    if c.deferrable {
        sb.push_str(" DEFERRABLE");
    }
    if c.initially {
        sb.push_str(" INITIALLY DEFERRED");
    }
    if c.not_enforced {
        sb.push_str(" NOT ENFORCED");
    }
    append_options(st, script, sb, true);
}

fn is_generate_not_valid(st: St, script: &Script) -> bool {
    let c = con(st);
    if matches!(c.kind, ConKind::Pk(_)) || !script.settings.generate_constraint_not_valid {
        return false;
    }
    if script.settings.syntax_at_least(PgVersion::V18) {
        return true;
    }
    is_generate_not_valid_table(st.up())
}

fn is_generate_not_valid_table(parent: St) -> bool {
    match parent.body() {
        Body::Table(t) => {
            if t.is_partition() {
                return false;
            }
            t.is_regular() && t.partition_by.is_none()
        }
        _ => false,
    }
}

/// `PgConstraint.appendOptions`.
pub fn append_options(st: St, script: &mut Script, mut sb: String, need_not_valid: bool) {
    let c = con(st);
    let generate = is_generate_not_valid(st, script);
    if need_not_valid && (c.not_valid || generate) {
        sb.push_str(" NOT VALID");
    }
    sb.push(';');
    if generate && !c.not_valid {
        sb.push_str("\n\n");
        sb.push_str(&alter_table_head(st));
        sb.push_str(" VALIDATE CONSTRAINT ");
        sb.push_str(&st.quoted_name());
        sb.push(';');
    }
    // appendExtraOptions
    if let ConKind::Pk(p) = &c.kind
        && p.clustered
    {
        sb.push_str("\n\n");
        sb.push_str(&alter_table_head(st));
        sb.push_str(" CLUSTER ON ");
        sb.push_str(st.name());
        sb.push(';');
    }
    if script.settings.generate_exist_do_block {
        script.add_statement(super::wrap_in_do(&sb, c.error_code()));
    } else {
        sb.pop();
        if !sb.is_empty() {
            script.add_statement(sb);
        }
    }
    super::append_comments(st, script);
}

pub fn drop_sql(st: St, script: &mut Script, exists: bool) {
    let mut sb = alter_table_head(st);
    sb.push_str("\n\tDROP CONSTRAINT ");
    if exists {
        sb.push_str("IF EXISTS ");
    }
    sb.push_str(&st.quoted_name());
    script.add_statement(sb);
}

/// `compareUnalterable` (the Fk override does not check the deferrable flags).
fn compare_unalterable(a: &Constraint, b: &Constraint) -> bool {
    let base = a.deferrable == b.deferrable
        && a.initially == b.initially
        && a.not_enforced == b.not_enforced;
    match (&a.kind, &b.kind) {
        (ConKind::Pk(x), ConKind::Pk(y)) => {
            base && x.primary == y.primary
                && x.distinct == y.distinct
                && x.columns == y.columns
                && x.includes == y.includes
                && map_eq(&x.params, &y.params)
                && x.tablespace == y.tablespace
                && x.without_overlaps == y.without_overlaps
        }
        (ConKind::Fk(x), ConKind::Fk(y)) => {
            x.foreign_schema == y.foreign_schema
                && x.foreign_table == y.foreign_table
                && x.columns == y.columns
                && x.del_act_cols == y.del_act_cols
                && x.refs == y.refs
                && x.match_ == y.match_
                && x.del_action == y.del_action
                && x.upd_action == y.upd_action
                && x.period_column == y.period_column
                && x.period_ref_column == y.period_ref_column
        }
        (
            ConKind::Check {
                inherit: i1,
                expression: e1,
            },
            ConKind::Check {
                inherit: i2,
                expression: e2,
            },
        ) => base && i1 == i2 && e1 == e2,
        (ConKind::NotNull { .. }, ConKind::NotNull { .. }) => base,
        (ConKind::Exclude(x), ConKind::Exclude(y)) => {
            base && map_eq(&x.params, &y.params)
                && x.includes == y.includes
                && same_columns(&x.columns, &y.columns)
                && super::index::same_method(&x.index_method, &y.index_method)
                && x.predicate == y.predicate
                && x.tablespace == y.tablespace
        }
        _ => false,
    }
}

/// `PgConstraint.compare` (local fields).
pub fn compare(a: &Constraint, b: &Constraint) -> bool {
    if !compare_unalterable(a, b) || a.not_valid != b.not_valid {
        return false;
    }
    match (&a.kind, &b.kind) {
        (ConKind::Pk(x), ConKind::Pk(y)) => x.clustered == y.clustered,
        (ConKind::NotNull { no_inherit: x }, ConKind::NotNull { no_inherit: y }) => x == y,
        _ => true,
    }
}

pub fn alter_sql(old: St, new: St, script: &mut Script) -> State {
    let start = script.size();
    let (o, n) = (con(old), con(new));
    if !compare_unalterable(o, n) {
        return State::Recreate;
    }
    if o.not_valid && !n.not_valid {
        script.add_statement(format!(
            "{}\n\tVALIDATE CONSTRAINT {}",
            alter_table_head(old),
            old.quoted_name()
        ));
    }
    compare_extra_options(old, new, script);
    super::append_alter_comments(old, new, script);
    object_state(false, script, start)
}

fn compare_extra_options(old: St, new: St, script: &mut Script) {
    let (o, n) = (con(old), con(new));
    match (&o.kind, &n.kind) {
        (ConKind::Pk(x), ConKind::Pk(y)) => {
            if x.clustered != y.clustered {
                if y.clustered {
                    script.add_statement(format!(
                        "{} CLUSTER ON {}",
                        alter_table_head(old),
                        old.name()
                    ));
                } else if !super::index::is_clustered_container(new.up()) {
                    script.add_statement(format!("{} SET WITHOUT CLUSTER", alter_table_head(old)));
                }
            }
        }
        (ConKind::Fk(_), ConKind::Fk(_)) => {
            let base = o.deferrable == n.deferrable
                && o.initially == n.initially
                && o.not_enforced == n.not_enforced;
            if !base {
                let mut sb = format!(
                    "{}\n\tALTER CONSTRAINT {}",
                    alter_table_head(old),
                    old.quoted_name()
                );
                if o.deferrable != n.deferrable && !n.deferrable {
                    sb.push_str(" NOT DEFERRABLE");
                    script.add_statement(sb.clone());
                } else {
                    sb.push_str(" DEFERRABLE INITIALLY ");
                    sb.push_str(if n.initially { "DEFERRED" } else { "IMMEDIATE" });
                }
                if o.not_enforced != n.not_enforced {
                    sb.push_str(if n.not_enforced { " NOT " } else { " " });
                    sb.push_str("ENFORCED");
                }
                script.add_statement(sb);
            }
        }
        (ConKind::NotNull { no_inherit: x }, ConKind::NotNull { no_inherit: y }) if x != y => {
            script.add_statement(format!(
                "{}\n\tALTER CONSTRAINT {}{}",
                alter_table_head(old),
                new.quoted_name(),
                if *y { " NO INHERIT" } else { " INHERIT" }
            ));
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- not null

fn default_not_null_name(st: St) -> String {
    let col = st.up();
    let tbl = col.up();
    crate::model::default_object_name(tbl.name(), Some(col.name()), "not_null")
}

pub fn is_complex_not_null(st: St) -> bool {
    let c = con(st);
    let no_inherit = matches!(c.kind, ConKind::NotNull { no_inherit: true });
    st.comment().is_some() || c.not_valid || no_inherit || st.name() != default_not_null_name(st)
}

/// `getDefinitionForColumn`.
pub fn not_null_definition_for_column(st: St, sb: &mut String) {
    if st.name() != default_not_null_name(st) || st.comment().is_some() {
        sb.push_str(" CONSTRAINT ");
        sb.push_str(&st.quoted_name());
    }
    sb.push_str(" NOT NULL");
    if matches!(con(st).kind, ConKind::NotNull { no_inherit: true }) {
        sb.push_str(" NO INHERIT");
    }
}

pub fn is_pk(st: St) -> bool {
    st.kind() == Kind::Constraint && matches!(con(st).kind, ConKind::Pk(_))
}
