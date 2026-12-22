//! pgCodeKeeper's project format (ADR-007): `PgWorkDirs`, `PgModelExporter.exportFull` and
//! `PgProjectLoader`. A project is a directory with a `.pgcodekeeper` marker, one folder per
//! object kind (schema objects under `SCHEMA/<schema>/`) and one `.sql` file per object name.

use crate::kinds::Body;
use crate::loader::Loader;
use crate::model::{Db, Kind, St};
use crate::script::Script;
use crate::settings::Settings;
use crate::{Error, java};
use std::path::{Path, PathBuf};
use std::{fs, io};

pub const MARKER: &str = ".pgcodekeeper";
/// The objects pgCodeKeeper leaves out of a comparison. Not read yet (ADR-030).
pub const IGNORE_LIST: &str = ".pgcodekeeperignore";
pub const ALT_DIRS_FILE: &str = "structure.properties";
pub const EXPORT_VERSION: &str = "0.6.0";
pub const GROUP_DELIMITER: &str =
    "\n\n--------------------------------------------------------------------------------\n\n";

pub fn has_ignore_list(dir: &Path) -> bool {
    dir.join(IGNORE_LIST).is_file()
}

/// `DirRule`: which directory a kind of object goes to.
#[derive(Debug, Clone)]
struct DirRule {
    key: &'static str,
    dir: String,
    kind: Kind,
    /// Lives under `SCHEMA/<schema>/`.
    sub: bool,
    /// Matches only some objects of the kind (checked before the generic rule).
    specific: Option<fn(St) -> bool>,
}

fn is_trigger_function(st: St) -> bool {
    matches!(st.body(), Body::Function(f) if st.kind() == Kind::Function
        && f.returns.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("trigger")))
}

fn is_foreign_table(st: St) -> bool {
    matches!(st.body(), Body::Table(t) if t.is_foreign())
}

fn is_mat_view(st: St) -> bool {
    matches!(st.body(), Body::View(v) if v.materialized)
}

/// `PgWorkDirs`, with the overrides of `structure.properties`.
#[derive(Debug, Clone)]
pub struct WorkDirs {
    rules: Vec<DirRule>,
    split_by_schema: bool,
}

impl WorkDirs {
    pub fn new(alt_dirs_file: Option<&Path>) -> Self {
        let r = |key, dir: &str, kind, sub, specific| DirRule {
            key,
            dir: dir.to_owned(),
            kind,
            sub,
            specific,
        };
        let mut rules = vec![
            r("SCHEMA", "SCHEMA", Kind::Schema, false, None),
            r("COLLATION", "COLLATION", Kind::Collation, true, None),
            r("TYPE", "TYPE", Kind::Type, true, None),
            r("DOMAIN", "DOMAIN", Kind::Domain, true, None),
            r("SEQUENCE", "SEQUENCE", Kind::Sequence, true, None),
            r(
                "TRIGGER_FUNC",
                "FUNCTION",
                Kind::Function,
                true,
                Some(is_trigger_function as fn(St) -> bool),
            ),
            r("FUNCTION", "FUNCTION", Kind::Function, true, None),
            r("PROCEDURE", "PROCEDURE", Kind::Procedure, true, None),
            r("AGGREGATE", "AGGREGATE", Kind::Aggregate, true, None),
            r("OPERATOR", "OPERATOR", Kind::Operator, true, None),
            r(
                "FOREIGN_TABLE",
                "TABLE",
                Kind::Table,
                true,
                Some(is_foreign_table as fn(St) -> bool),
            ),
            r("TABLE", "TABLE", Kind::Table, true, None),
            r(
                "MAT_VIEW",
                "VIEW",
                Kind::View,
                true,
                Some(is_mat_view as fn(St) -> bool),
            ),
            r("VIEW", "VIEW", Kind::View, true, None),
            r("STATISTICS", "STATISTICS", Kind::Statistics, true, None),
            r("FTS_PARSER", "FTS_PARSER", Kind::FtsParser, true, None),
            r(
                "FTS_TEMPLATE",
                "FTS_TEMPLATE",
                Kind::FtsTemplate,
                true,
                None,
            ),
            r(
                "FTS_DICTIONARY",
                "FTS_DICTIONARY",
                Kind::FtsDictionary,
                true,
                None,
            ),
            r(
                "FTS_CONFIGURATION",
                "FTS_CONFIGURATION",
                Kind::FtsConfiguration,
                true,
                None,
            ),
            r("EXTENSION", "EXTENSION", Kind::Extension, false, None),
            r(
                "EVENT_TRIGGER",
                "EVENT_TRIGGER",
                Kind::EventTrigger,
                false,
                None,
            ),
            r(
                "USER_MAPPING",
                "USER_MAPPING",
                Kind::UserMapping,
                false,
                None,
            ),
            r("CAST", "CAST", Kind::Cast, false, None),
            r("SERVER", "SERVER", Kind::Server, false, None),
            r(
                "FOREIGN_DATA_WRAPPER",
                "FDW",
                Kind::ForeignDataWrapper,
                false,
                None,
            ),
        ];
        let mut split_by_schema = true;
        if let Some(text) = alt_dirs_file.and_then(|f| fs::read_to_string(f).ok()) {
            for (k, v) in parse_properties(&text) {
                if k == "is_split_by_schema" {
                    split_by_schema = v.eq_ignore_ascii_case("true");
                } else if let Some(rule) = rules.iter_mut().find(|r| r.key == k) {
                    rule.dir = v;
                }
            }
        }
        Self {
            rules,
            split_by_schema,
        }
    }

    pub fn for_project(dir: &Path) -> Self {
        Self::new(Some(&dir.join(ALT_DIRS_FILE)))
    }

    fn rule(&self, st: St) -> Option<&DirRule> {
        let mut generic = None;
        for r in &self.rules {
            if r.kind != st.kind() {
                continue;
            }
            match r.specific {
                Some(pred) if pred(st) => return Some(r),
                Some(_) => {}
                None => {
                    if generic.is_none() {
                        generic = Some(r);
                    }
                }
            }
        }
        generic
    }

    /// `getRelativeFilePath`: sub-elements go to their table or view's file.
    pub fn relative_path(&self, st: St) -> PathBuf {
        let mut st = st;
        while matches!(
            st.kind(),
            Kind::Column
                | Kind::Constraint
                | Kind::Index
                | Kind::Trigger
                | Kind::Rule
                | Kind::Policy
        ) {
            st = st.up();
        }
        let rule = self
            .rule(st)
            .expect("every exported kind has a directory rule");
        let mut file = format!("{}.sql", valid_filename(st.bare_name()));
        let in_schema = st.kind() != Kind::Schema && rule.sub;
        if !self.split_by_schema && in_schema {
            file = format!("{}.{file}", valid_filename(st.schema_name()));
        }
        if self.split_by_schema {
            let schema_dir = &self.rules[0].dir;
            if st.kind() == Kind::Schema {
                return PathBuf::from(schema_dir)
                    .join(valid_filename(st.bare_name()))
                    .join(file);
            }
            if rule.sub {
                return PathBuf::from(schema_dir)
                    .join(valid_filename(st.schema_name()))
                    .join(&rule.dir)
                    .join(file);
            }
        }
        PathBuf::from(&rule.dir).join(file)
    }
}

/// `FileUtils.getValidFilename`.
pub fn valid_filename(name: &str) -> String {
    name.chars()
        .map(|c| if r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
        .collect()
}

/// `java.util.Properties` for the simple `key=value` files projects use.
fn parse_properties(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('!'))
        .filter_map(|l| {
            let i = l.find(['=', ':'])?;
            Some((l[..i].trim().to_owned(), l[i + 1..].trim().to_owned()))
        })
        .collect()
}

/// `getSQL(true, settings)`: an object's creation script on default settings.
pub fn object_sql(st: St) -> String {
    let mut script = Script::new(&Settings::default(), ";");
    crate::kinds::creation_sql(st, &mut script);
    script.full_script()
}

/// `ExportTableOrder`: table sub-elements after the rest, then by name.
fn export_rank(st: St) -> u8 {
    match st.kind() {
        Kind::Index => 1,
        Kind::Trigger => 2,
        Kind::Rule => 3,
        Kind::Constraint => 4,
        Kind::Policy => 5,
        Kind::Statistics => 6,
        _ => 0,
    }
}

/// The text of every project file `db` makes, by path under `out` (the order `export` writes).
pub fn file_texts(db: &Db, dirs: &WorkDirs, out: &Path) -> Vec<(PathBuf, String)> {
    let mut sts: Vec<St> = db.st(0).descendants();
    sts.sort_by(|a, b| {
        export_rank(*a)
            .cmp(&export_rank(*b))
            .then_with(|| java::compare_strings(a.bare_name(), b.bare_name()))
    });
    let mut files: Vec<(PathBuf, String)> = Vec::new();
    for st in sts {
        let path = out.join(dirs.relative_path(st));
        let sql = object_sql(st);
        if sql.is_empty() {
            continue;
        }
        match files.iter_mut().find(|(p, _)| *p == path) {
            Some((_, text)) => {
                if !text.is_empty() {
                    text.push_str(GROUP_DELIMITER);
                }
                text.push_str(&sql);
            }
            None => files.push((path, sql)),
        }
    }
    files
}

/// `exportFull`: writes every object of `db` under `out` (which must not hold object folders).
pub fn export(db: &Db, out: &Path) -> io::Result<Vec<PathBuf>> {
    let dirs = WorkDirs::for_project(out);
    if out.exists() {
        if !out.is_dir() {
            return Err(io::Error::other(format!(
                "{} is not a directory",
                out.display()
            )));
        }
        for r in &dirs.rules {
            let first = r.dir.split('/').next().unwrap_or(&r.dir);
            if out.join(first).exists() {
                return Err(io::Error::other(format!(
                    "{} already contains a {first} folder",
                    out.display()
                )));
            }
        }
    } else {
        fs::create_dir_all(out)?;
    }
    let files = file_texts(db, &dirs, out);
    let mut written = Vec::new();
    for (path, text) in files {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        io::Write::write_all(&mut f, format!("{text}\n").as_bytes())?;
        written.push(path);
    }
    fs::write(out.join(MARKER), format!("version = {EXPORT_VERSION}\n"))?;
    Ok(written)
}

/// The `.sql` files of a directory, sorted.
fn sql_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut v: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sql")))
        .collect();
    v.sort();
    Ok(v)
}

/// `PgProjectLoader.loadAndAnalyze`: every file of a project into one database.
pub fn load(dir: &Path, settings: &Settings) -> Result<Db, Error> {
    let dirs = WorkDirs::for_project(dir);
    let mut files = Vec::new();
    let io_err = |e: io::Error| Error::Load(e.to_string());
    let mut loaded: Vec<String> = Vec::new();
    if dirs.split_by_schema {
        let schema_root = dir.join(&dirs.rules[0].dir);
        let mut schemas: Vec<PathBuf> = if schema_root.is_dir() {
            fs::read_dir(&schema_root)
                .map_err(io_err)?
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        } else {
            Vec::new()
        };
        schemas.sort();
        for r in &dirs.rules {
            if r.sub {
                if !loaded.contains(&r.dir) {
                    loaded.push(r.dir.clone());
                    for s in &schemas {
                        files.extend(sql_files(&s.join(&r.dir)).map_err(io_err)?);
                    }
                }
            } else if r.key == "SCHEMA" {
                for s in &schemas {
                    files.extend(sql_files(s).map_err(io_err)?);
                }
            } else if !loaded.contains(&r.dir) {
                loaded.push(r.dir.clone());
                files.extend(sql_files(&dir.join(&r.dir)).map_err(io_err)?);
            }
        }
    } else {
        for r in &dirs.rules {
            if !loaded.contains(&r.dir) {
                loaded.push(r.dir.clone());
                files.extend(sql_files(&dir.join(&r.dir)).map_err(io_err)?);
            }
        }
    }
    let mut l = Loader::new(settings, false);
    for f in files {
        let sql =
            fs::read_to_string(&f).map_err(|e| Error::Load(format!("{}: {e}", f.display())))?;
        l.load_sql(&sql)
            .map_err(|e| Error::Load(format!("{}: {e}", f.display())))?;
    }
    Ok(l.finish())
}

/// Whether `dir` is a project (has the `.pgcodekeeper` marker).
pub fn is_project(dir: &Path) -> bool {
    dir.join(MARKER).is_file()
}

/// An object in the old (project) or new (source) database.
#[derive(Clone, Copy)]
enum Item {
    Old(usize),
    New(usize),
}

/// `exportPartial`: writes the selected differences into the project at `dir`, whose
/// contents are `old`; only the files of changed objects are rewritten.
pub fn update(
    dir: &Path,
    old: &Db,
    new: &Db,
    tree: &crate::diff::Tree,
    selected: &[usize],
) -> io::Result<Vec<PathBuf>> {
    use crate::diff::Side;
    let dirs = WorkDirs::for_project(dir);
    let mut list: Vec<Item> = old
        .st(0)
        .descendants()
        .into_iter()
        .map(|s| Item::Old(s.id))
        .collect();
    let st = |i: Item| match i {
        Item::Old(id) => old.st(id),
        Item::New(id) => new.st(id),
    };
    let mut paths: Vec<PathBuf> = Vec::new();
    let delete = |p: PathBuf| {
        let full = dir.join(&p);
        if full.is_file() {
            let _ = fs::remove_file(&full);
        }
        p
    };
    for &el in selected {
        let e = &tree.els[el];
        if e.kind == Kind::Database {
            continue;
        }
        match e.side {
            Side::Left => {
                let Some(o) = tree.statement(el, old) else {
                    continue;
                };
                list.retain(|i| !matches!(i, Item::Old(id) if *id == o.id));
                for c in o.children() {
                    list.retain(|i| !matches!(i, Item::Old(id) if *id == c.id));
                    delete(dirs.relative_path(c));
                }
                paths.push(delete(dirs.relative_path(o)));
            }
            Side::Right => {
                let Some(n) = tree.statement(el, new) else {
                    continue;
                };
                list.push(Item::New(n.id));
                paths.push(delete(dirs.relative_path(n)));
            }
            Side::Both => {
                let (Some(o), Some(n)) = (tree.statement(el, old), tree.statement(el, new)) else {
                    continue;
                };
                if let Some(pos) = list
                    .iter()
                    .position(|i| matches!(i, Item::Old(id) if *id == o.id))
                {
                    list[pos] = Item::New(n.id);
                }
                paths.push(delete(dirs.relative_path(n)));
            }
        }
    }
    let mut items: Vec<Item> = list
        .into_iter()
        .filter(|i| paths.contains(&dirs.relative_path(st(*i))))
        .collect();
    items.sort_by(|a, b| {
        let (x, y) = (st(*a), st(*b));
        export_rank(x)
            .cmp(&export_rank(y))
            .then_with(|| java::compare_strings(x.bare_name(), y.bare_name()))
    });
    let mut files: Vec<(PathBuf, String)> = Vec::new();
    for i in items {
        let s = st(i);
        let path = dir.join(dirs.relative_path(s));
        let sql = object_sql(s);
        if sql.is_empty() {
            continue;
        }
        match files.iter_mut().find(|(p, _)| *p == path) {
            Some((_, text)) => {
                text.push_str(GROUP_DELIMITER);
                text.push_str(&sql);
            }
            None => files.push((path, sql)),
        }
    }
    let mut written = Vec::new();
    for (path, text) in files {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, format!("{text}\n"))?;
        written.push(path);
    }
    fs::write(dir.join(MARKER), format!("version = {EXPORT_VERSION}\n"))?;
    Ok(written)
}
