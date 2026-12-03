//! `PgAbstractType` (composite, enum, range, base, shell) and `PgDomain`.

use super::{Body, State, constraint, object_state};
use crate::model::{Id, St};
use crate::script::Script;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Range {
    pub subtype: Option<String>,
    pub subtype_opclass: Option<String>,
    pub collation: Option<String>,
    pub canonical: Option<String>,
    pub subtype_diff: Option<String>,
    pub multirange: Option<String>,
}

/// `PgBaseType` options, in output order; `passed_by_value` is a flag.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Base {
    pub input: String,
    pub output: String,
    /// (keyword, value) pairs after OUTPUT, in `appendDef` order.
    pub options: Vec<(&'static str, String)>,
    pub passed_by_value: bool,
}

pub const BASE_OPTIONS_BEFORE: [&str; 7] = [
    "RECEIVE",
    "SEND",
    "TYPMOD_IN",
    "TYPMOD_OUT",
    "ANALYZE",
    "SUBSCRIPT",
    "INTERNALLENGTH",
];
pub const BASE_OPTIONS_AFTER: [&str; 9] = [
    "ALIGNMENT",
    "STORAGE",
    "LIKE",
    "CATEGORY",
    "PREFERRED",
    "DEFAULT",
    "ELEMENT",
    "DELIMITER",
    "COLLATABLE",
];

#[derive(Debug, Clone, PartialEq)]
pub enum TypeBody {
    /// Attributes are `Column` objects held in the type's `columns`.
    Composite,
    Enum(Vec<String>),
    Range(Range),
    Base(Base),
    Shell,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Domain {
    pub data_type: String,
    pub collation: Option<String>,
    pub default_value: Option<String>,
    pub not_null: bool,
    /// Check constraints (parent: the domain, not children of it).
    pub constraints: Vec<Id>,
}

fn ty(st: St<'_>) -> &TypeBody {
    match st.body() {
        Body::Type(t) => t,
        _ => panic!("not a type: {st:?}"),
    }
}

fn dom(st: St<'_>) -> &Domain {
    match st.body() {
        Body::Domain(d) => d,
        _ => panic!("not a domain: {st:?}"),
    }
}

fn opt(sb: &mut String, name: &str, value: Option<&str>) {
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        sb.push_str(&format!(",\n\t{name} = {v}"));
    }
}

fn base_opt<'a>(b: &'a Base, key: &str) -> Option<&'a str> {
    b.options
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.as_str())
}

fn definition(st: St, sb: &mut String) {
    match ty(st) {
        TypeBody::Composite => {
            sb.push_str(" AS (");
            let attrs: Vec<String> = st
                .columns()
                .map(|a| {
                    let c = super::column::col(a);
                    let mut s = format!(
                        "\n\t{} {}",
                        crate::model::quote(a.name()),
                        c.type_.as_deref().unwrap_or("")
                    );
                    if let Some(cl) = &c.collation {
                        s.push_str(" COLLATE ");
                        s.push_str(cl);
                    }
                    s
                })
                .collect();
            sb.push_str(&attrs.join(","));
            sb.push_str("\n)");
        }
        TypeBody::Enum(values) => {
            sb.push_str(" AS ENUM (");
            sb.push_str(
                &values
                    .iter()
                    .map(|v| format!("\n\t{v}"))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            sb.push_str("\n)");
        }
        TypeBody::Range(r) => {
            sb.push_str(" AS RANGE (\n\tsubtype = ");
            sb.push_str(r.subtype.as_deref().unwrap_or("null"));
            opt(sb, "subtype_opclass", r.subtype_opclass.as_deref());
            opt(sb, "collation", r.collation.as_deref());
            opt(sb, "canonical", r.canonical.as_deref());
            opt(sb, "subtype_diff", r.subtype_diff.as_deref());
            opt(sb, "multirange_type_name", r.multirange.as_deref());
            sb.push_str("\n)");
        }
        TypeBody::Base(b) => {
            sb.push_str(&format!(
                " (\n\tINPUT = {},\n\tOUTPUT = {}",
                b.input, b.output
            ));
            for k in BASE_OPTIONS_BEFORE {
                opt(sb, k, base_opt(b, k));
            }
            if b.passed_by_value {
                sb.push_str(",\n\tPASSEDBYVALUE");
            }
            for k in BASE_OPTIONS_AFTER {
                opt(sb, k, base_opt(b, k));
            }
            sb.push_str("\n)");
        }
        TypeBody::Shell => {}
    }
}

pub fn creation_sql(st: St, script: &mut Script) {
    if let Body::Domain(d) = st.body() {
        let mut sql = format!("CREATE DOMAIN {} AS {}", st.qualified_name(), d.data_type);
        if let Some(c) = d.collation.as_deref().filter(|c| !c.is_empty()) {
            sql.push_str(" COLLATE ");
            sql.push_str(c);
        }
        if d.not_null {
            sql.push_str(" NOT NULL");
        }
        if let Some(v) = d.default_value.as_deref().filter(|v| !v.is_empty()) {
            sql.push_str(" DEFAULT ");
            sql.push_str(v);
        }
        let mut not_valid = Vec::new();
        for &c in &d.constraints {
            let cs = st.at(c);
            if constraint::con(cs).not_valid {
                not_valid.push(cs);
            } else {
                sql.push_str(&format!(
                    "\n\tCONSTRAINT {} {}",
                    cs.quoted_name(),
                    constraint::definition(cs)
                ));
            }
        }
        script.add_statement(sql);
        for cs in not_valid {
            constraint::creation_sql(cs, script);
        }
        super::owner_sql(st, script);
        super::append_privileges(st, script);
        super::append_comments(st, script);
        for &c in &d.constraints {
            super::append_comments(st.at(c), script);
        }
        return;
    }
    let mut sb = format!("CREATE TYPE {}", st.qualified_name());
    definition(st, &mut sb);
    script.add_statement(sb);
    super::owner_sql(st, script);
    super::append_privileges(st, script);
    super::append_comments(st, script);
    if matches!(ty(st), TypeBody::Composite) {
        for a in st.columns() {
            super::append_comments(a, script);
        }
    }
}

pub fn drop_sql(st: St, script: &mut Script, exists: bool) {
    super::default_drop_sql(st, script, exists);
}

fn attr_names(st: St<'_>) -> Vec<&str> {
    st.columns().map(|c| c.name()).collect()
}

/// `StatementUtils.isColumnsOrderChanged(new, old)`.
fn order_changed(new: &[&str], old: &[&str]) -> bool {
    let mut i: i64 = -1;
    for c in new {
        match old.iter().position(|o| o == c) {
            None => i = i64::MAX,
            Some(idx) if (idx as i64) < i => return true,
            Some(idx) => i = idx as i64,
        }
    }
    false
}

fn compare_unalterable(old: St, new: St) -> bool {
    match (ty(old), ty(new)) {
        (TypeBody::Composite, TypeBody::Composite) => {
            !order_changed(&attr_names(new), &attr_names(old))
        }
        (TypeBody::Enum(o), TypeBody::Enum(n)) => {
            let mut ni = n.iter();
            for oe in o {
                match ni.next() {
                    None => return false,
                    Some(x) if x == oe => {}
                    Some(_) => {
                        if !ni.by_ref().any(|x| x == oe) {
                            return false;
                        }
                    }
                }
            }
            true
        }
        (TypeBody::Range(a), TypeBody::Range(b)) => a == b,
        (TypeBody::Base(a), TypeBody::Base(b)) => a == b,
        (TypeBody::Shell, TypeBody::Shell) => true,
        _ => false,
    }
}

pub fn alter_sql(old: St, new: St, script: &mut Script) -> State {
    if matches!(old.body(), Body::Domain(_)) {
        return alter_domain(old, new, script);
    }
    let start = script.size();
    if std::mem::discriminant(ty(old)) != std::mem::discriminant(ty(new))
        || !compare_unalterable(old, new)
    {
        return State::Recreate;
    }
    let mut need_deps = false;
    match (ty(old), ty(new)) {
        (TypeBody::Composite, TypeBody::Composite) => {
            let mut sb = String::new();
            for a in new.columns() {
                let ac = super::column::col(a);
                match old.column(a.name()) {
                    None => alter_attr(&mut sb, "ADD", " ", a),
                    Some(o) => {
                        let oc = super::column::col(o);
                        if oc.type_ != ac.type_ || ac.collation != oc.collation {
                            alter_attr(&mut sb, "ALTER", " TYPE ", a);
                        }
                    }
                }
            }
            for a in old.columns() {
                if new.column(a.name()).is_none() {
                    alter_attr(&mut sb, "DROP", ",", a);
                }
            }
            if !sb.is_empty() {
                sb.pop();
                script.add_statement(format!("ALTER TYPE {}{sb}", old.qualified_name()));
                need_deps = true;
            }
        }
        (TypeBody::Enum(o), TypeBody::Enum(n)) => {
            for (i, v) in n.iter().enumerate() {
                if !o.contains(v) {
                    let mut sql = format!("ALTER TYPE {}\n\tADD VALUE {v}", old.qualified_name());
                    if i == 0 {
                        sql.push_str(&format!(
                            " BEFORE {}",
                            o.first().map(String::as_str).unwrap_or("")
                        ));
                    } else {
                        sql.push_str(&format!(" AFTER {}", n[i - 1]));
                    }
                    script.add_statement(sql);
                }
            }
        }
        _ => {}
    }
    super::append_alter_owner(old, new, script);
    super::alter_privileges(old, new, script);
    super::append_alter_comments(old, new, script);
    if matches!(ty(old), TypeBody::Composite) {
        for na in new.columns() {
            match old.column(na.name()) {
                Some(oa) => super::append_alter_comments(oa, na, script),
                None => super::append_comments(na, script),
            }
        }
    }
    object_state(need_deps, script, start)
}

fn alter_attr(sb: &mut String, action: &str, delim: &str, a: St) {
    sb.push_str(&format!(
        "\n\t{action} ATTRIBUTE {}{delim}",
        a.quoted_name()
    ));
    if action != "DROP" {
        let c = super::column::col(a);
        sb.push_str(c.type_.as_deref().unwrap_or(""));
        if let Some(cl) = &c.collation {
            sb.push_str(" COLLATE ");
            sb.push_str(cl);
        }
        sb.push(',');
    }
}

fn domain_constraint<'a>(st: St<'a>, name: &str) -> Option<St<'a>> {
    dom(st)
        .constraints
        .iter()
        .map(|&c| st.at(c))
        .find(|c| c.name() == name)
}

fn alter_domain(old: St, new: St, script: &mut Script) -> State {
    let start = script.size();
    let (o, n) = (dom(old), dom(new));
    if o.data_type != n.data_type || o.collation != n.collation {
        return State::Recreate;
    }
    if o.default_value != n.default_value {
        let mut sql = format!("ALTER DOMAIN {}", old.qualified_name());
        match &n.default_value {
            None => sql.push_str("\n\tDROP DEFAULT"),
            Some(d) => sql.push_str(&format!("\n\tSET DEFAULT {d}")),
        }
        script.add_statement(sql);
    }
    if o.not_null != n.not_null {
        script.add_statement(format!(
            "ALTER DOMAIN {}\n\t{} NOT NULL",
            old.qualified_name(),
            if n.not_null { "SET" } else { "DROP" }
        ));
    }
    super::append_alter_owner(old, new, script);
    super::alter_privileges(old, new, script);
    super::append_alter_comments(old, new, script);
    for &oc in &o.constraints {
        let ocs = old.at(oc);
        let exists = script.settings.generate_exists;
        match domain_constraint(new, ocs.name()) {
            None => constraint::drop_sql(ocs, script, exists),
            Some(ncs) => {
                if constraint::alter_sql(ocs, ncs, script) == State::Recreate {
                    constraint::drop_sql(ocs, script, exists);
                    constraint::creation_sql(ncs, script);
                }
            }
        }
    }
    for &nc in &n.constraints {
        let ncs = new.at(nc);
        if domain_constraint(old, ncs.name()).is_none() {
            constraint::creation_sql(ncs, script);
        }
    }
    object_state(false, script, start)
}

/// `PgDomain.compare` / type compare (local fields).
pub fn compare(a: St, b: St) -> bool {
    match (a.body(), b.body()) {
        (Body::Domain(x), Body::Domain(y)) => {
            x.data_type == y.data_type
                && x.collation == y.collation
                && x.default_value == y.default_value
                && x.not_null == y.not_null
                && x.constraints.len() == y.constraints.len()
                && x.constraints.iter().all(|&c| {
                    y.constraints
                        .iter()
                        .any(|&d| super::equals(a.at(c), b.at(d)))
                })
        }
        (Body::Type(x), Body::Type(y)) => {
            std::mem::discriminant(&**x) == std::mem::discriminant(&**y)
                && match (&**x, &**y) {
                    (TypeBody::Composite, TypeBody::Composite) => {
                        let ac: Vec<St> = a.columns().collect();
                        let bc: Vec<St> = b.columns().collect();
                        ac.len() == bc.len()
                            && ac.iter().zip(&bc).all(|(p, q)| super::equals(*p, *q))
                    }
                    (p, q) => p == q,
                }
        }
        _ => false,
    }
}

pub fn compare_domain(a: St, b: St) -> bool {
    compare(a, b)
}

/// `PgCompositeType.getAttr(name).setComment`.
pub fn set_attr_comment(db: &mut crate::model::Db, id: Id, attr: &str, comment: Option<String>) {
    if let Some(c) = db.st(id).column(attr).map(|c| c.id) {
        db.obj_mut(c).comment = comment;
    }
}
