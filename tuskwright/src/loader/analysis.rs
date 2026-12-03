//! Dependency analysis of expressions, queries and function bodies (`FullAnalyze` and the
//! `*AnalysisLauncher` classes, over `PgSelect` / `PgValueExpr`), on pg_query's parse trees.
//!
//! The original resolves every name with full type inference over a catalog of system
//! objects. This walk keeps the parts that reach the dependency graph: relations, their
//! columns, types in casts, `'name'::regclass` literals, functions in user schemas and the
//! primary keys behind `GROUP BY` columns, collected in the original's traversal order.

use crate::kinds::{Body, ConKind};
use crate::model::{Db, Id, Kind, ObjRef, St};
use crate::settings::Settings;
use pg_query::NodeEnum;
use pg_query::protobuf::{self as pb, Node};

#[derive(Debug, Clone, PartialEq)]
pub enum LaunchKind {
    /// A value expression (column default, generated column, argument default).
    Vex,
    Constraint,
    Domain,
    Statistics,
    /// A trigger's WHEN condition: NEW and OLD name its table.
    TriggerWhen,
    /// A rule's condition or command: NEW and OLD name its table.
    Rule,
    Index,
    View,
    /// `RETURN expr` / `BEGIN ATOMIC ... END` bodies.
    FunctionBody,
    /// A string body in this language (`sql`, `plpgsql`).
    FunctionDef(String),
}

#[derive(Debug, Clone)]
pub struct Launcher {
    pub stmt: Id,
    pub kind: LaunchKind,
    /// The source text the launcher analyzes (`getFullCtxText` of its context).
    pub text: String,
}

/// `FullAnalyze.fullAnalyze`: views first, then every other launcher in order.
pub fn run(db: &mut Db, launchers: &[Launcher], settings: &Settings) {
    // analyzeAggregate: an aggregate with a FINALFUNC returns what that function returns
    let aggs: Vec<(Id, crate::model::ObjRef)> = db
        .objs
        .iter()
        .enumerate()
        .filter_map(|(i, o)| match &o.body {
            Body::Function(f) => f.aggregate.as_ref()?.final_ref.clone().map(|r| (i, r)),
            _ => None,
        })
        .collect();
    for (id, r) in aggs {
        let returns = db.statement(&r).and_then(|f| match &db.objs[f].body {
            Body::Function(ff) => ff.returns.clone(),
            _ => None,
        });
        if let Body::Function(f) = &mut db.obj_mut(id).body
            && returns.is_some()
        {
            f.returns = returns;
        }
    }
    let views = launchers.iter().filter(|l| l.kind == LaunchKind::View);
    let rest = launchers.iter().filter(|l| l.kind != LaunchKind::View);
    for l in views.chain(rest) {
        if db.objs[l.stmt].parent.is_none() {
            continue;
        }
        let (deps, cols) = analyze(db, l, settings);
        let obj = db.obj_mut(l.stmt);
        for d in deps {
            obj.add_dep(d);
        }
        if let (Some(cols), Body::View(v)) = (cols, &mut obj.body) {
            v.analyzed_columns = if v.column_names.is_empty() {
                cols
            } else {
                v.column_names.clone()
            };
        }
    }
}

fn analyze(db: &Db, l: &Launcher, settings: &Settings) -> (Vec<ObjRef>, Option<Vec<String>>) {
    let mut view_cols = None;
    let st = db.st(l.stmt);
    let text = l.text.as_str();
    let mut an = An {
        db,
        deps: Vec::new(),
        no_functions: false,
        args: Vec::new(),
        recs: Vec::new(),
    };
    // the table an expression of a column, constraint or index belongs to
    let table_scope = |st: St| -> Scope {
        let mut sc = Scope::default();
        if let Some(t) = st.parent()
            && let Some(s) = t.parent()
        {
            sc.rels.push(Rel {
                alias: None,
                schema: Some(s.name().to_owned()),
                name: t.name().to_owned(),
                cols: None,
            });
        }
        sc
    };
    match &l.kind {
        LaunchKind::Vex => {
            let sc = if st.kind() == Kind::Column {
                table_scope(st)
            } else {
                Scope::default()
            };
            an.expr_text(text, &sc);
        }
        LaunchKind::Statistics => {
            let mut sc = Scope::default();
            if let Body::Simple(b) = st.body()
                && let crate::kinds::SimpleBody::Statistics { schema, table, .. } = &**b
            {
                sc.rels.push(Rel {
                    alias: None,
                    schema: schema.clone(),
                    name: table.clone(),
                    cols: None,
                });
            }
            an.expr_text(text, &sc);
        }
        LaunchKind::Constraint | LaunchKind::Index => {
            let sc = table_scope(st);
            an.expr_text(text, &sc);
        }
        LaunchKind::TriggerWhen | LaunchKind::Rule => {
            let mut sc = Scope::default();
            if let Some(t) = st.parent()
                && let Some(s) = t.parent()
            {
                for a in ["new", "old"] {
                    sc.rels.push(Rel {
                        alias: Some(a.to_owned()),
                        schema: Some(s.name().to_owned()),
                        name: t.name().to_owned(),
                        cols: None,
                    });
                }
            }
            if l.kind == LaunchKind::Rule
                && pg_query::parse(text, 0).is_ok_and(|p| !p.protobuf.stmts.is_empty())
                && !text.trim_start().to_uppercase().starts_with("SELECT")
                || text.trim_start().to_uppercase().starts_with("SELECT")
                    && l.kind == LaunchKind::Rule
            {
                if let Ok(p) = pg_query::parse(text, 0) {
                    for raw in &p.protobuf.stmts {
                        if let Some(n) = raw.stmt.as_ref() {
                            an.statement(n, &sc);
                        }
                    }
                }
            } else {
                an.expr_text(text, &sc);
            }
        }
        LaunchKind::Domain => an.expr_text(&text.replace("VALUE", "NULL"), &Scope::default()),
        LaunchKind::View => {
            if let Ok(p) = pg_query::parse(text, 0) {
                for raw in &p.protobuf.stmts {
                    match raw.stmt.as_ref().and_then(|n| n.node.as_ref()) {
                        Some(NodeEnum::SelectStmt(s)) => {
                            view_cols = Some(an.select(s, &Scope::default()))
                        }
                        _ => {
                            if let Some(n) = raw.stmt.as_ref() {
                                an.statement(n, &Scope::default());
                            }
                        }
                    }
                }
            }
        }
        LaunchKind::FunctionBody => {
            an.no_functions = !settings.enable_function_bodies_dependencies;
            an.args = function_args(st);
            let body = text.trim_start();
            if let Some(expr) = body
                .strip_prefix("RETURN")
                .or_else(|| body.strip_prefix("return"))
            {
                let sc = an.root_scope();
                an.expr_text(expr, &sc);
            } else {
                // BEGIN ATOMIC <statements> END
                let after_begin = body.get(5..).unwrap_or("").trim_start();
                let inner = after_begin.get(6..).unwrap_or("").trim_end();
                let inner = inner
                    .strip_suffix("END")
                    .or_else(|| inner.strip_suffix("end"))
                    .unwrap_or(inner);
                an.sql_text(inner);
            }
        }
        LaunchKind::FunctionDef(lang) => {
            an.no_functions = !settings.enable_function_bodies_dependencies;
            an.args = function_args(st);
            let raw = text;
            let body = unquote(raw);
            if lang.eq_ignore_ascii_case("sql") {
                an.sql_text(&body);
            } else {
                an.plpgsql(&body, st);
            }
        }
    }
    (an.deps, view_cols)
}

fn unquote(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix('$') {
        let tag_end = rest.find('$').map(|i| i + 2).unwrap_or(1);
        return raw[tag_end..raw.len() - tag_end].to_owned();
    }
    let start = raw.find('\'').map(|i| i + 1).unwrap_or(0);
    raw[start..raw.len().saturating_sub(1)].replace("''", "'")
}

#[derive(Debug, Clone)]
struct Rel {
    alias: Option<String>,
    schema: Option<String>,
    name: String,
    /// Columns of a subquery or CTE (no database relation behind it).
    cols: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default)]
struct Scope {
    rels: Vec<Rel>,
    ctes: Vec<(String, Vec<String>)>,
    parent: Option<Box<Scope>>,
}

impl Scope {
    fn child(&self) -> Scope {
        Scope {
            rels: Vec::new(),
            ctes: Vec::new(),
            parent: Some(Box::new(self.clone())),
        }
    }
    fn cte(&self, name: &str) -> Option<&Vec<String>> {
        self.ctes
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, c)| c)
            .or_else(|| self.parent.as_ref()?.cte(name))
    }
}

struct An<'a> {
    db: &'a Db,
    deps: Vec<ObjRef>,
    no_functions: bool,
    /// Function arguments as namespace variables: `$n` and names → relation types.
    args: Vec<Rel>,
    /// PL/pgSQL records in scope: name → (column, type).
    recs: Vec<(String, Vec<(String, String)>)>,
}

/// `declareNamespaceVar` for every argument whose type is a schema-qualified relation.
fn function_args(st: St) -> Vec<Rel> {
    let mut out = Vec::new();
    if let Body::Function(f) = st.body() {
        for (i, a) in f.args.iter().enumerate() {
            let t = a.data_type.trim_end_matches("[]");
            let parts = parse_qname(t);
            if parts.len() < 2 {
                continue;
            }
            let (s, n) = (
                parts[parts.len() - 2].clone(),
                parts[parts.len() - 1].clone(),
            );
            let mut names = vec![format!("${}", i + 1)];
            if let Some(nm) = &a.name {
                names.push(nm.clone());
            }
            for nm in names {
                out.push(Rel {
                    alias: Some(nm),
                    schema: Some(s.clone()),
                    name: n.clone(),
                    cols: None,
                });
            }
        }
    }
    out
}

fn is_system(s: &str) -> bool {
    s.eq_ignore_ascii_case("pg_catalog") || s.eq_ignore_ascii_case("information_schema")
}

fn sval(n: &Node) -> Option<&str> {
    match n.node.as_ref()? {
        NodeEnum::String(s) => Some(&s.sval),
        _ => None,
    }
}

fn names(list: &[Node]) -> Vec<String> {
    list.iter().filter_map(sval).map(str::to_owned).collect()
}

impl<'a> An<'a> {
    fn dep(&mut self, r: ObjRef) {
        if let Some(s) = &r.schema
            && is_system(s)
        {
            return;
        }
        if self.no_functions && matches!(r.kind, Kind::Function | Kind::Procedure) {
            return;
        }
        if !self.deps.contains(&r) {
            self.deps.push(r);
        }
    }

    fn qualified(&mut self, schema: &str, name: &str, kind: Kind) {
        if is_system(schema) {
            return;
        }
        self.dep(ObjRef::top(schema, Kind::Schema));
        self.dep(ObjRef::obj(schema, name, kind));
    }

    fn relation(&self, schema: Option<&str>, name: &str) -> Option<St<'a>> {
        let s = self.db.schema(Some(schema?))?;
        self.db.st(s).relation(name)
    }

    /// Columns of a database relation (tables include inherited columns first).
    fn rel_columns(&self, r: St<'a>) -> Vec<String> {
        match r.body() {
            Body::Table(t) => {
                let mut out = Vec::new();
                for inh in &t.inherits {
                    if let Some(p) = self.relation(inh.schema.as_deref(), &inh.table) {
                        out.extend(self.rel_columns(p));
                    }
                }
                out.extend(
                    r.columns()
                        .filter(|c| matches!(c.body(), Body::Column(cd) if cd.type_.is_some()))
                        .map(|c| c.name().to_owned()),
                );
                out
            }
            Body::View(v) => {
                if v.column_names.is_empty() {
                    v.analyzed_columns.clone()
                } else {
                    v.column_names.clone()
                }
            }
            _ => Vec::new(),
        }
    }

    fn column_dep(&mut self, rel: &Rel, col: &str) -> bool {
        if let Some(cols) = &rel.cols {
            return cols.iter().any(|c| c == col);
        }
        let Some(r) = self.relation(rel.schema.as_deref(), &rel.name) else {
            return false;
        };
        let schema = r.schema_name().to_owned();
        let has = self.rel_columns(r).iter().any(|c| c == col)
            || matches!(
                col,
                "oid" | "tableoid" | "xmin" | "xmax" | "cmin" | "cmax" | "ctid"
            );
        if has && !is_system(&schema) {
            let name = r.name().to_owned();
            self.dep(ObjRef::sub(&schema, &name, col, Kind::Column));
        }
        has
    }

    fn expr_text(&mut self, text: &str, sc: &Scope) {
        let sql = format!("SELECT {text}");
        if let Ok(p) = pg_query::parse(&sql, 0) {
            for raw in &p.protobuf.stmts {
                if let Some(NodeEnum::SelectStmt(s)) =
                    raw.stmt.as_ref().and_then(|n| n.node.as_ref())
                {
                    for t in &s.target_list {
                        self.node(t, sc);
                    }
                }
            }
        }
    }

    fn root_scope(&self) -> Scope {
        Scope {
            rels: self.args.clone(),
            ..Scope::default()
        }
    }

    fn sql_text(&mut self, text: &str) {
        let sc = self.root_scope();
        if let Ok(p) = pg_query::parse(text, 0) {
            for raw in &p.protobuf.stmts {
                if let Some(n) = raw.stmt.as_ref() {
                    self.statement(n, &sc);
                }
            }
        }
    }

    /// PL/pgSQL is compiled by PostgreSQL's own compiler (`parse_plpgsql`), which checks the
    /// body against the declaration: wrap it in the function's own signature.
    fn plpgsql(&mut self, body: &str, st: St) {
        let (kind, sig, returns) = match st.body() {
            Body::Function(f) => {
                let mut sig = String::from("tusk_f(");
                let args: Vec<String> = f
                    .args
                    .iter()
                    .map(|a| {
                        let mut s = String::new();
                        crate::kinds::function::declaration(a, &mut s, false, true);
                        s
                    })
                    .collect();
                sig.push_str(&args.join(", "));
                sig.push(')');
                let kind = if st.kind() == Kind::Procedure {
                    "PROCEDURE"
                } else {
                    "FUNCTION"
                };
                let returns = f
                    .returns
                    .as_ref()
                    .map(|r| format!(" RETURNS {r}"))
                    .unwrap_or_default();
                (kind, sig, returns)
            }
            _ => (
                "FUNCTION",
                "tusk_f()".to_owned(),
                " RETURNS void".to_owned(),
            ),
        };
        let mut tag = "$tusk$".to_owned();
        while body.contains(&tag) {
            tag.insert(1, 'x');
        }
        // pgCodeKeeper's parser accepts undeclared variables; PostgreSQL's compiler does not:
        // declare the ones it reports and try again
        let mut extra = String::new();
        let mut json = None;
        for _ in 0..16 {
            let wrapped =
                format!("CREATE {kind} {sig}{returns} LANGUAGE plpgsql AS {tag}{extra}{body}{tag}");
            match pg_query::parse_plpgsql(&wrapped) {
                Ok(j) => {
                    json = Some(j);
                    break;
                }
                Err(e) => {
                    let msg = e.to_string();
                    let Some(var) = msg
                        .split('"')
                        .nth(1)
                        .filter(|_| msg.contains("is not a known variable"))
                    else {
                        break;
                    };
                    extra.push_str(&format!("DECLARE \"{}\" text;\n", var.replace('"', "\"\"")));
                }
            }
        }
        let Some(json) = json else { return };
        let mut recs: Vec<(String, Vec<(String, String)>)> = Vec::new();
        self.plpgsql_walk(&json, &mut recs);
    }

    /// Walks a `parse_plpgsql` tree in document order: variable types, SQL statements and
    /// expressions; a FOR loop's record has its query's column types inside the loop only.
    fn plpgsql_walk(
        &mut self,
        v: &serde_json::Value,
        recs: &mut Vec<(String, Vec<(String, String)>)>,
    ) {
        match v {
            serde_json::Value::Object(m) => {
                if let Some(fors) = m.get("PLpgSQL_stmt_fors") {
                    let query = fors
                        .pointer("/query/PLpgSQL_expr/query")
                        .and_then(|q| q.as_str())
                        .unwrap_or("");
                    let rec = fors
                        .pointer("/var/PLpgSQL_rec/refname")
                        .or_else(|| fors.pointer("/var/PLpgSQL_row/refname"))
                        .and_then(|r| r.as_str())
                        .unwrap_or("")
                        .to_owned();
                    self.plpgsql_query(query, recs);
                    recs.push((rec, query_column_types(query)));
                    if let Some(body) = fors.get("body") {
                        self.plpgsql_walk(body, recs);
                    }
                    recs.pop();
                    return;
                }
                for (k, val) in m {
                    if k == "PLpgSQL_type" {
                        if let Some(t) = val.get("typname").and_then(|t| t.as_str()) {
                            let t = t.trim_end_matches("%rowtype").trim_end_matches("%ROWTYPE");
                            let parts: Vec<&str> = t.split('.').collect();
                            if parts.len() == 2 {
                                self.qualified(parts[0], parts[1].trim_matches('"'), Kind::Type);
                            }
                        }
                        continue;
                    }
                    if k == "query"
                        && let Some(q) = val.as_str()
                    {
                        self.plpgsql_query(q, recs);
                        continue;
                    }
                    self.plpgsql_walk(val, recs);
                }
            }
            serde_json::Value::Array(a) => {
                for x in a {
                    self.plpgsql_walk(x, recs);
                }
            }
            _ => {}
        }
    }

    /// One PL/pgSQL expression or statement; `x = expr` assignments are analyzed as `expr`.
    fn plpgsql_query(&mut self, q: &str, recs: &[(String, Vec<(String, String)>)]) {
        self.recs = recs.to_vec();
        if pg_query::parse(q, 0).is_ok() {
            self.sql_text(q);
        } else {
            let expr = match q.split_once(":=").or_else(|| q.split_once('=')) {
                Some((lhs, rhs)) if !lhs.contains('(') => rhs,
                _ => q,
            };
            let sc = self.root_scope();
            self.expr_text(expr, &sc);
        }
        self.recs.clear();
    }

    fn statement(&mut self, n: &Node, sc: &Scope) {
        match n.node.as_ref() {
            Some(NodeEnum::SelectStmt(s)) => {
                self.select(s, sc);
            }
            Some(NodeEnum::InsertStmt(s)) => {
                let mut sc2 = sc.child();
                if let Some(w) = &s.with_clause {
                    self.with(w, &mut sc2);
                }
                if let Some(r) = &s.relation {
                    let rel = self.range_var(r);
                    for c in &s.cols {
                        if let Some(NodeEnum::ResTarget(t)) = c.node.as_ref() {
                            self.column_dep(&rel, &t.name);
                        }
                    }
                    sc2.rels.push(rel);
                }
                if let Some(q) = &s.select_stmt {
                    self.statement(q, sc);
                }
                for r in s.returning_clause.iter().flat_map(|c| c.exprs.iter()) {
                    self.node(r, &sc2);
                }
            }
            Some(NodeEnum::UpdateStmt(s)) => {
                let mut sc2 = sc.child();
                if let Some(w) = &s.with_clause {
                    self.with(w, &mut sc2);
                }
                if let Some(r) = &s.relation {
                    let rel = self.range_var(r);
                    for t in &s.target_list {
                        if let Some(NodeEnum::ResTarget(t)) = t.node.as_ref() {
                            self.column_dep(&rel, &t.name);
                        }
                    }
                    sc2.rels.push(rel);
                }
                for f in &s.from_clause {
                    self.range_item(f, &mut sc2);
                }
                for t in &s.target_list {
                    if let Some(NodeEnum::ResTarget(t)) = t.node.as_ref()
                        && let Some(v) = &t.val
                    {
                        self.node(v, &sc2);
                    }
                }
                if let Some(w) = &s.where_clause {
                    self.node(w, &sc2);
                }
                for r in s.returning_clause.iter().flat_map(|c| c.exprs.iter()) {
                    self.node(r, &sc2);
                }
            }
            Some(NodeEnum::TruncateStmt(s)) => {
                for r in &s.relations {
                    if let Some(NodeEnum::RangeVar(rv)) = r.node.as_ref() {
                        self.range_var(rv);
                    }
                }
            }
            Some(NodeEnum::ExplainStmt(s)) => {
                if let Some(q) = &s.query {
                    self.statement(q, sc);
                }
            }
            Some(NodeEnum::MergeStmt(s)) => {
                let mut sc2 = sc.child();
                if let Some(w) = &s.with_clause {
                    self.with(w, &mut sc2);
                }
                if let Some(r) = &s.relation {
                    let rel = self.range_var(r);
                    sc2.rels.push(rel);
                }
                if let Some(src) = &s.source_relation {
                    self.range_item(src, &mut sc2);
                }
                if let Some(j) = &s.join_condition {
                    self.node(j, &sc2);
                }
                let target = sc2.rels.first().cloned();
                for w in &s.merge_when_clauses {
                    if let Some(NodeEnum::MergeWhenClause(mw)) = w.node.as_ref() {
                        if let Some(c) = &mw.condition {
                            self.node(c, &sc2);
                        }
                        for t in &mw.target_list {
                            if let (Some(NodeEnum::ResTarget(rt)), Some(tr)) =
                                (t.node.as_ref(), &target)
                            {
                                if !rt.name.is_empty() {
                                    self.column_dep(tr, &rt.name);
                                }
                                if let Some(v) = &rt.val {
                                    self.node(v, &sc2);
                                }
                            }
                        }
                        for v in &mw.values {
                            self.node(v, &sc2);
                        }
                    }
                }
                for r in s.returning_clause.iter().flat_map(|c| c.exprs.iter()) {
                    self.node(r, &sc2);
                }
            }
            Some(NodeEnum::DeleteStmt(s)) => {
                let mut sc2 = sc.child();
                if let Some(w) = &s.with_clause {
                    self.with(w, &mut sc2);
                }
                if let Some(r) = &s.relation {
                    let rel = self.range_var(r);
                    sc2.rels.push(rel);
                }
                for f in &s.using_clause {
                    self.range_item(f, &mut sc2);
                }
                if let Some(w) = &s.where_clause {
                    self.node(w, &sc2);
                }
                for r in s.returning_clause.iter().flat_map(|c| c.exprs.iter()) {
                    self.node(r, &sc2);
                }
            }
            _ => {}
        }
    }

    fn with(&mut self, w: &pb::WithClause, sc: &mut Scope) {
        for c in &w.ctes {
            if let Some(NodeEnum::CommonTableExpr(cte)) = c.node.as_ref() {
                let mut cols = names(&cte.aliascolnames);
                if w.recursive {
                    sc.ctes.push((cte.ctename.clone(), cols.clone()));
                }
                if let Some(q) = &cte.ctequery {
                    let out = match q.node.as_ref() {
                        Some(NodeEnum::SelectStmt(s)) => self.select(s, sc),
                        _ => {
                            self.statement(q, sc);
                            Vec::new()
                        }
                    };
                    if cols.is_empty() {
                        cols = out;
                    }
                }
                sc.ctes.retain(|(n, _)| *n != cte.ctename);
                sc.ctes.push((cte.ctename.clone(), cols));
            }
        }
    }

    fn range_var(&mut self, r: &pb::RangeVar) -> Rel {
        let schema = if r.schemaname.is_empty() {
            None
        } else {
            Some(r.schemaname.clone())
        };
        if let Some(s) = &schema {
            self.qualified(s, &r.relname, Kind::Table);
        }
        Rel {
            alias: r.alias.as_ref().map(|a| a.aliasname.clone()),
            schema: schema.or_else(|| Some("pg_catalog".to_owned())),
            name: r.relname.clone(),
            cols: None,
        }
    }

    /// `PgSelect.analyze`: returns the output column names.
    fn select(&mut self, s: &pb::SelectStmt, parent: &Scope) -> Vec<String> {
        let mut sc = parent.child();
        if let Some(w) = &s.with_clause {
            self.with(w, &mut sc);
        }

        let out = if s.op > 1 {
            let l = s
                .larg
                .as_ref()
                .map(|l| self.select(l, &sc))
                .unwrap_or_default();
            if let Some(r) = &s.rarg {
                self.select(r, &sc);
            }
            l
        } else if !s.values_lists.is_empty() {
            for v in &s.values_lists {
                self.node(v, &sc);
            }
            Vec::new()
        } else {
            for f in &s.from_clause {
                self.range_item(f, &mut sc);
            }
            let mut cols = Vec::new();
            for t in &s.target_list {
                if let Some(NodeEnum::ResTarget(rt)) = t.node.as_ref()
                    && let Some(v) = &rt.val
                {
                    if let Some(star) = self.star(v, &sc) {
                        cols.extend(star);
                        continue;
                    }
                    self.node(v, &sc);
                    cols.push(if rt.name.is_empty() {
                        output_name(v)
                    } else {
                        rt.name.clone()
                    });
                }
            }
            for d in &s.distinct_clause {
                self.node(d, &sc);
            }
            if let Some(w) = &s.where_clause {
                self.node(w, &sc);
            }
            if let Some(h) = &s.having_clause {
                self.node(h, &sc);
            }
            if !s.group_clause.is_empty() {
                // groupBy: a fresh dependency set, each entry followed by its primary key
                // grouping sets go straight to the outer set; plain expressions to the fresh one
                let mut group = Vec::new();
                for g in &s.group_clause {
                    if matches!(g.node.as_ref(), Some(NodeEnum::GroupingSet(_))) {
                        self.node(g, &sc);
                    } else {
                        let outer = std::mem::replace(&mut self.deps, std::mem::take(&mut group));
                        self.node(g, &sc);
                        group = std::mem::replace(&mut self.deps, outer);
                    }
                }
                for d in group {
                    self.dep(d.clone());
                    self.pk_dep(&d);
                }
            }
            for w in &s.window_clause {
                self.node(w, &sc);
            }
            cols
        };
        for o in &s.sort_clause {
            self.node(o, &sc);
        }
        if let Some(l) = &s.limit_offset {
            self.node(l, &sc);
        }
        if let Some(l) = &s.limit_count {
            self.node(l, &sc);
        }
        for l in &s.locking_clause {
            if let Some(NodeEnum::LockingClause(lc)) = l.node.as_ref() {
                for r in &lc.locked_rels {
                    if let Some(NodeEnum::RangeVar(rv)) = r.node.as_ref() {
                        self.range_var(rv);
                    }
                }
            }
        }
        out
    }

    /// `addPrimaryKeyDepcy`: a grouped column in a primary key depends on that key.
    fn pk_dep(&mut self, d: &ObjRef) {
        if d.kind != Kind::Column {
            return;
        }
        let (Some(s), Some(t), Some(c)) = (&d.schema, &d.table, &d.column) else {
            return;
        };
        let Some(tbl) = self.relation(Some(s), t) else {
            return;
        };
        if tbl.kind() != Kind::Table {
            return;
        }
        let pks: Vec<String> = tbl
            .children_of_kind(Kind::Constraint)
            .filter(|k| matches!(k.body(), Body::Constraint(con) if matches!(&con.kind, ConKind::Pk(p) if p.primary && p.columns.contains(c))))
            .map(|k| k.name().to_owned())
            .collect();
        for pk in pks {
            self.dep(ObjRef::sub(s, t, &pk, Kind::Constraint));
        }
    }

    /// `*` / `t.*` in a select list: every column of the relations.
    fn star(&mut self, v: &Node, sc: &Scope) -> Option<Vec<String>> {
        let Some(NodeEnum::ColumnRef(cr)) = v.node.as_ref() else {
            return None;
        };
        let last_star = matches!(
            cr.fields.last().and_then(|f| f.node.as_ref()),
            Some(NodeEnum::AStar(_))
        );
        if !last_star {
            return None;
        }
        let qual = names(&cr.fields);
        let mut out = Vec::new();
        let rels: Vec<Rel> = sc
            .rels
            .iter()
            .filter(|r| match qual.last() {
                None => true,
                Some(q) => {
                    r.alias.as_deref() == Some(q.as_str()) || (r.alias.is_none() && r.name == *q)
                }
            })
            .cloned()
            .collect();
        for r in rels {
            let cols = match &r.cols {
                Some(c) => c.clone(),
                None => match self.relation(r.schema.as_deref(), &r.name) {
                    Some(rel) => self.rel_columns(rel),
                    None => Vec::new(),
                },
            };
            for c in &cols {
                self.column_dep(&r, c);
            }
            out.extend(cols);
        }
        Some(out)
    }

    fn range_item(&mut self, n: &Node, sc: &mut Scope) {
        match n.node.as_ref() {
            Some(NodeEnum::RangeVar(rv)) => {
                if rv.schemaname.is_empty()
                    && let Some(cols) = sc.cte(&rv.relname).cloned()
                {
                    sc.rels.push(Rel {
                        alias: rv.alias.as_ref().map(|a| a.aliasname.clone()),
                        schema: None,
                        name: rv.relname.clone(),
                        cols: Some(cols),
                    });
                    return;
                }
                let rel = self.range_var(rv);
                sc.rels.push(rel);
            }
            Some(NodeEnum::JoinExpr(j)) => {
                if let Some(l) = &j.larg {
                    self.range_item(l, sc);
                }
                if let Some(r) = &j.rarg {
                    self.range_item(r, sc);
                }
                if let Some(q) = &j.quals {
                    self.node(q, sc);
                }
            }
            Some(NodeEnum::RangeSubselect(rs)) => {
                let cols = match rs.subquery.as_ref().and_then(|q| q.node.as_ref()) {
                    Some(NodeEnum::SelectStmt(s)) => self.select(s, sc),
                    _ => Vec::new(),
                };
                let alias = rs
                    .alias
                    .as_ref()
                    .map(|a| a.aliasname.clone())
                    .unwrap_or_default();
                sc.rels.push(Rel {
                    alias: Some(alias.clone()),
                    schema: None,
                    name: alias,
                    cols: Some(cols),
                });
            }
            Some(NodeEnum::RangeFunction(rf)) => {
                for f in &rf.functions {
                    self.node(f, sc);
                }
                let alias = rf
                    .alias
                    .as_ref()
                    .map(|a| a.aliasname.clone())
                    .unwrap_or_default();
                sc.rels.push(Rel {
                    alias: Some(alias.clone()),
                    schema: None,
                    name: alias,
                    cols: Some(Vec::new()),
                });
            }
            _ => self.node(n, sc),
        }
    }

    fn column_ref(&mut self, cr: &pb::ColumnRef, sc: &Scope) {
        let parts = names(&cr.fields);
        if parts.is_empty()
            || matches!(
                cr.fields.last().and_then(|f| f.node.as_ref()),
                Some(NodeEnum::AStar(_))
            )
        {
            return;
        }
        let col = parts[parts.len() - 1].clone();
        if parts.len() == 1 {
            let mut s = Some(sc);
            while let Some(cur) = s {
                for r in cur.rels.clone() {
                    if self.column_dep(&r, &col) {
                        return;
                    }
                }
                s = cur.parent.as_deref();
            }
            return;
        }
        let qual = &parts[parts.len() - 2];
        let schema = if parts.len() >= 3 {
            Some(parts[parts.len() - 3].clone())
        } else {
            None
        };
        let mut s = Some(sc);
        while let Some(cur) = s {
            for r in cur.rels.clone() {
                let matches = match &r.alias {
                    Some(a) => a == qual,
                    None => r.name == *qual && (schema.is_none() || schema == r.schema),
                };
                if matches {
                    if r.cols.is_none() {
                        if let Some(sch) = &schema {
                            self.dep(ObjRef::top(sch, Kind::Schema));
                        }
                        if r.name == *qual
                            && let Some(rs) = &r.schema
                            && !is_system(rs)
                        {
                            self.dep(ObjRef::obj(rs, &r.name, Kind::Table));
                        }
                    }
                    self.column_dep(&r, &col);
                    return;
                }
            }
            s = cur.parent.as_deref();
        }
    }

    fn type_name(&mut self, t: &pb::TypeName) {
        let n = names(&t.names);
        if n.len() >= 2 {
            let (s, name) = (&n[n.len() - 2], &n[n.len() - 1]);
            self.qualified(s, name, Kind::Type);
        }
    }

    /// `regCast`: a string literal cast to a `reg*` type names an object.
    fn reg_cast(&mut self, literal: &str, reg: &str) {
        if reg == "regnamespace" {
            let parts = parse_qname(literal);
            if let Some(n) = parts.first()
                && !is_system(n)
            {
                self.dep(ObjRef::top(n, Kind::Schema));
            }
            return;
        }
        let head = if matches!(reg, "regprocedure" | "regoperator") {
            literal.split('(').next().unwrap_or(literal)
        } else {
            literal
        };
        let parts = parse_qname(head);
        if parts.len() < 2 {
            return;
        }
        let (s, n) = (&parts[parts.len() - 2], &parts[parts.len() - 1]);
        match reg {
            "regclass" => self.qualified(s, n, Kind::Table),
            "regtype" => self.qualified(s, n, Kind::Type),
            "regconfig" => self.qualified(s, n, Kind::FtsConfiguration),
            "regdictionary" => self.qualified(s, n, Kind::FtsDictionary),
            "regprocedure" | "regoperator" => {
                if is_system(s) {
                    return;
                }
                let Some(open) = n.find('(').or_else(|| literal.find('(').map(|_| n.len())) else {
                    return;
                };
                let _ = open;
                let (name, args) = match literal.find('(') {
                    Some(i) => {
                        let head = parse_qname(&literal[..i]);
                        (
                            head.last().cloned().unwrap_or_default(),
                            literal[i..].to_owned(),
                        )
                    }
                    None => return,
                };
                let inner = args.trim().trim_start_matches('(').trim_end_matches(')');
                let types: Vec<String> = inner
                    .split(',')
                    .map(|t| t.trim())
                    .filter(|t| !t.is_empty())
                    .map(crate::loader::stmt::convert_alias)
                    .collect();
                self.dep(ObjRef::top(s, Kind::Schema));
                if reg == "regprocedure" {
                    let sig = format!("{}({})", crate::model::quote(&name), types.join(", "));
                    self.dep(ObjRef::obj(s, &sig, Kind::Function));
                } else {
                    let none =
                        |t: Option<&String>| t.filter(|t| !t.eq_ignore_ascii_case("NONE")).cloned();
                    let l = none(types.first());
                    let r = none(types.get(1));
                    let sig = format!(
                        "{name}({}, {})",
                        l.as_deref().unwrap_or("NONE"),
                        r.as_deref().unwrap_or("NONE")
                    );
                    self.dep(ObjRef::obj(s, &sig, Kind::Operator));
                }
            }
            "regoper" => {
                if is_system(s) {
                    return;
                }
                self.dep(ObjRef::top(s, Kind::Schema));
                if let Some(sid) = self.db.schema(Some(s)) {
                    let op = self
                        .db
                        .st(sid)
                        .children_of_kind(Kind::Operator)
                        .find(|o| o.bare_name() == n);
                    if let Some(o) = op {
                        let sig = o.name().to_owned();
                        self.dep(ObjRef::obj(s, &sig, Kind::Operator));
                    }
                }
            }
            "regproc" => {
                if is_system(s) {
                    return;
                }
                self.dep(ObjRef::top(s, Kind::Schema));
                if let Some(sid) = self.db.schema(Some(s)) {
                    let f = self
                        .db
                        .st(sid)
                        .children()
                        .into_iter()
                        .find(|f| f.kind().is_function_like() && f.bare_name() == n);
                    if let Some(f) = f {
                        let sig = f.name().to_owned();
                        self.dep(ObjRef::obj(s, &sig, Kind::Function));
                    }
                }
            }
            _ => {}
        }
    }

    fn func_call(&mut self, f: &pb::FuncCall, sc: &Scope) {
        let n = names(&f.funcname);
        let mut arg_types = Vec::new();
        for a in &f.args {
            self.node(a, sc);
            arg_types.push(self.simple_type(a, sc));
        }
        for o in &f.agg_order {
            self.node(o, sc);
        }
        if let Some(flt) = &f.agg_filter {
            self.node(flt, sc);
        }
        if let Some(w) = &f.over {
            for p in &w.partition_clause {
                self.node(p, sc);
            }
            for o in &w.order_clause {
                self.node(o, sc);
            }
        }
        if n.len() < 2 {
            return;
        }
        let (schema, name) = (&n[n.len() - 2], &n[n.len() - 1]);
        if is_system(schema) {
            return;
        }
        self.dep(ObjRef::top(schema, Kind::Schema));
        let Some(sid) = self.db.schema(Some(schema)) else {
            return;
        };
        let candidates: Vec<St> = self
            .db
            .st(sid)
            .children()
            .into_iter()
            .filter(|c| c.kind().is_function_like() && c.bare_name() == name)
            .collect();
        let mut best: Option<(St, usize)> = None;
        for c in candidates {
            let Body::Function(fd) = c.body() else {
                continue;
            };
            let ins: Vec<&crate::kinds::Arg> = fd.args.iter().filter(|a| a.mode != "OUT").collect();
            let n_args = arg_types.len();
            let variadic = ins.last().is_some_and(|a| a.mode == "VARIADIC");
            let ok = n_args <= ins.len() && ins[n_args..].iter().all(|a| a.default.is_some())
                || variadic && n_args >= ins.len() - 1;
            if !ok {
                continue;
            }
            let exact = ins
                .iter()
                .zip(&arg_types)
                .filter(|(a, t)| t.as_deref() == Some(a.data_type.as_str()))
                .count();
            if exact == n_args && ins.len() == n_args {
                best = Some((c, usize::MAX));
                break;
            }
            if best.is_none_or(|(_, e)| exact > e) {
                best = Some((c, exact));
            }
        }
        if let Some((c, _)) = best {
            let sig = c.name().to_owned();
            let kind = c.kind();
            self.dep(ObjRef::obj(schema, &sig, kind));
        }
    }

    /// A best-effort type of an argument, for overload resolution.
    fn simple_type(&self, n: &Node, sc: &Scope) -> Option<String> {
        match n.node.as_ref()? {
            NodeEnum::TypeCast(tc) => {
                let t = names(&tc.type_name.as_ref()?.names);
                let last = t.last()?.clone();
                Some(match last.as_str() {
                    "int4" => "integer".into(),
                    "int8" => "bigint".into(),
                    "int2" => "smallint".into(),
                    "bool" => "boolean".into(),
                    "float8" => "double precision".into(),
                    "varchar" => "character varying".into(),
                    _ => {
                        if t.len() >= 2 && !is_system(&t[t.len() - 2]) {
                            format!("{}.{}", t[t.len() - 2], last)
                        } else {
                            last
                        }
                    }
                })
            }
            NodeEnum::AConst(c) => match c.val.as_ref()? {
                pb::a_const::Val::Ival(_) => Some("integer".into()),
                pb::a_const::Val::Sval(_) => Some("text".into()),
                pb::a_const::Val::Boolval(_) => Some("boolean".into()),
                pb::a_const::Val::Fval(_) => Some("numeric".into()),
                _ => None,
            },
            NodeEnum::ColumnRef(cr) => {
                let parts = names(&cr.fields);
                let col = parts.last()?;
                if parts.len() == 2
                    && let Some((_, cols)) = self.recs.iter().rev().find(|(r, _)| *r == parts[0])
                {
                    return cols.iter().find(|(c, _)| c == col).map(|(_, t)| t.clone());
                }
                let mut s = Some(sc);
                while let Some(cur) = s {
                    for r in &cur.rels {
                        if r.cols.is_some() {
                            continue;
                        }
                        if let Some(rel) = self.relation(r.schema.as_deref(), &r.name)
                            && let Some(c) = rel.column(col)
                            && let Body::Column(cd) = c.body()
                        {
                            return cd.type_.clone();
                        }
                    }
                    s = cur.parent.as_deref();
                }
                None
            }
            _ => None,
        }
    }

    fn node(&mut self, n: &Node, sc: &Scope) {
        let Some(e) = n.node.as_ref() else { return };
        match e {
            NodeEnum::ResTarget(t) => {
                if let Some(v) = &t.val {
                    self.node(v, sc);
                }
            }
            NodeEnum::ColumnRef(cr) => self.column_ref(cr, sc),
            NodeEnum::AExpr(a) => {
                if let Some(l) = &a.lexpr {
                    self.node(l, sc);
                }
                if let Some(r) = &a.rexpr {
                    self.node(r, sc);
                }
            }
            NodeEnum::BoolExpr(b) => self.list(&b.args, sc),
            NodeEnum::FuncCall(f) => self.func_call(f, sc),
            NodeEnum::TypeCast(tc) => {
                if let Some(a) = &tc.arg {
                    if let (Some(NodeEnum::AConst(c)), Some(t)) = (a.node.as_ref(), &tc.type_name)
                        && let Some(pb::a_const::Val::Sval(s)) = &c.val
                    {
                        let tn = names(&t.names);
                        if let Some(last) = tn.last()
                            && last.starts_with("reg")
                            && (tn.len() == 1 || tn[0] == "pg_catalog")
                        {
                            self.reg_cast(&s.sval, last);
                        }
                    }
                    self.node(a, sc);
                }
                if let Some(t) = &tc.type_name {
                    self.type_name(t);
                }
            }
            NodeEnum::SubLink(s) => {
                if let Some(t) = &s.testexpr {
                    self.node(t, sc);
                }
                if let Some(q) = &s.subselect
                    && let Some(NodeEnum::SelectStmt(sel)) = q.node.as_ref()
                {
                    self.select(sel, sc);
                }
            }
            NodeEnum::CaseExpr(c) => {
                if let Some(a) = &c.arg {
                    self.node(a, sc);
                }
                self.list(&c.args, sc);
                if let Some(d) = &c.defresult {
                    self.node(d, sc);
                }
            }
            NodeEnum::CaseWhen(w) => {
                if let Some(x) = &w.expr {
                    self.node(x, sc);
                }
                if let Some(r) = &w.result {
                    self.node(r, sc);
                }
            }
            NodeEnum::CoalesceExpr(c) => self.list(&c.args, sc),
            NodeEnum::MinMaxExpr(m) => self.list(&m.args, sc),
            NodeEnum::NullTest(t) => {
                if let Some(a) = &t.arg {
                    self.node(a, sc);
                }
            }
            NodeEnum::BooleanTest(t) => {
                if let Some(a) = &t.arg {
                    self.node(a, sc);
                }
            }
            NodeEnum::AArrayExpr(a) => self.list(&a.elements, sc),
            NodeEnum::RowExpr(r) => self.list(&r.args, sc),
            NodeEnum::AIndirection(i) => {
                if let Some(a) = &i.arg {
                    if let (Some(NodeEnum::ParamRef(p)), Some(first)) =
                        (a.node.as_ref(), i.indirection.first().and_then(sval))
                    {
                        let alias = format!("${}", p.number);
                        let rel = self
                            .args
                            .iter()
                            .find(|r| r.alias.as_deref() == Some(alias.as_str()))
                            .cloned();
                        if let Some(r) = rel {
                            self.column_dep(&r, first);
                        }
                    }
                    self.node(a, sc);
                }
            }
            NodeEnum::CollateClause(c) => {
                if let Some(a) = &c.arg {
                    self.node(a, sc);
                }
                let n = names(&c.collname);
                if n.len() >= 2 {
                    self.qualified(&n[n.len() - 2], &n[n.len() - 1], Kind::Collation);
                }
            }
            NodeEnum::SortBy(s) => {
                if let Some(x) = &s.node {
                    self.node(x, sc);
                }
            }
            NodeEnum::NamedArgExpr(a) => {
                if let Some(x) = &a.arg {
                    self.node(x, sc);
                }
            }
            NodeEnum::List(l) => self.list(&l.items, sc),
            NodeEnum::GroupingSet(g) => self.list(&g.content, sc),
            NodeEnum::GroupingFunc(g) => self.list(&g.args, sc),
            NodeEnum::WindowDef(w) => {
                self.list(&w.partition_clause, sc);
                self.list(&w.order_clause, sc);
            }
            NodeEnum::XmlExpr(x) => {
                self.list(&x.named_args, sc);
                self.list(&x.args, sc);
            }
            NodeEnum::SelectStmt(s) => {
                self.select(s, sc);
            }
            _ => {}
        }
    }

    fn list(&mut self, l: &[Node], sc: &Scope) {
        for n in l {
            self.node(n, sc);
        }
    }
}

/// The name a select item gets without an alias.
fn output_name(n: &Node) -> String {
    match n.node.as_ref() {
        Some(NodeEnum::ColumnRef(cr)) => names(&cr.fields).last().cloned().unwrap_or_default(),
        Some(NodeEnum::FuncCall(f)) => names(&f.funcname).last().cloned().unwrap_or_default(),
        Some(NodeEnum::TypeCast(tc)) => tc
            .arg
            .as_ref()
            .map(|a| output_name(a))
            .filter(|s| s != "?column?")
            .unwrap_or_else(|| {
                tc.type_name
                    .as_ref()
                    .map(|t| names(&t.names).last().cloned().unwrap_or_default())
                    .unwrap_or_default()
            }),
        _ => "?column?".to_owned(),
    }
}

/// `PgParserUtils.parseQName`: a possibly quoted, dotted name in a string literal.
fn parse_qname(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.trim().chars().peekable();
    let mut quoted_part = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted_part = true;
                while let Some(q) = chars.next() {
                    if q == '"' {
                        if chars.peek() == Some(&'"') {
                            chars.next();
                            cur.push('"');
                        } else {
                            break;
                        }
                    } else {
                        cur.push(q);
                    }
                }
            }
            '.' => {
                out.push(if quoted_part {
                    std::mem::take(&mut cur)
                } else {
                    std::mem::take(&mut cur).to_lowercase()
                });
                quoted_part = false;
            }
            c => cur.push(c),
        }
    }
    out.push(if quoted_part { cur } else { cur.to_lowercase() });
    out
}

/// Output column names and cast types of a FOR loop's query.
fn query_column_types(q: &str) -> Vec<(String, String)> {
    let Ok(p) = pg_query::parse(q, 0) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for raw in &p.protobuf.stmts {
        if let Some(NodeEnum::SelectStmt(s)) = raw.stmt.as_ref().and_then(|n| n.node.as_ref()) {
            for t in &s.target_list {
                if let Some(NodeEnum::ResTarget(rt)) = t.node.as_ref() {
                    let Some(v) = &rt.val else { continue };
                    let name = if rt.name.is_empty() {
                        output_name(v)
                    } else {
                        rt.name.clone()
                    };
                    if let Some(NodeEnum::TypeCast(tc)) = v.node.as_ref()
                        && let Some(tn) = tc.type_name.as_ref()
                        && let Some(last) = names(&tn.names).last()
                    {
                        let t = match last.as_str() {
                            "int4" => "integer",
                            "int8" => "bigint",
                            "int2" => "smallint",
                            "bool" => "boolean",
                            other => other,
                        };
                        out.push((name, t.to_owned()));
                    }
                }
            }
        }
    }
    out
}
