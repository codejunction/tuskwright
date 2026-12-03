//! Per-type statement behavior: `getCreationSQL`, `getDropSQL`, `appendAlterSQL`,
//! `compare` / `compareChildren` (Java `equals`) for every PG object type.

pub mod column;
pub mod constraint;
pub mod function;
pub mod index;
pub mod misc;
pub mod sequence;
pub mod table;
pub mod types;
pub mod view;

use crate::model::{Db, Id, Kind, Privilege, St, quote};
use crate::script::Script;

pub use column::Column;
pub use constraint::{ConKind, Constraint};
pub use function::{Arg, Function};
pub use index::Index;
pub use misc::*;
pub use sequence::Sequence;
pub use table::Table;
pub use types::*;
pub use view::View;

/// `ObjectState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Create,
    Recreate,
    Alter,
    Drop,
    AlterWithDep,
    Nothing,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Create => "CREATE",
            State::Recreate => "RECREATE",
            State::Alter => "ALTER",
            State::Drop => "DROP",
            State::AlterWithDep => "ALTER_WITH_DEP",
            State::Nothing => "NOTHING",
        }
    }
}

/// Type-specific data of a statement.
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    None,
    Table(Box<Table>),
    Column(Box<Column>),
    Constraint(Box<Constraint>),
    Sequence(Box<Sequence>),
    Index(Box<Index>),
    Function(Box<Function>),
    View(Box<View>),
    Extension(Extension),
    Trigger(Box<Trigger>),
    Rule(Box<Rule>),
    Policy(Box<Policy>),
    Type(Box<TypeBody>),
    Domain(Box<Domain>),
    Operator(Box<Operator>),
    Collation(Box<Collation>),
    Simple(Box<SimpleBody>),
}

/// `getObjectState(isNeedDepcies, script, startSize)`.
pub fn object_state(need_depcies: bool, script: &Script, start: usize) -> State {
    if script.size() == start {
        State::Nothing
    } else if need_depcies {
        State::AlterWithDep
    } else {
        State::Alter
    }
}

// ---------------------------------------------------------------- shared helpers

/// `PgAbstractStatement.isOwned`.
pub fn is_owned(st: St) -> bool {
    use Kind::*;
    matches!(
        st.kind(),
        ForeignDataWrapper
            | Server
            | EventTrigger
            | FtsConfiguration
            | FtsDictionary
            | Table
            | View
            | Schema
            | Function
            | Operator
            | Procedure
            | Aggregate
            | Sequence
            | Collation
            | Type
            | Domain
            | Statistics
    )
}

/// `getTypeName()` with the PG overrides.
pub fn type_name(st: St<'_>) -> &'static str {
    match st.body() {
        Body::View(v) if v.materialized => "MATERIALIZED VIEW",
        Body::Table(t) if t.is_foreign() => "FOREIGN TABLE",
        _ => st.kind().type_name(),
    }
}

/// `appendFullName`.
pub fn full_name(st: St) -> String {
    match st.body() {
        Body::Function(_) if st.kind() == Kind::Aggregate => misc::aggregate_full_name(st),
        Body::Function(f) => {
            let mut sb = format!("{}.", quote(st.up().name()));
            function::signature(f, &mut sb, false, true);
            sb
        }
        Body::Trigger(_) | Body::Rule(_) | Body::Policy(_) => {
            format!("{} ON {}", st.quoted_name(), st.up().qualified_name())
        }
        _ => st.qualified_name(),
    }
}

pub fn check_comments(st: St) -> bool {
    st.comment().is_some_and(|c| !c.is_empty())
}

pub fn append_comments(st: St, script: &mut Script) {
    if check_comments(st) {
        comment_sql(st, script);
    }
}

/// `appendCommentSql`.
pub fn comment_sql(st: St, script: &mut Script) {
    let value = if check_comments(st) {
        st.comment().unwrap_or("")
    } else {
        "NULL"
    };
    let sql = match st.body() {
        Body::Constraint(c) => match c.kind {
            ConKind::NotNull { .. } => format!(
                "COMMENT ON CONSTRAINT {} ON {} IS {value}",
                st.quoted_name(),
                st.up().up().qualified_name()
            ),
            _ => {
                let p = st.up();
                let dom = if p.kind() == Kind::Domain {
                    "DOMAIN "
                } else {
                    ""
                };
                format!(
                    "COMMENT ON CONSTRAINT {} ON {dom}{} IS {value}",
                    st.quoted_name(),
                    p.qualified_name()
                )
            }
        },
        _ => format!("COMMENT ON {} {} IS {value}", type_name(st), full_name(st)),
    };
    script.add_comment_statement(sql);
}

pub fn append_alter_comments(old: St, new: St, script: &mut Script) {
    if old.comment() != new.comment() {
        comment_sql(new, script);
    }
}

/// `PgAbstractStatement.appendOwnerSQL`.
pub fn owner_sql(st: St, script: &mut Script) {
    let Some(owner) = st.owner() else { return };
    if !is_owned(st) {
        return;
    }
    script.add_statement(format!(
        "ALTER {} {} OWNER TO {}",
        type_name(st),
        full_name(st),
        quote(owner)
    ));
}

/// `appendAlterOwner` (sequences override it).
pub fn append_alter_owner(old: St, new: St, script: &mut Script) {
    if matches!(old.body(), Body::Sequence(_)) {
        sequence::append_alter_owner(old, new, script);
        return;
    }
    if old.owner() != new.owner() {
        owner_sql(new, script);
    }
}

pub fn append_privileges(st: St, script: &mut Script) {
    for p in &st.obj().privileges {
        script.add_statement(p.creation_sql());
    }
}

fn privilege_set_eq(a: &[Privilege], b: &[Privilege]) -> bool {
    a.len() == b.len() && a.iter().all(|p| b.contains(p))
}

/// `PgAbstractStatement.alterPrivileges`.
pub fn alter_privileges(old: St, new: St, script: &mut Script) {
    let (op, np) = (&old.obj().privileges, &new.obj().privileges);
    if op.iter().all(|p| np.contains(p)) && old.owner() == new.owner() {
        let diff: Vec<&Privilege> = np.iter().filter(|p| !op.contains(p)).collect();
        if diff.iter().all(|p| !p.is_revoke()) {
            for p in diff {
                script.add_statement(p.creation_sql());
            }
            return;
        }
    }
    // AbstractStatement.alterPrivileges
    for p in op {
        if !p.is_revoke()
            && !np.contains(p)
            && let Some(d) = p.drop_sql()
        {
            script.add_statement(d);
        }
    }
    if !privilege_set_eq(op, np) {
        if new.kind() != Kind::Column {
            default_privileges(new, script);
        }
        for p in np {
            script.add_statement(p.creation_sql());
        }
    }
}

/// `PgPrivilege.appendDefaultPostgresPrivileges`.
fn default_privileges(st: St, script: &mut Script) {
    let (is_func, type_name) = match st.kind() {
        Kind::Function | Kind::Procedure | Kind::Type | Kind::Domain => (true, st.kind().name()),
        Kind::Aggregate => (true, "FUNCTION"),
        Kind::ForeignDataWrapper => (false, "FOREIGN DATA WRAPPER"),
        Kind::Server => (false, "FOREIGN SERVER"),
        Kind::View => (false, "TABLE"),
        Kind::Schema | Kind::Sequence | Kind::Table => (false, st.kind().name()),
        _ => return,
    };
    let name = match st.body() {
        Body::Function(f) => {
            let mut sb = format!("{type_name} {}.", quote(st.up().name()));
            function::signature(f, &mut sb, false, true);
            sb
        }
        _ => format!("{type_name} {}", st.qualified_name()),
    };
    let priv_ = |state: &str, role: &str| Privilege {
        state: state.to_owned(),
        permission: "ALL".to_owned(),
        name: Some(name.clone()),
        role: role.to_owned(),
        grant_option: false,
    };
    script.add_statement(priv_(if is_func { "GRANT" } else { "REVOKE" }, "PUBLIC").creation_sql());
    let Some(owner) = st.owner() else { return };
    let owner = quote(owner);
    script.add_statement(priv_("REVOKE", &owner).creation_sql());
    script.add_statement(priv_("GRANT", &owner).creation_sql());
}

/// `appendSqlWrappedInDo`.
pub fn wrap_in_do(body: &str, err_code: &str) -> String {
    let body = body.replace('\n', "\n\t");
    format!(
        "DO $$\nBEGIN\n\t{body}\nEXCEPTION WHEN OTHERS THEN\n\tIF (SQLSTATE = {err_code}) THEN\n\t\tRAISE NOTICE '%, skip', SQLERRM;\n\tELSE\n\t\tRAISE;\n\tEND IF;\nEND; $$\nLANGUAGE 'plpgsql'"
    )
}

pub fn if_not_exists(script: &Script) -> &'static str {
    if script.settings.generate_exists {
        "IF NOT EXISTS "
    } else {
        ""
    }
}

/// `getRenameCommand`.
pub fn rename_command(st: St, new_name: &str) -> String {
    if let Body::Constraint(c) = st.body()
        && matches!(c.kind, ConKind::NotNull { .. })
    {
        return format!(
            "ALTER TABLE {}\n\tRENAME CONSTRAINT {} TO {}",
            st.up().up().qualified_name(),
            st.quoted_name(),
            quote(new_name)
        );
    }
    format!(
        "ALTER {} {} RENAME TO {}",
        st.kind().name(),
        st.qualified_name(),
        quote(new_name)
    )
}

// ---------------------------------------------------------------- dispatch

/// `getCreationSQL`.
pub fn creation_sql(st: St, script: &mut Script) {
    match st.body() {
        Body::Table(_) => table::creation_sql(st, script),
        Body::Column(_) => column::creation_sql(st, script),
        Body::Constraint(_) => constraint::creation_sql(st, script),
        Body::Sequence(_) => sequence::creation_sql(st, script),
        Body::Index(_) => index::creation_sql(st, script),
        Body::Function(_) => function::creation_sql(st, script),
        Body::View(_) => view::creation_sql(st, script),
        Body::Type(_) | Body::Domain(_) => types::creation_sql(st, script),
        _ => misc::creation_sql(st, script),
    }
}

/// `getDropSQL(script, generateExists)`.
pub fn drop_sql(st: St, script: &mut Script, exists: bool) {
    match st.body() {
        Body::Column(_) => column::drop_sql(st, script, exists),
        Body::Constraint(_) => constraint::drop_sql(st, script, exists),
        Body::Trigger(_) | Body::Rule(_) | Body::Policy(_) | Body::Simple(_) => {
            misc::drop_sql(st, script, exists)
        }
        Body::Type(_) | Body::Domain(_) => types::drop_sql(st, script, exists),
        _ => default_drop_sql(st, script, exists),
    }
}

pub fn default_drop_sql(st: St, script: &mut Script, exists: bool) {
    let ie = if exists { "IF EXISTS " } else { "" };
    script.add_statement(format!("DROP {} {ie}{}", type_name(st), full_name(st)));
}

/// `appendAlterSQL`.
pub fn alter_sql(old: St, new: St, script: &mut Script) -> State {
    match old.body() {
        Body::Table(_) => table::alter_sql(old, new, script),
        Body::Column(_) => column::alter_sql(old, new, script),
        Body::Constraint(_) => constraint::alter_sql(old, new, script),
        Body::Sequence(_) => sequence::alter_sql(old, new, script),
        Body::Index(_) => index::alter_sql(old, new, script),
        Body::Function(_) => function::alter_sql(old, new, script),
        Body::View(_) => view::alter_sql(old, new, script),
        Body::Type(_) | Body::Domain(_) => types::alter_sql(old, new, script),
        _ => misc::alter_sql(old, new, script),
    }
}

pub fn can_drop(st: St) -> bool {
    match st.body() {
        Body::Index(i) => i.inherit.is_none(),
        _ => true,
    }
}

pub fn can_drop_before_create(st: St) -> bool {
    match st.body() {
        Body::Function(_) => true,
        Body::View(v) => !v.materialized,
        Body::Trigger(_) | Body::Rule(_) => true,
        _ => false,
    }
}

/// `IStatement.compare`: the statement's own fields, not its children.
pub fn compare(a: St, b: St) -> bool {
    if a.kind() != b.kind()
        || a.name() != b.name()
        || a.owner() != b.owner()
        || a.comment() != b.comment()
    {
        return false;
    }
    if !privilege_set_eq(&a.obj().privileges, &b.obj().privileges) {
        return false;
    }
    match (a.body(), b.body()) {
        (Body::Table(_), Body::Table(_)) => table::compare(a, b, true),
        (Body::Column(_), Body::Column(_)) => column::compare(a, b),
        (Body::Constraint(x), Body::Constraint(y)) => constraint::compare(x, y),
        (Body::Sequence(x), Body::Sequence(y)) => x == y,
        (Body::Function(x), Body::Function(y)) => function::compare(x, y),
        (Body::Index(x), Body::Index(y)) => index::compare(x, y),
        (Body::View(x), Body::View(y)) => view::compare(x, y),
        (Body::Domain(_), Body::Domain(_)) | (Body::Type(_), Body::Type(_)) => types::compare(a, b),
        (Body::Trigger(x), Body::Trigger(y)) => x.same(y),
        (Body::Policy(x), Body::Policy(y)) => x.same(y),
        (Body::Operator(x), Body::Operator(y)) => x.same(y),
        (Body::Simple(x), Body::Simple(y)) => misc::simple_same(x, y),
        (x, y) => x == y,
    }
}

/// Fields the original hashes but does not compare in `equals`: a difference there makes
/// `Comparison.compare` report a change (`hashCode() == && equals()`).
pub fn hash_eq(a: St, b: St) -> bool {
    match (a.body(), b.body()) {
        (Body::Constraint(x), Body::Constraint(y)) => {
            x.deferrable == y.deferrable
                && x.initially == y.initially
                && x.not_enforced == y.not_enforced
        }
        (Body::Function(x), Body::Function(y)) => x == y,
        _ => true,
    }
}

fn parent_names_eq(a: St, b: St) -> bool {
    let (mut p, mut q) = (a.parent(), b.parent());
    while let (Some(x), Some(y)) = (p, q) {
        if x.name() != y.name() {
            return false;
        }
        p = x.parent();
        q = y.parent();
    }
    p.is_none() && q.is_none()
}

/// Map equality of a child group (`LinkedHashMap.equals`).
fn group_eq(a: St, b: St, kinds: &[Kind]) -> bool {
    let ac: Vec<St> = a
        .obj()
        .children
        .iter()
        .map(|&c| a.at(c))
        .filter(|c| kinds.contains(&c.kind()))
        .collect();
    let bc: Vec<St> = b
        .obj()
        .children
        .iter()
        .map(|&c| b.at(c))
        .filter(|c| kinds.contains(&c.kind()))
        .collect();
    ac.len() == bc.len()
        && ac
            .iter()
            .all(|x| bc.iter().any(|y| y.name() == x.name() && equals(*x, *y)))
}

/// `compareChildren`.
pub fn compare_children(a: St, b: St) -> bool {
    use Kind::*;
    match a.kind() {
        Database => [Extension, EventTrigger, ForeignDataWrapper, Server, Cast]
            .iter()
            .all(|k| group_eq(a, b, &[*k])),
        Table | View => {
            let mut ok = [Index, Trigger, Rule, Policy]
                .iter()
                .all(|k| group_eq(a, b, &[*k]));
            if a.kind() == Table {
                ok = ok && group_eq(a, b, &[Constraint]);
            }
            ok
        }
        Schema => {
            group_eq(a, b, &[Function, Procedure, Aggregate])
                && [
                    Sequence,
                    View,
                    Table,
                    Type,
                    Domain,
                    Collation,
                    FtsParser,
                    FtsTemplate,
                    FtsDictionary,
                    FtsConfiguration,
                    Operator,
                    Statistics,
                ]
                .iter()
                .all(|k| group_eq(a, b, &[*k]))
        }
        _ => true,
    }
}

/// Java `equals` of two statements.
pub fn equals(a: St, b: St) -> bool {
    compare(a, b) && parent_names_eq(a, b) && compare_children(a, b)
}

/// Hash equality over the parts the original's `hashCode` covers: the statement, its
/// columns (with their not-null constraints and identity sequences) and hashed children.
fn hash_deep_eq(a: St, b: St) -> bool {
    if !hash_eq(a, b) {
        return false;
    }
    let ac: Vec<St> = a.columns().collect();
    let bc: Vec<St> = b.columns().collect();
    for (x, y) in ac.iter().zip(&bc) {
        if !hash_deep_eq(*x, *y) {
            return false;
        }
        if let (Some(p), Some(q)) = (not_null_of(*x), not_null_of(*y))
            && !hash_eq(p, q)
        {
            return false;
        }
    }
    if a.kind() == Kind::Database {
        return true;
    }
    for c in a.children() {
        if let Some(d) = b.child(c.name(), c.kind())
            && !hash_deep_eq(c, d)
        {
            return false;
        }
    }
    if let (Body::Domain(x), Body::Domain(y)) = (a.body(), b.body()) {
        for (&p, &q) in x.constraints.iter().zip(&y.constraints) {
            if !hash_eq(a.at(p), b.at(q)) {
                return false;
            }
        }
    }
    true
}

/// `Comparison.compare`: same hash and `equals`.
pub fn same(settings: &crate::Settings, a: St, b: St) -> bool {
    if hash_deep_eq(a, b) && equals(a, b) {
        return true;
    }
    if a.kind() == Kind::Table && settings.ignore_column_order {
        return table::compare(a, b, false) && compare_children(a, b);
    }
    false
}

/// The not-null constraint a column holds, if any.
pub fn not_null_of(col: St) -> Option<St> {
    match col.body() {
        Body::Column(c) => c.not_null.map(|id| col.at(id)),
        _ => None,
    }
}

/// Display name of a function / operator inside `St::qualified_name`.
pub fn signature_name(st: St) -> String {
    st.name().to_owned()
}

/// Copies an object (and its children) between arenas: `deepCopy`. Used by the loader.
pub fn _unused(_: &Db, _: Id) {}

// ---------------------------------------------------------------- small utils

/// `LinkedHashMap.put`: replaces in place, appends when new.
pub fn map_put(map: &mut Vec<(String, String)>, k: String, v: String) {
    if let Some(e) = map.iter_mut().find(|(key, _)| *key == k) {
        e.1 = v;
    } else {
        map.push((k, v));
    }
}

pub fn map_get<'a>(map: &'a [(String, String)], k: &str) -> Option<&'a str> {
    map.iter()
        .find(|(key, _)| key == k)
        .map(|(_, v)| v.as_str())
}

/// `Map.equals` (order-insensitive).
pub fn map_eq(a: &[(String, String)], b: &[(String, String)]) -> bool {
    a.len() == b.len() && a.iter().all(|(k, v)| map_get(b, k) == Some(v.as_str()))
}

/// `StatementUtils.appendCols`.
pub fn append_cols(sb: &mut String, cols: &[String]) {
    sb.push('(');
    sb.push_str(&cols.iter().map(|c| quote(c)).collect::<Vec<_>>().join(", "));
    sb.push(')');
}

/// `StatementUtils.appendOptions`.
pub fn append_options(sb: &mut String, opts: &[(String, String)], delim: &str) {
    let parts: Vec<String> = opts
        .iter()
        .map(|(k, v)| {
            if v.is_empty() {
                k.clone()
            } else {
                format!("{k}{delim}{v}")
            }
        })
        .collect();
    sb.push_str(&parts.join(", "));
}

/// `ISimpleOptionContainer.compareOptions`.
pub fn compare_options(
    old: St,
    new: St,
    oo: &[(String, String)],
    no: &[(String, String)],
    script: &mut Script,
) {
    let mut set = String::new();
    let mut reset = String::new();
    for (k, v) in oo {
        match map_get(no, k) {
            Some(nv) => {
                if v != nv {
                    set.push_str(k);
                    if !nv.is_empty() {
                        set.push('=');
                        set.push_str(nv);
                    }
                    set.push_str(", ");
                }
            }
            None => {
                reset.push_str(k);
                reset.push_str(", ");
            }
        }
    }
    for (k, v) in no {
        if map_get(oo, k).is_none() {
            set.push_str(k);
            if !v.is_empty() {
                set.push('=');
                set.push_str(v);
            }
            set.push_str(", ");
        }
    }
    let kind = old.kind();
    let tn = if kind == Kind::View {
        type_name(new)
    } else {
        kind.name()
    };
    for (opt, action) in [(set, " SET ("), (reset, " RESET (")] {
        if opt.is_empty() {
            continue;
        }
        let opt = &opt[..opt.len() - 2];
        let mut sql = String::from("ALTER ");
        if kind == Kind::Column {
            let t = old.up();
            sql.push_str(&format!(
                "TABLE ONLY {}.{} ALTER ",
                t.up().quoted_name(),
                t.quoted_name()
            ));
        }
        sql.push_str(tn);
        sql.push(' ');
        if kind != Kind::Column {
            let mut p = old.up();
            if kind == Kind::Index {
                p = p.up();
            }
            sql.push_str(&p.quoted_name());
            sql.push('.');
        }
        sql.push_str(&old.quoted_name());
        sql.push_str(action);
        sql.push_str(opt);
        sql.push(')');
        script.add_statement(sql);
    }
}
