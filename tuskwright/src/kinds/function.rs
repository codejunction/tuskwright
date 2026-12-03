//! `PgAbstractFunction`, `PgFunction`, `PgProcedure` (aggregates live in `misc`).

use super::{Body, State, object_state};
use crate::model::{Kind, St, quote};
use crate::script::Script;

/// `Argument` with its `ArgMode`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arg {
    /// `IN`, `INOUT`, `OUT`, `VARIADIC`.
    pub mode: String,
    pub name: Option<String>,
    pub data_type: String,
    pub default: Option<String>,
}

/// `Argument.appendDeclaration`.
pub fn declaration(a: &Arg, sb: &mut String, with_default: bool, with_name: bool) {
    a.declaration(sb, with_default, with_name);
}

impl Arg {
    fn declaration(&self, sb: &mut String, with_default: bool, with_name: bool) {
        if with_name {
            if self.mode != "IN" {
                sb.push_str(&self.mode);
                sb.push(' ');
            }
            if let Some(n) = self.name.as_deref().filter(|n| !n.is_empty()) {
                sb.push_str(&quote(n));
                sb.push(' ');
            }
        }
        sb.push_str(&self.data_type);
        if with_default && let Some(d) = self.default.as_deref().filter(|d| !d.is_empty()) {
            sb.push_str(" = ");
            sb.push_str(d);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    pub bare_name: String,
    pub args: Vec<Arg>,
    pub transforms: Vec<String>,
    pub configurations: Vec<(String, String)>,
    pub returns_columns: Vec<(String, String)>,
    pub rows: f32,
    pub window: bool,
    pub strict: bool,
    pub leakproof: bool,
    pub security_definer: bool,
    pub cost: Option<String>,
    pub language: Option<String>,
    pub parallel: Option<String>,
    pub volatile: Option<String>,
    pub body: String,
    pub support: Option<String>,
    pub execute_on: Option<String>,
    pub in_statement_body: bool,
    pub returns: Option<String>,
    /// Aggregate-only data (`PgAggregate`).
    pub aggregate: Option<Box<super::misc::Aggregate>>,
}

impl Function {
    pub fn new(name: &str) -> Self {
        Self {
            bare_name: name.to_owned(),
            args: Vec::new(),
            transforms: Vec::new(),
            configurations: Vec::new(),
            returns_columns: Vec::new(),
            rows: 1000.0,
            window: false,
            strict: false,
            leakproof: false,
            security_definer: false,
            cost: None,
            language: None,
            parallel: None,
            volatile: None,
            body: String::new(),
            support: None,
            execute_on: None,
            in_statement_body: false,
            returns: None,
            aggregate: None,
        }
    }

    /// `getSignature()`: the function's name in its schema.
    pub fn signature(&self) -> String {
        let mut sb = String::new();
        signature(self, &mut sb, false, false);
        sb
    }

    /// `setLanguageCost`.
    pub fn set_language_cost(&mut self, language: Option<String>, cost: Option<f32>) {
        if let Some(c) = cost {
            // `"" + (cost % 1 == 0 ? cost.intValue() : cost)`: the ternary promotes to float
            let val = java_float_to_string(c);
            let internal = matches!(language.as_deref(), Some("internal" | "c"));
            if (internal && c != 1.0) || (!internal && c != 100.0) {
                self.cost = Some(val);
            }
        }
        self.language = language;
    }
}

/// `Float.toString` for ordinary magnitudes.
pub fn java_float_to_string(f: f32) -> String {
    if f.fract() == 0.0 && f.abs() < 1e7 {
        format!("{}.0", f as i64)
    } else {
        format!("{f}")
    }
}

/// Java's `(int) f` when whole, else `Float.toString` (ROWS).
pub fn java_float(f: f32) -> String {
    if f % 1.0 == 0.0 {
        format!("{}", f as i64)
    } else {
        let s = format!("{f}");
        if s.contains('.') { s } else { format!("{s}.0") }
    }
}

pub fn func(st: St<'_>) -> &Function {
    match st.body() {
        Body::Function(f) => f,
        _ => panic!("not a function: {st:?}"),
    }
}

/// `appendFunctionSignature`.
pub fn signature(f: &Function, sb: &mut String, with_defaults: bool, with_names: bool) {
    sb.push_str(&quote(&f.bare_name));
    sb.push('(');
    let mut comma = false;
    for a in &f.args {
        if !with_names && a.mode == "OUT" {
            continue;
        }
        if comma {
            sb.push_str(", ");
        }
        a.declaration(sb, with_defaults, with_names);
        comma = true;
    }
    sb.push(')');
}

pub fn full_sql(st: St, sb: &mut String) {
    let f = func(st);
    sb.push_str("CREATE OR REPLACE ");
    sb.push_str(st.kind().name());
    sb.push(' ');
    sb.push_str(&quote(st.schema_name()));
    sb.push('.');
    signature(f, sb, true, true);
    if let Some(r) = &f.returns {
        sb.push_str(" RETURNS ");
        sb.push_str(r);
    }
    sb.push_str("\n    ");
    if let Some(l) = &f.language {
        sb.push_str("LANGUAGE ");
        sb.push_str(&quote(l));
    }
    if !f.transforms.is_empty() {
        sb.push_str(" TRANSFORM ");
        sb.push_str(
            &f.transforms
                .iter()
                .map(|t| format!("FOR TYPE {t}"))
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    if f.window {
        sb.push_str(" WINDOW");
    }
    if let Some(v) = &f.volatile {
        sb.push(' ');
        sb.push_str(v);
    }
    if f.strict {
        sb.push_str(" STRICT");
    }
    if let Some(e) = &f.execute_on {
        sb.push_str(" EXECUTE ON ");
        sb.push_str(e);
    }
    if f.security_definer {
        sb.push_str(" SECURITY DEFINER");
    }
    if f.leakproof {
        sb.push_str(" LEAKPROOF");
    }
    if let Some(p) = &f.parallel {
        sb.push_str(" PARALLEL ");
        sb.push_str(p);
    }
    if let Some(c) = &f.cost {
        sb.push_str(" COST ");
        sb.push_str(c);
    }
    if f.rows != 1000.0 {
        sb.push_str(" ROWS ");
        sb.push_str(&java_float(f.rows));
    }
    if let Some(s) = &f.support {
        sb.push_str(" SUPPORT ");
        sb.push_str(s);
    }
    for (k, v) in &f.configurations {
        sb.push_str("\n    SET ");
        sb.push_str(k);
        sb.push(' ');
        if v == "FROM CURRENT" {
            sb.push_str(v);
        } else {
            sb.push_str("TO ");
            sb.push_str(v);
        }
    }
    sb.push_str("\n    ");
    if !f.in_statement_body {
        sb.push_str("AS ");
    }
    sb.push_str(&f.body);
}

pub fn creation_sql(st: St, script: &mut Script) {
    if st.kind() == Kind::Aggregate {
        super::misc::aggregate_creation_sql(st, script);
        return;
    }
    let mut sb = String::new();
    full_sql(st, &mut sb);
    script.add_statement(sb);
    super::owner_sql(st, script);
    super::append_privileges(st, script);
    super::append_comments(st, script);
}

fn compare_unalterable(a: &Function, b: &Function) -> bool {
    a.args == b.args
        && a.body == b.body
        && a.window == b.window
        && a.language == b.language
        && a.parallel == b.parallel
        && a.volatile == b.volatile
        && a.strict == b.strict
        && a.security_definer == b.security_definer
        && a.leakproof == b.leakproof
        && a.rows == b.rows
        && a.cost == b.cost
        && a.transforms == b.transforms
        && super::map_eq(&a.configurations, &b.configurations)
        && a.execute_on == b.execute_on
        && a.support == b.support
        && a.returns == b.returns
        && match (&a.aggregate, &b.aggregate) {
            (Some(x), Some(y)) => x.same(y),
            (None, None) => true,
            _ => false,
        }
}

pub fn compare(a: &Function, b: &Function) -> bool {
    compare_unalterable(a, b)
}

/// `needDrop`: the signature, a default or the result type changed.
pub fn need_drop(old: St, new: St) -> bool {
    let (o, n) = (func(old), func(new));
    if old.kind() == Kind::Function && o.returns != n.returns {
        return true;
    }
    let mut oi = o.args.iter();
    let mut ni = n.args.iter();
    loop {
        match (oi.next(), ni.next()) {
            (Some(a), Some(b)) => {
                if a.default
                    .as_ref()
                    .is_some_and(|d| Some(d) != b.default.as_ref())
                {
                    return true;
                }
                if a.name != b.name || a.data_type != b.data_type || a.mode != b.mode {
                    return true;
                }
            }
            (None, None) => return false,
            _ => return true,
        }
    }
}

pub fn alter_sql(old: St, new: St, script: &mut Script) -> State {
    if old.kind() == Kind::Aggregate {
        return super::misc::aggregate_alter_sql(old, new, script);
    }
    let start = script.size();
    let mut need_deps = false;
    if !compare_unalterable(func(old), func(new)) {
        if need_drop(old, new) {
            return State::Recreate;
        }
        // `!deps.equals(newFunction.deps)`: set equality
        let (od, nd) = (&old.obj().deps, &new.obj().deps);
        need_deps = od.len() != nd.len() || od.iter().any(|d| !nd.contains(d));
        let mut sb = String::new();
        full_sql(new, &mut sb);
        script.add_statement(sb);
    }
    super::append_alter_owner(old, new, script);
    super::alter_privileges(old, new, script);
    super::append_alter_comments(old, new, script);
    object_state(need_deps, script, start)
}
