//! Tuskwright: PostgreSQL schema-as-code. A Rust port of pgCodeKeeper's core
//! (Apache-2.0, TAXTELECOM LLC); see `rust/DECISIONS.md`.

pub mod agent;
mod conn;
pub mod convert;
pub mod danger;
pub mod datamove;
pub mod dbtools;
pub mod diff;
pub mod docs;
pub mod envs;
pub mod git;
pub mod graph;
pub mod install;
pub mod java;
pub mod kinds;
pub mod live;
pub mod loader;
pub mod mcp;
pub mod model;
pub mod pgtools;
#[path = "../../utils-rs/src/port.rs"]
#[allow(dead_code, clippy::all)]
pub mod pgutils;
pub mod plugins;
pub mod project;
pub mod resolver;
pub mod script;
#[cfg(feature = "server")]
pub mod server;
pub mod session;
pub mod settings;
pub mod terminal;
pub mod verify;
pub mod workspace;

pub use model::Db;
pub use settings::{PgVersion, Settings};

#[derive(Debug)]
pub enum Error {
    /// The SQL could not be parsed by PostgreSQL's parser (ADR-003, ADR-010).
    Parse(String),
    /// The SQL parsed but could not be loaded into the schema model.
    Load(String),
    /// A script stopped, with the part before that in the database already (ADR-029).
    Unfinished(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(m) => write!(f, "parse error: {m}"),
            Self::Load(m) => write!(f, "load error: {m}"),
            Self::Unfinished(m) => write!(f, "deployed in part: {m}"),
        }
    }
}

impl std::error::Error for Error {}

/// Compares two SQL dumps and returns the migration script from `old_sql` to `new_sql`
/// (`PgCodeKeeperApi.diff` over two dump loaders).
pub fn diff_sql(old_sql: &str, new_sql: &str, settings: &Settings) -> Result<String, Error> {
    let old_db = loader::load(old_sql, settings)?;
    let new_db = loader::load(new_sql, settings)?;
    Ok(diff_dbs(&old_db, &new_db, settings))
}

/// `PgCodeKeeperApi.diff(provider, oldDb, newDb, settings)`.
pub fn diff_dbs(old_db: &model::Db, new_db: &model::Db, settings: &Settings) -> String {
    let mut tree = diff::Tree::create(settings, old_db, new_db);
    tree.set_all_checked();
    convert::create_script(&mut tree, old_db, new_db, settings)
}

/// Loads a source the way the CLI and the app name them: a `postgres://` URL, a project
/// directory, or a SQL dump file.
pub fn load_source(source: &str, settings: &Settings) -> Result<model::Db, Error> {
    if live::is_url(source) {
        return live::load(source, settings);
    }
    let path = std::path::Path::new(source);
    if path.is_dir() {
        if !project::is_project(path) {
            return Err(Error::Load(format!(
                "{source} is not a project (no {})",
                project::MARKER
            )));
        }
        return project::load(path, settings);
    }
    let sql = std::fs::read_to_string(path).map_err(|e| Error::Load(format!("{source}: {e}")))?;
    loader::load(&sql, settings)
}
