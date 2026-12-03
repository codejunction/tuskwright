//! `PgDumpLoader`: SQL text → schema model. PostgreSQL's parser (pg_query) validates the
//! script and splits it into statements (ADR-003); the statements are read from its token
//! stream with the source-text rules of pgCodeKeeper's parsers.

pub mod analysis;
pub mod lex;
pub mod stmt;

use crate::Error;
use crate::kinds::Body;
use crate::model::{DEFAULT_SCHEMA, Db, Kind};
use crate::settings::Settings;
use lex::Lex;

/// Parser state that `SET` statements change (`PgCustomParserListener`).
#[derive(Default)]
pub struct ListenerState {
    pub tablespace: Option<String>,
    pub access_method: Option<String>,
    pub oids: Option<String>,
}

/// Loads SQL into one database: a dump (one script) or a project (one script per file).
pub struct Loader<'s> {
    db: Db,
    settings: &'s Settings,
    launchers: Vec<analysis::Launcher>,
}

impl<'s> Loader<'s> {
    /// `createDatabaseWithSchema` (dumps start with `public`) or `createDatabase` (projects).
    pub fn new(settings: &'s Settings, with_public: bool) -> Self {
        let mut db = Db::new();
        if with_public {
            let public = db.alloc(Kind::Schema, DEFAULT_SCHEMA, Body::None);
            db.objs[0].children.push(public);
            db.objs[public].parent = Some(0);
            db.default_schema = Some(public);
        }
        Self {
            db,
            settings,
            launchers: Vec::new(),
        }
    }

    /// `PgDumpLoader.loadWithoutAnalyze`: one script's statements into the database.
    pub fn load_sql(&mut self, sql: &str) -> Result<(), Error> {
        let parsed = pg_query::parse(sql, 0).map_err(|e| Error::Parse(e.to_string()))?;
        let lx = Lex::new(sql).map_err(Error::Parse)?;
        let mut state = ListenerState::default();
        for raw in &parsed.protobuf.stmts {
            let start = raw.stmt_location as usize;
            let len = if raw.stmt_len == 0 {
                sql.len() - start
            } else {
                raw.stmt_len as usize
            };
            let end = start + len;
            let a = lx.toks.partition_point(|t| t.start < start);
            let mut b = lx.toks.partition_point(|t| t.start < end);
            while b > a && lx.raw(b - 1) == ";" {
                b -= 1;
            }
            if a >= b {
                continue;
            }
            let node = raw.stmt.as_ref().and_then(|s| s.node.as_ref());
            let mut p = stmt::P {
                cur: lex::Cur {
                    lx: &lx,
                    pos: a,
                    end: b,
                },
                db: &mut self.db,
                settings: self.settings,
                state: &mut state,
                launchers: &mut self.launchers,
                node,
            };
            p.statement()
                .map_err(|e| Error::Load(format!("{e} in: {}", lx.full(a, b.min(a + 12)))))?;
        }
        Ok(())
    }

    /// Sorts inherited columns and runs the dependency analysis (`FullAnalyze`).
    pub fn finish(mut self) -> Db {
        let tables: Vec<usize> = (0..self.db.objs.len())
            .filter(|&i| self.db.objs[i].kind == Kind::Table)
            .collect();
        for t in tables {
            crate::kinds::table::sort_columns(&mut self.db, t);
        }
        analysis::run(&mut self.db, &self.launchers, self.settings);
        self.db
    }
}

/// Loads a dump and runs the dependency analysis (`loadAndAnalyze`).
pub fn load(sql: &str, settings: &Settings) -> Result<Db, Error> {
    let mut l = Loader::new(settings, true);
    l.load_sql(sql)?;
    Ok(l.finish())
}
