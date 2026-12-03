//! The schema model: `AbstractStatement` and its PG subclasses as one arena (`Db`) of
//! `Obj` nodes. A statement is addressed by `(db, id)`; `St` bundles the two.
//!
//! Children keep the original's per-type `LinkedHashMap` order: `children` holds insertion
//! order and `St::children` sorts it stably by the container's group order (`fillChildrenList`).

use crate::kinds::Body;
use crate::pgutils;

/// `DbObjType`, in declaration order (the ordinal matters to `CompareTree`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Database,
    Cast,
    User,
    Role,
    Assembly,
    Schema,
    Extension,
    EventTrigger,
    ForeignDataWrapper,
    Server,
    UserMapping,
    Collation,
    Type,
    Domain,
    Sequence,
    Operator,
    FtsParser,
    FtsTemplate,
    FtsDictionary,
    FtsConfiguration,
    Table,
    Dictionary,
    Column,
    Function,
    Procedure,
    Aggregate,
    Index,
    Constraint,
    View,
    Statistics,
    Trigger,
    Rule,
    Policy,
}

impl Kind {
    /// `DbObjType.getTypeName()`.
    pub fn type_name(self) -> &'static str {
        match self {
            Kind::EventTrigger => "EVENT TRIGGER",
            Kind::ForeignDataWrapper => "FOREIGN DATA WRAPPER",
            Kind::UserMapping => "USER MAPPING",
            Kind::FtsParser => "TEXT SEARCH PARSER",
            Kind::FtsTemplate => "TEXT SEARCH TEMPLATE",
            Kind::FtsDictionary => "TEXT SEARCH DICTIONARY",
            Kind::FtsConfiguration => "TEXT SEARCH CONFIGURATION",
            k => k.name(),
        }
    }

    /// `DbObjType.name()` / `toString()`.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Database => "DATABASE",
            Kind::Cast => "CAST",
            Kind::User => "USER",
            Kind::Role => "ROLE",
            Kind::Assembly => "ASSEMBLY",
            Kind::Schema => "SCHEMA",
            Kind::Extension => "EXTENSION",
            Kind::EventTrigger => "EVENT_TRIGGER",
            Kind::ForeignDataWrapper => "FOREIGN_DATA_WRAPPER",
            Kind::Server => "SERVER",
            Kind::UserMapping => "USER_MAPPING",
            Kind::Collation => "COLLATION",
            Kind::Type => "TYPE",
            Kind::Domain => "DOMAIN",
            Kind::Sequence => "SEQUENCE",
            Kind::Operator => "OPERATOR",
            Kind::FtsParser => "FTS_PARSER",
            Kind::FtsTemplate => "FTS_TEMPLATE",
            Kind::FtsDictionary => "FTS_DICTIONARY",
            Kind::FtsConfiguration => "FTS_CONFIGURATION",
            Kind::Table => "TABLE",
            Kind::Dictionary => "DICTIONARY",
            Kind::Column => "COLUMN",
            Kind::Function => "FUNCTION",
            Kind::Procedure => "PROCEDURE",
            Kind::Aggregate => "AGGREGATE",
            Kind::Index => "INDEX",
            Kind::Constraint => "CONSTRAINT",
            Kind::View => "VIEW",
            Kind::Statistics => "STATISTICS",
            Kind::Trigger => "TRIGGER",
            Kind::Rule => "RULE",
            Kind::Policy => "POLICY",
        }
    }

    /// `DbObjType.valueOf(name)`.
    pub fn from_name(name: &str) -> Option<Kind> {
        use Kind::*;
        [
            Database,
            Cast,
            User,
            Role,
            Assembly,
            Schema,
            Extension,
            EventTrigger,
            ForeignDataWrapper,
            Server,
            UserMapping,
            Collation,
            Type,
            Domain,
            Sequence,
            Operator,
            FtsParser,
            FtsTemplate,
            FtsDictionary,
            FtsConfiguration,
            Table,
            Dictionary,
            Column,
            Function,
            Procedure,
            Aggregate,
            Index,
            Constraint,
            View,
            Statistics,
            Trigger,
            Rule,
            Policy,
        ]
        .into_iter()
        .find(|k| k.name() == name)
    }

    pub fn is_function_like(self) -> bool {
        matches!(self, Kind::Function | Kind::Procedure | Kind::Aggregate)
    }
}

/// `ObjectReference(schema, table, column, type)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ObjRef {
    pub schema: Option<String>,
    pub table: Option<String>,
    pub column: Option<String>,
    pub kind: Kind,
}

impl ObjRef {
    pub fn new(
        schema: Option<&str>,
        table: Option<&str>,
        column: Option<&str>,
        kind: Kind,
    ) -> Self {
        Self {
            schema: schema.map(str::to_owned),
            table: table.map(str::to_owned),
            column: column.map(str::to_owned),
            kind,
        }
    }
    pub fn top(name: &str, kind: Kind) -> Self {
        Self::new(Some(name), None, None, kind)
    }
    pub fn obj(schema: &str, name: &str, kind: Kind) -> Self {
        Self::new(Some(schema), Some(name), None, kind)
    }
    pub fn sub(schema: &str, table: &str, name: &str, kind: Kind) -> Self {
        Self::new(Some(schema), Some(table), Some(name), kind)
    }
}

/// `PgPrivilege` (`AbstractPrivilege`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Privilege {
    pub state: String,
    pub permission: String,
    pub name: Option<String>,
    pub role: String,
    pub grant_option: bool,
}

impl Privilege {
    pub fn is_revoke(&self) -> bool {
        self.state.eq_ignore_ascii_case("REVOKE")
    }
    fn sql(&self, revoke: bool) -> String {
        let mut sb = String::new();
        sb.push_str(if revoke { "REVOKE" } else { "GRANT" });
        sb.push(' ');
        sb.push_str(&self.permission);
        if let Some(n) = &self.name {
            sb.push_str(" ON ");
            sb.push_str(n);
        }
        sb.push_str(if revoke { " FROM " } else { " TO " });
        sb.push_str(&self.role);
        if self.grant_option {
            sb.push_str(if revoke {
                " CASCADE"
            } else {
                " WITH GRANT OPTION"
            });
        }
        sb
    }
    pub fn creation_sql(&self) -> String {
        self.sql(self.is_revoke())
    }
    pub fn drop_sql(&self) -> Option<String> {
        (!self.is_revoke()).then(|| self.sql(true))
    }
}

pub type Id = usize;

#[derive(Debug, Clone)]
pub struct Obj {
    pub kind: Kind,
    pub name: String,
    pub parent: Option<Id>,
    /// Children in insertion order (columns are kept apart in `columns`).
    pub children: Vec<Id>,
    /// Table columns, in order.
    pub columns: Vec<Id>,
    pub owner: Option<String>,
    pub comment: Option<String>,
    /// `LinkedHashSet<IPrivilege>`.
    pub privileges: Vec<Privilege>,
    /// `LinkedHashSet<ObjectReference>`.
    pub deps: Vec<ObjRef>,
    pub body: Body,
}

#[derive(Debug, Clone)]
pub struct Db {
    pub objs: Vec<Obj>,
    pub default_schema: Option<Id>,
}

pub const ROOT: Id = 0;
pub const DEFAULT_SCHEMA: &str = "public";

impl Default for Db {
    fn default() -> Self {
        Self::new()
    }
}

impl Db {
    pub fn new() -> Self {
        let root = Obj::new(Kind::Database, "DB_name_placeholder", Body::None);
        Self {
            objs: vec![root],
            default_schema: None,
        }
    }

    pub fn st(&self, id: Id) -> St<'_> {
        St { db: self, id }
    }

    /// Creates an object with no parent.
    pub fn alloc(&mut self, kind: Kind, name: &str, body: Body) -> Id {
        self.objs.push(Obj::new(kind, name, body));
        self.objs.len() - 1
    }

    /// `addChild` / `addUnique`: errors when a child of that group and name exists.
    pub fn add_child(&mut self, parent: Id, child: Id) -> Result<(), String> {
        let (kind, name) = (self.objs[child].kind, self.objs[child].name.clone());
        if kind == Kind::Column {
            if self.st(parent).column(&name).is_some() {
                return Err(format!("duplicate column {name}"));
            }
            self.objs[parent].columns.push(child);
        } else {
            if self.st(parent).child_in_group(&name, kind).is_some() {
                return Err(format!("duplicate {} {name}", kind.name()));
            }
            self.objs[parent].children.push(child);
        }
        self.objs[child].parent = Some(parent);
        Ok(())
    }

    /// Detaches `child` from `parent` (`replaceTable`, shell types).
    pub fn remove_child(&mut self, parent: Id, child: Id) {
        self.objs[parent].children.retain(|&c| c != child);
        self.objs[child].parent = None;
    }

    pub fn obj(&self, id: Id) -> &Obj {
        &self.objs[id]
    }
    pub fn obj_mut(&mut self, id: Id) -> &mut Obj {
        &mut self.objs[id]
    }

    pub fn schema(&self, name: Option<&str>) -> Option<Id> {
        match name {
            None => self.default_schema,
            Some(n) => self.st(ROOT).child(n, Kind::Schema).map(|s| s.id),
        }
    }

    /// `PgDatabase.getStatement(ObjectReference)`.
    pub fn statement(&self, r: &ObjRef) -> Option<Id> {
        let root = self.st(ROOT);
        let key = r.schema.as_deref();
        match r.kind {
            Kind::Database => return Some(ROOT),
            Kind::Schema
            | Kind::Extension
            | Kind::ForeignDataWrapper
            | Kind::EventTrigger
            | Kind::Server
            | Kind::UserMapping
            | Kind::Cast => return root.child(key?, r.kind).map(|s| s.id),
            _ => {}
        }
        let s = self.st(self.schema(key)?);
        let table = r.table.as_deref()?;
        let found = match r.kind {
            Kind::Domain
            | Kind::Sequence
            | Kind::View
            | Kind::Collation
            | Kind::FtsParser
            | Kind::FtsTemplate
            | Kind::FtsDictionary
            | Kind::FtsConfiguration
            | Kind::Statistics => s.child(table, r.kind),
            Kind::Type => s
                .child(table, Kind::Type)
                .or_else(|| s.child(table, Kind::Domain))
                .or_else(|| s.relation(table)),
            Kind::Function | Kind::Procedure | Kind::Aggregate => s.function(table),
            Kind::Operator => {
                let by_sig = if table.contains('(') {
                    s.child(table, Kind::Operator)
                } else {
                    None
                };
                by_sig.or_else(|| {
                    let ops: Vec<St> = s
                        .children_of_kind(Kind::Operator)
                        .filter(|o| o.bare_name() == table)
                        .collect();
                    (ops.len() == 1).then(|| ops[0])
                })
            }
            Kind::Table => s.relation(table),
            Kind::Index => s.index_by_name(table),
            Kind::Column => s.child(table, Kind::Table)?.column(r.column.as_deref()?),
            Kind::Constraint | Kind::Trigger | Kind::Rule | Kind::Policy => {
                let sc = s
                    .child(table, Kind::Table)
                    .or_else(|| s.child(table, Kind::View))?;
                sc.child(r.column.as_deref()?, r.kind)
            }
            _ => None,
        };
        found.map(|s| s.id)
    }
}

impl Obj {
    pub fn new(kind: Kind, name: &str, body: Body) -> Self {
        Self {
            kind,
            name: name.to_owned(),
            parent: None,
            children: Vec::new(),
            columns: Vec::new(),
            owner: None,
            comment: None,
            privileges: Vec::new(),
            deps: Vec::new(),
            body,
        }
    }

    pub fn add_dep(&mut self, r: ObjRef) {
        if !self.deps.contains(&r) {
            self.deps.push(r);
        }
    }

    /// `AbstractStatement.addPrivilege` (set semantics).
    pub fn add_privilege_raw(&mut self, p: Privilege) {
        if !self.privileges.contains(&p) {
            self.privileges.push(p);
        }
    }

    /// `PgAbstractStatement.addPrivilege`: filters the implicit `ALL` grants pg_dump writes.
    pub fn add_privilege(&mut self, p: Privilege) {
        let loc_owner =
            if self.owner.is_none() && self.kind == Kind::Schema && self.name == DEFAULT_SCHEMA {
                Some("postgres".to_owned())
            } else {
                self.owner.clone()
            };
        if self.kind != Kind::Column && p.permission.eq_ignore_ascii_case("ALL") {
            if p.role == "PUBLIC" {
                let is_func = matches!(
                    self.kind,
                    Kind::Function | Kind::Procedure | Kind::Aggregate | Kind::Domain | Kind::Type
                );
                if is_func != p.is_revoke() {
                    return;
                }
            }
            if !p.is_revoke()
                && Some(&p.role) == loc_owner.as_ref()
                && let Some(i) = self
                    .privileges
                    .iter()
                    .position(|x| x.is_revoke() && x.role == p.role && x.permission == p.permission)
            {
                self.privileges.remove(i);
                return;
            }
            self.add_privilege_raw(p);
        } else {
            self.add_privilege_raw(p);
        }
    }
}

/// A statement in a database.
#[derive(Clone, Copy)]
pub struct St<'a> {
    pub db: &'a Db,
    pub id: Id,
}

impl std::fmt::Debug for St<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.kind().name(), self.qualified_name())
    }
}

impl PartialEq for St<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.db, other.db) && self.id == other.id
    }
}
impl Eq for St<'_> {}

impl<'a> St<'a> {
    pub fn obj(self) -> &'a Obj {
        &self.db.objs[self.id]
    }
    pub fn kind(self) -> Kind {
        self.obj().kind
    }
    pub fn name(self) -> &'a str {
        &self.obj().name
    }
    pub fn body(self) -> &'a Body {
        &self.obj().body
    }
    pub fn owner(self) -> Option<&'a str> {
        self.obj().owner.as_deref()
    }
    pub fn comment(self) -> Option<&'a str> {
        self.obj().comment.as_deref()
    }
    pub fn at(self, id: Id) -> St<'a> {
        St { db: self.db, id }
    }
    pub fn parent(self) -> Option<St<'a>> {
        self.obj().parent.map(|p| self.at(p))
    }
    /// The parent; every statement but the database has one.
    pub fn up(self) -> St<'a> {
        self.parent().unwrap_or(self)
    }
    pub fn is_db(self) -> bool {
        self.kind() == Kind::Database
    }

    /// `getBareName`: functions override it to drop the signature.
    pub fn bare_name(self) -> &'a str {
        match self.body() {
            Body::Function(f) => &f.bare_name,
            Body::Operator(o) => &o.bare_name,
            _ => self.name(),
        }
    }

    pub fn quoted_name(self) -> String {
        match self.kind() {
            Kind::Cast | Kind::UserMapping | Kind::Database => self.name().to_owned(),
            _ => quote(self.bare_name()),
        }
    }

    /// `AbstractStatement.getQualifiedName` (with the PG overrides).
    pub fn qualified_name(self) -> String {
        match self.body() {
            Body::Function(_) | Body::Operator(_) => {
                return format!(
                    "{}.{}",
                    self.up().quoted_name(),
                    crate::kinds::signature_name(self)
                );
            }
            _ => {}
        }
        if let Body::Simple(b) = self.body() {
            match &**b {
                crate::kinds::SimpleBody::Cast { source, target, .. } => {
                    return format!("({source} AS {target})");
                }
                crate::kinds::SimpleBody::UserMapping { user, server, .. } => {
                    return format!("{} SERVER {}", quote(user), quote(server));
                }
                _ => {}
            }
        }
        if self.kind() == Kind::Index {
            // PgIndex: schema-qualified, not table-qualified
            let schema = self.up().up();
            return format!("{}.{}", schema.quoted_name(), self.quoted_name());
        }
        let mut parts = vec![self.quoted_name()];
        let mut p = self.parent();
        while let Some(par) = p {
            if par.is_db() {
                break;
            }
            parts.push(par.quoted_name());
            p = par.parent();
        }
        parts.reverse();
        parts.join(".")
    }

    /// `ISearchPath.getContainingSchema` for schema members and their children.
    pub fn schema(self) -> Option<St<'a>> {
        let mut p = Some(self);
        while let Some(s) = p {
            if s.kind() == Kind::Schema {
                return Some(s);
            }
            p = s.parent();
        }
        None
    }
    pub fn schema_name(self) -> &'a str {
        self.schema().map(|s| s.name()).unwrap_or("")
    }

    fn group_order(self) -> &'static [&'static [Kind]] {
        use Kind::*;
        match self.kind() {
            Database => &[
                &[Schema],
                &[Extension],
                &[EventTrigger],
                &[ForeignDataWrapper],
                &[Server],
                &[UserMapping],
                &[Cast],
            ],
            Schema => &[
                &[Function, Procedure, Aggregate],
                &[Sequence],
                &[Table],
                &[View],
                &[Type],
                &[Domain],
                &[FtsParser],
                &[FtsTemplate],
                &[FtsDictionary],
                &[FtsConfiguration],
                &[Operator],
                &[Collation],
                &[Statistics],
            ],
            Table => &[&[Index], &[Trigger], &[Rule], &[Policy], &[Constraint]],
            View => &[&[Index], &[Trigger], &[Rule], &[Policy]],
            _ => &[],
        }
    }

    fn group_of(self, kind: Kind) -> usize {
        self.group_order()
            .iter()
            .position(|g| g.contains(&kind))
            .unwrap_or(usize::MAX)
    }

    /// `getChildren()`: per-group maps in `fillChildrenList` order.
    pub fn children(self) -> Vec<St<'a>> {
        let mut v: Vec<St<'a>> = self.obj().children.iter().map(|&c| self.at(c)).collect();
        v.sort_by_key(|c| self.group_of(c.kind()));
        v
    }

    pub fn children_of_kind(self, kind: Kind) -> impl Iterator<Item = St<'a>> {
        self.obj()
            .children
            .iter()
            .map(move |&c| self.at(c))
            .filter(move |c| c.kind() == kind)
    }

    pub fn has_children(self) -> bool {
        !self.obj().children.is_empty()
    }

    pub fn columns(self) -> impl Iterator<Item = St<'a>> {
        self.obj().columns.iter().map(move |&c| self.at(c))
    }

    pub fn column(self, name: &str) -> Option<St<'a>> {
        self.columns().find(|c| c.name() == name)
    }

    /// A child with that name in the same group (the map `addUnique` checks).
    fn child_in_group(self, name: &str, kind: Kind) -> Option<St<'a>> {
        let g = self.group_of(kind);
        self.obj()
            .children
            .iter()
            .map(|&c| self.at(c))
            .find(|c| c.name() == name && self.group_of(c.kind()) == g)
    }

    /// `getChild(name, type)`.
    pub fn child(self, name: &str, kind: Kind) -> Option<St<'a>> {
        if kind == Kind::Column {
            return self.column(name);
        }
        let found = self.child_in_group(name, kind).filter(|c| c.kind() == kind);
        if found.is_none() && kind == Kind::Constraint && self.kind() == Kind::Table {
            return self
                .columns()
                .filter_map(|c| crate::kinds::not_null_of(c))
                .find(|nn| nn.name() == name);
        }
        found
    }

    pub fn function(self, signature: &str) -> Option<St<'a>> {
        self.obj()
            .children
            .iter()
            .map(|&c| self.at(c))
            .find(|c| c.kind().is_function_like() && c.name() == signature)
    }

    /// `PgSchema.getRelation`: table, view or sequence.
    pub fn relation(self, name: &str) -> Option<St<'a>> {
        self.child(name, Kind::Table)
            .or_else(|| self.child(name, Kind::View))
            .or_else(|| self.child(name, Kind::Sequence))
    }

    pub fn index_by_name(self, name: &str) -> Option<St<'a>> {
        self.children()
            .into_iter()
            .filter(|c| matches!(c.kind(), Kind::Table | Kind::View))
            .find_map(|c| c.child(name, Kind::Index))
    }

    /// `getDescendants()`: each container's children, then its containers' descendants.
    pub fn descendants(self) -> Vec<St<'a>> {
        let mut out = Vec::new();
        self.fill_descendants(&mut out);
        out
    }

    fn fill_descendants(self, out: &mut Vec<St<'a>>) {
        let ch = self.children();
        out.extend(ch.iter().copied());
        match self.kind() {
            Kind::Database => {
                for s in ch.iter().filter(|c| c.kind() == Kind::Schema) {
                    s.fill_descendants(out);
                }
            }
            Kind::Schema => {
                for k in [Kind::Table, Kind::View] {
                    for s in ch.iter().filter(|c| c.kind() == k) {
                        s.fill_descendants(out);
                    }
                }
            }
            _ => {}
        }
    }

    /// `getTwin(db)`: the statement with the same path in another database.
    pub fn twin<'b>(self, other: &'b Db) -> Option<St<'b>> {
        if std::ptr::eq(self.db, other) {
            return Some(St {
                db: other,
                id: self.id,
            });
        }
        if self.is_db() {
            return Some(other.st(ROOT));
        }
        let tp = self.parent()?.twin(other)?;
        tp.child(self.name(), self.kind())
    }
}

/// `PgDiffUtils.getQuotedName`.
pub fn quote(name: &str) -> String {
    pgutils::get_quoted_name(name.to_owned()).unwrap_or_else(|_| name.to_owned())
}

/// `Utils.quoteString`.
pub fn quote_string(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// `PgDiffUtils.getDefaultObjectName` (PostgreSQL's `makeObjectName`), byte-truncated to 63.
pub fn default_object_name(table: &str, column: Option<&str>, suffix: &str) -> String {
    let (tb, cb, sb) = (
        table.as_bytes(),
        column.unwrap_or("").as_bytes(),
        suffix.as_bytes(),
    );
    let overhead = usize::from(column.is_some()) + sb.len() + 1;
    let remaining = 64 - 1 - overhead;
    let (mut tl, mut cl) = (tb.len(), cb.len());
    while tl + cl > remaining {
        if tl > cl {
            tl -= 1;
        } else {
            cl -= 1;
        }
    }
    let clip = |b: &[u8], mut l: usize| {
        while l > 0 && l < b.len() && (b[l] & 0xC0) == 0x80 {
            l -= 1;
        }
        l
    };
    let mut out = tb[..clip(tb, tl)].to_vec();
    if column.is_some() {
        out.push(b'_');
        out.extend_from_slice(&cb[..clip(cb, cl)]);
    }
    out.push(b'_');
    out.extend_from_slice(sb);
    String::from_utf8_lossy(&out).into_owned()
}
