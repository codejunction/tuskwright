//! Statement readers: the `pg/parser/statement` classes over pg_query tokens.

use super::ListenerState;
use super::analysis::{LaunchKind, Launcher};
use super::lex::{Cur, Res};
use crate::kinds::constraint::{Exclude, Fk, SimpleColumn};
use crate::kinds::table::{Inherits, TableKind};
use crate::kinds::{
    self, Arg, Body, Column, ConKind, Constraint, Function, Index, Sequence, Table, View, map_put,
};
use crate::model::{
    DEFAULT_SCHEMA, Db, Id, Kind, ObjRef, Privilege, default_object_name, quote, quote_string,
};
use crate::pgutils;
use crate::settings::Settings;
use pg_query::NodeEnum;

pub struct P<'x, 'l, 'a> {
    pub cur: Cur<'l, 'a>,
    pub db: &'x mut Db,
    pub settings: &'x Settings,
    pub state: &'x mut ListenerState,
    pub launchers: &'x mut Vec<Launcher>,
    pub node: Option<&'x NodeEnum>,
}

const COL_STOPS: &[&str] = &[
    "CONSTRAINT",
    "NOT",
    "NULL",
    "CHECK",
    "DEFAULT",
    "UNIQUE",
    "PRIMARY",
    "REFERENCES",
    "GENERATED",
    "COLLATE",
    "COMPRESSION",
    "STORAGE",
    "OPTIONS",
    "ENCODING",
    "DEFERRABLE",
    "INITIALLY",
];

fn is_system_schema(s: &str) -> bool {
    pgutils::is_system_schema(s.to_owned()).unwrap_or(false)
}

/// `PgParserAbstract.convertAlias`.
pub fn convert_alias(t: &str) -> String {
    let alias = t.to_lowercase();
    match alias.as_str() {
        "int8" => return "bigint".into(),
        "bool" => return "boolean".into(),
        "float8" => return "double precision".into(),
        "int" | "int4" => return "integer".into(),
        "float4" => return "real".into(),
        "int2" => return "smallint".into(),
        _ => {}
    }
    let starts =
        |id: &str| pgutils::starts_with_id(alias.clone(), id.to_owned(), 0).unwrap_or(false);
    let rest = |n: usize| t.get(n..).unwrap_or("").to_owned();
    if starts("varbit") {
        return format!("bit varying{}", rest(6));
    }
    if starts("varchar") {
        return format!("character varying{}", rest(7));
    }
    if starts("char") {
        return format!("character{}", rest(4));
    }
    if starts("decimal") {
        return format!("numeric{}", rest(7));
    }
    if starts("timetz") {
        return format!("time{} with time zone", rest(6));
    }
    if starts("timestamptz") {
        return format!("timestamp{} with time zone", rest(11));
    }
    t.to_owned()
}

/// `index_parameters`: INCLUDE columns, WITH parameters, USING INDEX TABLESPACE.
type IndexParams = (Vec<String>, Vec<(String, String)>, Option<String>);
/// A function argument, the token range of its default and its type.
type ParsedArg = (Arg, Option<(usize, usize)>, DataType);
/// `(source AS target)`: both texts and token ranges.
type CastName = (String, String, (usize, usize), (usize, usize));

/// A parsed `data_type`: its `getTypeName` text and the type dependency, if qualified.
struct DataType {
    name: String,
    dep: Option<(String, String)>,
}

impl<'x, 'l, 'a> P<'x, 'l, 'a> {
    fn lx(&self) -> &'l super::lex::Lex<'a> {
        self.cur.lx
    }

    fn schema_id(&self, schema: Option<&str>) -> Res<Id> {
        let s = schema.ok_or_else(|| "Schema name is missing".to_owned())?;
        self.db
            .schema(Some(s))
            .ok_or_else(|| format!("Schema not found: {s}"))
    }

    fn split_name(parts: &[String]) -> (Option<String>, String) {
        let n = parts.len();
        let name = parts[n - 1].clone();
        let schema = if n >= 2 {
            Some(parts[n - 2].clone())
        } else {
            None
        };
        (schema, name)
    }

    fn add_dep(
        &mut self,
        id: Id,
        schema: Option<&str>,
        table: Option<&str>,
        column: Option<&str>,
        kind: Kind,
    ) {
        if let Some(s) = schema {
            if is_system_schema(s) {
                return;
            }
        } else if !matches!(
            kind,
            Kind::Schema | Kind::Extension | Kind::ForeignDataWrapper | Kind::Server
        ) {
            return;
        }
        self.db
            .obj_mut(id)
            .add_dep(ObjRef::new(schema, table, column, kind));
    }

    fn add_child(&mut self, parent: Id, child: Id) -> Res<()> {
        self.db.add_child(parent, child)
    }

    fn launch(&mut self, stmt: Id, kind: LaunchKind, range: (usize, usize)) {
        let text = self.lx().full(range.0, range.1).to_owned();
        self.launchers.push(Launcher { stmt, kind, text });
    }

    pub fn statement(&mut self) -> Res<()> {
        let c = &mut self.cur;
        if c.eat("CREATE") {
            c.eat_seq(&["OR", "REPLACE"]);
            if self.cur.eat("SCHEMA") {
                return self.create_schema();
            }
            if self.cur.is("EXTENSION") {
                self.cur.bump();
                return self.create_extension();
            }
            if self.cur.eat("SEQUENCE") {
                return self.create_sequence(true);
            }
            if self.cur.eat_seq(&["UNLOGGED", "SEQUENCE"]) {
                return self.create_sequence(false);
            }
            if self.cur.is("FUNCTION") || self.cur.is("PROCEDURE") {
                return self.create_function();
            }
            if self.cur.eat("TYPE") {
                return self.create_type();
            }
            if self.cur.is("TRIGGER") || self.cur.is_seq(&["CONSTRAINT", "TRIGGER"]) {
                return self.create_trigger();
            }
            if self.cur.eat("RULE") {
                return self.create_rule();
            }
            if self.cur.eat("POLICY") {
                return self.create_policy();
            }
            if self.cur.eat("COLLATION") {
                return self.create_collation();
            }
            if self.cur.eat("CAST") {
                return self.create_cast();
            }
            if self.cur.eat_seq(&["EVENT", "TRIGGER"]) {
                return self.create_event_trigger();
            }
            if self.cur.eat_seq(&["FOREIGN", "DATA", "WRAPPER"]) {
                return self.create_fdw();
            }
            if self.cur.eat_seq(&["FOREIGN", "TABLE"]) {
                return self.create_foreign_table();
            }
            if self.cur.eat("SERVER") {
                return self.create_server();
            }
            if self.cur.eat_seq(&["USER", "MAPPING"]) {
                return self.create_user_mapping();
            }
            if self.cur.eat_seq(&["TEXT", "SEARCH"]) {
                return self.create_fts();
            }
            if self.cur.eat("STATISTICS") {
                return self.create_statistics();
            }
            if self.cur.eat("OPERATOR") {
                return self.create_operator();
            }
            if self.cur.eat("AGGREGATE") {
                return self.create_aggregate();
            }
            if self.cur.eat("DOMAIN") {
                return self.create_domain();
            }
            if self.cur.is("UNIQUE") || self.cur.is("INDEX") {
                return self.create_index();
            }
            if matches!(self.node, Some(NodeEnum::ViewStmt(_)))
                || (matches!(self.node, Some(NodeEnum::CreateTableAsStmt(_)))
                    && self.cur.is("MATERIALIZED"))
            {
                return self.create_view();
            }
            if matches!(self.node, Some(NodeEnum::CreateStmt(_))) {
                return self.create_table();
            }
            return Ok(());
        }
        if self.cur.eat("ALTER") {
            if self.cur.eat("TABLE") || self.cur.eat_seq(&["FOREIGN", "TABLE"]) {
                return self.alter_table();
            }
            if self.cur.eat("SEQUENCE") {
                return self.alter_sequence();
            }
            if self.cur.eat("INDEX") {
                return self.alter_index();
            }
            if self.cur.eat_seq(&["TEXT", "SEARCH", "CONFIGURATION"]) {
                return self.alter_fts_configuration();
            }
            if self.cur.eat_seq(&["EVENT", "TRIGGER"]) {
                return self.alter_event_trigger();
            }
            if self.cur.is("STATISTICS") {
                let save = self.cur.pos;
                self.cur.bump();
                if self.alter_statistics()? {
                    return Ok(());
                }
                self.cur.pos = save;
            }
            if self.cur.is("DOMAIN") && !self.cur.is_seq(&["DOMAIN", "_"]) {
                let save = self.cur.pos;
                self.cur.bump();
                if self.alter_domain()? {
                    return Ok(());
                }
                self.cur.pos = save;
            }
            if self.cur.is("VIEW")
                || self.cur.is_seq(&["MATERIALIZED", "VIEW"])
                || self.cur.is_seq(&["FOREIGN", "TABLE"])
            {
                return self.alter_relation_owner();
            }
            return self.alter_owner();
        }
        if self.cur.eat_seq(&["COMMENT", "ON"]) {
            return self.comment_on();
        }
        if self.cur.is("GRANT") || self.cur.is("REVOKE") {
            return self.grant();
        }
        if self.cur.eat("SET") {
            return self.set();
        }
        Ok(())
    }

    // ------------------------------------------------------------ SET

    fn set(&mut self) -> Res<()> {
        let c = &mut self.cur;
        if c.is("SESSION") || c.is("LOCAL") {
            c.bump();
        }
        if c.at_end() || !c.lx.is_ident_tok(c.pos) || c.is_at(1, ".") {
            return Ok(());
        }
        let param = c.ident()?.to_lowercase();
        if !(c.eat("=") || c.eat("TO")) || c.is("DEFAULT") || c.at_end() {
            return Ok(());
        }
        let (a, b) = c.until(&[]);
        let value = c.lx.get_text(a, b);
        match param.as_str() {
            "default_with_oids" => {
                self.state.oids = if value == "false" { None } else { Some(value) }
            }
            "default_tablespace" => {
                self.state.tablespace = if value.is_empty() || value == "''" {
                    None
                } else {
                    Some(value)
                };
            }
            "default_table_access_method" => self.state.access_method = Some(value),
            _ => {}
        }
        Ok(())
    }

    // ------------------------------------------------------------ schema / extension

    fn create_schema(&mut self) -> Res<()> {
        self.cur.eat_seq(&["IF", "NOT", "EXISTS"]);
        if self.cur.is("AUTHORIZATION") {
            return Ok(());
        }
        let name = self.cur.ident()?;
        let id = match self
            .db
            .default_schema
            .filter(|&d| self.db.obj(d).name == name)
        {
            Some(d) => d,
            None => {
                let id = self.db.alloc(Kind::Schema, &name, Body::None);
                self.add_child(0, id)?;
                id
            }
        };
        if self.cur.eat("AUTHORIZATION") {
            let user = self.cur.ident()?;
            if !self.settings.ignore_privileges && (name != DEFAULT_SCHEMA || user != "postgres") {
                self.db.obj_mut(id).owner = Some(user);
            }
        }
        Ok(())
    }

    fn create_extension(&mut self) -> Res<()> {
        self.cur.eat_seq(&["IF", "NOT", "EXISTS"]);
        let name = self.cur.ident()?;
        let mut ext = kinds::Extension::default();
        self.cur.eat("WITH");
        let mut schema = None;
        while !self.cur.at_end() {
            if self.cur.eat("SCHEMA") {
                schema = Some(self.cur.ident()?);
            } else {
                self.cur.bump();
            }
        }
        ext.schema = schema.clone();
        let id = self.db.alloc(Kind::Extension, &name, Body::Extension(ext));
        if let Some(s) = &schema {
            self.db.obj_mut(id).add_dep(ObjRef::top(s, Kind::Schema));
        }
        self.add_child(0, id)
    }

    // ------------------------------------------------------------ data types

    /// Reads a `data_type` up to a depth-0 stop word.
    fn data_type(&mut self, stops: &[&str]) -> Res<DataType> {
        let start = self.cur.pos;
        let setof = self.cur.eat("SETOF");
        let type_start = self.cur.pos;
        let (_, end) = self.cur.until(stops);
        let lx = self.lx();
        let full = lx.full(start, end).to_owned();
        // predefined_type: without SETOF and trailing array brackets
        let mut pend = end;
        while pend > type_start
            && (lx.raw(pend - 1) == "]"
                || lx.raw(pend - 1) == "["
                || lx.raw(pend - 1).eq_ignore_ascii_case("ARRAY"))
        {
            if lx.raw(pend - 1) == "]" {
                while pend > type_start && lx.raw(pend - 1) != "[" {
                    pend -= 1;
                }
            }
            pend -= 1;
        }
        let pre = lx.full(type_start, pend).to_owned();
        let name = if pre.starts_with('"') {
            full
        } else {
            let alias = convert_alias(&pre);
            if alias != pre {
                full.replacen(&pre, &alias, 1)
            } else {
                full
            }
        };
        let _ = setof;
        // schema-qualified non-builtin type
        let dep = if pend >= type_start + 3
            && lx.raw(type_start + 1) == "."
            && lx.is_ident_tok(type_start)
        {
            let s = lx.text_of(type_start);
            let mut n = lx.text_of(type_start + 2);
            if n.ends_with("%TYPE") {
                n.truncate(n.len() - 5);
            }
            Some((s, n))
        } else {
            None
        };
        Ok(DataType { name, dep })
    }

    fn add_type_dep(&mut self, id: Id, dt: &DataType) {
        if let Some((s, n)) = &dt.dep {
            self.add_dep(id, Some(s), Some(n), None, Kind::Type);
        }
    }

    // ------------------------------------------------------------ tables

    fn create_table(&mut self) -> Res<()> {
        let c = &mut self.cur;
        let mut logged = true;
        loop {
            if c.eat("GLOBAL") || c.eat("LOCAL") || c.eat("TEMP") || c.eat("TEMPORARY") {
                continue;
            }
            if c.eat("UNLOGGED") {
                logged = false;
                continue;
            }
            break;
        }
        c.expect("TABLE")?;
        c.eat_seq(&["IF", "NOT", "EXISTS"]);
        let parts = c.qname()?;
        let (schema_name, table_name) = Self::split_name(&parts);
        let schema = self.schema_id(schema_name.as_deref())?;
        let schema_name = schema_name.unwrap_or_default();
        let tid;
        if self.cur.eat("OF") {
            let dt = self.data_type(&[
                "(",
                "WITH",
                "WITHOUT",
                "TABLESPACE",
                "PARTITION",
                "USING",
                "ON",
            ])?;
            tid = self.db.alloc(
                Kind::Table,
                &table_name,
                Body::Table(Box::new(Table::new(TableKind::Typed {
                    of_type: dt.name.clone(),
                }))),
            );
            if self.cur.is("(") {
                self.type_columns(tid, &schema_name)?;
            }
            self.add_type_dep(tid, &dt);
        } else if self.cur.eat_seq(&["PARTITION", "OF"]) {
            let parent = self.cur.qname()?;
            tid = self.db.alloc(
                Kind::Table,
                &table_name,
                Body::Table(Box::new(Table::new(TableKind::Partition {
                    bounds: String::new(),
                }))),
            );
            if self.cur.is("(") {
                self.type_columns(tid, &schema_name)?;
            }
            let a = self.cur.pos;
            if self.cur.eat("DEFAULT") {
            } else {
                self.cur.expect("FOR")?;
                self.cur.expect("VALUES")?;
                self.skip_bound()?;
            }
            let bounds = self.lx().full(a, self.cur.pos).to_owned();
            if let Body::Table(t) = &mut self.db.obj_mut(tid).body {
                t.tkind = TableKind::Partition { bounds };
            }
            self.add_inherit(tid, &parent)?;
        } else {
            tid = self.db.alloc(
                Kind::Table,
                &table_name,
                Body::Table(Box::new(Table::new(TableKind::Simple))),
            );
            self.define_columns(tid, &schema_name)?;
        }
        self.regular_table_options(tid, logged)?;
        self.add_child(schema, tid)?;
        // identity sequences: parent is the schema
        let cols = self.db.obj(tid).columns.clone();
        for col in cols {
            if let Body::Column(cd) = &self.db.obj(col).body
                && let Some(seq) = cd.sequence
            {
                if let Body::Sequence(s) = &mut self.db.obj_mut(seq).body {
                    s.logged = logged;
                }
                self.db.obj_mut(seq).parent = Some(schema);
            }
        }
        Ok(())
    }

    fn skip_bound(&mut self) -> Res<()> {
        // FOR VALUES IN (...) | FROM (...) TO (...) | WITH (...)
        while !self.cur.at_end() && !self.cur.is("WITH")
            || self.cur.is_at(1, "(") && self.cur.is("WITH")
        {
            if self.cur.is("(") {
                self.cur.parens()?;
                if !(self.cur.is("TO")) {
                    if self.cur.is("WITH") && !self.cur.is_at(1, "(") {
                        break;
                    }
                    if !self.cur.is("TO") && !self.cur.is("(") {
                        break;
                    }
                }
            } else {
                self.cur.bump();
            }
        }
        Ok(())
    }

    fn regular_table_options(&mut self, tid: Id, logged: bool) -> Res<()> {
        let mut has_oids: Option<bool> = None;
        let mut options: Vec<(String, String)> = Vec::new();
        let mut tablespace = None;
        let mut partition_by = None;
        let mut method = None;
        while !self.cur.at_end() {
            if self.cur.eat_seq(&["PARTITION", "BY"]) {
                let a = self.cur.pos;
                while !self.cur.at_end() && !self.cur.is("(") {
                    self.cur.bump();
                }
                self.cur.parens()?;
                partition_by = Some(self.lx().full(a, self.cur.pos).to_owned());
            } else if self.cur.eat("USING") {
                method = Some(self.cur.ident()?);
            } else if self.cur.eat_seq(&["WITHOUT", "OIDS"]) {
                has_oids = Some(false);
            } else if self.cur.eat_seq(&["WITH", "OIDS"]) {
                has_oids = Some(true);
            } else if self.cur.eat("WITH") {
                let (a, b) = self.cur.parens()?;
                for (s, e) in self.cur.split_commas(a, b) {
                    let (key, value) = self.storage_param(s, e);
                    if key.eq_ignore_ascii_case("OIDS") {
                        if value.eq_ignore_ascii_case("TRUE")
                            || value.eq_ignore_ascii_case("'TRUE'")
                        {
                            has_oids = Some(true);
                        }
                    } else if let Some(k) = key.strip_prefix("toast.") {
                        map_put(&mut options, format!("toast.{}", quote(k)), value);
                    } else {
                        map_put(&mut options, quote(&key), value);
                    }
                }
            } else if self.cur.eat("TABLESPACE") {
                tablespace = Some(self.cur.ident()?);
            } else {
                self.cur.bump();
            }
        }
        let st_tablespace = self.state.tablespace.clone();
        let st_oids = self.state.oids.clone();
        let st_method = self.state.access_method.clone();
        if let Body::Table(t) = &mut self.db.obj_mut(tid).body {
            t.logged = logged;
            t.options = options;
            t.tablespace = tablespace.or(st_tablespace);
            match has_oids {
                Some(v) => t.has_oids = v,
                None => t.has_oids = st_oids.is_some(),
            }
            t.partition_by = partition_by;
            if let Some(m) = method {
                t.method = m;
            } else if let Some(m) = st_method
                && t.partition_by.is_none()
            {
                t.method = m;
            }
        }
        Ok(())
    }

    /// `storage_parameter_option`: `name[=value]` as `getText()`s.
    fn storage_param(&self, a: usize, b: usize) -> (String, String) {
        let lx = self.lx();
        match (a..b).find(|&i| lx.raw(i) == "=") {
            Some(eq) => (lx.get_text(a, eq), lx.get_text(eq + 1, b)),
            None => (lx.get_text(a, b), String::new()),
        }
    }

    fn define_columns(&mut self, tid: Id, schema: &str) -> Res<()> {
        let (a, b) = self.cur.parens()?;
        let items = self.cur.split_commas(a, b);
        let after = self.cur.pos;
        for (s, e) in items {
            self.cur.pos = s;
            let save_end = self.cur.end;
            self.cur.end = e;
            if self.is_table_constraint_start() {
                self.table_constraint(tid, schema, None)?;
            } else if !self.cur.is("LIKE") {
                let name = self.cur.ident()?;
                self.column_definition(tid, schema, &name, true)?;
            }
            self.cur.end = save_end;
        }
        self.cur.pos = after;
        if self.cur.eat("INHERITS") {
            let (a, b) = self.cur.parens()?;
            let after = self.cur.pos;
            for (s, e) in self.cur.split_commas(a, b) {
                self.cur.pos = s;
                let save = self.cur.end;
                self.cur.end = e;
                let q = self.cur.qname()?;
                self.cur.end = save;
                self.add_inherit(tid, &q)?;
            }
            self.cur.pos = after;
        }
        Ok(())
    }

    fn type_columns(&mut self, tid: Id, schema: &str) -> Res<()> {
        let (a, b) = self.cur.parens()?;
        let after = self.cur.pos;
        for (s, e) in self.cur.split_commas(a, b) {
            self.cur.pos = s;
            let save = self.cur.end;
            self.cur.end = e;
            if self.is_table_constraint_start() {
                self.table_constraint(tid, schema, None)?;
            } else {
                let name = self.cur.ident()?;
                self.cur.eat_seq(&["WITH", "OPTIONS"]);
                self.column_definition(tid, schema, &name, false)?;
            }
            self.cur.end = save;
        }
        self.cur.pos = after;
        Ok(())
    }

    fn is_table_constraint_start(&self) -> bool {
        let c = &self.cur;
        c.is("CONSTRAINT")
            || c.is("CHECK")
            || c.is("UNIQUE")
            || c.is("PRIMARY")
            || c.is("FOREIGN")
            || c.is("EXCLUDE")
            || (c.is("NOT") && c.is_at(1, "NULL"))
    }

    fn add_inherit(&mut self, tid: Id, q: &[String]) -> Res<()> {
        let (s, n) = Self::split_name(q);
        let s = Some(s.ok_or_else(|| format!("Schema name is missing for {n}"))?);
        if let Body::Table(t) = &mut self.db.obj_mut(tid).body {
            t.inherits.push(Inherits {
                schema: s.clone(),
                table: n.clone(),
            });
        }
        self.add_dep(tid, s.as_deref(), Some(&n), None, Kind::Table);
        Ok(())
    }

    fn table_name(&self, tid: Id) -> String {
        self.db.obj(tid).name.clone()
    }

    /// `addColumn`: a column definition after its name.
    fn column_definition(&mut self, tid: Id, schema: &str, name: &str, with_type: bool) -> Res<Id> {
        let mut col = Column::default();
        let cid = self.db.alloc(Kind::Column, name, Body::None);
        if with_type && !self.cur.at_end() && !self.is_col_stop() {
            let dt = self.data_type(COL_STOPS)?;
            col.type_ = Some(dt.name.clone());
            self.add_type_dep(cid, &dt);
        }
        self.db.obj_mut(cid).body = Body::Column(Box::new(col));
        self.db.objs[cid].parent = Some(tid);
        let mut table_constraints = Vec::new();
        while !self.cur.at_end() {
            if self.cur.eat("COLLATE") {
                let a = self.cur.pos;
                let q = self.cur.qname()?;
                let text = self.lx().full(a, self.cur.pos).to_owned();
                self.col_mut(cid).collation = Some(text);
                let (s, n) = Self::split_name(&q);
                self.add_dep(cid, s.as_deref(), Some(&n), None, Kind::Collation);
            } else if self.cur.eat("COMPRESSION") {
                if !self.cur.eat("DEFAULT") {
                    let m = self.cur.ident()?;
                    self.col_mut(cid).compression = Some(m);
                }
            } else if self.cur.eat("STORAGE") {
                let s = self.lx().raw(self.cur.bump()).to_owned();
                self.col_mut(cid).storage = Some(s);
            } else if self.cur.eat("OPTIONS") {
                let (a, b) = self.cur.parens()?;
                let is_foreign = matches!(&self.db.obj(tid).body, Body::Table(t) if t.is_foreign());
                if is_foreign {
                    for (s, e) in self.cur.split_commas(a, b) {
                        let key = self.lx().text_of(s);
                        let value = if e > s + 1 {
                            self.lx().get_text(s + 1, e)
                        } else {
                            String::new()
                        };
                        map_put(&mut self.col_mut(cid).f_options, quote(&key), value);
                    }
                }
            } else {
                if let Some(c) = self.column_constraint(tid, cid, schema)? {
                    table_constraints.push(c);
                }
            }
        }
        self.add_child(tid, cid)?;
        for c in table_constraints {
            self.add_child(tid, c)?;
        }
        Ok(cid)
    }

    fn is_col_stop(&self) -> bool {
        COL_STOPS.iter().any(|s| self.cur.is(s))
    }

    fn col_mut(&mut self, cid: Id) -> &mut Column {
        match &mut self.db.obj_mut(cid).body {
            Body::Column(c) => c,
            _ => unreachable!("column"),
        }
    }

    /// One `constraint_common` on a column; returns a table constraint to add.
    fn column_constraint(&mut self, tid: Id, cid: Id, schema: &str) -> Res<Option<Id>> {
        let tname = self.table_name(tid);
        let cname = self.db.obj(cid).name.clone();
        let con_name = if self.cur.eat("CONSTRAINT") {
            Some(self.cur.ident()?)
        } else {
            None
        };
        if self.cur.eat("DEFAULT") {
            let (a, b) = self.cur.until(COL_STOPS);
            let text = self.lx().expression_text(a, b);
            self.col_mut(cid).default_value = Some(text);
            self.launch(cid, LaunchKind::Vex, (a, b));
        } else if self.cur.is("NOT") && self.cur.is_at(1, "NULL") {
            self.cur.pos += 2;
            let no_inherit = self.cur.eat_seq(&["NO", "INHERIT"]);
            let not_valid = self.cur.eat_seq(&["NOT", "VALID"]);
            self.add_not_null(cid, &tname, con_name.as_deref(), no_inherit, not_valid);
        } else if self.cur.eat("NULL") {
        } else if self.cur.eat("REFERENCES") {
            let name = con_name
                .clone()
                .unwrap_or_else(|| default_object_name(&tname, Some(&cname), "fkey"));
            let mut fk = Fk::default();
            let mut deps = Vec::new();
            self.fk_tail(&mut fk, &mut deps, Some(&cname), schema, &tname)?;
            let id = self.finish_constraint((name, Constraint::new(ConKind::Fk(fk))), tid)?;
            for d in deps {
                self.db.obj_mut(id).add_dep(d);
            }
            return Ok(Some(id));
        } else if self.cur.is("UNIQUE") || self.cur.is("PRIMARY") {
            let primary = self.cur.is("PRIMARY");
            let name = con_name.clone().unwrap_or_else(|| {
                if primary {
                    default_object_name(&tname, None, "pkey")
                } else {
                    default_object_name(&tname, Some(&cname), "key")
                }
            });
            let mut c = Constraint::pk(primary);
            let mut deps = Vec::new();
            self.pk_body(&mut c, &mut deps, Some(&cname), schema, &tname)?;
            if primary {
                self.add_not_null(cid, &tname, None, false, false);
            }
            let id = self.finish_constraint((name, c), tid)?;
            for d in deps {
                self.db.obj_mut(id).add_dep(d);
            }
            return Ok(Some(id));
        } else if self.cur.eat("CHECK") {
            let name = con_name
                .clone()
                .unwrap_or_else(|| default_object_name(&tname, Some(&cname), "check"));
            let (a, b) = self.cur.parens()?;
            let expr = format!("({})", self.lx().full(a, b));
            let inherit = !self.cur.eat_seq(&["NO", "INHERIT"]);
            let c = Constraint::new(ConKind::Check {
                inherit,
                expression: expr,
            });
            let id = self.finish_constraint((name, c), tid)?;
            self.launch(id, LaunchKind::Constraint, (a, b));
            return Ok(Some(id));
        } else if self.cur.eat("GENERATED") {
            if self.cur.eat("ALWAYS") {
                if self.cur.eat("AS") {
                    if self.cur.eat("IDENTITY") {
                        self.identity(tid, cid, "ALWAYS")?;
                    } else {
                        let (a, b) = self.cur.parens()?;
                        let stored = self.cur.eat("STORED");
                        if !stored {
                            self.cur.eat("VIRTUAL");
                        }
                        let text = self.lx().expression_text(a, b);
                        let c = self.col_mut(cid);
                        c.generation_option =
                            Some(if stored { "STORED" } else { "VIRTUAL" }.into());
                        c.default_value = Some(text);
                        self.launch(cid, LaunchKind::Vex, (a, b));
                    }
                }
            } else {
                self.cur.expect("BY")?;
                self.cur.expect("DEFAULT")?;
                self.cur.expect("AS")?;
                self.cur.expect("IDENTITY")?;
                self.identity(tid, cid, "BY DEFAULT")?;
            }
        } else {
            return Err(format!(
                "unsupported column clause at '{}'",
                self.cur.context()
            ));
        }
        // trailing deferrable options belong to the (dropped) constraint
        self.constraint_tail(&mut Constraint::new(ConKind::NotNull { no_inherit: false }));
        Ok(None)
    }

    fn add_not_null(
        &mut self,
        cid: Id,
        tname: &str,
        name: Option<&str>,
        no_inherit: bool,
        not_valid: bool,
    ) {
        let cname = self.db.obj(cid).name.clone();
        let name = name
            .map(str::to_owned)
            .unwrap_or_else(|| default_object_name(tname, Some(&cname), "not_null"));
        let mut c = Constraint::new(ConKind::NotNull { no_inherit });
        c.not_valid = not_valid;
        let id = self
            .db
            .alloc(Kind::Constraint, &name, Body::Constraint(Box::new(c)));
        self.db.objs[id].parent = Some(cid);
        self.col_mut(cid).not_null = Some(id);
    }

    fn identity(&mut self, tid: Id, cid: Id, kind: &str) -> Res<()> {
        let tname = self.table_name(tid);
        let cname = self.db.obj(cid).name.clone();
        let mut name = default_object_name(&tname, Some(&cname), "seq");
        let mut seq = Sequence::default();
        if let Some(t) = &self.col_mut(cid).type_.clone() {
            seq.set_data_type(t);
        }
        if self.cur.is("(") {
            let (a, b) = self.cur.parens()?;
            let after = self.cur.pos;
            self.cur.pos = a;
            let save = self.cur.end;
            self.cur.end = b;
            if let Some(n) = self.sequence_body(&mut seq)? {
                name = n;
            }
            self.cur.end = save;
            self.cur.pos = after;
        } else {
            seq.set_min_max_inc(1, None, None, 0);
        }
        let sid = self
            .db
            .alloc(Kind::Sequence, &name, Body::Sequence(Box::new(seq)));
        let c = self.col_mut(cid);
        c.sequence = Some(sid);
        c.identity_type = Some(kind.to_owned());
        Ok(())
    }

    /// `PgCreateSequence.fillSequence`; returns `SEQUENCE NAME`'s last part.
    fn sequence_body(&mut self, seq: &mut Sequence) -> Res<Option<String>> {
        let mut inc: i64 = 1;
        let mut max = None;
        let mut min = None;
        let mut name = None;
        let num = |p: &mut Self| -> Res<String> {
            let a = p.cur.pos;
            if p.cur.is("-") || p.cur.is("+") {
                p.cur.bump();
            }
            p.cur.bump();
            Ok(p.lx().get_text(a, p.cur.pos))
        };
        let parse = |s: &str| s.parse::<i64>().map_err(|e| format!("{e}: {s}"));
        while !self.cur.at_end() {
            if self.cur.eat("AS") {
                let t = self.lx().text_of(self.cur.bump());
                seq.set_data_type(&t);
            } else if self.cur.eat_seq(&["SEQUENCE", "NAME"]) {
                let q = self.cur.qname()?;
                name = Some(q[q.len() - 1].clone());
            } else if self.cur.eat("INCREMENT") {
                self.cur.eat("BY");
                inc = parse(&num(self)?)?;
            } else if self.cur.eat_seq(&["NO", "MINVALUE"]) || self.cur.eat_seq(&["NO", "MAXVALUE"])
            {
            } else if self.cur.eat("MINVALUE") {
                min = Some(parse(&num(self)?)?);
            } else if self.cur.eat("MAXVALUE") {
                max = Some(parse(&num(self)?)?);
            } else if self.cur.eat("START") {
                self.cur.eat("WITH");
                seq.start_with = Some(num(self)?);
            } else if self.cur.eat("CACHE") {
                seq.cache = Some(num(self)?);
            } else if self.cur.eat_seq(&["NO", "CYCLE"]) {
                seq.cycle = false;
            } else if self.cur.eat("CYCLE") {
                seq.cycle = true;
            } else if self.cur.eat_seq(&["OWNED", "BY"]) {
                let q = self.cur.qname()?;
                if !(q.len() == 1 && q[0].eq_ignore_ascii_case("none")) {
                    let n = q.len();
                    let get = |i: usize| {
                        if n > i {
                            Some(q[n - 1 - i].as_str())
                        } else {
                            None
                        }
                    };
                    seq.owned_by = Some(ObjRef::new(get(2), get(1), get(0), Kind::Column));
                }
            } else {
                self.cur.bump();
            }
        }
        let dt = seq.data_type.clone();
        let _ = dt;
        seq.set_min_max_inc(inc, max, min, 0);
        Ok(name)
    }

    fn constraint_tail(&mut self, c: &mut Constraint) {
        loop {
            if self.cur.eat_seq(&["NOT", "VALID"]) {
                c.not_valid = true;
            } else if self.cur.eat_seq(&["NOT", "DEFERRABLE"]) {
                c.deferrable = false;
            } else if self.cur.eat("DEFERRABLE") {
                c.deferrable = true;
            } else if self.cur.eat_seq(&["INITIALLY", "DEFERRED"]) {
                c.initially = true;
            } else if self.cur.eat_seq(&["INITIALLY", "IMMEDIATE"]) {
                c.initially = false;
            } else if self.cur.eat_seq(&["NOT", "ENFORCED"]) {
                c.not_enforced = true;
            } else if self.cur.eat("ENFORCED") {
                c.not_enforced = false;
            } else {
                break;
            }
        }
    }

    fn finish_constraint(&mut self, (name, mut c): (String, Constraint), tid: Id) -> Res<Id> {
        self.constraint_tail(&mut c);
        let _ = tid;
        Ok(self
            .db
            .alloc(Kind::Constraint, &name, Body::Constraint(Box::new(c))))
    }

    fn name_list(&mut self) -> Res<Vec<String>> {
        let (a, b) = self.cur.parens()?;
        let after = self.cur.pos;
        let mut out = Vec::new();
        for (s, e) in self.cur.split_commas(a, b) {
            self.cur.pos = s;
            let save = self.cur.end;
            self.cur.end = e;
            let q = self.cur.qname()?;
            out.push(q[q.len() - 1].clone());
            self.cur.end = save;
        }
        self.cur.pos = after;
        Ok(out)
    }

    fn fk_tail(
        &mut self,
        fk: &mut Fk,
        deps: &mut Vec<ObjRef>,
        column: Option<&str>,
        schema: &str,
        table: &str,
    ) -> Res<()> {
        let q = self.cur.qname()?;
        let (rs, rt) = Self::split_name(&q);
        if rs.is_none() && column.is_some() {
            while !self.cur.at_end()
                && !self.cur.is("DEFERRABLE")
                && !self.cur.is("INITIALLY")
                && !self.cur.is("NOT")
            {
                self.cur.bump();
            }
            return Ok(());
        }
        fk.foreign_schema = rs.clone();
        fk.foreign_table = rt.clone();
        if let Some(s) = &rs
            && !is_system_schema(s)
        {
            deps.push(ObjRef::obj(s, &rt, Kind::Table));
        }
        if let Some(c) = column {
            fk.columns.push(c.to_owned());
            deps.push(ObjRef::sub(schema, table, c, Kind::Column));
        }
        if self.cur.is("(") {
            let (a, b) = self.cur.parens()?;
            let after = self.cur.pos;
            let items = self.cur.split_commas(a, b);
            for (s, e) in items {
                self.cur.pos = s;
                let save = self.cur.end;
                self.cur.end = e;
                let period = self.cur.eat("PERIOD");
                let q = self.cur.qname()?;
                let col = q[q.len() - 1].clone();
                self.cur.end = save;
                if period {
                    fk.period_ref_column = Some(col.clone());
                } else {
                    fk.refs.push(col.clone());
                }
                if let Some(s) = &rs {
                    deps.push(ObjRef::sub(s, &rt, &col, Kind::Column));
                }
            }
            self.cur.pos = after;
        }
        loop {
            if self.cur.eat("MATCH") {
                if self.cur.eat("FULL") {
                    fk.match_ = Some("FULL".into());
                } else if self.cur.eat("SIMPLE") {
                    fk.match_ = Some("SIMPLE".into());
                } else {
                    self.cur.eat("PARTIAL");
                }
            } else if self.cur.eat("ON") {
                let delete = self.cur.eat("DELETE");
                if !delete {
                    self.cur.expect("UPDATE")?;
                }
                let action = if self.cur.eat("CASCADE") {
                    Some("CASCADE".to_owned())
                } else if self.cur.eat("RESTRICT") {
                    Some("RESTRICT".to_owned())
                } else if self.cur.eat_seq(&["SET", "NULL"]) {
                    Some("SET NULL".to_owned())
                } else if self.cur.eat_seq(&["SET", "DEFAULT"]) {
                    Some("SET DEFAULT".to_owned())
                } else {
                    self.cur.eat_seq(&["NO", "ACTION"]);
                    None
                };
                if delete {
                    fk.del_action = action;
                    if self.cur.is("(") {
                        fk.del_act_cols = self.name_list()?;
                    }
                } else {
                    fk.upd_action = action;
                }
            } else {
                break;
            }
        }
        Ok(())
    }

    fn pk_body(
        &mut self,
        c: &mut Constraint,
        deps: &mut Vec<ObjRef>,
        column: Option<&str>,
        schema: &str,
        table: &str,
    ) -> Res<()> {
        let ConKind::Pk(pk) = &mut c.kind else {
            return Ok(());
        };
        if self.cur.eat("PRIMARY") {
            self.cur.expect("KEY")?;
        } else {
            self.cur.expect("UNIQUE")?;
            if self.cur.eat("NULLS") {
                pk.distinct = self.cur.eat("NOT");
                self.cur.expect("DISTINCT")?;
            }
        }
        if let Some(col) = column {
            pk.columns.push(col.to_owned());
            deps.push(ObjRef::sub(schema, table, col, Kind::Column));
        } else {
            let (a, b) = self.cur.parens()?;
            let after = self.cur.pos;
            for (s, e) in self.cur.split_commas(a, b) {
                self.cur.pos = s;
                let save = self.cur.end;
                self.cur.end = e;
                let q = self.cur.qname()?;
                let col = q[q.len() - 1].clone();
                let without = self.cur.eat_seq(&["WITHOUT", "OVERLAPS"]);
                self.cur.end = save;
                deps.push(ObjRef::sub(schema, table, &col, Kind::Column));
                if without {
                    pk.without_overlaps = Some(col);
                } else {
                    pk.columns.push(col);
                }
            }
            self.cur.pos = after;
        }
        let (includes, params, tablespace) = self.index_parameters(deps, schema, table)?;
        pk.includes = includes;
        pk.params = params;
        if tablespace.is_some() {
            pk.tablespace = tablespace;
        }
        Ok(())
    }

    /// `index_parameters`: INCLUDE, WITH, USING INDEX TABLESPACE.
    fn index_parameters(
        &mut self,
        deps: &mut Vec<ObjRef>,
        schema: &str,
        table: &str,
    ) -> Res<IndexParams> {
        let mut includes = Vec::new();
        let mut params = Vec::new();
        let mut tablespace = None;
        if self.cur.eat("INCLUDE") {
            includes = self.name_list()?;
            for i in &includes {
                deps.push(ObjRef::sub(schema, table, i, Kind::Column));
            }
        }
        if self.cur.is("WITH") && self.cur.is_at(1, "(") {
            self.cur.bump();
            let (a, b) = self.cur.parens()?;
            for (s, e) in self.cur.split_commas(a, b) {
                let lx = self.lx();
                let (k, v) = match (s..e).find(|&i| lx.raw(i) == "=") {
                    Some(eq) => (lx.get_text(s, eq), lx.get_text(eq + 1, e)),
                    None => (lx.get_text(s, e), String::new()),
                };
                params.push((k, v));
            }
        }
        if self.cur.eat_seq(&["USING", "INDEX", "TABLESPACE"]) {
            tablespace = Some(self.cur.ident()?);
        }
        Ok((includes, params, tablespace))
    }

    /// A table-level `constraint_common` (CREATE TABLE item or ALTER TABLE ADD).
    fn table_constraint(
        &mut self,
        tid: Id,
        schema: &str,
        alter_tablespace: Option<String>,
    ) -> Res<Option<Id>> {
        let tname = self.table_name(tid);
        let name = if self.cur.eat("CONSTRAINT") {
            self.cur.ident()?
        } else {
            String::new()
        };
        if self.cur.is("NOT") && self.cur.is_at(1, "NULL") {
            self.cur.pos += 2;
            let q = self.cur.qname()?;
            let col = q[q.len() - 1].clone();
            let no_inherit = self.cur.eat_seq(&["NO", "INHERIT"]);
            let not_valid = self.cur.eat_seq(&["NOT", "VALID"]);
            let cid = match self.db.st(tid).column(&col) {
                Some(c) => c.id,
                None => {
                    let is_part =
                        matches!(&self.db.obj(tid).body, Body::Table(t) if t.is_partition());
                    if !is_part {
                        return Err(format!("column {col} not found"));
                    }
                    let id = self
                        .db
                        .alloc(Kind::Column, &col, Body::Column(Box::default()));
                    self.add_child(tid, id)?;
                    id
                }
            };
            let n = if name.is_empty() {
                None
            } else {
                Some(name.as_str())
            };
            self.add_not_null(cid, &tname, n, no_inherit, not_valid);
            return Ok(None);
        }
        let mut deps = Vec::new();
        let mut launch = None;
        let mut c = if self.cur.is("PRIMARY") || self.cur.is("UNIQUE") {
            let mut c = Constraint::pk(self.cur.is("PRIMARY"));
            self.pk_body(&mut c, &mut deps, None, schema, &tname)?;
            c
        } else if self.cur.eat("FOREIGN") {
            self.cur.expect("KEY")?;
            let mut fk = Fk::default();
            let (a, b) = self.cur.parens()?;
            let after = self.cur.pos;
            for (s, e) in self.cur.split_commas(a, b) {
                self.cur.pos = s;
                let save = self.cur.end;
                self.cur.end = e;
                let period = self.cur.eat("PERIOD");
                let q = self.cur.qname()?;
                let col = q[q.len() - 1].clone();
                self.cur.end = save;
                deps.push(ObjRef::sub(schema, &tname, &col, Kind::Column));
                if period {
                    fk.period_column = Some(col);
                } else {
                    fk.columns.push(col);
                }
            }
            self.cur.pos = after;
            self.cur.expect("REFERENCES")?;
            // the referenced table goes first in the dependency set
            let mut fdeps = Vec::new();
            self.fk_tail(&mut fk, &mut fdeps, None, schema, &tname)?;
            let mut all = Vec::new();
            if let Some(first) = fdeps.first() {
                all.push(first.clone());
            }
            all.append(&mut deps);
            all.extend(fdeps.into_iter().skip(1));
            deps = all;
            Constraint::new(ConKind::Fk(fk))
        } else if self.cur.eat("CHECK") {
            let (a, b) = self.cur.parens()?;
            let expr = self.lx().full(a, b).to_owned();
            let inherit = !self.cur.eat_seq(&["NO", "INHERIT"]);
            launch = Some((a, b));
            Constraint::new(ConKind::Check {
                inherit,
                expression: expr,
            })
        } else if self.cur.eat("EXCLUDE") {
            let mut ex = Exclude::default();
            if self.cur.eat("USING") {
                ex.index_method = Some(self.lx().text_of(self.cur.bump()));
            }
            let (a, b) = self.cur.parens()?;
            let after = self.cur.pos;
            for (s, e) in self.cur.split_commas(a, b) {
                let lx = self.lx();
                let with = (s..e)
                    .rev()
                    .find(|&i| lx.raw(i).eq_ignore_ascii_case("WITH"))
                    .unwrap_or(e);
                let mut col = self.simple_column(s, with)?;
                col.operator = Some(lx.get_text(with + 1, e));
                ex.columns.push(col);
                launch.get_or_insert((s, with));
            }
            self.cur.pos = after;
            let (includes, params, tablespace) =
                self.index_parameters(&mut deps, schema, &tname)?;
            ex.includes = includes;
            ex.params = params;
            ex.tablespace = tablespace;
            if self.cur.eat("WHERE") {
                let (a, b) = self.cur.parens()?;
                ex.predicate = Some(self.lx().full(a - 1, b + 1).to_owned());
            }
            Constraint::new(ConKind::Exclude(ex))
        } else {
            return Err(format!(
                "unsupported table constraint at '{}'",
                self.cur.context()
            ));
        };
        if let Some(ts) = alter_tablespace.or_else(|| self.state.tablespace.clone()) {
            match &mut c.kind {
                ConKind::Pk(p) if p.tablespace.is_none() => p.tablespace = Some(ts),
                ConKind::Exclude(e) if e.tablespace.is_none() => e.tablespace = Some(ts),
                _ => {}
            }
        }
        self.constraint_tail(&mut c);
        let id = self
            .db
            .alloc(Kind::Constraint, &name, Body::Constraint(Box::new(c)));
        for d in deps {
            self.db.obj_mut(id).add_dep(d);
        }
        self.add_child(tid, id)?;
        if let Some(r) = launch {
            self.launch(id, LaunchKind::Constraint, r);
        }
        Ok(Some(id))
    }

    /// `index_column` / `fillSimpleColumns` for one item `[a, b)`.
    fn simple_column(&mut self, a: usize, b: usize) -> Res<SimpleColumn> {
        let lx = self.lx();
        let mut end = b;
        let mut col = SimpleColumn::default();
        // NULLS FIRST/LAST
        if end >= a + 2 && lx.raw(end - 2).eq_ignore_ascii_case("NULLS") {
            let first = lx.raw(end - 1).eq_ignore_ascii_case("FIRST");
            end -= 2;
            let desc = end > a && lx.raw(end - 1).eq_ignore_ascii_case("DESC");
            if desc && !first {
                col.nulls_ordering = Some(" NULLS LAST".into());
            } else if !desc && first {
                col.nulls_ordering = Some(" NULLS FIRST".into());
            }
        }
        if end > a && lx.raw(end - 1).eq_ignore_ascii_case("DESC") {
            col.desc = true;
            end -= 1;
        } else if end > a && lx.raw(end - 1).eq_ignore_ascii_case("ASC") {
            end -= 1;
        }
        // expression: a parenthesized expr, a function call, or a name; then COLLATE, opclass
        let mut i = a;
        let mut depth = 0;
        let mut expr_end = a;
        while i < end {
            match lx.raw(i) {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => {}
            }
            i += 1;
            if depth == 0 {
                expr_end = i;
                // a name followed by "(" is a function call: keep going
                if i < end && lx.raw(i) == "(" {
                    continue;
                }
                if i < end && lx.raw(i) == "." {
                    i += 1;
                    continue;
                }
                break;
            }
        }
        let mut rest = expr_end;
        if rest < end && lx.raw(rest).eq_ignore_ascii_case("COLLATE") {
            let cs = rest + 1;
            let mut ce = cs + 1;
            while ce + 1 < end && lx.raw(ce) == "." {
                ce += 2;
            }
            col.name = lx.full(a, expr_end).to_owned();
            col.collation = Some(lx.full(cs, ce).to_owned());
            rest = ce;
        } else {
            col.name = lx.full(a, expr_end).to_owned();
        }
        if rest < end {
            let mut oc_end = rest + 1;
            while oc_end + 1 < end && lx.raw(oc_end) == "." {
                oc_end += 2;
            }
            col.op_class = Some(lx.get_text(rest, oc_end));
            if oc_end < end && lx.raw(oc_end) == "(" {
                let inner = (oc_end + 1, end - 1);
                for (s, e) in self.cur.split_commas(inner.0, inner.1) {
                    if let Some(eq) = (s..e).find(|&k| lx.raw(k) == "=") {
                        col.op_class_params
                            .push((lx.get_text(s, eq), lx.get_text(eq + 1, e)));
                    }
                }
            }
        }
        Ok(col)
    }

    fn alter_table(&mut self) -> Res<()> {
        self.cur.eat_seq(&["IF", "EXISTS"]);
        self.cur.eat("ONLY");
        let q = self.cur.qname()?;
        self.cur.eat("*");
        let (s, n) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        let schema_name = s.unwrap_or_default();
        if self.cur.eat_seq(&["ATTACH", "PARTITION"]) {
            let pq = self.cur.qname()?;
            let (_, pn) = Self::split_name(&pq);
            let a = self.cur.pos;
            if !self.cur.eat("DEFAULT") {
                self.cur.expect("FOR")?;
                self.cur.expect("VALUES")?;
                self.skip_bound()?;
            }
            let bounds = self.lx().full(a, self.cur.pos).to_owned();
            let id = self.db.alloc(
                Kind::Table,
                &pn,
                Body::Table(Box::new(Table::new(TableKind::Partition { bounds }))),
            );
            self.add_inherit(id, &q)?;
            if let Some(old) = self.db.st(schema).child(&pn, Kind::Table).map(|t| t.id) {
                self.db.remove_child(schema, old);
            }
            return self.add_child(schema, id);
        }
        let (a, b) = (self.cur.pos, self.cur.end);
        for (s, e) in self.cur.split_commas(a, b) {
            self.cur.pos = s;
            self.cur.end = e;
            self.table_action(schema, &schema_name, &n)?;
        }
        Ok(())
    }

    fn table_of(&self, schema: Id, name: &str) -> Res<Id> {
        self.db
            .st(schema)
            .child(name, Kind::Table)
            .map(|t| t.id)
            .ok_or_else(|| format!("table {name} not found"))
    }

    fn table_action(&mut self, schema: Id, schema_name: &str, tname: &str) -> Res<()> {
        let c = &mut self.cur;
        if c.eat_seq(&["OWNER", "TO"]) {
            let owner = self.cur.ident()?;
            if !self.settings.ignore_privileges
                && let Some(r) = self.db.st(schema).relation(tname)
            {
                let id = r.id;
                self.db.obj_mut(id).owner = Some(owner);
            }
            return Ok(());
        }
        if c.eat_seq(&["CLUSTER", "ON"]) {
            let iname = self.cur.ident()?;
            let cont = self
                .db
                .st(schema)
                .relation(tname)
                .map(|r| r.id)
                .ok_or("relation not found")?;
            if let Some(con) = self
                .db
                .st(cont)
                .child(&iname, Kind::Constraint)
                .map(|x| x.id)
            {
                if let Body::Constraint(k) = &mut self.db.obj_mut(con).body
                    && let ConKind::Pk(p) = &mut k.kind
                {
                    p.clustered = true;
                }
            } else if let Some(i) = self.db.st(cont).child(&iname, Kind::Index).map(|x| x.id)
                && let Body::Index(ix) = &mut self.db.obj_mut(i).body
            {
                ix.clustered = true;
            }
            return Ok(());
        }
        let tid = self.table_of(schema, tname)?;
        if self.cur.eat("ADD") {
            if self.is_table_constraint_start() {
                let ts = self.state.tablespace.clone();
                self.table_constraint(tid, schema_name, ts)?;
                return Ok(());
            }
            self.cur.eat("COLUMN");
            self.cur.eat_seq(&["IF", "NOT", "EXISTS"]);
            let name = self.cur.ident()?;
            self.column_definition(tid, schema_name, &name, true)?;
            return Ok(());
        }
        if self.cur.eat("ALTER") {
            self.cur.eat("COLUMN");
            let col = self.cur.ident()?;
            let cid = match self.db.st(tid).column(&col) {
                Some(c) => c.id,
                None => {
                    let has_inh =
                        matches!(&self.db.obj(tid).body, Body::Table(t) if !t.inherits.is_empty());
                    if !has_inh {
                        return Err(format!("column {col} not found"));
                    }
                    let id = self.db.alloc(
                        Kind::Column,
                        &col,
                        Body::Column(Box::new(Column {
                            is_inherit: true,
                            ..Column::default()
                        })),
                    );
                    self.add_child(tid, id)?;
                    id
                }
            };
            return self.column_action(schema, tid, cid);
        }
        if self.cur.eat_seq(&["SET", "WITHOUT", "OIDS"]) {
            self.set_table(tid, |t| t.has_oids = false);
        } else if self.cur.eat_seq(&["SET", "WITH", "OIDS"]) {
            self.set_table(tid, |t| t.has_oids = true);
        } else if self.cur.is("ENABLE") || self.cur.is("DISABLE") {
            let enable = self.cur.eat("ENABLE");
            if !enable {
                self.cur.bump();
            }
            let mode = if self.cur.eat("REPLICA") {
                "ENABLE REPLICA"
            } else if self.cur.eat("ALWAYS") {
                "ENABLE ALWAYS"
            } else if enable {
                "ENABLE"
            } else {
                "DISABLE"
            };
            if self.cur.eat("TRIGGER") {
                if self.cur.at_end() || self.cur.is("ALL") || self.cur.is("USER") {
                    return Ok(());
                }
                let tr = self.cur.ident()?;
                match self.db.st(tid).child(&tr, Kind::Trigger).map(|t| t.id) {
                    Some(t) => kinds::misc::set_trigger_state(self.db, t, mode),
                    None => {
                        let has_inh = matches!(&self.db.obj(tid).body, Body::Table(t) if !t.inherits.is_empty());
                        if !has_inh {
                            return Err("ALTER TRIGGER error".into());
                        }
                        self.set_table(tid, |t| {
                            map_put(&mut t.trigger_states, tr.clone(), mode.to_owned())
                        });
                    }
                }
            } else if self.cur.eat("RULE") {
                let r = self.cur.ident()?;
                if let Some(rid) = self.db.st(tid).child(&r, Kind::Rule).map(|t| t.id)
                    && mode != "ENABLE"
                {
                    kinds::misc::set_rule_state(self.db, rid, mode);
                }
            } else if self.cur.eat_seq(&["ROW", "LEVEL", "SECURITY"]) {
                self.set_table(tid, |t| t.row_security = enable);
            }
        } else if self
            .cur
            .eat_seq(&["NO", "FORCE", "ROW", "LEVEL", "SECURITY"])
        {
            self.set_table(tid, |t| t.force_security = false);
        } else if self.cur.eat_seq(&["FORCE", "ROW", "LEVEL", "SECURITY"]) {
            self.set_table(tid, |t| t.force_security = true);
        }
        Ok(())
    }

    fn set_table(&mut self, tid: Id, f: impl FnOnce(&mut Table)) {
        if let Body::Table(t) = &mut self.db.obj_mut(tid).body {
            f(t);
        }
    }

    fn column_action(&mut self, schema: Id, tid: Id, cid: Id) -> Res<()> {
        let tname = self.table_name(tid);
        if self.cur.eat_seq(&["SET", "STATISTICS"]) {
            let a = self.cur.pos;
            if self.cur.is("-") {
                self.cur.bump();
            }
            self.cur.bump();
            let v = self.lx().get_text(a, self.cur.pos);
            self.col_mut(cid).statistics = Some(v.parse().map_err(|e| format!("{e}"))?);
        } else if self.cur.eat_seq(&["SET", "NOT", "NULL"]) {
            self.add_not_null(cid, &tname, None, false, false);
        } else if self.cur.eat_seq(&["SET", "DEFAULT"]) {
            let (a, b) = (self.cur.pos, self.cur.end);
            self.cur.pos = b;
            let text = self.lx().full(a, b).replace('\r', "");
            self.col_mut(cid).default_value = Some(text);
            self.launch(cid, LaunchKind::Vex, (a, b));
        } else if self.cur.eat_seq(&["SET", "STORAGE"]) {
            let s = self.lx().raw(self.cur.bump()).to_owned();
            self.col_mut(cid).storage = Some(s);
        } else if self.cur.is("SET") && self.cur.is_at(1, "(") {
            self.cur.bump();
            let (a, b) = self.cur.parens()?;
            for (s, e) in self.cur.split_commas(a, b) {
                let (k, v) = self.storage_param(s, e);
                map_put(&mut self.col_mut(cid).options, quote(&k), v);
            }
        } else if self.cur.eat("OPTIONS") {
            let (a, b) = self.cur.parens()?;
            for (s, e) in self.cur.split_commas(a, b) {
                let mut s = s;
                if self.lx().raw(s).eq_ignore_ascii_case("ADD")
                    || self.lx().raw(s).eq_ignore_ascii_case("SET")
                {
                    s += 1;
                }
                let key = self.lx().text_of(s);
                let value = if e > s + 1 {
                    self.lx().get_text(s + 1, e)
                } else {
                    String::new()
                };
                map_put(&mut self.col_mut(cid).f_options, quote(&key), value);
            }
        } else if self.cur.eat_seq(&["ADD", "GENERATED"]) {
            let kind = if self.cur.eat("ALWAYS") {
                "ALWAYS"
            } else {
                self.cur.expect("BY")?;
                self.cur.expect("DEFAULT")?;
                "BY DEFAULT"
            };
            self.cur.expect("AS")?;
            self.cur.expect("IDENTITY")?;
            let mut seq = Sequence::default();
            if let Some(t) = self.col_mut(cid).type_.clone() {
                seq.set_data_type(&t);
            }
            let mut name = None;
            if self.cur.is("(") {
                let (a, b) = self.cur.parens()?;
                self.cur.pos = a;
                self.cur.end = b;
                name = self.sequence_body(&mut seq)?;
            } else {
                seq.set_min_max_inc(1, None, None, 0);
            }
            if let Body::Table(t) = &self.db.obj(tid).body
                && t.is_regular()
            {
                seq.logged = t.logged;
            }
            let sid = self.db.alloc(
                Kind::Sequence,
                name.as_deref().unwrap_or(""),
                Body::Sequence(Box::new(seq)),
            );
            self.db.objs[sid].parent = Some(schema);
            let c = self.col_mut(cid);
            c.sequence = Some(sid);
            c.identity_type = Some(kind.to_owned());
        }
        Ok(())
    }

    // ------------------------------------------------------------ sequences

    fn create_sequence(&mut self, logged: bool) -> Res<()> {
        self.cur.eat_seq(&["IF", "NOT", "EXISTS"]);
        let q = self.cur.qname()?;
        let (s, n) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        let mut seq = Sequence {
            logged,
            ..Sequence::default()
        };
        self.sequence_body(&mut seq)?;
        let id = self
            .db
            .alloc(Kind::Sequence, &n, Body::Sequence(Box::new(seq)));
        self.add_child(schema, id)
    }

    fn alter_sequence(&mut self) -> Res<()> {
        self.cur.eat_seq(&["IF", "EXISTS"]);
        let q = self.cur.qname()?;
        let (s, n) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        if self.cur.eat_seq(&["OWNER", "TO"]) {
            let owner = self.cur.ident()?;
            if !self.settings.ignore_privileges
                && let Some(id) = self.db.st(schema).child(&n, Kind::Sequence).map(|x| x.id)
            {
                self.db.obj_mut(id).owner = Some(owner);
            }
            return Ok(());
        }
        if self.cur.eat("SET") {
            let logged = self.cur.eat("LOGGED");
            if !logged && !self.cur.eat("UNLOGGED") {
                return Ok(());
            }
            if self.db.st(schema).child(&n, Kind::Sequence).is_some() {
                return Ok(());
            }
            for t in self
                .db
                .st(schema)
                .children_of_kind(Kind::Table)
                .map(|t| t.id)
                .collect::<Vec<_>>()
            {
                for c in self.db.obj(t).columns.clone() {
                    if let Body::Column(cd) = &self.db.obj(c).body
                        && let Some(sid) = cd.sequence
                        && self.db.obj(sid).name == n
                    {
                        if let Body::Sequence(sq) = &mut self.db.obj_mut(sid).body {
                            sq.logged = logged;
                        }
                        return Ok(());
                    }
                }
            }
            return Err(format!("sequence {n} not found"));
        }
        let id = self
            .db
            .st(schema)
            .child(&n, Kind::Sequence)
            .map(|x| x.id)
            .ok_or(format!("sequence {n} not found"))?;
        while !self.cur.at_end() {
            if self.cur.eat_seq(&["OWNED", "BY"]) {
                let q = self.cur.qname()?;
                if !(q.len() == 1 && q[0].eq_ignore_ascii_case("none")) {
                    let k = q.len();
                    let get = |i: usize| {
                        if k > i {
                            Some(q[k - 1 - i].as_str())
                        } else {
                            None
                        }
                    };
                    let r = ObjRef::new(get(2), get(1), get(0), Kind::Column);
                    if let Body::Sequence(sq) = &mut self.db.obj_mut(id).body {
                        sq.owned_by = Some(r);
                    }
                }
            } else {
                self.cur.bump();
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ indexes

    fn create_index(&mut self) -> Res<()> {
        let unique = self.cur.eat("UNIQUE");
        self.cur.expect("INDEX")?;
        self.cur.eat("CONCURRENTLY");
        self.cur.eat_seq(&["IF", "NOT", "EXISTS"]);
        let name = if self.cur.is("ON") {
            String::new()
        } else {
            self.cur.ident()?
        };
        self.cur.expect("ON")?;
        self.cur.eat("ONLY");
        let q = self.cur.qname()?;
        let (s, tname) = Self::split_name(&q);
        let schema_name = s.clone().ok_or("Schema name is missing")?;
        let mut ind = Index {
            unique,
            ..Index::default()
        };
        let mut deps = Vec::new();
        if self.cur.eat("USING") {
            ind.method = Some(self.lx().text_of(self.cur.bump()));
        }
        let (a, b) = self.cur.parens()?;
        let after = self.cur.pos;
        let range = (a, b);
        for (s, e) in self.cur.split_commas(a, b) {
            ind.columns.push(self.simple_column(s, e)?);
        }
        self.cur.pos = after;
        if self.cur.eat("INCLUDE") {
            ind.includes = self.name_list()?;
            for i in &ind.includes {
                deps.push(ObjRef::sub(&schema_name, &tname, i, Kind::Column));
            }
        }
        if self.cur.eat("NULLS") {
            ind.nulls_distinction = !self.cur.eat("NOT");
            self.cur.expect("DISTINCT")?;
        }
        if self.cur.is("WITH") && self.cur.is_at(1, "(") {
            self.cur.bump();
            let (a, b) = self.cur.parens()?;
            for (s, e) in self.cur.split_commas(a, b) {
                let (k, v) = self.storage_param(s, e);
                map_put(&mut ind.options, quote(&k), v);
            }
        }
        if self.cur.eat("TABLESPACE") {
            let a = self.cur.pos;
            self.cur.bump();
            ind.tablespace = Some(self.lx().full(a, self.cur.pos).to_owned());
        } else if let Some(ts) = &self.state.tablespace {
            ind.tablespace = Some(ts.clone());
        }
        let mut where_range = None;
        if self.cur.eat("WHERE") {
            let (a, b) = (self.cur.pos, self.cur.end);
            ind.where_ = Some(self.lx().expression_text(a, b));
            where_range = Some((a, b));
        }
        if name.is_empty() {
            return Ok(());
        }
        let schema = self.schema_id(Some(&schema_name))?;
        let cont = self
            .db
            .st(schema)
            .child(&tname, Kind::Table)
            .or_else(|| self.db.st(schema).child(&tname, Kind::View))
            .map(|c| c.id)
            .ok_or(format!("relation {tname} not found"))?;
        let id = self
            .db
            .alloc(Kind::Index, &name, Body::Index(Box::new(ind)));
        for d in deps {
            self.db.obj_mut(id).add_dep(d);
        }
        self.add_child(cont, id)?;
        self.launch(id, LaunchKind::Index, range);
        if let Some(r) = where_range {
            self.launch(id, LaunchKind::Index, r);
        }
        Ok(())
    }

    fn alter_index(&mut self) -> Res<()> {
        if self.cur.eat("ALL") {
            return Ok(());
        }
        self.cur.eat_seq(&["IF", "EXISTS"]);
        let q = self.cur.qname()?;
        if self.cur.eat_seq(&["ATTACH", "PARTITION"]) {
            let iq = self.cur.qname()?;
            let (is, iname) = Self::split_name(&iq);
            let schema = self.schema_id(is.as_deref())?;
            let (ps, pn) = Self::split_name(&q);
            if let Some(i) = self.db.st(schema).index_by_name(&iname).map(|x| x.id) {
                if let Body::Index(ix) = &mut self.db.obj_mut(i).body {
                    ix.inherit = Some(Inherits {
                        schema: ps.clone(),
                        table: pn.clone(),
                    });
                }
                self.add_dep(i, ps.as_deref(), Some(&pn), None, Kind::Index);
            }
        } else if self.cur.eat_seq(&["OWNER", "TO"]) {
        }
        Ok(())
    }

    // ------------------------------------------------------------ functions

    /// `function_args` → arguments.
    fn function_args(&mut self, defaults: bool) -> Res<Vec<ParsedArg>> {
        let (a, b) = self.cur.parens()?;
        let after = self.cur.pos;
        let mut out = Vec::new();
        for (s, e) in self.cur.split_commas(a, b) {
            self.cur.pos = s;
            let save = self.cur.end;
            self.cur.end = e;
            let mut mode = "IN".to_owned();
            for m in ["INOUT", "IN", "OUT", "VARIADIC"] {
                if self.cur.is(m) {
                    mode = m.to_owned();
                    self.cur.bump();
                    break;
                }
            }
            // name? type: a name is followed by more than a type would need
            let mut name = None;
            if self.is_arg_name() {
                name = Some(self.cur.ident()?);
                if mode == "IN" {
                    for m in ["INOUT", "IN", "OUT", "VARIADIC"] {
                        if self.cur.is(m) {
                            mode = m.to_owned();
                            self.cur.bump();
                            break;
                        }
                    }
                }
            }
            let dt = self.data_type(&["DEFAULT", "="])?;
            let mut def_range = None;
            let mut default = None;
            if self.cur.eat("DEFAULT") || self.cur.eat("=") {
                let (x, y) = (self.cur.pos, self.cur.end);
                self.cur.pos = y;
                if defaults {
                    default = Some(self.lx().full(x, y).replace('\r', ""));
                    def_range = Some((x, y));
                }
            }
            self.cur.end = save;
            out.push((
                Arg {
                    mode,
                    name,
                    data_type: dt.name.clone(),
                    default,
                },
                def_range,
                dt,
            ));
        }
        self.cur.pos = after;
        Ok(out)
    }

    /// In `name type`, the first identifier is an argument name.
    fn is_arg_name(&self) -> bool {
        let c = &self.cur;
        if c.at_end() || !c.lx.is_ident_tok(c.pos) {
            return false;
        }
        let next = c.raw_at(1);
        if next.is_empty() || next == "." || next == "(" || next == "[" || next == "%" {
            return false;
        }
        if c.is_at(1, "DEFAULT") || next == "=" {
            return false;
        }
        // multi-word built-in types
        let multi = [
            ("DOUBLE", "PRECISION"),
            ("CHARACTER", "VARYING"),
            ("BIT", "VARYING"),
            ("TIMESTAMP", "WITH"),
            ("TIMESTAMP", "WITHOUT"),
            ("TIME", "WITH"),
            ("TIME", "WITHOUT"),
            ("NATIONAL", "CHARACTER"),
            ("CHAR", "VARYING"),
            ("INTERVAL", "YEAR"),
            ("INTERVAL", "DAY"),
            ("INTERVAL", "HOUR"),
            ("INTERVAL", "MINUTE"),
            ("INTERVAL", "MONTH"),
            ("INTERVAL", "SECOND"),
        ];
        !multi.iter().any(|(x, y)| c.is(x) && c.is_at(1, y))
    }

    fn create_function(&mut self) -> Res<()> {
        let procedure = self.cur.eat("PROCEDURE");
        if !procedure {
            self.cur.expect("FUNCTION")?;
        }
        let q = self.cur.qname()?;
        let (s, name) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        let args = self.function_args(true)?;
        let mut f = Function::new(&name);
        let fid = self.db.alloc(
            if procedure {
                Kind::Procedure
            } else {
                Kind::Function
            },
            "",
            Body::None,
        );
        let mut ret_deps = Vec::new();
        let mut cost: Option<f32> = None;
        let mut language: Option<String> = None;
        let mut body_range = None;
        let mut sql_body = None;
        let mut def_launch = Vec::new();
        for (arg, dr, dt) in args {
            ret_deps.push(dt);
            if let Some(r) = dr {
                def_launch.push(r);
            }
            f.args.push(arg);
        }
        let arg_deps = std::mem::take(&mut ret_deps);
        while !self.cur.at_end() {
            if self
                .cur
                .eat_seq(&["RETURNS", "NULL", "ON", "NULL", "INPUT"])
            {
                f.strict = true;
            } else if self.cur.eat("RETURNS") {
                if self.cur.eat("TABLE") {
                    let (a, b) = self.cur.parens()?;
                    let after = self.cur.pos;
                    let mut cols = Vec::new();
                    for (s, e) in self.cur.split_commas(a, b) {
                        self.cur.pos = s;
                        let save = self.cur.end;
                        self.cur.end = e;
                        let cname = self.cur.ident()?;
                        let dt = self.data_type(&[])?;
                        self.cur.end = save;
                        cols.push(format!("{} {}", quote(&cname), dt.name));
                        f.returns_columns.push((cname, dt.name.clone()));
                        ret_deps.push(dt);
                    }
                    self.cur.pos = after;
                    f.returns = Some(format!("TABLE({})", cols.join(", ")));
                } else {
                    let dt = self.data_type(&[
                        "LANGUAGE",
                        "AS",
                        "IMMUTABLE",
                        "STABLE",
                        "VOLATILE",
                        "STRICT",
                        "CALLED",
                        "SECURITY",
                        "LEAKPROOF",
                        "NOT",
                        "PARALLEL",
                        "COST",
                        "ROWS",
                        "SUPPORT",
                        "SET",
                        "WINDOW",
                        "EXTERNAL",
                        "TRANSFORM",
                        "RETURN",
                        "BEGIN",
                        "WITH",
                    ])?;
                    f.returns = Some(dt.name.clone());
                    ret_deps.push(dt);
                }
            } else if self.cur.eat("WINDOW") {
                f.window = true;
            } else if self.cur.eat("IMMUTABLE") {
                f.volatile = Some("IMMUTABLE".into());
            } else if self.cur.eat("STABLE") {
                f.volatile = Some("STABLE".into());
            } else if self.cur.eat("VOLATILE") {
            } else if self.cur.eat("STRICT")
                || self
                    .cur
                    .eat_seq(&["RETURNS", "NULL", "ON", "NULL", "INPUT"])
            {
                f.strict = true;
            } else if self.cur.eat_seq(&["CALLED", "ON", "NULL", "INPUT"]) {
            } else if self.cur.eat_seq(&["EXTERNAL", "SECURITY", "DEFINER"])
                || self.cur.eat_seq(&["SECURITY", "DEFINER"])
            {
                f.security_definer = true;
            } else if self.cur.eat_seq(&["EXTERNAL", "SECURITY", "INVOKER"])
                || self.cur.eat_seq(&["SECURITY", "INVOKER"])
            {
            } else if self.cur.eat_seq(&["NOT", "LEAKPROOF"]) {
                f.leakproof = false;
            } else if self.cur.eat("LEAKPROOF") {
                f.leakproof = true;
            } else if self.cur.eat("LANGUAGE") {
                language = Some(self.lx().text_of(self.cur.bump()));
            } else if self.cur.eat("COST") {
                let t = self.lx().get_text(self.cur.pos, self.cur.pos + 1);
                self.cur.bump();
                cost = Some(t.parse().map_err(|e| format!("{e}"))?);
            } else if self.cur.eat("ROWS") {
                let t = self.lx().get_text(self.cur.pos, self.cur.pos + 1);
                self.cur.bump();
                let v: f32 = t.parse().map_err(|e| format!("{e}"))?;
                if v != 0.0 {
                    f.rows = v;
                }
            } else if self.cur.eat("PARALLEL") {
                let p = self.lx().raw(self.cur.bump()).to_uppercase();
                if p == "SAFE" || p == "RESTRICTED" {
                    f.parallel = Some(p);
                }
            } else if self.cur.eat("SUPPORT") {
                let a = self.cur.pos;
                let sq = self.cur.qname()?;
                f.support = Some(self.lx().full(a, self.cur.pos).to_owned());
                let (ss, sn) = Self::split_name(&sq);
                if let Some(ss) = ss
                    && !is_system_schema(&ss)
                {
                    self.db.obj_mut(fid).add_dep(ObjRef::obj(
                        &ss,
                        &format!("{}(internal)", quote(&sn)),
                        Kind::Function,
                    ));
                }
            } else if self.cur.eat("TRANSFORM") {
                while self.cur.eat_seq(&["FOR", "TYPE"]) {
                    let (a, b) = self.cur.until(&[
                        "AS",
                        "LANGUAGE",
                        "IMMUTABLE",
                        "STABLE",
                        "VOLATILE",
                        "STRICT",
                        "CALLED",
                        "SECURITY",
                        "LEAKPROOF",
                        "NOT",
                        "PARALLEL",
                        "COST",
                        "ROWS",
                        "SUPPORT",
                        "SET",
                        "WINDOW",
                        "RETURN",
                        "BEGIN",
                        "RETURNS",
                    ]);
                    f.transforms.push(self.lx().full(a, b).to_owned());
                    if !self.cur.eat(",") {
                        break;
                    }
                }
            } else if self.cur.eat("SET") {
                self.function_set(&mut f)?;
            } else if self.cur.eat("AS") {
                let def = self.cur.bump();
                let def_text = self.lx().raw(def);
                if self.cur.eat(",") {
                    let sym = self.cur.bump();
                    let probin = unquote_string(def_text);
                    let symbol = unquote_string(self.lx().raw(sym));
                    let sym_q = if !symbol.contains('\'') && !symbol.contains('\\') {
                        quote_string(&symbol)
                    } else {
                        pgutils::quote_string_dollar(symbol).unwrap_or_default()
                    };
                    f.body = format!("{}, {sym_q}", quote_string(&probin)).replace('\r', "");
                } else {
                    let definition = unquote_string(def_text);
                    f.body = pgutils::quote_string_dollar(definition)
                        .unwrap_or_default()
                        .replace('\r', "");
                    body_range = Some(def);
                }
            } else if self.cur.is("RETURN") || self.cur.is_seq(&["BEGIN", "ATOMIC"]) {
                let (a, b) = (self.cur.pos, self.cur.end);
                self.cur.pos = b;
                f.in_statement_body = true;
                f.body = self.lx().full(a, b).replace('\r', "");
                sql_body = Some((a, b));
            } else if self.cur.is("WITH") && self.cur.is_at(1, "(") {
                self.cur.bump();
                let (a, b) = self.cur.parens()?;
                for (s, e) in self.cur.split_commas(a, b) {
                    let t = self.lx().get_text(s, e);
                    if t.eq_ignore_ascii_case("isStrict") {
                        f.strict = true;
                    } else if t.eq_ignore_ascii_case("isCachable") {
                        f.volatile = Some("IMMUTABLE".into());
                    }
                }
            } else {
                return Err(format!(
                    "unsupported function clause at '{}'",
                    self.cur.context()
                ));
            }
        }
        if sql_body.is_some() && language.is_none() {
            language = Some("sql".into());
        }
        f.set_language_cost(language.clone(), cost);
        let signature = f.signature();
        for dt in arg_deps.iter().chain(ret_deps.iter()) {
            if let Some((s, n)) = &dt.dep
                && !is_system_schema(s)
            {
                self.db.obj_mut(fid).add_dep(ObjRef::obj(s, n, Kind::Type));
            }
        }
        // order as the original: return type deps come before argument deps
        let ret_first: Vec<ObjRef> = ret_deps
            .iter()
            .filter_map(|d| d.dep.clone())
            .filter(|(s, _)| !is_system_schema(s))
            .map(|(s, n)| ObjRef::obj(&s, &n, Kind::Type))
            .collect();
        let arg_list: Vec<ObjRef> = arg_deps
            .iter()
            .filter_map(|d| d.dep.clone())
            .filter(|(s, _)| !is_system_schema(s))
            .map(|(s, n)| ObjRef::obj(&s, &n, Kind::Type))
            .collect();
        let others: Vec<ObjRef> = self
            .db
            .obj(fid)
            .deps
            .iter()
            .filter(|d| d.kind != Kind::Type)
            .cloned()
            .collect();
        let mut deps = Vec::new();
        for d in arg_list.into_iter().chain(others).chain(ret_first) {
            if !deps.contains(&d) {
                deps.push(d);
            }
        }
        self.db.obj_mut(fid).deps = deps;
        self.db.obj_mut(fid).name = signature;
        self.db.obj_mut(fid).body = Body::Function(Box::new(f));
        self.add_child(schema, fid)?;
        for r in def_launch {
            self.launch(fid, LaunchKind::Vex, r);
        }
        if let Some(r) = sql_body {
            self.launch(fid, LaunchKind::FunctionBody, r);
        } else if let Some(t) = body_range
            && language
                .as_deref()
                .is_some_and(|l| l.eq_ignore_ascii_case("sql") || l.eq_ignore_ascii_case("plpgsql"))
        {
            self.launch(
                fid,
                LaunchKind::FunctionDef(language.clone().unwrap_or_default()),
                (t, t + 1),
            );
        }
        Ok(())
    }

    fn function_set(&mut self, f: &mut Function) -> Res<()> {
        let a = self.cur.pos;
        let first = self.lx().text_of(a);
        let mut parts = vec![first.clone()];
        self.cur.bump();
        while self.cur.eat(".") {
            parts.push(self.lx().text_of(self.cur.bump()));
        }
        let lower = parts.join(".").to_lowercase();
        if lower == "role"
            && !self.cur.is_seq(&["FROM", "CURRENT"])
            && !self.cur.is("TO")
            && !self.cur.is("=")
        {
            let r = self.lx().text_of(self.cur.bump());
            let v = if r.eq_ignore_ascii_case("none") {
                "none".to_owned()
            } else {
                r
            };
            map_put(&mut f.configurations, "role".into(), quote_string(&v));
            return Ok(());
        }
        if lower == "session" && self.cur.eat("AUTHORIZATION") {
            if self.cur.eat("DEFAULT") {
                return Ok(());
            }
            let t = self.cur.bump();
            let raw = self.lx().raw(t);
            let v = if raw.starts_with('\'') {
                raw.to_owned()
            } else {
                quote_string(&self.lx().text_of(t))
            };
            map_put(&mut f.configurations, "session_authorization".into(), v);
            return Ok(());
        }
        if lower == "xml" && self.cur.eat("OPTION") {
            let doc = self.cur.eat("DOCUMENT");
            if !doc {
                self.cur.bump();
            }
            map_put(
                &mut f.configurations,
                "xmloption".into(),
                if doc { "'document'" } else { "'content'" }.into(),
            );
            return Ok(());
        }
        if lower == "time" && self.cur.eat("ZONE") {
            let (x, y) = self
                .cur
                .until(&["SET", "LANGUAGE", "AS", "RETURN", "BEGIN"]);
            let v = self.lx().full(x, y).to_owned();
            if !v.eq_ignore_ascii_case("LOCAL") && !v.eq_ignore_ascii_case("DEFAULT") {
                map_put(&mut f.configurations, "\"TimeZone\"".into(), v);
            }
            return Ok(());
        }
        let par = if parts.len() > 1 {
            quote(&parts.join("."))
        } else {
            let p = quote(&parts[0]);
            if p.eq_ignore_ascii_case("timezone") {
                "\"TimeZone\"".to_owned()
            } else {
                p
            }
        };
        if self.cur.eat_seq(&["FROM", "CURRENT"]) {
            map_put(&mut f.configurations, par, "FROM CURRENT".into());
            return Ok(());
        }
        if !self.cur.eat("TO") {
            self.cur.expect("=")?;
        }
        if self.cur.eat("DEFAULT") {
            map_put(&mut f.configurations, par, "DEFAULT".into());
            return Ok(());
        }
        let mut vals = Vec::new();
        loop {
            let (x, y) = self.cur.until(&[
                "SET",
                "LANGUAGE",
                "AS",
                "RETURN",
                "BEGIN",
                "IMMUTABLE",
                "STABLE",
                "VOLATILE",
                "STRICT",
                "SECURITY",
                "COST",
                "ROWS",
                "PARALLEL",
                "LEAKPROOF",
                "SUPPORT",
                "WINDOW",
            ]);
            vals.push(self.lx().full(x, y).to_owned());
            if !self.cur.eat(",") {
                break;
            }
        }
        map_put(&mut f.configurations, par, vals.join(", "));
        Ok(())
    }

    // ------------------------------------------------------------ types / domains

    fn create_type(&mut self) -> Res<()> {
        use crate::kinds::types::{Base, Range, TypeBody};
        let q = self.cur.qname()?;
        let (s, n) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        let schema_name = s.unwrap_or_default();
        let id = self.db.alloc(Kind::Type, &n, Body::None);
        let body = if self.cur.eat_seq(&["AS", "ENUM"]) {
            let (a, b) = self.cur.parens()?;
            let lx = self.lx();
            TypeBody::Enum(
                self.cur
                    .split_commas(a, b)
                    .into_iter()
                    .map(|(x, y)| lx.get_text(x, y))
                    .collect(),
            )
        } else if self.cur.eat_seq(&["AS", "RANGE"]) {
            let (a, b) = self.cur.parens()?;
            let mut r = Range::default();
            for (x, y) in self.cur.split_commas(a, b) {
                let key = self.lx().raw(x).to_lowercase();
                let (vs, ve) = (x + 2, y);
                let full = self.lx().full(vs, ve).to_owned();
                match key.as_str() {
                    "subtype" => {
                        self.cur.pos = vs;
                        let save = self.cur.end;
                        self.cur.end = ve;
                        let dt = self.data_type(&[])?;
                        self.cur.end = save;
                        r.subtype = Some(dt.name.clone());
                        self.add_type_dep(id, &dt);
                    }
                    "subtype_opclass" => r.subtype_opclass = Some(full),
                    "collation" => {
                        let parts = self.parts(vs, ve);
                        let (cs, cn) = Self::split_name(&parts);
                        self.add_dep(id, cs.as_deref(), Some(&cn), None, Kind::Collation);
                        r.collation = Some(full);
                    }
                    "canonical" => {
                        let parts = self.parts(vs, ve);
                        let (fs, fname) = Self::split_name(&parts);
                        let sig = format!("{}({}.{})", quote(&fname), schema_name, n);
                        self.add_dep(id, fs.as_deref(), Some(&sig), None, Kind::Function);
                        r.canonical = Some(full);
                    }
                    "subtype_diff" => {
                        let parts = self.parts(vs, ve);
                        let (fs, fname) = Self::split_name(&parts);
                        let st = r.subtype.clone().unwrap_or_default();
                        let sig = format!("{}({st}, {st})", quote(&fname));
                        self.add_dep(id, fs.as_deref(), Some(&sig), None, Kind::Function);
                        r.subtype_diff = Some(full);
                    }
                    "multirange_type_name" => {
                        r.multirange = Some(self.lx().get_text(vs, ve));
                        let parts = self.parts(vs, ve);
                        if parts.len() > 1 {
                            let (ms, mn) = Self::split_name(&parts);
                            self.add_dep(id, ms.as_deref(), Some(&mn), None, Kind::Type);
                        }
                    }
                    _ => {}
                }
            }
            TypeBody::Range(r)
        } else if self.cur.eat("AS") {
            let (a, b) = self.cur.parens()?;
            self.db.objs[id].body = Body::Type(Box::new(TypeBody::Composite));
            for (x, y) in self.cur.split_commas(a, b) {
                self.cur.pos = x;
                let save = self.cur.end;
                self.cur.end = y;
                let name = self.cur.ident()?;
                let dt = self.data_type(&["COLLATE"])?;
                self.add_type_dep(id, &dt);
                let mut col = Column {
                    type_: Some(dt.name),
                    ..Column::default()
                };
                if self.cur.eat("COLLATE") {
                    let cs = self.cur.pos;
                    let parts = self.cur.qname()?;
                    col.collation = Some(self.lx().full(cs, self.cur.pos).to_owned());
                    let (ps, pn) = Self::split_name(&parts);
                    self.add_dep(id, ps.as_deref(), Some(&pn), None, Kind::Collation);
                }
                self.cur.end = save;
                let cid = self
                    .db
                    .alloc(Kind::Column, &name, Body::Column(Box::new(col)));
                self.db.objs[cid].parent = Some(id);
                self.db.objs[id].columns.push(cid);
            }
            TypeBody::Composite
        } else if self.cur.is("(") {
            let (a, b) = self.cur.parens()?;
            let mut base = Base::default();
            let mut deps: Vec<(Vec<String>, String)> = Vec::new();
            let type_sig = format!("({schema_name}.{n})");
            for (x, y) in self.cur.split_commas(a, b) {
                let key = self.lx().raw(x).to_uppercase();
                let has_value = y > x + 1 && self.lx().raw(x + 1) == "=";
                let (vs, ve) = (x + 2, y);
                let full = if has_value {
                    self.lx().full(vs, ve).to_owned()
                } else {
                    String::new()
                };
                let text = if has_value {
                    self.lx().get_text(vs, ve)
                } else {
                    String::new()
                };
                let parts = if has_value {
                    self.parts(vs, ve)
                } else {
                    Vec::new()
                };
                let mut put = |k: &'static str, v: String| base.options.push((k, v));
                match key.as_str() {
                    "INPUT" => {
                        base.input = full;
                        deps.push((parts.clone(), "(cstring)".into()));
                        deps.push((parts, "(cstring, oid, integer)".into()));
                    }
                    "OUTPUT" => {
                        base.output = full;
                        deps.push((parts, type_sig.clone()));
                    }
                    "RECEIVE" => {
                        put("RECEIVE", full);
                        deps.push((parts.clone(), "(internal)".into()));
                        deps.push((parts, "(internal, oid, integer)".into()));
                    }
                    "SEND" => {
                        put("SEND", full);
                        deps.push((parts, type_sig.clone()));
                    }
                    "TYPMOD_IN" => {
                        put("TYPMOD_IN", full);
                        deps.push((parts, "(cstring[])".into()));
                    }
                    "TYPMOD_OUT" => {
                        put("TYPMOD_OUT", full);
                        deps.push((parts, "(integer)".into()));
                    }
                    "ANALYZE" => {
                        put("ANALYZE", full);
                        deps.push((parts, "(internal)".into()));
                    }
                    "SUBSCRIPT" => {
                        put("SUBSCRIPT", full);
                        deps.push((parts, "(internal)".into()));
                    }
                    "INTERNALLENGTH" => put("INTERNALLENGTH", full),
                    "PASSEDBYVALUE" => base.passed_by_value = true,
                    "ALIGNMENT" => put("ALIGNMENT", full),
                    "STORAGE" => put("STORAGE", text),
                    "LIKE" => put("LIKE", full),
                    "CATEGORY" => put("CATEGORY", text),
                    "PREFERRED" => put("PREFERRED", full),
                    "DEFAULT" => put("DEFAULT", text),
                    "ELEMENT" => {
                        self.cur.pos = vs;
                        let save = self.cur.end;
                        self.cur.end = ve;
                        let dt = self.data_type(&[])?;
                        self.cur.end = save;
                        self.add_type_dep(id, &dt);
                        base.options.push(("ELEMENT", dt.name));
                    }
                    "DELIMITER" => put("DELIMITER", text),
                    "COLLATABLE" => put("COLLATABLE", full),
                    _ => {}
                }
            }
            // the original adds these dependencies in a fixed order
            let order = [
                "SUBSCRIPT",
                "ANALYZE",
                "TYPMOD_OUT",
                "TYPMOD_IN",
                "SEND",
                "RECEIVE",
                "OUTPUT",
                "INPUT",
            ];
            let _ = order;
            for (parts, sig) in deps.into_iter().rev().collect::<Vec<_>>().into_iter().rev() {
                if parts.len() > 1 {
                    let (fs, fname) = Self::split_name(&parts);
                    let r = format!("{}{sig}", quote(&fname));
                    self.add_dep(id, fs.as_deref(), Some(&r), None, Kind::Function);
                }
            }
            TypeBody::Base(base)
        } else {
            TypeBody::Shell
        };
        self.db.objs[id].body = Body::Type(Box::new(body));
        // a full type replaces its shell
        if let Some(shell) = self.db.st(schema).child(&n, Kind::Type).map(|t| t.id)
            && matches!(&self.db.obj(shell).body, Body::Type(t) if matches!(**t, crate::kinds::TypeBody::Shell))
            && !matches!(&self.db.obj(id).body, Body::Type(t) if matches!(**t, crate::kinds::TypeBody::Shell))
        {
            self.db.remove_child(schema, shell);
        }
        self.add_child(schema, id)
    }

    /// The name parts of tokens `[a, b)`.
    fn parts(&self, a: usize, b: usize) -> Vec<String> {
        let lx = self.lx();
        (a..b)
            .filter(|&i| lx.raw(i) != ".")
            .map(|i| lx.text_of(i))
            .collect()
    }

    fn create_domain(&mut self) -> Res<()> {
        let q = self.cur.qname()?;
        let (s, n) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        self.cur.eat("AS");
        let id = self.db.alloc(Kind::Domain, &n, Body::None);
        let dt = self.data_type(&["COLLATE", "DEFAULT", "CONSTRAINT", "NOT", "NULL", "CHECK"])?;
        self.add_type_dep(id, &dt);
        let mut d = crate::kinds::Domain {
            data_type: dt.name,
            ..Default::default()
        };
        let mut checks = Vec::new();
        let mut launch = Vec::new();
        while !self.cur.at_end() {
            if self.cur.eat("COLLATE") {
                let cs = self.cur.pos;
                let parts = self.cur.qname()?;
                d.collation = Some(self.lx().full(cs, self.cur.pos).to_owned());
                let (ps, pn) = Self::split_name(&parts);
                self.add_dep(id, ps.as_deref(), Some(&pn), None, Kind::Collation);
            } else if self.cur.eat("DEFAULT") {
                let (a, b) = self
                    .cur
                    .until(&["CONSTRAINT", "NOT", "NULL", "CHECK", "COLLATE"]);
                d.default_value = Some(self.lx().expression_text(a, b));
                launch.push((LaunchKind::Vex, (a, b)));
            } else {
                let name = if self.cur.eat("CONSTRAINT") {
                    self.cur.ident()?
                } else {
                    String::new()
                };
                if self.cur.eat("CHECK") {
                    let (a, b) = self.cur.parens()?;
                    let mut c = Constraint::new(ConKind::Check {
                        inherit: true,
                        expression: self.lx().full(a, b).replace('\r', ""),
                    });
                    c.not_valid = self.cur.eat_seq(&["NOT", "VALID"]);
                    checks.push((name, c));
                    launch.push((LaunchKind::Domain, (a, b)));
                } else if self.cur.eat_seq(&["NOT", "NULL"]) {
                    d.not_null = true;
                } else if self.cur.eat("NULL") {
                    d.not_null = false;
                } else {
                    self.cur.bump();
                }
            }
        }
        for (name, c) in checks {
            let cid = self
                .db
                .alloc(Kind::Constraint, &name, Body::Constraint(Box::new(c)));
            self.db.objs[cid].parent = Some(id);
            d.constraints.push(cid);
        }
        self.db.objs[id].body = Body::Domain(Box::new(d));
        self.add_child(schema, id)?;
        for (k, r) in launch {
            self.launch(id, k, r);
        }
        Ok(())
    }

    /// `ALTER DOMAIN ... ADD CONSTRAINT`; false when the statement is not that.
    fn alter_domain(&mut self) -> Res<bool> {
        let q = self.cur.qname()?;
        let (s, n) = Self::split_name(&q);
        if !self.cur.eat("ADD") {
            return Ok(self.cur.is_seq(&["OWNER", "TO"]) && false);
        }
        let schema = self.schema_id(s.as_deref())?;
        let id = self
            .db
            .st(schema)
            .child(&n, Kind::Domain)
            .map(|d| d.id)
            .ok_or(format!("domain {n} not found"))?;
        let name = if self.cur.eat("CONSTRAINT") {
            self.cur.ident()?
        } else {
            String::new()
        };
        if !self.cur.eat("CHECK") {
            return Ok(true);
        }
        let (a, b) = self.cur.parens()?;
        let mut c = Constraint::new(ConKind::Check {
            inherit: true,
            expression: self.lx().full(a, b).replace('\r', ""),
        });
        c.not_valid = self.cur.eat_seq(&["NOT", "VALID"]);
        let cid = self
            .db
            .alloc(Kind::Constraint, &name, Body::Constraint(Box::new(c)));
        self.db.objs[cid].parent = Some(id);
        if let Body::Domain(d) = &mut self.db.obj_mut(id).body {
            d.constraints.push(cid);
        }
        self.launch(id, LaunchKind::Domain, (a, b));
        Ok(true)
    }

    // ------------------------------------------------------------ triggers / rules / policies

    fn container(&self, q: &[String]) -> Res<(Id, String, String)> {
        let (s, n) = Self::split_name(q);
        let schema = self.schema_id(s.as_deref())?;
        let st = self.db.st(schema);
        let c = st
            .child(&n, Kind::Table)
            .or_else(|| st.child(&n, Kind::View))
            .ok_or(format!("relation {n} not found"))?;
        Ok((c.id, s.unwrap_or_default(), n))
    }

    fn create_trigger(&mut self) -> Res<()> {
        let mut t = kinds::Trigger {
            constraint: self.cur.eat("CONSTRAINT"),
            ..Default::default()
        };
        self.cur.expect("TRIGGER")?;
        let name = self.cur.ident()?;
        t.tg_type = if self.cur.eat("AFTER") {
            "AFTER".into()
        } else if self.cur.eat_seq(&["INSTEAD", "OF"]) {
            "INSTEAD OF".into()
        } else {
            self.cur.eat("BEFORE");
            "BEFORE".into()
        };
        let mut cols = Vec::new();
        loop {
            if self.cur.eat("INSERT") {
                t.on_insert = true;
            } else if self.cur.eat("DELETE") {
                t.on_delete = true;
            } else if self.cur.eat("TRUNCATE") {
                t.on_truncate = true;
            } else if self.cur.eat("UPDATE") {
                t.on_update = true;
                if self.cur.eat("OF") {
                    loop {
                        cols.push(self.cur.ident()?);
                        if !self.cur.eat(",") {
                            break;
                        }
                    }
                }
            }
            if !self.cur.eat("OR") {
                break;
            }
        }
        self.cur.expect("ON")?;
        let tq = self.cur.qname()?;
        let (cont, schema_name, tname) = self.container(&tq)?;
        let id = self.db.alloc(Kind::Trigger, &name, Body::None);
        let mut when_range = None;
        while !self.cur.at_end() {
            if self.cur.eat("FROM") {
                let rq = self.cur.qname()?;
                let (rs, rn) = Self::split_name(&rq);
                let rs2 = rs.clone().unwrap_or_else(|| schema_name.clone());
                t.ref_table = Some(format!("{}.{}", quote(&rs2), quote(&rn)));
                self.add_dep(id, rs.as_deref(), Some(&rn), None, Kind::Table);
            } else if self.cur.eat_seq(&["NOT", "DEFERRABLE"]) {
                self.cur.eat_seq(&["INITIALLY", "IMMEDIATE"]);
                self.cur.eat_seq(&["INITIALLY", "DEFERRED"]);
            } else if self.cur.eat("DEFERRABLE") {
                if self.cur.eat_seq(&["INITIALLY", "DEFERRED"]) {
                    t.immediate = Some(false);
                } else if self.cur.eat_seq(&["INITIALLY", "IMMEDIATE"]) {
                    t.immediate = Some(true);
                }
            } else if self.cur.eat_seq(&["INITIALLY", "DEFERRED"])
                || self.cur.eat_seq(&["INITIALLY", "IMMEDIATE"])
            {
            } else if self.cur.eat("REFERENCING") {
                loop {
                    let new = if self.cur.eat("NEW") {
                        true
                    } else if self.cur.eat("OLD") {
                        false
                    } else {
                        break;
                    };
                    self.cur.eat("TABLE");
                    self.cur.eat("AS");
                    let n = self.cur.ident()?;
                    if new {
                        t.new_table = Some(n);
                    } else {
                        t.old_table = Some(n);
                    }
                }
            } else if self.cur.eat("FOR") {
                self.cur.eat("EACH");
                if self.cur.eat("ROW") {
                    t.for_each_row = true;
                } else {
                    self.cur.eat("STATEMENT");
                    t.for_each_row = false;
                }
            } else if self.cur.eat("WHEN") {
                let (a, b) = self.cur.parens()?;
                t.when = Some(self.lx().full(a, b).to_owned());
                when_range = Some((a, b));
            } else if self.cur.eat("EXECUTE") {
                if !self.cur.eat("FUNCTION") {
                    self.cur.expect("PROCEDURE")?;
                }
                let (a, b) = (self.cur.pos, self.cur.end);
                t.function = self.lx().full(a, b).to_owned();
                let fq = self.cur.qname()?;
                if fq.len() > 1 {
                    let (fs, fname) = Self::split_name(&fq);
                    self.add_dep(
                        id,
                        fs.as_deref(),
                        Some(&format!("{}()", quote(&fname))),
                        None,
                        Kind::Function,
                    );
                }
                self.cur.pos = b;
            } else {
                self.cur.bump();
            }
        }
        for c in &cols {
            if !t.update_columns.contains(c) {
                t.update_columns.push(c.clone());
            }
            self.add_dep(id, Some(&schema_name), Some(&tname), Some(c), Kind::Column);
        }
        self.db.objs[id].body = Body::Trigger(Box::new(t));
        self.add_child(cont, id)?;
        if let Some(r) = when_range {
            self.launch(id, LaunchKind::TriggerWhen, r);
        }
        Ok(())
    }

    fn create_rule(&mut self) -> Res<()> {
        let name = self.cur.ident()?;
        self.cur.expect("AS")?;
        self.cur.expect("ON")?;
        let event = self.lx().raw(self.cur.bump()).to_uppercase();
        self.cur.expect("TO")?;
        let tq = self.cur.qname()?;
        let (cont, _, _) = self.container(&tq)?;
        let mut r = kinds::Rule {
            event,
            ..Default::default()
        };
        let mut ranges = Vec::new();
        if self.cur.eat("WHERE") {
            let (a, b) = self.cur.until(&["DO"]);
            r.condition = Some(self.lx().full(a, b).to_owned());
            ranges.push((a, b));
        }
        self.cur.expect("DO")?;
        self.cur.eat("ALSO");
        r.instead = self.cur.eat("INSTEAD");
        if !self.cur.eat("NOTHING") {
            let (a, b) = if self.cur.is("(") {
                self.cur.parens()?
            } else {
                (self.cur.pos, self.cur.end)
            };
            let lx = self.lx();
            let mut s = a;
            for i in a..=b {
                if i == b || lx.raw(i) == ";" {
                    if i > s {
                        r.commands.push(lx.full(s, i).replace('\r', ""));
                        ranges.push((s, i));
                    }
                    s = i + 1;
                }
            }
        }
        let id = self.db.alloc(Kind::Rule, &name, Body::Rule(Box::new(r)));
        self.add_child(cont, id)?;
        for rg in ranges {
            self.launch(id, LaunchKind::Rule, rg);
        }
        Ok(())
    }

    fn create_policy(&mut self) -> Res<()> {
        let name = self.cur.ident()?;
        self.cur.expect("ON")?;
        let tq = self.cur.qname()?;
        let (cont, _, _) = self.container(&tq)?;
        let mut p = kinds::Policy {
            permissive: true,
            ..Default::default()
        };
        let mut ranges = Vec::new();
        while !self.cur.at_end() {
            if self.cur.eat("AS") {
                p.permissive = !self.cur.eat("RESTRICTIVE");
                self.cur.eat("PERMISSIVE");
            } else if self.cur.eat("FOR") {
                if !self.cur.eat("ALL") {
                    p.event = Some(self.lx().raw(self.cur.bump()).to_uppercase());
                }
            } else if self.cur.eat("TO") {
                loop {
                    let a = self.cur.pos;
                    self.cur.bump();
                    let role = self.lx().full(a, self.cur.pos).to_owned();
                    if !p.roles.contains(&role) {
                        p.roles.push(role);
                    }
                    if !self.cur.eat(",") {
                        break;
                    }
                }
            } else if self.cur.eat("USING") {
                let a = self.cur.pos;
                self.cur.parens()?;
                p.using = Some(self.lx().full(a, self.cur.pos).to_owned());
                ranges.push((a, self.cur.pos));
            } else if self.cur.eat_seq(&["WITH", "CHECK"]) {
                let a = self.cur.pos;
                self.cur.parens()?;
                p.check = Some(self.lx().full(a, self.cur.pos).to_owned());
                ranges.push((a, self.cur.pos));
            } else {
                self.cur.bump();
            }
        }
        let id = self
            .db
            .alloc(Kind::Policy, &name, Body::Policy(Box::new(p)));
        self.add_child(cont, id)?;
        for r in ranges {
            self.launch(id, LaunchKind::Vex, r);
        }
        Ok(())
    }

    // ------------------------------------------------------------ smaller objects

    fn simple_id(&mut self, kind: Kind, name: &str, b: kinds::SimpleBody) -> Id {
        self.db.alloc(kind, name, Body::Simple(Box::new(b)))
    }

    /// A function name with a fixed signature as a dependency (`addDepSafe(..., signature)`).
    fn func_dep(&mut self, id: Id, a: usize, b: usize, sig: &str) {
        let parts = self.parts(a, b);
        if parts.len() > 1 {
            let (fs, fname) = Self::split_name(&parts);
            let r = format!("{}{sig}", quote(&fname));
            self.add_dep(id, fs.as_deref(), Some(&r), None, Kind::Function);
        }
    }

    /// `key = value` options inside parentheses: (keyword, value range).
    fn eq_options(&mut self) -> Res<Vec<(String, (usize, usize))>> {
        let (a, b) = self.cur.parens()?;
        let lx = self.lx();
        let mut out = Vec::new();
        for (x, y) in self.cur.split_commas(a, b) {
            let key = lx.raw(x).to_uppercase();
            let vs = if x + 1 < y && lx.raw(x + 1) == "=" {
                x + 2
            } else {
                x + 1
            };
            out.push((key, (vs, y)));
        }
        Ok(out)
    }

    fn create_collation(&mut self) -> Res<()> {
        self.cur.eat_seq(&["IF", "NOT", "EXISTS"]);
        let q = self.cur.qname()?;
        let (s, n) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        let mut c = kinds::Collation {
            deterministic: true,
            ..Default::default()
        };
        if self.cur.eat("FROM") {
            return Ok(());
        }
        for (key, (vs, ve)) in self.eq_options()? {
            let lx = self.lx();
            let val = if lx.raw(vs).eq_ignore_ascii_case("DEFAULT") {
                "default".to_owned()
            } else {
                lx.get_text(vs, ve)
            };
            match key.as_str() {
                "LOCALE" => {
                    c.lc_collate = Some(val.clone());
                    c.lc_ctype = Some(val);
                }
                "LC_COLLATE" => c.lc_collate = Some(val),
                "LC_CTYPE" => c.lc_ctype = Some(val),
                "PROVIDER" => c.provider = Some(val),
                "RULES" => c.rules = Some(val),
                "DETERMINISTIC" => {
                    let v = val.trim_matches('\'').to_lowercase();
                    c.deterministic = matches!(v.as_str(), "1" | "true" | "on" | "yes");
                }
                _ => {}
            }
        }
        let id = self
            .db
            .alloc(Kind::Collation, &n, Body::Collation(Box::new(c)));
        self.add_child(schema, id)
    }

    /// `(source AS target)`: the name text and the two type ranges.
    fn cast_name(&mut self) -> Res<CastName> {
        let (a, b) = self.cur.parens()?;
        let lx = self.lx();
        let as_pos = (a..b)
            .find(|&i| lx.raw(i).eq_ignore_ascii_case("AS"))
            .ok_or("AS is missing")?;
        Ok((
            lx.full(a, as_pos).to_owned(),
            lx.full(as_pos + 1, b).to_owned(),
            (a, as_pos),
            (as_pos + 1, b),
        ))
    }

    fn create_cast(&mut self) -> Res<()> {
        let (source, target, r1, r2) = self.cast_name()?;
        let after = self.cur.pos;
        let name = format!("{source} AS {target}");
        let id = self.db.alloc(Kind::Cast, &name, Body::None);
        for (x, y) in [r1, r2] {
            self.cur.pos = x;
            let save = self.cur.end;
            self.cur.end = y;
            let dt = self.data_type(&[])?;
            self.cur.end = save;
            self.add_type_dep(id, &dt);
        }
        self.cur.pos = after;
        let (mut method, mut function, mut context) =
            ("BINARY".to_owned(), None, "EXPLICIT".to_owned());
        if self.cur.eat_seq(&["WITH", "FUNCTION"]) {
            method = "FUNCTION".into();
            let fa = self.cur.pos;
            self.cur.qname()?;
            let fe = self.cur.pos;
            let args_a = self.cur.pos;
            self.cur.parens()?;
            let args = self.lx().full(args_a, self.cur.pos).to_owned();
            function = Some(format!("{}{args}", self.lx().full(fa, fe)));
            self.func_dep(id, fa, fe, &args);
        } else if self.cur.eat_seq(&["WITH", "INOUT"]) {
            method = "INOUT".into();
        } else {
            self.cur.eat_seq(&["WITHOUT", "FUNCTION"]);
        }
        if self.cur.eat_seq(&["AS", "ASSIGNMENT"]) {
            context = "ASSIGNMENT".into();
        } else if self.cur.eat_seq(&["AS", "IMPLICIT"]) {
            context = "IMPLICIT".into();
        }
        self.db.objs[id].body = Body::Simple(Box::new(kinds::SimpleBody::Cast {
            function,
            method,
            context,
            source,
            target,
        }));
        self.add_child(0, id)
    }

    fn comment_on_cast(&mut self) -> Res<()> {
        let (source, target, _, _) = self.cast_name()?;
        self.cur.expect("IS")?;
        let comment = if self.cur.is("NULL") {
            None
        } else {
            Some(self.lx().full(self.cur.pos, self.cur.end).replace('\r', ""))
        };
        let name = format!("{source} AS {target}");
        if let Some(id) = self.db.st(0).child(&name, Kind::Cast).map(|x| x.id) {
            self.db.obj_mut(id).comment = comment;
        }
        Ok(())
    }

    fn create_event_trigger(&mut self) -> Res<()> {
        let name = self.cur.ident()?;
        self.cur.expect("ON")?;
        let event = self.lx().text_of(self.cur.bump());
        let mut tags = Vec::new();
        let id = self.db.alloc(Kind::EventTrigger, &name, Body::None);
        let mut executable = String::new();
        while !self.cur.at_end() {
            if self.cur.eat("WHEN") || self.cur.eat("AND") {
                let var = self.cur.ident()?;
                self.cur.expect("IN")?;
                let (a, b) = self.cur.parens()?;
                if var.to_lowercase() == "tag" {
                    let lx = self.lx();
                    for (x, y) in self.cur.split_commas(a, b) {
                        tags.push(lx.get_text(x, y));
                    }
                }
            } else if self.cur.eat("EXECUTE") {
                if !self.cur.eat("FUNCTION") {
                    self.cur.expect("PROCEDURE")?;
                }
                let (a, b) = (self.cur.pos, self.cur.end);
                executable = self.lx().full(a, b).to_owned();
                let fq = self.cur.qname()?;
                if fq.len() > 1 {
                    let (fs, fname) = Self::split_name(&fq);
                    self.add_dep(
                        id,
                        fs.as_deref(),
                        Some(&format!("{}()", quote(&fname))),
                        None,
                        Kind::Function,
                    );
                }
                self.cur.pos = b;
            } else {
                self.cur.bump();
            }
        }
        self.db.objs[id].body = Body::Simple(Box::new(kinds::SimpleBody::EventTrigger {
            tags,
            executable,
            event,
            mode: None,
        }));
        self.add_child(0, id)
    }

    fn alter_event_trigger(&mut self) -> Res<()> {
        let name = self.cur.ident()?;
        let Some(id) = self.db.st(0).child(&name, Kind::EventTrigger).map(|x| x.id) else {
            return Ok(());
        };
        let mode = if self.cur.eat("DISABLE") {
            Some("DISABLE")
        } else if self.cur.eat_seq(&["ENABLE", "REPLICA"]) {
            Some("ENABLE REPLICA")
        } else if self.cur.eat_seq(&["ENABLE", "ALWAYS"]) {
            Some("ENABLE ALWAYS")
        } else {
            if self.cur.eat_seq(&["OWNER", "TO"]) && !self.settings.ignore_privileges {
                let owner = self.cur.ident()?;
                self.db.obj_mut(id).owner = Some(owner);
            }
            None
        };
        if let Some(m) = mode
            && let Body::Simple(b) = &mut self.db.obj_mut(id).body
            && let kinds::SimpleBody::EventTrigger { mode, .. } = &mut **b
        {
            *mode = Some(m.to_owned());
        }
        Ok(())
    }

    /// `define_foreign_options`: `OPTIONS (key 'value', ...)`.
    fn foreign_options(&mut self) -> Res<Vec<(String, String)>> {
        let mut out = Vec::new();
        if !self.cur.eat("OPTIONS") {
            return Ok(out);
        }
        let (a, b) = self.cur.parens()?;
        let lx = self.lx();
        for (x, y) in self.cur.split_commas(a, b) {
            let key = lx.text_of(x);
            let value = if y > x + 1 {
                lx.full(x + 1, y).to_owned()
            } else {
                String::new()
            };
            map_put(&mut out, quote(&key), value);
        }
        Ok(out)
    }

    fn create_fdw(&mut self) -> Res<()> {
        let name = self.cur.ident()?;
        let id = self.db.alloc(Kind::ForeignDataWrapper, &name, Body::None);
        let (mut handler, mut validator, mut connection) = (None, None, None);
        let mut options = Vec::new();
        while !self.cur.at_end() {
            if self.cur.eat_seq(&["NO", "HANDLER"])
                || self.cur.eat_seq(&["NO", "VALIDATOR"])
                || self.cur.eat_seq(&["NO", "CONNECTION"])
            {
            } else if self.cur.is("HANDLER")
                || self.cur.is("VALIDATOR")
                || self.cur.is("CONNECTION")
            {
                let which = self.lx().raw(self.cur.bump()).to_uppercase();
                let a = self.cur.pos;
                self.cur.qname()?;
                let b = self.cur.pos;
                let text = self.lx().full(a, b).to_owned();
                match which.as_str() {
                    "HANDLER" => {
                        handler = Some(text);
                        self.func_dep(id, a, b, "()");
                    }
                    "VALIDATOR" => {
                        validator = Some(text);
                        self.func_dep(id, a, b, "(text[], oid)");
                    }
                    _ => {
                        connection = Some(text);
                        self.func_dep(id, a, b, "(oid, oid, internal)");
                    }
                }
            } else if self.cur.is("OPTIONS") {
                options = self.foreign_options()?;
            } else {
                self.cur.bump();
            }
        }
        self.db.objs[id].body = Body::Simple(Box::new(kinds::SimpleBody::Fdw {
            handler,
            validator,
            connection,
            options,
        }));
        self.add_child(0, id)
    }

    fn create_server(&mut self) -> Res<()> {
        self.cur.eat_seq(&["IF", "NOT", "EXISTS"]);
        let name = self.cur.ident()?;
        let id = self.db.alloc(Kind::Server, &name, Body::None);
        let (mut stype, mut version) = (None, None);
        if self.cur.eat("TYPE") {
            let a = self.cur.bump();
            stype = Some(self.lx().full(a, a + 1).to_owned());
        }
        if self.cur.eat("VERSION") {
            let a = self.cur.bump();
            version = Some(self.lx().full(a, a + 1).to_owned());
        }
        self.cur.expect("FOREIGN")?;
        self.cur.expect("DATA")?;
        self.cur.expect("WRAPPER")?;
        let fdw = self.cur.ident()?;
        self.db
            .obj_mut(id)
            .add_dep(ObjRef::top(&fdw, Kind::ForeignDataWrapper));
        let options = self.foreign_options()?;
        self.db.objs[id].body = Body::Simple(Box::new(kinds::SimpleBody::Server {
            stype,
            version,
            fdw,
            options,
        }));
        self.add_child(0, id)
    }

    fn create_user_mapping(&mut self) -> Res<()> {
        self.cur.eat_seq(&["IF", "NOT", "EXISTS"]);
        self.cur.expect("FOR")?;
        if self.cur.is("USER") {
            return Ok(());
        }
        let user = self.lx().text_of(self.cur.bump());
        self.cur.expect("SERVER")?;
        let server = self.cur.ident()?;
        let name = format!("{user} SERVER {server}");
        let id = self.db.alloc(Kind::UserMapping, &name, Body::None);
        self.db
            .obj_mut(id)
            .add_dep(ObjRef::top(&server, Kind::Server));
        let options = self.foreign_options()?;
        self.db.objs[id].body = Body::Simple(Box::new(kinds::SimpleBody::UserMapping {
            user,
            server,
            options,
        }));
        self.add_child(0, id)
    }

    fn create_foreign_table(&mut self) -> Res<()> {
        self.cur.eat_seq(&["IF", "NOT", "EXISTS"]);
        let parts = self.cur.qname()?;
        let (schema_name, table_name) = Self::split_name(&parts);
        let schema = self.schema_id(schema_name.as_deref())?;
        let schema_name = schema_name.unwrap_or_default();
        let lx = self.lx();
        let mut depth = 0;
        let mut srv = None;
        for i in self.cur.pos..self.cur.end {
            match lx.raw(i) {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ if depth == 0 && lx.raw(i).eq_ignore_ascii_case("SERVER") => {
                    srv = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let srv = srv.ok_or("SERVER is missing")?;
        let server = lx.text_of(srv + 1);
        let save = self.cur.pos;
        self.cur.pos = srv + 2;
        let options = self.foreign_options()?;
        self.cur.pos = save;
        let end = self.cur.end;
        self.cur.end = srv;
        let tid = self.db.alloc(Kind::Table, &table_name, Body::None);
        if self.cur.eat_seq(&["PARTITION", "OF"]) {
            let parent = self.cur.qname()?;
            let mut t = Table::new(TableKind::ForeignPartition {
                server: server.clone(),
                bounds: String::new(),
            });
            t.options = options;
            self.db.objs[tid].body = Body::Table(Box::new(t));
            if self.cur.is("(") {
                self.type_columns(tid, &schema_name)?;
            }
            let a = self.cur.pos;
            let bounds = self.lx().full(a, srv).to_owned();
            if let Body::Table(t) = &mut self.db.obj_mut(tid).body {
                t.tkind = TableKind::ForeignPartition {
                    server: server.clone(),
                    bounds,
                };
            }
            self.add_inherit(tid, &parent)?;
        } else {
            let mut t = Table::new(TableKind::ForeignSimple {
                server: server.clone(),
            });
            t.options = options;
            self.db.objs[tid].body = Body::Table(Box::new(t));
            self.define_columns(tid, &schema_name)?;
        }
        self.cur.end = end;
        self.db
            .obj_mut(tid)
            .add_dep(ObjRef::top(&server, Kind::Server));
        self.add_child(schema, tid)
    }

    fn create_fts(&mut self) -> Res<()> {
        let what = self.lx().raw(self.cur.bump()).to_uppercase();
        let q = self.cur.qname()?;
        let (s, n) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        let opts = self.eq_options()?;
        let lx = self.lx();
        let get = |k: &str| opts.iter().find(|(key, _)| key == k).map(|(_, r)| *r);
        let full = |r: Option<(usize, usize)>| r.map(|(a, b)| lx.full(a, b).to_owned());
        match what.as_str() {
            "PARSER" => {
                let body = kinds::SimpleBody::FtsParser {
                    start: full(get("START")).unwrap_or_default(),
                    gettoken: full(get("GETTOKEN")).unwrap_or_default(),
                    end: full(get("END")).unwrap_or_default(),
                    headline: full(get("HEADLINE")),
                    lextypes: full(get("LEXTYPES")).unwrap_or_default(),
                };
                let id = self.simple_id(Kind::FtsParser, &n, body);
                for (k, sig) in [
                    ("START", "(internal, integer)"),
                    ("GETTOKEN", "(internal, internal, internal)"),
                    ("END", "(internal)"),
                    ("LEXTYPES", "(internal)"),
                    ("HEADLINE", "(internal, internal, tsquery)"),
                ] {
                    if let Some((a, b)) = get(k) {
                        self.func_dep(id, a, b, sig);
                    }
                }
                self.add_child(schema, id)
            }
            "TEMPLATE" => {
                let body = kinds::SimpleBody::FtsTemplate {
                    init: full(get("INIT")),
                    lexize: full(get("LEXIZE")).unwrap_or_default(),
                };
                let id = self.simple_id(Kind::FtsTemplate, &n, body);
                if let Some((a, b)) = get("INIT") {
                    self.func_dep(id, a, b, "(internal)");
                }
                if let Some((a, b)) = get("LEXIZE") {
                    self.func_dep(id, a, b, "(internal, internal, internal, internal)");
                }
                self.add_child(schema, id)
            }
            "DICTIONARY" => {
                let mut options = Vec::new();
                let mut template = String::new();
                let mut tparts = Vec::new();
                for (k, (a, b)) in &opts {
                    if k == "TEMPLATE" {
                        template = lx.full(*a, *b).to_owned();
                        tparts = self.parts(*a, *b);
                    } else {
                        let key = lx.text_of(*a - 2);
                        map_put(&mut options, quote(&key), lx.get_text(*a, *b));
                    }
                }
                let id = self.simple_id(
                    Kind::FtsDictionary,
                    &n,
                    kinds::SimpleBody::FtsDictionary { template, options },
                );
                if !tparts.is_empty() {
                    let (ts, tn) = Self::split_name(&tparts);
                    self.add_dep(id, ts.as_deref(), Some(&tn), None, Kind::FtsTemplate);
                }
                self.add_child(schema, id)
            }
            _ => {
                let pr = get("PARSER").ok_or("PARSER is missing")?;
                let pparts = self.parts(pr.0, pr.1);
                let body = kinds::SimpleBody::FtsConfiguration {
                    parser: lx.full(pr.0, pr.1).to_owned(),
                    dictionaries: Vec::new(),
                };
                let id = self.simple_id(Kind::FtsConfiguration, &n, body);
                let (ps, pn) = Self::split_name(&pparts);
                self.add_dep(id, ps.as_deref(), Some(&pn), None, Kind::FtsParser);
                self.add_child(schema, id)
            }
        }
    }

    fn alter_fts_configuration(&mut self) -> Res<()> {
        let q = self.cur.qname()?;
        let (s, n) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        let id = self
            .db
            .st(schema)
            .child(&n, Kind::FtsConfiguration)
            .map(|x| x.id)
            .ok_or("configuration not found")?;
        if self.cur.eat_seq(&["OWNER", "TO"]) {
            let owner = self.cur.ident()?;
            if !self.settings.ignore_privileges {
                self.db.obj_mut(id).owner = Some(owner);
            }
            return Ok(());
        }
        if !self.cur.eat_seq(&["ADD", "MAPPING", "FOR"]) {
            return Ok(());
        }
        let mut types = Vec::new();
        loop {
            let a = self.cur.bump();
            types.push(self.lx().full(a, a + 1).to_owned());
            if !self.cur.eat(",") {
                break;
            }
        }
        self.cur.expect("WITH")?;
        let mut dics = Vec::new();
        loop {
            let a = self.cur.pos;
            let parts = self.cur.qname()?;
            dics.push(self.lx().full(a, self.cur.pos).to_owned());
            let (ds, dn) = Self::split_name(&parts);
            self.add_dep(id, ds.as_deref(), Some(&dn), None, Kind::FtsDictionary);
            if !self.cur.eat(",") {
                break;
            }
        }
        if let Body::Simple(b) = &mut self.db.obj_mut(id).body
            && let kinds::SimpleBody::FtsConfiguration { dictionaries, .. } = &mut **b
        {
            for t in types {
                map_put(dictionaries, t, dics.join(", "));
            }
        }
        Ok(())
    }

    fn create_statistics(&mut self) -> Res<()> {
        self.cur.eat_seq(&["IF", "NOT", "EXISTS"]);
        if self.cur.is("ON") || self.cur.is("(") {
            return Ok(());
        }
        let q = self.cur.qname()?;
        let (s, n) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        let mut kinds_list = Vec::new();
        if self.cur.is("(") {
            kinds_list = self.name_list()?;
        }
        self.cur.expect("ON")?;
        let lx = self.lx();
        let from = (self.cur.pos..self.cur.end)
            .rev()
            .find(|&i| lx.raw(i).eq_ignore_ascii_case("FROM"))
            .ok_or("FROM is missing")?;
        let mut exprs = Vec::new();
        let mut ranges = Vec::new();
        for (a, b) in self.cur.split_commas(self.cur.pos, from) {
            exprs.push(lx.expression_text(a, b));
            ranges.push((a, b));
        }
        self.cur.pos = from + 1;
        let tq = self.cur.qname()?;
        let (ts, tn) = Self::split_name(&tq);
        let body = kinds::SimpleBody::Statistics {
            kinds: kinds_list,
            exprs,
            statistics: -1,
            schema: ts.clone(),
            table: tn.clone(),
        };
        let id = self.simple_id(Kind::Statistics, &n, body);
        for r in ranges {
            self.launch(id, LaunchKind::Statistics, r);
        }
        self.add_dep(id, ts.as_deref(), Some(&tn), None, Kind::Table);
        self.add_child(schema, id)
    }

    /// `ALTER STATISTICS ... SET STATISTICS n`; false when the statement is something else.
    fn alter_statistics(&mut self) -> Res<bool> {
        let q = self.cur.qname()?;
        if !self.cur.eat_seq(&["SET", "STATISTICS"]) {
            return Ok(false);
        }
        if self.cur.is("DEFAULT") {
            return Ok(true);
        }
        let a = self.cur.pos;
        if self.cur.is("-") {
            self.cur.bump();
        }
        self.cur.bump();
        let v: i32 = self
            .lx()
            .get_text(a, self.cur.pos)
            .parse()
            .map_err(|e| format!("{e}"))?;
        let (s, n) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        if let Some(id) = self.db.st(schema).child(&n, Kind::Statistics).map(|x| x.id)
            && let Body::Simple(b) = &mut self.db.obj_mut(id).body
            && let kinds::SimpleBody::Statistics { statistics, .. } = &mut **b
        {
            *statistics = v;
        }
        Ok(true)
    }

    /// An operator name: `[schema.]op` where `op` is an operator token.
    fn operator_name(&mut self) -> Res<(Option<String>, String)> {
        let mut schema = None;
        if self.cur.lx.is_ident_tok(self.cur.pos) && self.cur.is_at(1, ".") {
            schema = Some(self.cur.ident()?);
            self.cur.bump();
        }
        let a = self.cur.bump();
        Ok((schema, self.lx().raw(a).to_owned()))
    }

    fn create_operator(&mut self) -> Res<()> {
        let (s, name) = self.operator_name()?;
        let schema = self.schema_id(s.as_deref())?;
        let mut o = kinds::Operator {
            bare_name: name,
            ..Default::default()
        };
        let id = self.db.alloc(Kind::Operator, "", Body::None);
        let mut func = None;
        let mut rest = None;
        let mut join = None;
        let opts = self.eq_options()?;
        for (key, (a, b)) in opts {
            match key.as_str() {
                "PROCEDURE" => func = Some((a, b)),
                "LEFTARG" | "RIGHTARG" => {
                    self.cur.pos = a;
                    let save = self.cur.end;
                    self.cur.end = b;
                    let dt = self.data_type(&[])?;
                    self.cur.end = save;
                    self.add_type_dep(id, &dt);
                    if key == "LEFTARG" {
                        o.left = Some(dt.name);
                    } else {
                        o.right = Some(dt.name);
                    }
                }
                "COMMUTATOR" | "NEGATOR" => {
                    let lx = self.lx();
                    let text = if lx.raw(a).eq_ignore_ascii_case("OPERATOR") {
                        let sch = lx.text_of(a + 2);
                        let op = lx.get_text(a + 4, b - 1);
                        format!("OPERATOR({}.{op})", quote(&sch))
                    } else {
                        lx.get_text(a, b)
                    };
                    if key == "COMMUTATOR" {
                        o.commutator = Some(text);
                    } else {
                        o.negator = Some(text);
                    }
                }
                "MERGES" => o.merges = true,
                "HASHES" => o.hashes = true,
                "RESTRICT" => rest = Some((a, b)),
                "JOIN" => join = Some((a, b)),
                _ => {}
            }
        }
        let args = match (&o.left, &o.right) {
            (Some(l), Some(r)) => format!("({l}, {r})"),
            (Some(l), None) => format!("({l})"),
            (None, r) => format!("({})", r.as_deref().unwrap_or("null")),
        };
        if let Some((a, b)) = func {
            o.procedure = Some(self.lx().full(a, b).to_owned());
            self.func_dep(id, a, b, &args);
        }
        if let Some((a, b)) = rest {
            o.restrict = Some(self.lx().full(a, b).to_owned());
            self.func_dep(id, a, b, &args);
        }
        if let Some((a, b)) = join {
            o.join = Some(self.lx().full(a, b).to_owned());
            self.func_dep(id, a, b, &args);
        }
        self.db.objs[id].name = o.signature();
        self.db.objs[id].body = Body::Operator(Box::new(o));
        self.add_child(schema, id)
    }

    /// `parseOperatorSignature`: `op(left, right)` from `(left, right)` with NONE.
    fn operator_signature(&mut self, name: &str) -> Res<String> {
        let (a, b) = self.cur.parens()?;
        let items = self.cur.split_commas(a, b);
        let mut sides = Vec::new();
        for (x, y) in items {
            if self.lx().raw(x).eq_ignore_ascii_case("NONE") {
                sides.push(None);
            } else {
                self.cur.pos = x;
                let save = self.cur.end;
                self.cur.end = y;
                sides.push(Some(self.data_type(&[])?.name));
                self.cur.end = save;
            }
        }
        self.cur.pos = b + 1;
        let l = sides.first().cloned().flatten();
        let r = sides.get(1).cloned().flatten();
        Ok(format!(
            "{name}({}, {})",
            l.as_deref().unwrap_or("NONE"),
            r.as_deref().unwrap_or("NONE")
        ))
    }

    // ------------------------------------------------------------ aggregates

    /// `getParamFuncSignature`.
    fn agg_func_sig(f: &Function, a: &kinds::Aggregate, param: &str) -> String {
        let decl = |args: &[Arg]| -> String {
            let mut s = String::new();
            for arg in args {
                kinds::function::declaration(arg, &mut s, false, true);
                s.push_str(", ");
            }
            s
        };
        let direct = a.direct_count.min(f.args.len());
        let order_by = &f.args[direct..];
        let mut sb = String::from("(");
        match param {
            "SFUNC" | "MSFUNC" | "MINVFUNC" => {
                let t = if param == "SFUNC" {
                    a.s_type.clone()
                } else {
                    a.ms_type.clone().unwrap_or_default()
                };
                sb.push_str(&t);
                sb.push_str(", ");
                sb.push_str(&decl(if order_by.is_empty() {
                    &f.args
                } else {
                    order_by
                }));
            }
            "FINALFUNC" | "MFINALFUNC" => {
                let t = if param == "FINALFUNC" {
                    a.s_type.clone()
                } else {
                    a.ms_type.clone().unwrap_or_default()
                };
                sb.push_str(&t);
                sb.push_str(", ");
                if direct > 0 && !order_by.is_empty() {
                    sb.push_str(&decl(&f.args[..direct]));
                }
            }
            "COMBINEFUNC" => sb.push_str(&format!("{0}, {0}, ", a.s_type)),
            "DESERIALFUNC" => {
                sb.push_str("bytea, ");
                sb.push_str(&decl(&f.args));
            }
            _ => sb.push_str(&decl(&f.args)),
        }
        sb.truncate(sb.len().saturating_sub(2).max(1));
        sb.push(')');
        sb
    }

    fn agg_args(&mut self, items: &[(usize, usize)], f: &mut Function, id: Id) -> Res<()> {
        for &(x, y) in items {
            self.cur.pos = x;
            let save = self.cur.end;
            self.cur.end = y;
            let mut mode = "IN".to_owned();
            for m in ["INOUT", "IN", "OUT", "VARIADIC"] {
                if self.cur.is(m) {
                    mode = m.to_owned();
                    self.cur.bump();
                    break;
                }
            }
            let name = if self.is_arg_name() {
                Some(self.cur.ident()?)
            } else {
                None
            };
            let dt = self.data_type(&[])?;
            self.cur.end = save;
            self.add_type_dep(id, &dt);
            f.args.push(Arg {
                mode,
                name,
                data_type: dt.name,
                default: None,
            });
        }
        Ok(())
    }

    fn create_aggregate(&mut self) -> Res<()> {
        let q = self.cur.qname()?;
        let (s, name) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        let schema_name = s.clone().unwrap_or_default();
        let id = self.db.alloc(Kind::Aggregate, "", Body::None);
        let mut f = Function::new(&name);
        let mut a = kinds::Aggregate {
            kind: "NORMAL".into(),
            ..Default::default()
        };
        let mut has_args = false;
        // function_args: `(*)`, `(args)`, `(args ORDER BY args)`
        if self.cur.is("(") && !self.is_old_style_agg() {
            has_args = true;
            let (x, y) = self.cur.parens()?;
            let after = self.cur.pos;
            let lx = self.lx();
            let order = (x..y).find(|&i| {
                lx.raw(i).eq_ignore_ascii_case("ORDER")
                    && i + 1 < y
                    && lx.raw(i + 1).eq_ignore_ascii_case("BY")
            });
            let star = y == x + 1 && lx.raw(x) == "*";
            if !star {
                let direct_end = order.unwrap_or(y);
                let direct = if direct_end > x {
                    self.cur.split_commas(x, direct_end)
                } else {
                    Vec::new()
                };
                self.agg_args(&direct, &mut f, id)?;
                a.direct_count = f.args.len();
                if let Some(o) = order {
                    let rest = self.cur.split_commas(o + 2, y);
                    self.agg_args(&rest, &mut f, id)?;
                }
            }
            self.cur.pos = after;
        }
        // options
        let mut opts = self.eq_options()?;
        let lx = self.lx();
        // `func_name(args)` keeps only the name (aggregate_function_args are ignored)
        for (k, r) in opts.iter_mut() {
            if k.ends_with("FUNC")
                && let Some(p) = (r.0..r.1).find(|&i| lx.raw(i) == "(")
            {
                r.1 = p;
            }
        }
        let text = |r: (usize, usize)| lx.full(r.0, r.1).to_owned();
        let get_text = |r: (usize, usize)| lx.get_text(r.0, r.1);
        let mut deps: Vec<(&'static str, (usize, usize))> = Vec::new();
        let mut fin_mod = None;
        let mut mfin_mod = None;
        for (key, r) in &opts {
            if key == "BASETYPE" && !has_args && !lx.raw(r.0).eq_ignore_ascii_case("ANY") {
                self.cur.pos = r.0;
                let save = self.cur.end;
                self.cur.end = r.1;
                let dt = self.data_type(&[])?;
                self.cur.end = save;
                f.args.push(Arg {
                    mode: "IN".into(),
                    name: None,
                    data_type: text(*r),
                    default: None,
                });
                self.add_type_dep(id, &dt);
                a.direct_count = 1;
            }
        }
        // STYPE first (its dependency is added before the arguments' in the original)
        let stype = opts
            .iter()
            .find(|(k, _)| k == "STYPE")
            .map(|(_, r)| *r)
            .ok_or("STYPE is missing")?;
        a.s_type = text(stype);
        let st_deps = {
            self.cur.pos = stype.0;
            let save = self.cur.end;
            self.cur.end = stype.1;
            let dt = self.data_type(&[])?;
            self.cur.end = save;
            dt
        };
        let arg_deps: Vec<ObjRef> = std::mem::take(&mut self.db.obj_mut(id).deps);
        self.add_type_dep(id, &st_deps);
        for d in arg_deps {
            self.db.obj_mut(id).add_dep(d);
        }
        for (key, r) in &opts {
            match key.as_str() {
                "SFUNC" => {
                    a.s_func = text(*r);
                    deps.push(("SFUNC", *r));
                }
                "SSPACE" => a.s_space = get_text(*r).parse().unwrap_or(0),
                "FINALFUNC" => {
                    a.final_func = Some(text(*r));
                    deps.push(("FINALFUNC", *r));
                }
                "FINALFUNC_EXTRA" => a.final_func_extra = true,
                "FINALFUNC_MODIFY" => fin_mod = Some(lx.raw(r.0).to_uppercase()),
                "COMBINEFUNC" => {
                    a.combine_func = Some(text(*r));
                    deps.push(("COMBINEFUNC", *r));
                }
                "SERIALFUNC" => {
                    a.serial_func = Some(text(*r));
                    deps.push(("SERIALFUNC", *r));
                }
                "DESERIALFUNC" => {
                    a.deserial_func = Some(text(*r));
                    deps.push(("DESERIALFUNC", *r));
                }
                "INITCOND" => a.init_cond = Some(get_text(*r)),
                "MSFUNC" => {
                    a.ms_func = Some(text(*r));
                    deps.push(("MSFUNC", *r));
                }
                "MINVFUNC" => {
                    a.minv_func = Some(text(*r));
                    deps.push(("MINVFUNC", *r));
                }
                "MSTYPE" => a.ms_type = Some(text(*r)),
                "MSSPACE" => a.ms_space = get_text(*r).parse().unwrap_or(0),
                "MFINALFUNC" => {
                    a.mfinal_func = Some(text(*r));
                    deps.push(("MFINALFUNC", *r));
                }
                "MFINALFUNC_EXTRA" => a.mfinal_func_extra = true,
                "MFINALFUNC_MODIFY" => mfin_mod = Some(lx.raw(r.0).to_uppercase()),
                "MINITCOND" => a.minit_cond = Some(get_text(*r)),
                "SORTOP" => {
                    let (op_text, schema_op) = if lx.raw(r.0).eq_ignore_ascii_case("OPERATOR") {
                        let sch = lx.text_of(r.0 + 2);
                        let op = lx.get_text(r.0 + 4, r.1 - 1);
                        (format!("OPERATOR({}.{op})", quote(&sch)), Some((sch, op)))
                    } else {
                        (lx.get_text(r.0, r.1), None)
                    };
                    a.sort_op = Some(op_text);
                    if let Some((sch, op)) = schema_op {
                        let t = f
                            .args
                            .first()
                            .map(|x| x.data_type.clone())
                            .unwrap_or_default();
                        self.add_dep(
                            id,
                            Some(&sch),
                            Some(&format!("{op}({t}, {t})")),
                            None,
                            Kind::Operator,
                        );
                    }
                }
                "PARALLEL" => f.parallel = Some(lx.raw(r.0).to_uppercase()),
                "HYPOTHETICAL" => a.kind = "HYPOTHETICAL".into(),
                _ => {}
            }
        }
        if a.final_func.is_none() {
            f.returns = Some(get_text(stype));
        }
        if a.kind != "HYPOTHETICAL" && f.args.len() != a.direct_count {
            a.kind = "ORDERED".into();
        }
        let default_mod = if a.kind == "NORMAL" {
            "READ_ONLY"
        } else {
            "READ_WRITE"
        };
        let norm = |m: Option<String>| m.map(|m| m.replace('-', "_")).filter(|m| m != default_mod);
        a.final_func_modify = norm(fin_mod);
        a.mfinal_func_modify = norm(mfin_mod);
        // function dependencies with their computed signatures: SFUNC, then MSTYPE, then the rest
        let mstype = opts.iter().find(|(k, _)| k == "MSTYPE").map(|(_, r)| *r);
        let mut ordered = Vec::new();
        ordered.extend(deps.iter().filter(|(p, _)| *p == "SFUNC").copied());
        let rest: Vec<(&'static str, (usize, usize))> = deps
            .iter()
            .filter(|(p, _)| *p != "SFUNC")
            .copied()
            .collect();
        let mut pending_mstype = mstype;
        let mut all: Vec<(&'static str, (usize, usize))> = ordered;
        all.push(("MSTYPE_DEP", (0, 0)));
        all.extend(rest);
        for (param, (x, y)) in all {
            if param == "MSTYPE_DEP" {
                if let Some(r) = pending_mstype.take() {
                    self.cur.pos = r.0;
                    let save = self.cur.end;
                    self.cur.end = r.1;
                    let dt = self.data_type(&[])?;
                    self.cur.end = save;
                    self.add_type_dep(id, &dt);
                }
                continue;
            }
            let sig = Self::agg_func_sig(&f, &a, param);
            let parts = self.parts(x, y);
            if param == "FINALFUNC" && parts.len() > 1 {
                let (fs, fname) = Self::split_name(&parts);
                a.final_ref = Some(ObjRef::new(
                    fs.as_deref(),
                    Some(&format!("{fname}{sig}")),
                    None,
                    Kind::Function,
                ));
            }
            self.func_dep(id, x, y, &sig);
        }
        f.aggregate = Some(Box::new(a));
        let mut sig = f.signature();
        if !has_args && f.args.is_empty() {
            sig = format!("{}()", quote(&name));
        }
        let _ = schema_name;
        self.db.objs[id].name = sig;
        self.db.objs[id].body = Body::Function(Box::new(f));
        self.add_child(schema, id)
    }

    /// `CREATE AGGREGATE name (BASETYPE = ...)`: options right after the name.
    fn is_old_style_agg(&self) -> bool {
        let c = &self.cur;
        c.is("(") && c.is_at(2, "=")
    }

    // ------------------------------------------------------------ views

    fn create_view(&mut self) -> Res<()> {
        let materialized = self.cur.eat("MATERIALIZED");
        self.cur.eat("TEMP");
        self.cur.eat("TEMPORARY");
        let recursive = self.cur.eat("RECURSIVE");
        self.cur.expect("VIEW")?;
        self.cur.eat_seq(&["IF", "NOT", "EXISTS"]);
        let q = self.cur.qname()?;
        let (s, n) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        let mut v = View {
            materialized,
            ..View::default()
        };
        if self.cur.is("(") {
            v.column_names = self.name_list()?;
        }
        if materialized {
            if self.cur.eat("USING") {
                v.method = self.cur.ident()?;
            } else if let Some(m) = &self.state.access_method {
                v.method = m.clone();
            }
        }
        if self.cur.is("WITH") && self.cur.is_at(1, "(") {
            self.cur.bump();
            let (a, b) = self.cur.parens()?;
            for (s, e) in self.cur.split_commas(a, b) {
                let (k, val) = self.storage_param(s, e);
                map_put(&mut v.options, quote(&k), val);
            }
        }
        if materialized {
            if self.cur.eat("TABLESPACE") {
                v.tablespace = Some(self.cur.ident()?);
            } else if let Some(ts) = &self.state.tablespace {
                v.tablespace = Some(ts.clone());
            }
        }
        self.cur.expect("AS")?;
        let a = self.cur.pos;
        let mut b = self.cur.end;
        // trailing WITH [CASCADED|LOCAL] CHECK OPTION / WITH [NO] DATA
        let lx = self.lx();
        if b >= a + 3
            && lx.raw(b - 1).eq_ignore_ascii_case("OPTION")
            && lx.raw(b - 2).eq_ignore_ascii_case("CHECK")
        {
            let mut w = b - 2;
            let mut local = false;
            if lx.raw(w - 1).eq_ignore_ascii_case("LOCAL") {
                local = true;
                w -= 1;
            } else if lx.raw(w - 1).eq_ignore_ascii_case("CASCADED") {
                w -= 1;
            }
            map_put(
                &mut v.options,
                "check_option".into(),
                if local { "local" } else { "cascaded" }.into(),
            );
            b = w - 1;
        }
        if materialized && b >= a + 2 && lx.raw(b - 1).eq_ignore_ascii_case("DATA") {
            let no = lx.raw(b - 2).eq_ignore_ascii_case("NO");
            v.with_data = !no;
            b -= if no { 3 } else { 2 };
        } else if materialized {
            v.with_data = true;
        }
        if recursive {
            let cols = v
                .column_names
                .iter()
                .map(|c| quote(c))
                .collect::<Vec<_>>()
                .join(", ");
            let name_text = q.last().map(|x| quote(x)).unwrap_or_default();
            v.query = format!(
                "WITH RECURSIVE {name_text}({cols}) AS (\n{}\n)\nSELECT {cols}\nFROM {name_text}",
                lx.full(a, b)
            );
            v.normalized_query = v.query.clone();
            v.column_names.clear();
        } else {
            v.query = lx.full(a, b).to_owned();
            v.normalized_query = lx.normalized(a, b);
        }
        self.cur.pos = self.cur.end;
        let id = self.db.alloc(Kind::View, &n, Body::View(Box::new(v)));
        self.add_child(schema, id)?;
        self.launch(id, LaunchKind::View, (a, b));
        Ok(())
    }

    fn alter_relation_owner(&mut self) -> Res<()> {
        let mut kind = Kind::View;
        if self.cur.eat_seq(&["FOREIGN", "TABLE"]) {
            kind = Kind::Table;
        } else {
            self.cur.eat("MATERIALIZED");
            self.cur.expect("VIEW")?;
        }
        self.cur.eat_seq(&["IF", "EXISTS"]);
        self.cur.eat("ONLY");
        let q = self.cur.qname()?;
        let (s, n) = Self::split_name(&q);
        let schema = self.schema_id(s.as_deref())?;
        let Some(id) = self.db.st(schema).child(&n, kind).map(|x| x.id) else {
            return Ok(());
        };
        let (a, b) = (self.cur.pos, self.cur.end);
        for (x, y) in self.cur.split_commas(a, b) {
            self.cur.pos = x;
            self.cur.end = y;
            if self.cur.eat_seq(&["OWNER", "TO"]) {
                let owner = self.cur.ident()?;
                if !self.settings.ignore_privileges {
                    self.db.obj_mut(id).owner = Some(owner);
                }
            } else if self.cur.eat_seq(&["CLUSTER", "ON"]) {
                let iname = self.cur.ident()?;
                if let Some(i) = self.db.st(id).child(&iname, Kind::Index).map(|x| x.id)
                    && let Body::Index(ix) = &mut self.db.obj_mut(i).body
                {
                    ix.clustered = true;
                }
            } else if self.cur.eat("ALTER") {
                self.cur.eat("COLUMN");
                let col = self.cur.ident()?;
                if self.cur.eat_seq(&["SET", "DEFAULT"]) {
                    let v = self.lx().full(self.cur.pos, self.cur.end).to_owned();
                    if let Body::View(view) = &mut self.db.obj_mut(id).body {
                        map_put(&mut view.default_values, col, v);
                    }
                }
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ owner / comment / grant

    /// Object kind keyword(s) at the cursor, for ALTER ... OWNER TO / COMMENT ON / GRANT ON.
    fn object_kind(&mut self) -> Option<Kind> {
        let c = &mut self.cur;
        let k = if c.eat("SCHEMA") {
            Kind::Schema
        } else if c.eat("TABLE") {
            Kind::Table
        } else if c.eat("SEQUENCE") {
            Kind::Sequence
        } else if c.eat("FUNCTION") {
            Kind::Function
        } else if c.eat("PROCEDURE") {
            Kind::Procedure
        } else if c.eat("AGGREGATE") {
            Kind::Aggregate
        } else if c.eat("VIEW") || c.eat_seq(&["MATERIALIZED", "VIEW"]) {
            Kind::View
        } else if c.eat("TYPE") {
            Kind::Type
        } else if c.eat("DOMAIN") {
            Kind::Domain
        } else if c.eat("INDEX") {
            Kind::Index
        } else if c.eat("COLUMN") {
            Kind::Column
        } else if c.eat("CONSTRAINT") {
            Kind::Constraint
        } else if c.eat("EXTENSION") {
            Kind::Extension
        } else if c.eat("TRIGGER") {
            Kind::Trigger
        } else if c.eat("RULE") {
            Kind::Rule
        } else if c.eat("POLICY") {
            Kind::Policy
        } else if c.eat("COLLATION") {
            Kind::Collation
        } else if c.eat("OPERATOR") {
            Kind::Operator
        } else if c.eat("SERVER") {
            Kind::Server
        } else if c.eat_seq(&["FOREIGN", "DATA", "WRAPPER"]) {
            Kind::ForeignDataWrapper
        } else if c.eat_seq(&["FOREIGN", "TABLE"]) {
            Kind::Table
        } else if c.eat_seq(&["FOREIGN", "SERVER"]) {
            Kind::Server
        } else if c.eat_seq(&["EVENT", "TRIGGER"]) {
            Kind::EventTrigger
        } else if c.eat("STATISTICS") {
            Kind::Statistics
        } else if c.eat("CAST") {
            Kind::Cast
        } else if c.eat_seq(&["TEXT", "SEARCH", "DICTIONARY"]) {
            Kind::FtsDictionary
        } else if c.eat_seq(&["TEXT", "SEARCH", "CONFIGURATION"]) {
            Kind::FtsConfiguration
        } else if c.eat_seq(&["TEXT", "SEARCH", "PARSER"]) {
            Kind::FtsParser
        } else if c.eat_seq(&["TEXT", "SEARCH", "TEMPLATE"]) {
            Kind::FtsTemplate
        } else {
            return None;
        };
        Some(k)
    }

    /// Finds a schema-level or top-level object by kind and name parts.
    fn find(&mut self, kind: Kind, q: &[String], signature: Option<String>) -> Res<Option<Id>> {
        let (s, n) = Self::split_name(q);
        let top = matches!(
            kind,
            Kind::Schema
                | Kind::Extension
                | Kind::ForeignDataWrapper
                | Kind::Server
                | Kind::EventTrigger
        );
        if top {
            return Ok(self.db.st(0).child(&n, kind).map(|x| x.id));
        }
        let schema = self.db.st(self.schema_id(s.as_deref())?);
        Ok(match kind {
            Kind::Function | Kind::Procedure | Kind::Aggregate => {
                let sig = format!("{}{}", quote(&n), signature.unwrap_or_default());
                schema.function(&sig).map(|x| x.id)
            }
            Kind::Table => schema.relation(&n).map(|x| x.id),
            Kind::Type => schema
                .child(&n, Kind::Type)
                .or_else(|| schema.child(&n, Kind::Domain))
                .map(|x| x.id),
            Kind::Index => schema.index_by_name(&n).map(|x| x.id),
            _ => schema.child(&n, kind).map(|x| x.id),
        })
    }

    /// `parseArguments`: the signature part `(type, ...)` without OUT arguments; an
    /// aggregate's `ORDER BY` arguments follow its direct ones, `(*)` has none.
    fn signature_args(&mut self) -> Res<String> {
        if self.cur.is("(") && self.cur.is_at(1, "*") && self.cur.is_at(2, ")") {
            self.cur.pos += 3;
            return Ok("()".to_owned());
        }
        let lx = self.lx();
        let (a, b) = {
            let save = self.cur.pos;
            let r = self.cur.parens()?;
            self.cur.pos = save;
            r
        };
        if let Some(o) = (a..b).find(|&i| {
            lx.raw(i).eq_ignore_ascii_case("ORDER") && lx.raw(i + 1).eq_ignore_ascii_case("BY")
        }) {
            let mut f = Function::new("noname");
            for (x, y) in self
                .cur
                .split_commas(a, o)
                .into_iter()
                .chain(self.cur.split_commas(o + 2, b))
            {
                self.cur.pos = x;
                let save = self.cur.end;
                self.cur.end = y;
                let mut mode = "IN".to_owned();
                for m in ["INOUT", "IN", "OUT", "VARIADIC"] {
                    if self.cur.is(m) {
                        mode = m.to_owned();
                        self.cur.bump();
                        break;
                    }
                }
                let name = if self.is_arg_name() {
                    Some(self.cur.ident()?)
                } else {
                    None
                };
                let dt = self.data_type(&[])?;
                self.cur.end = save;
                f.args.push(Arg {
                    mode,
                    name,
                    data_type: dt.name,
                    default: None,
                });
            }
            self.cur.pos = b + 1;
            let sig = f.signature();
            return Ok(sig["noname".len()..].to_owned());
        }
        let args = self.function_args(false)?;
        let mut f = Function::new("noname");
        f.args = args.into_iter().map(|(a, _, _)| a).collect();
        let sig = f.signature();
        Ok(sig["noname".len()..].to_owned())
    }

    fn alter_owner(&mut self) -> Res<()> {
        let Some(kind) = self.object_kind() else {
            return Ok(());
        };
        if self.settings.ignore_privileges {
            return Ok(());
        }
        if kind == Kind::Operator {
            let (s, name) = self.operator_name()?;
            let sig = self.operator_signature(&name)?;
            if !self.cur.eat_seq(&["OWNER", "TO"]) {
                return Ok(());
            }
            let owner = self.cur.ident()?;
            let schema = self.schema_id(s.as_deref())?;
            if let Some(id) = self.db.st(schema).child(&sig, Kind::Operator).map(|x| x.id) {
                self.db.obj_mut(id).owner = Some(owner);
            }
            return Ok(());
        }
        let q = self.cur.qname()?;
        let sig = if kind.is_function_like() && self.cur.is("(") {
            Some(self.signature_args()?)
        } else {
            None
        };
        if !self.cur.eat_seq(&["OWNER", "TO"]) {
            return Ok(());
        }
        let owner = self.cur.ident()?;
        if kind == Kind::Schema
            && q.last().map(String::as_str) == Some(DEFAULT_SCHEMA)
            && owner == "postgres"
        {
            return Ok(());
        }
        if let Some(id) = self.find(kind, &q, sig)? {
            self.db.obj_mut(id).owner = Some(owner);
        }
        Ok(())
    }

    fn comment_on(&mut self) -> Res<()> {
        let Some(kind) = self.object_kind() else {
            return Ok(());
        };
        if kind == Kind::Operator {
            let (s, name) = self.operator_name()?;
            let sig = self.operator_signature(&name)?;
            self.cur.expect("IS")?;
            let comment = if self.cur.is("NULL") {
                None
            } else {
                Some(self.lx().full(self.cur.pos, self.cur.end).replace('\r', ""))
            };
            let schema = self.schema_id(s.as_deref())?;
            if let Some(id) = self.db.st(schema).child(&sig, Kind::Operator).map(|x| x.id) {
                self.db.obj_mut(id).comment = comment;
            }
            return Ok(());
        }
        if kind == Kind::Cast {
            return self.comment_on_cast();
        }
        let q = self.cur.qname()?;
        let sig = if kind.is_function_like() && self.cur.is("(") {
            Some(self.signature_args()?)
        } else {
            None
        };
        let mut parent: Option<Vec<String>> = None;
        let mut on_domain = false;
        if matches!(
            kind,
            Kind::Constraint | Kind::Trigger | Kind::Rule | Kind::Policy
        ) && self.cur.eat("ON")
        {
            on_domain = self.cur.eat("DOMAIN");
            parent = Some(self.cur.qname()?);
        }
        self.cur.expect("IS")?;
        let comment = if self.cur.is("NULL") {
            None
        } else {
            let (a, b) = (self.cur.pos, self.cur.end);
            Some(self.lx().full(a, b).replace('\r', ""))
        };
        let (_, name) = Self::split_name(&q);
        let target = match kind {
            Kind::Column => {
                let n = q.len();
                if n < 3 {
                    return Err("COMMENT ON COLUMN: table name is missing".into());
                }
                let schema = self.schema_id(Some(&q[n - 3]))?;
                let tname = &q[n - 2];
                if let Some(t) = self.db.st(schema).child(tname, Kind::Table).map(|t| t.id) {
                    match self.db.st(t).column(&name).map(|c| c.id) {
                        Some(c) => Some(c),
                        None => {
                            let has_inh = matches!(&self.db.obj(t).body, Body::Table(x) if !x.inherits.is_empty());
                            if !has_inh {
                                return Err(format!("column {name} not found"));
                            }
                            let id = self.db.alloc(
                                Kind::Column,
                                &name,
                                Body::Column(Box::new(Column {
                                    is_inherit: true,
                                    ..Column::default()
                                })),
                            );
                            self.add_child(t, id)?;
                            Some(id)
                        }
                    }
                } else if let Some(v) = self.db.st(schema).child(tname, Kind::View).map(|v| v.id) {
                    if let (Body::View(view), Some(c)) =
                        (&mut self.db.obj_mut(v).body, comment.clone())
                        && !c.is_empty()
                    {
                        map_put(&mut view.column_comments, name.clone(), c);
                    }
                    None
                } else if let Some(t) = self.db.st(schema).child(tname, Kind::Type).map(|t| t.id) {
                    kinds::types::set_attr_comment(self.db, t, &name, comment.clone());
                    None
                } else {
                    return Err(format!("relation {tname} not found"));
                }
            }
            Kind::Constraint | Kind::Trigger | Kind::Rule | Kind::Policy => {
                let p = parent.ok_or("ON is missing")?;
                let (ps, pn) = Self::split_name(&p);
                let schema = self.db.st(self.schema_id(ps.as_deref())?);
                if on_domain {
                    let d = schema
                        .child(&pn, Kind::Domain)
                        .ok_or(format!("domain {pn} not found"))?;
                    let found = match d.body() {
                        Body::Domain(dd) => dd
                            .constraints
                            .iter()
                            .copied()
                            .find(|&c| self.db.obj(c).name == name),
                        _ => None,
                    };
                    if let Some(id) = found {
                        self.db.obj_mut(id).comment = comment;
                    }
                    return Ok(());
                }
                let cont = if kind == Kind::Constraint {
                    schema.child(&pn, Kind::Table)
                } else {
                    schema
                        .child(&pn, Kind::Table)
                        .or_else(|| schema.child(&pn, Kind::View))
                };
                cont.and_then(|c| c.child(&name, kind)).map(|x| x.id)
            }
            Kind::Schema if name == DEFAULT_SCHEMA => None,
            Kind::Index => {
                let (s, n) = Self::split_name(&q);
                let schema = self.db.st(self.schema_id(s.as_deref())?);
                let mut found = None;
                for c in schema.children() {
                    if matches!(c.kind(), Kind::Table | Kind::View) {
                        for ch in c.children() {
                            if ch.name() == n
                                && matches!(ch.kind(), Kind::Index | Kind::Constraint)
                                && (found.is_none() || ch.kind() == Kind::Index)
                            {
                                found = Some(ch.id);
                            }
                        }
                    }
                }
                found
            }
            _ => self.find(kind, &q, sig)?,
        };
        if let Some(id) = target {
            self.db.obj_mut(id).comment = comment;
        }
        Ok(())
    }

    fn grant(&mut self) -> Res<()> {
        let revoke = self.cur.is("REVOKE");
        let lx0 = self.lx();
        let go = (self.cur.pos..self.cur.end).any(|i| lx0.raw(i).eq_ignore_ascii_case("OPTION"));
        self.cur.bump();
        let state = if revoke { "REVOKE" } else { "GRANT" };
        if revoke {
            self.cur.eat_seq(&["GRANT", "OPTION", "FOR"]);
        }
        if self.settings.ignore_privileges {
            return Ok(());
        }
        // permissions up to ON
        let a = self.cur.pos;
        let mut depth = 0;
        while !self.cur.at_end() && !(depth == 0 && self.cur.is("ON")) {
            match self.cur.raw() {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => {}
            }
            self.cur.bump();
        }
        let perm_end = self.cur.pos;
        if !self.cur.eat("ON") {
            return Ok(()); // role grants
        }
        if self.cur.is("ALL") {
            return Ok(());
        }
        let explicit = self.object_kind();
        let kind = match explicit {
            None => Kind::Table,
            Some(Kind::Function | Kind::Procedure) => explicit.expect("kind"),
            Some(
                k @ (Kind::Table
                | Kind::Sequence
                | Kind::Domain
                | Kind::Schema
                | Kind::Type
                | Kind::Server
                | Kind::ForeignDataWrapper),
            ) => k,
            _ => return Ok(()),
        };
        // objects up to TO / FROM
        let mut targets: Vec<(Vec<String>, Option<String>)> = Vec::new();
        loop {
            let q = self.cur.qname()?;
            let sig = if kind.is_function_like() {
                Some(self.signature_args()?)
            } else {
                None
            };
            targets.push((q, sig));
            if !self.cur.eat(",") {
                break;
            }
        }
        if !(self.cur.eat("TO") || self.cur.eat("FROM")) {
            return Ok(());
        }
        let mut roles = Vec::new();
        loop {
            let group = self.cur.eat("GROUP");
            let a = self.cur.pos;
            if self.cur.is("CURRENT_USER")
                || self.cur.is("SESSION_USER")
                || self.cur.is("CURRENT_ROLE")
            {
                self.cur.bump();
            } else {
                self.cur.bump();
                let role = self.lx().full(a, self.cur.pos).to_owned();
                roles.push(if group { format!("GROUP {role}") } else { role });
            }
            if !self.cur.eat(",") {
                break;
            }
        }
        if roles.is_empty() {
            return Ok(());
        }
        // column privileges
        let lx = self.lx();
        let perm_items = self.cur.split_commas(a, perm_end);
        let has_cols = perm_items
            .iter()
            .any(|(s, e)| (*s..*e).any(|i| lx.raw(i) == "("));
        if has_cols {
            return self.grant_columns(state, &perm_items, &targets, &roles, go);
        }
        let permissions: Vec<String> = perm_items
            .iter()
            .map(|(s, e)| lx.full(*s, *e).to_uppercase())
            .collect();
        let permissions = permissions.join(",");
        for (q, sig) in targets {
            let Some(id) = self.find(kind, &q, sig)? else {
                return Err(format!("object {} not found", q.join(".")));
            };
            let st = self.db.st(id);
            let name = match kind {
                Kind::Function | Kind::Procedure => {
                    let mut sb = format!("{} {}.", kind.name(), quote(st.up().name()));
                    if let Body::Function(f) = st.body() {
                        kinds::function::signature(f, &mut sb, false, true);
                    }
                    sb
                }
                Kind::Server => format!("FOREIGN SERVER {}", st.qualified_name()),
                _ => format!("{} {}", kind.type_name(), st.qualified_name()),
            };
            for role in &roles {
                let p = Privilege {
                    state: state.to_owned(),
                    permission: permissions.clone(),
                    name: Some(name.clone()),
                    role: role.clone(),
                    grant_option: go,
                };
                self.db.obj_mut(id).add_privilege(p);
            }
        }
        Ok(())
    }

    fn grant_columns(
        &mut self,
        state: &str,
        perm_items: &[(usize, usize)],
        targets: &[(Vec<String>, Option<String>)],
        roles: &[String],
        go: bool,
    ) -> Res<()> {
        let lx = self.lx();
        // column → privileges, in HashMap order
        let mut col_priv: Vec<(String, Vec<String>)> = Vec::new();
        for (s, e) in perm_items {
            let open = (*s..*e).find(|&i| lx.raw(i) == "(");
            let Some(open) = open else { continue };
            let priv_name = lx.full(*s, open).trim().to_uppercase();
            for (cs, ce) in self.cur.split_commas(open + 1, e - 1) {
                let col = lx.get_text(cs, ce);
                match col_priv.iter_mut().find(|(c, _)| *c == col) {
                    Some(entry) => entry.1.push(priv_name.clone()),
                    None => col_priv.push((col, vec![priv_name.clone()])),
                }
            }
        }
        for (q, _) in targets {
            let Some(rel) = self.find(Kind::Table, q, None)? else {
                return Err(format!("relation {} not found", q.join(".")));
            };
            let qn = self.db.st(rel).qualified_name();
            for (col, privs) in crate::java::hash_order(&col_priv) {
                let perm = privs
                    .iter()
                    .map(|p| format!("{p}({col})"))
                    .collect::<Vec<_>>()
                    .join(",");
                for role in roles {
                    let p = Privilege {
                        state: state.to_owned(),
                        permission: perm.clone(),
                        name: Some(format!("TABLE {qn}")),
                        role: role.clone(),
                        grant_option: go,
                    };
                    if self.db.obj(rel).kind != Kind::Table {
                        self.db.obj_mut(rel).add_privilege(p);
                    } else {
                        let cid = self
                            .db
                            .st(rel)
                            .column(col)
                            .map(|c| c.id)
                            .ok_or(format!("column {col} not found"))?;
                        self.db.obj_mut(cid).add_privilege(p);
                    }
                }
            }
        }
        Ok(())
    }
}

/// `unquoteQuotedString` for a string constant token (plain, E'', or dollar-quoted).
fn unquote_string(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix('$') {
        let tag_end = rest.find('$').map(|i| i + 2).unwrap_or(1);
        let tag = &raw[..tag_end];
        return raw[tag_end..raw.len() - tag.len()].to_owned();
    }
    let start = raw.find('\'').map(|i| i + 1).unwrap_or(0);
    raw[start..raw.len().saturating_sub(1)].replace("''", "'")
}
