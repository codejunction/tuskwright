//! Schema, extension and the smaller object types: triggers, rules, policies, operators,
//! collations, aggregates, casts, FDWs, servers, user mappings, event triggers, FTS objects,
//! statistics.

use super::{Body, State, object_state};
use crate::model::{Kind, St};
use crate::script::Script;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Extension {
    pub schema: Option<String>,
    pub relocatable: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Trigger {
    /// `BEFORE`, `AFTER` or `INSTEAD OF`.
    pub tg_type: String,
    /// `HashSet<String>`.
    pub update_columns: Vec<String>,
    pub function: String,
    pub ref_table: Option<String>,
    pub state: Option<String>,
    pub for_each_row: bool,
    pub on_delete: bool,
    pub on_insert: bool,
    pub on_update: bool,
    pub on_truncate: bool,
    pub constraint: bool,
    pub immediate: Option<bool>,
    pub when: Option<String>,
    pub old_table: Option<String>,
    pub new_table: Option<String>,
}

impl Trigger {
    fn unalterable(&self, o: &Trigger) -> bool {
        let cols_eq = self.update_columns.len() == o.update_columns.len()
            && self
                .update_columns
                .iter()
                .all(|c| o.update_columns.contains(c));
        self.tg_type == o.tg_type
            && self.for_each_row == o.for_each_row
            && self.function == o.function
            && self.on_delete == o.on_delete
            && self.on_insert == o.on_insert
            && self.on_truncate == o.on_truncate
            && self.on_update == o.on_update
            && self.when == o.when
            && cols_eq
            && self.constraint == o.constraint
            && self.immediate == o.immediate
            && self.ref_table == o.ref_table
            && self.new_table == o.new_table
            && self.old_table == o.old_table
    }
    pub fn same(&self, o: &Trigger) -> bool {
        self.unalterable(o) && self.state == o.state
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Rule {
    pub event: String,
    pub condition: Option<String>,
    pub instead: bool,
    pub commands: Vec<String>,
    pub state: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Policy {
    /// `LinkedHashSet<String>`.
    pub roles: Vec<String>,
    pub check: Option<String>,
    pub permissive: bool,
    pub event: Option<String>,
    pub using: Option<String>,
}

impl Policy {
    fn roles_eq(&self, o: &Policy) -> bool {
        self.roles.len() == o.roles.len() && self.roles.iter().all(|r| o.roles.contains(r))
    }
    pub fn same(&self, o: &Policy) -> bool {
        self.permissive == o.permissive
            && self.event == o.event
            && self.roles_eq(o)
            && self.using == o.using
            && self.check == o.check
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Operator {
    pub bare_name: String,
    pub procedure: Option<String>,
    pub left: Option<String>,
    pub right: Option<String>,
    pub commutator: Option<String>,
    pub negator: Option<String>,
    pub merges: bool,
    pub hashes: bool,
    pub restrict: Option<String>,
    pub join: Option<String>,
}

impl Operator {
    /// `getSignature`: `name(left, right)` with `NONE` for a missing side.
    pub fn signature(&self) -> String {
        format!(
            "{}({}, {})",
            self.bare_name,
            self.left.as_deref().unwrap_or("NONE"),
            self.right.as_deref().unwrap_or("NONE")
        )
    }
    fn common(&self, o: &Operator) -> bool {
        self.procedure == o.procedure && self.left == o.left && self.right == o.right
    }
    fn unalterable(&self, o: &Operator, v17: bool) -> bool {
        if !self.common(o) {
            return false;
        }
        if v17 {
            return (self.commutator == o.commutator || self.commutator.is_none())
                && (self.negator == o.negator || self.negator.is_none())
                && (self.merges == o.merges || o.merges)
                && (self.hashes == o.hashes || o.hashes);
        }
        self.commutator == o.commutator
            && self.negator == o.negator
            && self.merges == o.merges
            && self.hashes == o.hashes
    }
    pub fn same(&self, o: &Operator) -> bool {
        self.unalterable(o, false) && self.restrict == o.restrict && self.join == o.join
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Collation {
    pub lc_collate: Option<String>,
    pub lc_ctype: Option<String>,
    pub provider: Option<String>,
    pub deterministic: bool,
    pub rules: Option<String>,
}

/// `PgAggregate` fields (the shared function fields live in `Function`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Aggregate {
    pub direct_count: usize,
    /// NORMAL, ORDERED, HYPOTHETICAL.
    pub kind: String,
    pub s_func: String,
    pub s_type: String,
    pub s_space: i32,
    pub final_func: Option<String>,
    pub final_func_extra: bool,
    pub final_func_modify: Option<String>,
    pub combine_func: Option<String>,
    pub serial_func: Option<String>,
    pub deserial_func: Option<String>,
    pub init_cond: Option<String>,
    pub ms_func: Option<String>,
    pub minv_func: Option<String>,
    pub ms_type: Option<String>,
    pub ms_space: i32,
    pub mfinal_func: Option<String>,
    pub mfinal_func_extra: bool,
    pub mfinal_func_modify: Option<String>,
    pub minit_cond: Option<String>,
    pub sort_op: Option<String>,
    /// The FINALFUNC as a reference, to take the aggregate's result type from.
    pub final_ref: Option<crate::model::ObjRef>,
}

impl Aggregate {
    /// `compareUnalterable` without `final_ref` (not part of the original's state).
    pub fn same(&self, o: &Aggregate) -> bool {
        let mut a = self.clone();
        let mut b = o.clone();
        a.final_ref = None;
        b.final_ref = None;
        a == b
    }
}

/// The smaller object types.
#[derive(Debug, Clone, PartialEq)]
pub enum SimpleBody {
    Cast {
        function: Option<String>,
        method: String,
        context: String,
        source: String,
        target: String,
    },
    EventTrigger {
        tags: Vec<String>,
        executable: String,
        event: String,
        mode: Option<String>,
    },
    Fdw {
        handler: Option<String>,
        validator: Option<String>,
        connection: Option<String>,
        options: Vec<(String, String)>,
    },
    Server {
        stype: Option<String>,
        version: Option<String>,
        fdw: String,
        options: Vec<(String, String)>,
    },
    UserMapping {
        user: String,
        server: String,
        options: Vec<(String, String)>,
    },
    FtsParser {
        start: String,
        gettoken: String,
        end: String,
        headline: Option<String>,
        lextypes: String,
    },
    FtsTemplate {
        init: Option<String>,
        lexize: String,
    },
    FtsDictionary {
        template: String,
        options: Vec<(String, String)>,
    },
    /// `dictionaries` is a `HashMap`.
    FtsConfiguration {
        parser: String,
        dictionaries: Vec<(String, String)>,
    },
    Statistics {
        kinds: Vec<String>,
        exprs: Vec<String>,
        statistics: i32,
        schema: Option<String>,
        table: String,
    },
}

/// `Map.equals` / `setLikeEquals` helpers for the simple bodies.
pub fn simple_same(a: &SimpleBody, b: &SimpleBody) -> bool {
    use SimpleBody::*;
    match (a, b) {
        (
            Fdw {
                handler: h1,
                validator: v1,
                connection: c1,
                options: o1,
            },
            Fdw {
                handler: h2,
                validator: v2,
                connection: c2,
                options: o2,
            },
        ) => h1 == h2 && v1 == v2 && c1 == c2 && super::map_eq(o1, o2),
        (
            Server {
                stype: t1,
                version: v1,
                fdw: f1,
                options: o1,
            },
            Server {
                stype: t2,
                version: v2,
                fdw: f2,
                options: o2,
            },
        ) => t1 == t2 && v1 == v2 && f1 == f2 && super::map_eq(o1, o2),
        (
            UserMapping {
                user: u1,
                server: s1,
                options: o1,
            },
            UserMapping {
                user: u2,
                server: s2,
                options: o2,
            },
        ) => u1 == u2 && s1 == s2 && super::map_eq(o1, o2),
        (
            FtsDictionary {
                template: t1,
                options: o1,
            },
            FtsDictionary {
                template: t2,
                options: o2,
            },
        ) => t1 == t2 && super::map_eq(o1, o2),
        (
            FtsConfiguration {
                parser: p1,
                dictionaries: d1,
            },
            FtsConfiguration {
                parser: p2,
                dictionaries: d2,
            },
        ) => p1 == p2 && super::map_eq(d1, d2),
        (
            Statistics {
                kinds: k1,
                exprs: e1,
                statistics: s1,
                schema: c1,
                table: t1,
            },
            Statistics {
                kinds: k2,
                exprs: e2,
                statistics: s2,
                schema: c2,
                table: t2,
            },
        ) => {
            k1 == k2
                && e1.len() == e2.len()
                && e1.iter().all(|e| e2.contains(e))
                && s1 == s2
                && c1 == c2
                && t1 == t2
        }
        (
            Cast {
                function: f1,
                method: m1,
                context: c1,
                ..
            },
            Cast {
                function: f2,
                method: m2,
                context: c2,
                ..
            },
        ) => f1 == f2 && m1 == m2 && c1 == c2,
        (x, y) => x == y,
    }
}

pub fn not_ported(st: St, script: &mut Script, what: &str) {
    script.add_statement(format!(
        "-- TUSKWRIGHT: {what} of {} {} is not ported",
        st.kind().name(),
        st.name()
    ));
}

pub fn creation_sql(st: St, script: &mut Script) {
    match (st.kind(), st.body()) {
        (Kind::Schema, _) => {
            let mut sb = String::from("CREATE SCHEMA ");
            sb.push_str(super::if_not_exists(script));
            sb.push_str(&st.qualified_name());
            script.add_statement(sb);
            super::owner_sql(st, script);
            super::append_privileges(st, script);
            super::append_comments(st, script);
        }
        (_, Body::Extension(e)) => {
            let mut sb = String::from("CREATE EXTENSION ");
            sb.push_str(super::if_not_exists(script));
            sb.push_str(&st.qualified_name());
            if let Some(s) = e.schema.as_deref().filter(|s| !s.is_empty()) {
                sb.push_str(" SCHEMA ");
                sb.push_str(s);
            }
            script.add_statement(sb);
            super::append_comments(st, script);
        }
        (_, Body::Trigger(t)) => {
            let mut sb = String::from("CREATE");
            if t.constraint {
                sb.push_str(" CONSTRAINT");
            }
            sb.push_str(" TRIGGER ");
            sb.push_str(&st.quoted_name());
            sb.push_str("\n\t");
            sb.push_str(&t.tg_type);
            let mut events = Vec::new();
            if t.on_insert {
                events.push("INSERT".to_owned());
            }
            if t.on_update {
                let mut u = "UPDATE".to_owned();
                if !t.update_columns.is_empty() {
                    let cols: Vec<(String, ())> =
                        t.update_columns.iter().map(|c| (c.clone(), ())).collect();
                    let ordered: Vec<String> = crate::java::hash_order(&cols)
                        .into_iter()
                        .map(|(k, _)| crate::model::quote(k))
                        .collect();
                    u.push_str(" OF ");
                    u.push_str(&ordered.join(", "));
                }
                events.push(u);
            }
            if t.on_delete {
                events.push("DELETE".to_owned());
            }
            if t.on_truncate {
                events.push("TRUNCATE".to_owned());
            }
            for (i, e) in events.iter().enumerate() {
                sb.push_str(if i == 0 { " " } else { " OR " });
                sb.push_str(e);
            }
            sb.push_str(" ON ");
            sb.push_str(&st.up().qualified_name());
            if t.constraint {
                if let Some(r) = &t.ref_table {
                    sb.push_str("\n\tFROM ");
                    sb.push_str(r);
                }
                match t.immediate {
                    Some(i) => {
                        sb.push_str("\n\tDEFERRABLE INITIALLY ");
                        sb.push_str(if i { "IMMEDIATE" } else { "DEFERRED" });
                    }
                    None => sb.push_str("\n\tNOT DEFERRABLE INITIALLY IMMEDIATE"),
                }
            }
            if t.old_table.is_some() || t.new_table.is_some() {
                sb.push_str("\n\tREFERENCING ");
                if let Some(n) = &t.new_table {
                    sb.push_str(&format!("NEW TABLE AS {n} "));
                }
                if let Some(o) = &t.old_table {
                    sb.push_str(&format!("OLD TABLE AS {o} "));
                }
            }
            sb.push_str("\n\tFOR EACH ");
            sb.push_str(if t.for_each_row { "ROW" } else { "STATEMENT" });
            if let Some(w) = &t.when {
                sb.push_str(&format!("\n\tWHEN ({w})"));
            }
            sb.push_str("\n\tEXECUTE PROCEDURE ");
            sb.push_str(&t.function);
            script.add_statement(sb);
            if let Some(s) = &t.state {
                script.add_statement(format!(
                    "ALTER TABLE {} {s} TRIGGER {}",
                    st.up().qualified_name(),
                    st.quoted_name()
                ));
            }
            super::append_comments(st, script);
        }
        (_, Body::Rule(r)) => {
            let mut sb = format!(
                "CREATE RULE {} AS\n    ON {} TO {}",
                st.quoted_name(),
                r.event,
                st.up().qualified_name()
            );
            if let Some(c) = r.condition.as_deref().filter(|c| !c.is_empty()) {
                sb.push_str("\n  WHERE ");
                sb.push_str(c);
            }
            sb.push_str(" DO ");
            if r.instead {
                sb.push_str("INSTEAD ");
            }
            match r.commands.len() {
                0 => sb.push_str("NOTHING"),
                1 => {
                    sb.push(' ');
                    sb.push_str(&r.commands[0]);
                }
                _ => {
                    sb.push('(');
                    for c in &r.commands {
                        sb.push(' ');
                        sb.push_str(c);
                        sb.push_str(";\n");
                    }
                    sb.push(')');
                }
            }
            script.add_statement(sb);
            if let Some(s) = &r.state {
                script.add_statement(format!(
                    "ALTER TABLE {} {s} RULE {}",
                    st.up().qualified_name(),
                    st.quoted_name()
                ));
            }
            super::append_comments(st, script);
        }
        (_, Body::Policy(p)) => {
            let mut sb = format!("CREATE POLICY {}", super::full_name(st));
            if !p.permissive {
                sb.push_str("\n  AS RESTRICTIVE");
            }
            if let Some(e) = &p.event {
                sb.push_str("\n  FOR ");
                sb.push_str(e);
            }
            if !p.roles.is_empty() {
                sb.push_str("\n  TO ");
                sb.push_str(&p.roles.join(", "));
            }
            if let Some(u) = p.using.as_deref().filter(|u| !u.is_empty()) {
                sb.push_str("\n  USING ");
                sb.push_str(u);
            }
            if let Some(c) = p.check.as_deref().filter(|c| !c.is_empty()) {
                sb.push_str("\n  WITH CHECK ");
                sb.push_str(c);
            }
            script.add_statement(sb);
            super::append_comments(st, script);
        }
        (_, Body::Collation(c)) => {
            let mut sb = format!(
                "CREATE COLLATION {}{} (",
                super::if_not_exists(script),
                st.qualified_name()
            );
            let lc = |v: &Option<String>| v.clone().unwrap_or_else(|| "null".into());
            if c.lc_collate == c.lc_ctype {
                sb.push_str(&format!("LOCALE = {}", lc(&c.lc_collate)));
            } else {
                sb.push_str(&format!(
                    "LC_COLLATE = {}, LC_CTYPE = {}",
                    lc(&c.lc_collate),
                    lc(&c.lc_ctype)
                ));
            }
            if let Some(p) = &c.provider {
                sb.push_str(&format!(", PROVIDER = {p}"));
            }
            if !c.deterministic {
                sb.push_str(", DETERMINISTIC = FALSE");
            }
            if let Some(r) = &c.rules {
                sb.push_str(&format!(", RULES = {r}"));
            }
            sb.push(')');
            script.add_statement(sb);
            super::owner_sql(st, script);
            super::append_comments(st, script);
        }
        (_, Body::Operator(o)) => {
            let mut sb = format!(
                "CREATE OPERATOR {}.{} (\n\tPROCEDURE = {}",
                crate::model::quote(st.schema_name()),
                o.bare_name,
                o.procedure.as_deref().unwrap_or("null")
            );
            for (k, v) in [
                ("LEFTARG", &o.left),
                ("RIGHTARG", &o.right),
                ("COMMUTATOR", &o.commutator),
                ("NEGATOR", &o.negator),
            ] {
                if let Some(v) = v {
                    sb.push_str(&format!(",\n\t{k} = {v}"));
                }
            }
            if o.merges {
                sb.push_str(",\n\tMERGES");
            }
            if o.hashes {
                sb.push_str(",\n\tHASHES");
            }
            for (k, v) in [("RESTRICT", &o.restrict), ("JOIN", &o.join)] {
                if let Some(v) = v {
                    sb.push_str(&format!(",\n\t{k} = {v}"));
                }
            }
            sb.push_str("\n)");
            script.add_statement(sb);
            super::owner_sql(st, script);
            super::append_privileges(st, script);
            super::append_comments(st, script);
        }
        (_, Body::Simple(b)) => simple_creation(st, b, script),
        _ => not_ported(st, script, "creation"),
    }
}

fn foreign_opts(opts: &[(String, String)], sb: &mut String) {
    if !opts.is_empty() {
        sb.push(' ');
    }
    super::table::foreign_options(opts, sb);
}

fn simple_creation(st: St, b: &SimpleBody, script: &mut Script) {
    use SimpleBody::*;
    let qn = st.qualified_name();
    match b {
        Cast {
            function,
            method,
            context,
            ..
        } => {
            let mut sb = format!("CREATE CAST {qn}");
            match method.as_str() {
                "FUNCTION" => sb.push_str(&format!(
                    " WITH FUNCTION {}",
                    function.as_deref().unwrap_or("")
                )),
                "INOUT" => sb.push_str(" WITH INOUT"),
                _ => sb.push_str(" WITHOUT FUNCTION"),
            }
            match context.as_str() {
                "IMPLICIT" => sb.push_str(" AS IMPLICIT"),
                "ASSIGNMENT" => sb.push_str(" AS ASSIGNMENT"),
                _ => {}
            }
            script.add_statement(sb);
            super::append_comments(st, script);
        }
        EventTrigger {
            tags,
            executable,
            event,
            mode,
        } => {
            let mut sb = format!(
                "CREATE EVENT TRIGGER {qn}
	ON {event}"
            );
            if !tags.is_empty() {
                sb.push_str(&format!(
                    "
	WHEN TAG IN ({})",
                    tags.join(", ")
                ));
            }
            sb.push_str(&format!(
                "
	EXECUTE PROCEDURE {executable}"
            ));
            script.add_statement(sb);
            if let Some(m) = mode {
                script.add_statement(format!("ALTER EVENT TRIGGER {qn} {m}"));
            }
            super::owner_sql(st, script);
            super::append_comments(st, script);
        }
        Fdw {
            handler,
            validator,
            connection,
            options,
        } => {
            let mut sb = format!("CREATE FOREIGN DATA WRAPPER {}", st.quoted_name());
            if let Some(h) = handler {
                sb.push_str(&format!(" HANDLER {h}"));
            }
            if let Some(v) = validator {
                sb.push_str(&format!(" VALIDATOR {v}"));
            }
            if let Some(c) = connection {
                sb.push_str(&format!(" CONNECTION {c}"));
            }
            foreign_opts(options, &mut sb);
            script.add_statement(sb);
            super::owner_sql(st, script);
            super::append_privileges(st, script);
            super::append_comments(st, script);
        }
        Server {
            stype,
            version,
            fdw,
            options,
        } => {
            let mut sb = format!(
                "CREATE SERVER {}{}",
                super::if_not_exists(script),
                st.quoted_name()
            );
            if let Some(t) = stype {
                sb.push_str(&format!(" TYPE {t}"));
            }
            if let Some(v) = version {
                sb.push_str(&format!(" VERSION {v}"));
            }
            sb.push_str(&format!(
                " FOREIGN DATA WRAPPER {}",
                crate::model::quote(fdw)
            ));
            foreign_opts(options, &mut sb);
            script.add_statement(sb);
            super::owner_sql(st, script);
            super::append_privileges(st, script);
            super::append_comments(st, script);
        }
        UserMapping { options, .. } => {
            let mut sb = format!(
                "CREATE USER MAPPING {}FOR {qn}",
                super::if_not_exists(script)
            );
            foreign_opts(options, &mut sb);
            script.add_statement(sb);
        }
        FtsParser {
            start,
            gettoken,
            end,
            headline,
            lextypes,
        } => {
            let mut sb = format!(
                "CREATE TEXT SEARCH PARSER {qn} (
	START = {start},
	GETTOKEN = {gettoken},
	END = {end},
	"
            );
            if let Some(h) = headline {
                sb.push_str(&format!(
                    "HEADLINE = {h},
	"
                ));
            }
            sb.push_str(&format!("LEXTYPES = {lextypes} )"));
            script.add_statement(sb);
            super::append_comments(st, script);
        }
        FtsTemplate { init, lexize } => {
            let mut sb = format!(
                "CREATE TEXT SEARCH TEMPLATE {qn} (
	"
            );
            if let Some(i) = init {
                sb.push_str(&format!(
                    "INIT = {i},
	"
                ));
            }
            sb.push_str(&format!("LEXIZE = {lexize} )"));
            script.add_statement(sb);
            super::append_comments(st, script);
        }
        FtsDictionary { template, options } => {
            let mut sb = format!(
                "CREATE TEXT SEARCH DICTIONARY {qn} (
	TEMPLATE = {template}"
            );
            for (k, v) in options {
                sb.push_str(&format!(
                    ",
	{k} = {v}"
                ));
            }
            sb.push_str(" )");
            script.add_statement(sb);
            super::owner_sql(st, script);
            super::append_comments(st, script);
        }
        FtsConfiguration {
            parser,
            dictionaries,
        } => {
            script.add_statement(format!(
                "CREATE TEXT SEARCH CONFIGURATION {qn} (
	PARSER = {parser} )"
            ));
            for (frag, dicts) in crate::java::hash_order(dictionaries) {
                script.add_statement(format!(
                    "ALTER TEXT SEARCH CONFIGURATION {qn}
	ADD MAPPING FOR {frag}
	WITH {dicts}"
                ));
            }
            super::owner_sql(st, script);
            super::append_comments(st, script);
        }
        Statistics {
            kinds,
            exprs,
            statistics,
            schema,
            table,
        } => {
            let mut sb = format!("CREATE STATISTICS {}{qn}", super::if_not_exists(script));
            if !kinds.is_empty() {
                sb.push_str(&format!(" ({})", kinds.join(", ")));
            }
            sb.push_str(" ON ");
            sb.push_str(&exprs.join(", "));
            sb.push_str(" FROM ");
            if let Some(s) = schema {
                sb.push_str(&crate::model::quote(s));
                sb.push('.');
            }
            sb.push_str(&crate::model::quote(table));
            script.add_statement(sb);
            if *statistics >= 0 {
                script.add_statement(format!("ALTER STATISTICS {qn} SET STATISTICS {statistics}"));
            }
            super::owner_sql(st, script);
            super::append_comments(st, script);
        }
    }
}

pub fn drop_sql(st: St, script: &mut Script, exists: bool) {
    if let Body::Simple(b) = st.body()
        && let SimpleBody::UserMapping { .. } = **b
    {
        let ie = if exists { "IF EXISTS " } else { "" };
        script.add_statement(format!("DROP USER MAPPING {ie}FOR {}", st.qualified_name()));
        return;
    }
    super::default_drop_sql(st, script, exists);
}

pub fn alter_sql(old: St, new: St, script: &mut Script) -> State {
    let start = script.size();
    match (old.kind(), old.body(), new.body()) {
        (Kind::Schema, _, _) => {
            super::append_alter_owner(old, new, script);
            super::alter_privileges(old, new, script);
            super::append_alter_comments(old, new, script);
            object_state(false, script, start)
        }
        (_, Body::Extension(o), Body::Extension(n)) => {
            let mut deps = false;
            if n.schema != o.schema {
                if !o.relocatable {
                    return State::Recreate;
                }
                script.add_statement(format!(
                    "ALTER EXTENSION {} SET SCHEMA {}",
                    old.quoted_name(),
                    n.schema.as_deref().unwrap_or("null")
                ));
                deps = true;
            }
            super::append_alter_comments(old, new, script);
            object_state(deps, script, start)
        }
        (_, Body::Collation(o), Body::Collation(n)) => {
            if o != n {
                return State::Recreate;
            }
            super::append_alter_owner(old, new, script);
            super::append_alter_comments(old, new, script);
            object_state(false, script, start)
        }
        (_, Body::Operator(o), Body::Operator(n)) => {
            let v17 = script
                .settings
                .syntax_at_least(crate::settings::PgVersion::V17);
            if !o.unalterable(n, v17) {
                return State::Recreate;
            }
            let mut sql = String::new();
            if o.restrict != n.restrict {
                sql.push_str(&format!(
                    "RESTRICT = {}, ",
                    n.restrict.as_deref().unwrap_or("NONE")
                ));
            }
            if o.join != n.join {
                sql.push_str(&format!("JOIN = {}, ", n.join.as_deref().unwrap_or("NONE")));
            }
            if o.commutator != n.commutator {
                sql.push_str(&format!(
                    "COMMUTATOR = {}, ",
                    n.commutator.as_deref().unwrap_or("null")
                ));
            }
            if o.negator != n.negator {
                sql.push_str(&format!(
                    "NEGATOR = {}, ",
                    n.commutator.as_deref().unwrap_or("null")
                ));
            }
            if o.hashes != n.hashes {
                sql.push_str("HASHES, ");
            }
            if o.merges != n.merges {
                sql.push_str("MERGES, ");
            }
            if !sql.is_empty() {
                sql.truncate(sql.len() - 2);
                script.add_statement(format!(
                    "ALTER OPERATOR {}\n\tSET ({sql})",
                    old.qualified_name()
                ));
            }
            super::append_alter_owner(old, new, script);
            super::append_alter_comments(old, new, script);
            object_state(false, script, start)
        }
        (_, Body::Simple(o), Body::Simple(n)) => simple_alter(old, new, o, n, script, start),
        (_, Body::Trigger(o), Body::Trigger(n)) => {
            if !o.unalterable(n) {
                return State::Recreate;
            }
            if o.state != n.state {
                let s = n.state.clone().unwrap_or_else(|| "ENABLE".to_owned());
                script.add_statement(format!(
                    "ALTER TABLE {} {s} TRIGGER {}",
                    old.up().qualified_name(),
                    new.quoted_name()
                ));
            }
            super::append_alter_comments(old, new, script);
            object_state(false, script, start)
        }
        (_, Body::Rule(o), Body::Rule(n)) => {
            if o.event != n.event
                || o.condition != n.condition
                || o.instead != n.instead
                || o.commands != n.commands
            {
                return State::Recreate;
            }
            if o.state != n.state {
                let s = n.state.clone().unwrap_or_else(|| "ENABLE".to_owned());
                script.add_statement(format!(
                    "ALTER TABLE {} {s} RULE {}",
                    old.up().qualified_name(),
                    new.quoted_name()
                ));
            }
            super::append_alter_comments(old, new, script);
            object_state(false, script, start)
        }
        (_, Body::Policy(o), Body::Policy(n)) => {
            if (o.using.is_some() && n.using.is_none())
                || (o.check.is_some() && n.check.is_none())
                || o.event != n.event
                || o.permissive != n.permissive
            {
                return State::Recreate;
            }
            let roles_changed = !o.roles_eq(n);
            if roles_changed || o.using != n.using || o.check != n.check {
                let mut sb = format!("ALTER POLICY {}", super::full_name(old));
                if roles_changed {
                    sb.push_str("\n  TO ");
                    sb.push_str(&if n.roles.is_empty() {
                        "PUBLIC".to_owned()
                    } else {
                        n.roles.join(", ")
                    });
                }
                if o.using != n.using {
                    sb.push_str(&format!(
                        "\n  USING {}",
                        n.using.as_deref().unwrap_or("null")
                    ));
                }
                if o.check != n.check {
                    sb.push_str(&format!(
                        "\n  WITH CHECK {}",
                        n.check.as_deref().unwrap_or("null")
                    ));
                }
                script.add_statement(sb);
            }
            super::append_alter_comments(old, new, script);
            object_state(false, script, start)
        }
        _ => {
            not_ported(old, script, "alter");
            object_state(false, script, start)
        }
    }
}

fn simple_alter(
    old: St,
    new: St,
    o: &SimpleBody,
    n: &SimpleBody,
    script: &mut Script,
    start: usize,
) -> State {
    use SimpleBody::*;
    let qn = old.qualified_name();
    let mut deps = false;
    match (o, n) {
        (Cast { .. }, Cast { .. }) => {
            if !simple_same(o, n) {
                return State::Recreate;
            }
        }
        (
            EventTrigger {
                tags: t1,
                executable: x1,
                event: e1,
                mode: m1,
            },
            EventTrigger {
                tags: t2,
                executable: x2,
                event: e2,
                mode: m2,
            },
        ) => {
            if x1 != x2 || t1 != t2 || e1 != e2 {
                return State::Recreate;
            }
            if m1 != m2 {
                script.add_statement(format!(
                    "ALTER EVENT TRIGGER {qn} {}",
                    m2.as_deref().unwrap_or("null")
                ));
            }
            super::append_alter_owner(old, new, script);
        }
        (
            Fdw {
                handler: h1,
                validator: v1,
                connection: c1,
                options: o1,
            },
            Fdw {
                handler: h2,
                validator: v2,
                connection: c2,
                options: o2,
            },
        ) => {
            let head = format!("ALTER FOREIGN DATA WRAPPER {qn}");
            for (word, a, b) in [
                ("HANDLER", h1, h2),
                ("VALIDATOR", v1, v2),
                ("CONNECTION", c1, c2),
            ] {
                if a != b {
                    match b {
                        Some(v) => {
                            script.add_statement(format!("{head} {word} {v}"));
                            deps = true;
                        }
                        None => script.add_statement(format!("{head} NO {word}")),
                    }
                }
            }
            super::table::compare_foreign_options(&head, o1, o2, script);
            super::append_alter_owner(old, new, script);
            super::alter_privileges(old, new, script);
        }
        (
            Server {
                stype: t1,
                version: v1,
                fdw: f1,
                options: o1,
            },
            Server {
                stype: t2,
                version: v2,
                fdw: f2,
                options: o2,
            },
        ) => {
            if f1 != f2 || t1 != t2 {
                return State::Recreate;
            }
            let head = format!("ALTER SERVER {qn}");
            if v1 != v2 {
                script.add_statement(format!(
                    "{head} VERSION {}",
                    v2.as_deref().unwrap_or("null")
                ));
            }
            super::table::compare_foreign_options(&head, o1, o2, script);
            super::append_alter_owner(old, new, script);
            super::alter_privileges(old, new, script);
        }
        (
            UserMapping {
                user: u1,
                server: s1,
                options: o1,
            },
            UserMapping {
                user: u2,
                server: s2,
                options: o2,
            },
        ) => {
            if u1 != u2 || s1 != s2 {
                return State::Recreate;
            }
            super::table::compare_foreign_options(
                &format!("ALTER USER MAPPING FOR {qn}"),
                o1,
                o2,
                script,
            );
            return object_state(false, script, start);
        }
        (FtsParser { .. }, FtsParser { .. }) | (FtsTemplate { .. }, FtsTemplate { .. }) => {
            if o != n {
                return State::Recreate;
            }
        }
        (
            FtsDictionary {
                template: t1,
                options: o1,
            },
            FtsDictionary {
                template: t2,
                options: o2,
            },
        ) => {
            if t1 != t2 {
                return State::Recreate;
            }
            let mut set = String::new();
            let mut reset = String::new();
            for (k, v) in o1 {
                match super::map_get(o2, k) {
                    Some(nv) if nv != v => set.push_str(&format!("{k}={nv}, ")),
                    Some(_) => {}
                    None => reset.push_str(&format!("{k}, ")),
                }
            }
            for (k, v) in o2 {
                if super::map_get(o1, k).is_none() {
                    set.push_str(&format!("{k}={v}, "));
                }
            }
            if !set.is_empty() || !reset.is_empty() {
                let mut sb = format!(
                    "ALTER TEXT SEARCH DICTIONARY {qn}
	({set}{reset}"
                );
                sb.truncate(sb.len() - 2);
                sb.push(')');
                script.add_statement(sb);
            }
        }
        (
            FtsConfiguration {
                parser: p1,
                dictionaries: d1,
            },
            FtsConfiguration {
                parser: p2,
                dictionaries: d2,
            },
        ) => {
            if p1 != p2 {
                return State::Recreate;
            }
            let head = format!("ALTER TEXT SEARCH CONFIGURATION {qn}");
            for (frag, dict) in crate::java::hash_order(d1) {
                match super::map_get(d2, frag) {
                    None => script.add_statement(format!(
                        "{head}
	DROP MAPPING FOR {frag}"
                    )),
                    Some(nd) if nd != dict => {
                        script.add_statement(format!(
                            "{head}
	ALTER MAPPING FOR {frag}
	WITH {nd}"
                        ));
                    }
                    _ => {}
                }
            }
            for (frag, dict) in crate::java::hash_order(d2) {
                if super::map_get(d1, frag).is_none() {
                    script.add_statement(format!(
                        "{head}
	ADD MAPPING FOR {frag}
	WITH {dict}"
                    ));
                }
            }
            super::append_alter_owner(old, new, script);
        }
        (
            Statistics {
                kinds: k1,
                exprs: e1,
                statistics: s1,
                schema: c1,
                table: t1,
            },
            Statistics {
                kinds: k2,
                exprs: e2,
                statistics: s2,
                schema: c2,
                table: t2,
            },
        ) => {
            let same_exprs = e1.len() == e2.len() && e1.iter().all(|e| e2.contains(e));
            if k1 != k2 || !same_exprs || c1 != c2 || t1 != t2 {
                return State::Recreate;
            }
            if s1 != s2 {
                script.add_statement(format!(
                    "ALTER STATISTICS {} SET STATISTICS {s2}",
                    new.qualified_name()
                ));
            }
            super::append_alter_owner(old, new, script);
        }
        _ => return State::Recreate,
    }
    super::append_alter_comments(old, new, script);
    object_state(deps, script, start)
}

/// `PgAggregate.appendFullName`: `schema.name(args ORDER BY args)` or `(*)`.
pub fn aggregate_full_name(st: St) -> String {
    let Body::Function(f) = st.body() else {
        return st.qualified_name();
    };
    let a = f.aggregate.as_deref().cloned().unwrap_or_default();
    let mut sb = format!(
        "{}.{}(",
        crate::model::quote(st.schema_name()),
        crate::model::quote(&f.bare_name)
    );
    if f.args.is_empty() {
        sb.push('*');
    } else {
        let mut first = true;
        let mut i = a.direct_count as i64;
        for arg in &f.args {
            if i == 0 {
                if !first {
                    sb.push(' ');
                }
                sb.push_str("ORDER BY ");
            } else if !first {
                sb.push_str(", ");
            }
            super::function::declaration(arg, &mut sb, false, true);
            first = false;
            i -= 1;
        }
    }
    sb.push(')');
    sb
}

fn aggregate_full_sql(st: St, sb: &mut String) {
    let Body::Function(f) = st.body() else { return };
    let a = f.aggregate.as_deref().cloned().unwrap_or_default();
    sb.push_str("CREATE AGGREGATE ");
    sb.push_str(&aggregate_full_name(st));
    sb.push_str(&format!(
        " (\n\tSFUNC = {},\n\tSTYPE = {}",
        a.s_func, a.s_type
    ));
    if a.s_space != 0 {
        sb.push_str(&format!(",\n\tSSPACE = {}", a.s_space));
    }
    let opt = |sb: &mut String, k: &str, v: &Option<String>| {
        if let Some(v) = v {
            sb.push_str(&format!(",\n\t{k} = {v}"));
        }
    };
    opt(sb, "FINALFUNC", &a.final_func);
    if a.final_func_extra {
        sb.push_str(",\n\tFINALFUNC_EXTRA");
    }
    opt(sb, "FINALFUNC_MODIFY", &a.final_func_modify);
    opt(sb, "COMBINEFUNC", &a.combine_func);
    opt(sb, "SERIALFUNC", &a.serial_func);
    opt(sb, "DESERIALFUNC", &a.deserial_func);
    opt(sb, "INITCOND", &a.init_cond);
    opt(sb, "MSFUNC", &a.ms_func);
    opt(sb, "MINVFUNC", &a.minv_func);
    opt(sb, "MSTYPE", &a.ms_type);
    if a.ms_space != 0 {
        sb.push_str(&format!(",\n\tMSSPACE = {}", a.ms_space));
    }
    opt(sb, "MFINALFUNC", &a.mfinal_func);
    if a.mfinal_func_extra {
        sb.push_str(",\n\tMFINALFUNC_EXTRA");
    }
    opt(sb, "MFINALFUNC_MODIFY", &a.mfinal_func_modify);
    opt(sb, "MINITCOND", &a.minit_cond);
    opt(sb, "SORTOP", &a.sort_op);
    opt(sb, "PARALLEL", &f.parallel);
    if a.kind == "HYPOTHETICAL" {
        sb.push_str(",\n\tHYPOTHETICAL");
    }
    sb.push_str("\n)");
}

pub fn aggregate_creation_sql(st: St, script: &mut Script) {
    let mut sb = String::new();
    aggregate_full_sql(st, &mut sb);
    script.add_statement(sb);
    super::owner_sql(st, script);
    super::append_privileges(st, script);
    super::append_comments(st, script);
}

pub fn aggregate_alter_sql(old: St, new: St, script: &mut Script) -> State {
    let start = script.size();
    let (Body::Function(o), Body::Function(n)) = (old.body(), new.body()) else {
        return State::Recreate;
    };
    if !super::function::compare(o, n) {
        return State::Recreate;
    }
    super::append_alter_owner(old, new, script);
    super::alter_privileges(old, new, script);
    super::append_alter_comments(old, new, script);
    object_state(false, script, start)
}

/// `PgTrigger.setTriggerState` (ALTER TABLE ... ENABLE/DISABLE TRIGGER).
pub fn set_trigger_state(db: &mut crate::model::Db, id: crate::model::Id, mode: &str) {
    if let Body::Trigger(t) = &mut db.obj_mut(id).body {
        t.state = Some(mode.to_owned());
    }
}

/// `PgRule.setEnabledState`.
pub fn set_rule_state(db: &mut crate::model::Db, id: crate::model::Id, mode: &str) {
    if let Body::Rule(r) = &mut db.obj_mut(id).body {
        r.state = Some(mode.to_owned());
    }
}
