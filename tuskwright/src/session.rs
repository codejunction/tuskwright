//! The compare session the desktop app and `tuskwright serve` share.
//!
//! A session compares two sources, A ("current") and B ("desired"). The script turns A into
//! B; deploying runs it on A when A is a database, and updating writes B's version of the
//! selected objects into A when A is a project.

use crate::diff::{Side, Tree};
use crate::model::{Db, Kind};
use crate::{Settings, convert, danger, project};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Script options as the UI sends them.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Options {
    pub transaction: bool,
    pub if_exists: bool,
    pub concurrently: bool,
    pub drop_before_create: bool,
    pub comments_to_end: bool,
    pub not_valid: bool,
    pub no_check_bodies: bool,
    pub ignore_column_order: bool,
    pub ignore_privileges: bool,
    /// A data copy follows: new indexes, triggers and foreign keys go after it (ADR-020).
    pub data: bool,
}

impl Options {
    pub fn settings(&self) -> Settings {
        let mut s = Settings::default();
        s.add_transaction = self.transaction;
        s.generate_exists = self.if_exists;
        s.concurrently_mode = self.concurrently;
        s.drop_before_create = self.drop_before_create;
        s.comments_to_end = self.comments_to_end;
        s.generate_constraint_not_valid = self.not_valid;
        s.disable_check_function_bodies = self.no_check_bodies;
        s.ignore_column_order = self.ignore_column_order;
        s.ignore_privileges = self.ignore_privileges;
        s.defer_post_data = self.data;
        s
    }
}

/// One difference in the tree.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: usize,
    pub parent: Option<usize>,
    pub name: String,
    pub kind: &'static str,
    /// "added" (only in B), "removed" (only in A) or "changed".
    pub change: &'static str,
    pub schema: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Compared {
    pub nodes: Vec<Node>,
    pub a_kind: &'static str,
    pub b_kind: &'static str,
    pub millis: u128,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Script {
    pub sql: String,
    pub dangers: Vec<&'static str>,
    /// Indexes built concurrently, on their own after the rest (ADR-029).
    pub builds: usize,
}

/// What a source string names: `database`, `project` or `dump`.
pub fn source_kind(s: &str) -> &'static str {
    if crate::live::is_url(s) {
        "database"
    } else if Path::new(s).is_dir() {
        "project"
    } else {
        "dump"
    }
}

fn label(kind: Kind) -> &'static str {
    match kind {
        Kind::FtsParser => "TEXT SEARCH PARSER",
        Kind::FtsTemplate => "TEXT SEARCH TEMPLATE",
        Kind::FtsDictionary => "TEXT SEARCH DICTIONARY",
        Kind::FtsConfiguration => "TEXT SEARCH CONFIGURATION",
        k => k.type_name(),
    }
}

/// Two loaded sources and their diff tree.
pub struct Session {
    pub a: (String, Db),
    pub b: (String, Db),
    pub tree: Tree,
}

/// Loads both sources (slow: may run `pg_dump`); call off the UI thread.
pub fn load(a: &str, b: &str, options: &Options) -> Result<(Db, Db), String> {
    let s = options.settings();
    let x = crate::load_source(a, &s).map_err(|e| format!("A: {e}"))?;
    let y = crate::load_source(b, &s).map_err(|e| format!("B: {e}"))?;
    Ok((x, y))
}

impl Session {
    pub fn new(a: String, db_a: Db, b: String, db_b: Db, options: &Options) -> Self {
        let tree = Tree::create(&options.settings(), &db_a, &db_b);
        Self {
            a: (a, db_a),
            b: (b, db_b),
            tree,
        }
    }

    pub fn nodes(&self) -> Vec<Node> {
        let (a, b) = (&self.a.1, &self.b.1);
        self.tree
            .els
            .iter()
            .enumerate()
            .skip(1)
            .map(|(id, e)| {
                let st = self
                    .tree
                    .statement(id, if e.side == Side::Right { b } else { a });
                Node {
                    id,
                    parent: e.parent.filter(|&p| p != 0),
                    name: e.name.clone(),
                    kind: label(e.kind),
                    change: match e.side {
                        Side::Left => "removed",
                        Side::Right => "added",
                        Side::Both => "changed",
                    },
                    schema: st.and_then(|s| s.schema()).map(|s| s.name().to_owned()),
                }
            })
            .collect()
    }

    /// The creation SQL of an object on each side.
    pub fn object_sql(&self, id: usize) -> Result<(Option<String>, Option<String>), String> {
        if id == 0 || id >= self.tree.els.len() {
            return Err("no such object".into());
        }
        Ok((
            self.tree.statement(id, &self.a.1).map(project::object_sql),
            self.tree.statement(id, &self.b.1).map(project::object_sql),
        ))
    }

    /// The migration script for the selected differences, with its dangers.
    pub fn script(&self, ids: &[usize], options: &Options) -> Result<Script, String> {
        let mut tree = self.tree.clone();
        for e in &mut tree.els {
            e.selected = false;
        }
        for &id in ids {
            if let Some(e) = tree.els.get_mut(id) {
                e.selected = true;
            }
        }
        let sql = convert::create_script(&mut tree, &self.a.1, &self.b.1, &options.settings());
        let dangers = if sql.trim().is_empty() {
            Vec::new()
        } else {
            danger::check(&sql, &[])?
                .into_iter()
                .map(|d| d.name())
                .collect()
        };
        let builds = crate::live::concurrent_builds(&sql);
        Ok(Script {
            sql,
            dangers,
            builds,
        })
    }

    /// The database to deploy to: A, when A is one.
    /// Refuses while a data migration runs (ADR-021).
    pub fn deploy_target(&self) -> Result<String, String> {
        crate::datamove::ensure_idle()?;
        if crate::live::is_url(&self.a.0) {
            Ok(self.a.0.clone())
        } else {
            Err("A is not a database".into())
        }
    }

    /// Plans copying the rows of database `source` into A, whose schema becomes B's (A's own
    /// with `as_is`: data only).
    pub fn data_plan(
        &self,
        source: &str,
        opts: &crate::datamove::DataOptions,
    ) -> Result<crate::datamove::Plan, String> {
        crate::datamove::plan(source, &self.deploy_target()?, self.desired(opts), opts)
    }

    /// The schema the target's tables have once the data is copied.
    pub fn desired(&self, opts: &crate::datamove::DataOptions) -> &Db {
        if opts.as_is { &self.a.1 } else { &self.b.1 }
    }

    /// Writes B's version of the selected objects into project A; returns files written.
    pub fn update_project(&self, ids: &[usize]) -> Result<usize, String> {
        let dir = Path::new(&self.a.0);
        if !project::is_project(dir) {
            return Err("A is not a project".into());
        }
        project::update(dir, &self.a.1, &self.b.1, &self.tree, ids)
            .map(|f| f.len())
            .map_err(|e| e.to_string())
    }
}

/// Exports a source into a new project directory; returns files written.
pub fn export_project(source: &str, dir: &str) -> Result<usize, String> {
    let db = crate::load_source(source, &Settings::default()).map_err(|e| e.to_string())?;
    project::export(&db, Path::new(dir))
        .map(|f| f.len())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_script_and_object_sql() {
        let opts = Options::default();
        let a =
            crate::loader::load("CREATE TABLE public.t (a integer);", &opts.settings()).unwrap();
        let b = crate::loader::load(
            "CREATE TABLE public.t (a integer, b text);",
            &opts.settings(),
        )
        .unwrap();
        let s = Session::new("a.sql".into(), a, "b.sql".into(), b, &opts);
        let nodes = s.nodes();
        let t = nodes.iter().find(|n| n.name == "t").expect("table node");
        assert_eq!(t.change, "changed");
        let all: Vec<usize> = nodes.iter().map(|n| n.id).collect();
        let script = s.script(&all, &opts).unwrap();
        assert!(script.sql.contains("ADD COLUMN b text"), "{}", script.sql);
        assert!(script.dangers.is_empty());
        let (x, y) = s.object_sql(t.id).unwrap();
        assert!(x.unwrap().contains("a integer") && y.unwrap().contains("b text"));
        assert!(s.deploy_target().is_err() && s.update_project(&all).is_err());
    }

    #[test]
    fn data_mode_holds_back_indexes_triggers_and_foreign_keys() {
        let mut opts = Options {
            transaction: true,
            ..Default::default()
        };
        let load = |sql: &str| crate::loader::load(sql, &opts.settings()).unwrap();
        let a = load("CREATE TABLE public.p (id integer, CONSTRAINT p_pkey PRIMARY KEY (id));");
        let b = load(
            "CREATE TABLE public.p (id integer, CONSTRAINT p_pkey PRIMARY KEY (id));
             CREATE TABLE public.c (id integer, p integer, CONSTRAINT c_pkey PRIMARY KEY (id));
             ALTER TABLE public.c ADD CONSTRAINT c_p_fkey FOREIGN KEY (p) REFERENCES public.p (id);
             CREATE INDEX c_p ON public.c USING btree (p);
             CREATE FUNCTION public.f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$;
             CREATE TRIGGER t BEFORE INSERT ON public.c FOR EACH ROW EXECUTE FUNCTION public.f();",
        );
        let s = Session::new("a".into(), a, "b".into(), b, &opts);
        let all: Vec<usize> = s.nodes().iter().map(|n| n.id).collect();
        let plain = s.script(&all, &opts).unwrap().sql;
        assert!(!plain.contains(crate::convert::DATA_MARKER));
        opts.data = true;
        let sql = s.script(&all, &opts).unwrap().sql;
        let (pre, post) = crate::datamove::split(&sql);
        assert!(
            pre.contains("CREATE TABLE public.c") && pre.contains("c_pkey"),
            "{sql}"
        );
        for held in ["CREATE INDEX c_p", "FOREIGN KEY", "CREATE TRIGGER t"] {
            assert!(post.contains(held) && !pre.contains(held), "{held}: {sql}");
        }
        // Each part is its own transaction.
        assert!(
            pre.starts_with("START TRANSACTION") && pre.ends_with("COMMIT TRANSACTION;"),
            "{pre}"
        );
        assert!(
            post.starts_with("START TRANSACTION") && post.ends_with("COMMIT TRANSACTION;"),
            "{post}"
        );
    }
}
