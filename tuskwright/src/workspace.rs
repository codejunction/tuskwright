//! Project management for the UI: the files of a project, reading and writing them inside the
//! project only, new objects from templates, a build check, and the deployment history kept in
//! `.tuskwright/deployments/` (the project loader reads only its own folders, so it is ignored).

use crate::model::Kind;
use crate::{Settings, project};
use serde::Serialize;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Where deployment scripts are recorded, relative to the project.
pub const HISTORY_DIR: &str = ".tuskwright/deployments";
/// The schema of an environment after each deployment, and before its first one (ADR-023).
pub const SNAPSHOT_DIR: &str = ".tuskwright/snapshots";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFile {
    /// Relative to the project, with `/`.
    pub path: String,
    pub schema: Option<String>,
    /// The object folder (`TABLE`, `VIEW`, …), `SCHEMA` for a schema's own file.
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub path: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Build {
    pub problems: Vec<Problem>,
    pub objects: usize,
    pub millis: u128,
}

fn require_project(dir: &Path) -> Result<(), String> {
    if project::is_project(dir) {
        Ok(())
    } else {
        Err(format!(
            "{} is not a project (no {})",
            dir.display(),
            project::MARKER
        ))
    }
}

/// `rel` inside `dir`: relative, no `..`, so the UI (and the web server) cannot reach outside.
fn inside(dir: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    if rel.is_empty() || !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(format!("{rel}: not a path inside the project"));
    }
    Ok(dir.join(p))
}

fn rel_string(dir: &Path, p: &Path) -> String {
    p.strip_prefix(dir)
        .unwrap_or(p)
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn walk(at: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(at)?.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        let name = e.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        if p.is_dir() {
            walk(&p, out)?;
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("sql")) {
            out.push(p);
        }
    }
    Ok(())
}

pub fn describe(path: &str) -> ProjectFile {
    let parts: Vec<&str> = path.split('/').collect();
    let stem = |s: &str| s.strip_suffix(".sql").unwrap_or(s).to_owned();
    let (schema, kind, name) = match parts.as_slice() {
        ["SCHEMA", s, f] => (Some(s.to_string()), "SCHEMA".to_owned(), stem(f)),
        ["SCHEMA", s, k, f] => (Some(s.to_string()), k.to_string(), stem(f)),
        [k, f] => (None, k.to_string(), stem(f)),
        _ => (None, "FILE".to_owned(), stem(parts.last().unwrap_or(&path))),
    };
    ProjectFile {
        path: path.to_owned(),
        schema,
        kind,
        name,
    }
}

/// Every `.sql` file of the project.
pub fn files(dir: &str) -> Result<Vec<ProjectFile>, String> {
    let dir = Path::new(dir);
    require_project(dir)?;
    let mut found = Vec::new();
    walk(dir, &mut found).map_err(|e| e.to_string())?;
    Ok(found
        .iter()
        .map(|p| describe(&rel_string(dir, p)))
        .collect())
}

pub fn read(dir: &str, rel: &str) -> Result<String, String> {
    let dir = Path::new(dir);
    require_project(dir)?;
    fs::read_to_string(inside(dir, rel)?).map_err(|e| format!("{rel}: {e}"))
}

pub fn write(dir: &str, rel: &str, text: &str) -> Result<(), String> {
    let dir = Path::new(dir);
    require_project(dir)?;
    let p = inside(dir, rel)?;
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&p, text).map_err(|e| format!("{rel}: {e}"))
}

pub fn delete(dir: &str, rel: &str) -> Result<(), String> {
    let dir = Path::new(dir);
    require_project(dir)?;
    fs::remove_file(inside(dir, rel)?).map_err(|e| format!("{rel}: {e}"))
}

/// Creates an empty project (the folder must be new or have no object folders).
pub fn create(dir: &str) -> Result<(), String> {
    project::export(&crate::model::Db::new(), Path::new(dir))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn quote(id: &str) -> String {
    let plain = id
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if plain {
        id.to_owned()
    } else {
        format!("\"{}\"", id.replace('"', "\"\""))
    }
}

/// Kinds whose object goes into its table's (or view's) file.
const CHILD_KINDS: &[&str] = &["INDEX", "CONSTRAINT", "TRIGGER", "POLICY"];

fn template(kind: &str, q: &str, name: &str, schema: &str) -> Option<String> {
    let n = quote(name);
    Some(match kind {
        "SCHEMA" => format!("CREATE SCHEMA {n};\n"),
        "TABLE" => format!(
            "CREATE TABLE {q} (\n    id bigint GENERATED ALWAYS AS IDENTITY,\n    CONSTRAINT {} PRIMARY KEY (id)\n);\n",
            quote(&format!("{name}_pkey"))
        ),
        "VIEW" => format!("CREATE VIEW {q} AS\n    SELECT 1 AS id;\n"),
        "MATERIALIZED VIEW" => format!("CREATE MATERIALIZED VIEW {q} AS\n    SELECT 1 AS id;\n"),
        "FUNCTION" => format!(
            "CREATE FUNCTION {q}() RETURNS integer\n    LANGUAGE sql STABLE\n    AS $$ SELECT 1 $$;\n"
        ),
        "TRIGGER FUNCTION" => format!(
            "CREATE FUNCTION {q}() RETURNS trigger\n    LANGUAGE plpgsql\n    AS $$\nBEGIN\n    RETURN NEW;\nEND;\n$$;\n"
        ),
        "PROCEDURE" => {
            format!("CREATE PROCEDURE {q}()\n    LANGUAGE plpgsql\n    AS $$\nBEGIN\nEND;\n$$;\n")
        }
        "AGGREGATE" => format!(
            "CREATE AGGREGATE {q}(integer) (\n    SFUNC = int4pl,\n    STYPE = integer\n);\n"
        ),
        "SEQUENCE" => format!("CREATE SEQUENCE {q};\n"),
        "ENUM TYPE" => format!("CREATE TYPE {q} AS ENUM ('a', 'b');\n"),
        "COMPOSITE TYPE" => format!("CREATE TYPE {q} AS (\n    id integer\n);\n"),
        "DOMAIN" => format!("CREATE DOMAIN {q} AS text;\n"),
        "COLLATION" => format!(
            "CREATE COLLATION {q} (provider = icu, deterministic = false, locale = 'und-u-ks-level2');\n"
        ),
        "EXTENSION" => format!("CREATE EXTENSION {n} SCHEMA {};\n", quote(schema)),
        "SERVER" => format!(
            "CREATE SERVER {n} FOREIGN DATA WRAPPER postgres_fdw OPTIONS (host 'localhost', dbname 'postgres');\n"
        ),
        _ => return None,
    })
}

/// The SQL a child object adds to table `t`; a trigger also names its trigger function `f`.
fn child_template(kind: &str, t: &str, name: &str, f: &str) -> Option<String> {
    let n = quote(name);
    Some(match kind {
        "INDEX" => format!("CREATE INDEX {n} ON {t} USING btree (id);"),
        "CONSTRAINT" => format!("ALTER TABLE {t}\n\tADD CONSTRAINT {n} CHECK (true);"),
        "TRIGGER" => format!(
            "CREATE TRIGGER {n} BEFORE INSERT OR UPDATE ON {t} FOR EACH ROW EXECUTE PROCEDURE {f}();"
        ),
        "POLICY" => format!("CREATE POLICY {n} ON {t}\n\tUSING (true);"),
        _ => return None,
    })
}

/// Writes a new object from a template at its place in the project (the project's own folder
/// rules, `structure.properties` included) and returns the path of the file to open. A child
/// (index, constraint, trigger, policy) is appended to the file of table `on` (a project path);
/// a trigger also gets a trigger function `<name>_fn` when there is none, and a policy turns on
/// row level security.
pub fn new_object(
    dir: &str,
    kind: &str,
    schema: &str,
    name: &str,
    on: &str,
) -> Result<String, String> {
    let needs_schema = !matches!(kind, "SCHEMA" | "SERVER");
    if name.trim().is_empty() || (needs_schema && schema.trim().is_empty()) {
        return Err("a name (and a schema) is needed".into());
    }
    if CHILD_KINDS.contains(&kind) {
        let parent = describe(on);
        let (Some(s), true) = (parent.schema.as_deref(), on.ends_with(".sql")) else {
            return Err(format!("pick the table for the {}", kind.to_lowercase()));
        };
        let t = format!("{}.{}", quote(s), quote(&parent.name));
        let f = format!("{}.{}", quote(s), quote(&format!("{name}_fn")));
        let mut text = read(dir, on)?.trim_end().to_owned();
        if kind == "TRIGGER"
            && !files(dir)?
                .iter()
                .any(|x| x.schema.as_deref() == Some(s) && x.name == format!("{name}_fn"))
        {
            new_object(dir, "TRIGGER FUNCTION", s, &format!("{name}_fn"), "")?;
        }
        if kind == "POLICY" && !text.contains("ENABLE ROW LEVEL SECURITY") {
            text.push_str(project::GROUP_DELIMITER);
            text.push_str(&format!("ALTER TABLE {t} ENABLE ROW LEVEL SECURITY;"));
        }
        let sql = child_template(kind, &t, name, &f).ok_or("no template")?;
        text.push_str(project::GROUP_DELIMITER);
        text.push_str(&sql);
        text.push('\n');
        write(dir, on, &text)?;
        return Ok(on.to_owned());
    }
    let q = format!("{}.{}", quote(schema), quote(name));
    let sql = template(kind, &q, name, schema).ok_or_else(|| format!("no template for {kind}"))?;
    // Load the template to find where the project keeps such an object.
    let mut probe = String::new();
    if kind != "SCHEMA" && kind != "SERVER" {
        probe.push_str(&format!("CREATE SCHEMA {};\n", quote(schema)));
    }
    probe.push_str(&sql);
    let settings = Settings::default();
    let mut l = crate::loader::Loader::new(&settings, false);
    l.load_sql(&probe).map_err(|e| e.to_string())?;
    let db = l.finish();
    let all = db.st(0).descendants();
    let st = all
        .iter()
        .find(|st| st.kind() != Kind::Schema || kind == "SCHEMA")
        .ok_or("the template made no object")?;
    let rel = rel_string(
        Path::new(""),
        &project::WorkDirs::for_project(Path::new(dir)).relative_path(*st),
    );
    let p = inside(Path::new(dir), &rel)?;
    if p.exists() {
        return Err(format!("{rel} already exists"));
    }
    write(dir, &rel, &sql)?;
    Ok(rel)
}

/// Checks every file's syntax, then loads the whole project the way compare and publish do.
pub fn build(dir: &str) -> Result<Build, String> {
    let started = std::time::Instant::now();
    let root = Path::new(dir);
    let all = files(dir)?;
    let mut problems = Vec::new();
    let mut texts = Vec::new();
    for f in &all {
        let text = read(dir, &f.path)?;
        if let Err(e) = pg_query::parse(&text, 0) {
            problems.push(Problem {
                path: Some(f.path.clone()),
                message: e.to_string(),
            });
        }
        texts.push(text);
    }
    let mut objects = 0;
    if problems.is_empty() {
        match project::load(root, &Settings::default()) {
            Ok(db) => objects = db.st(0).descendants().len(),
            Err(e) => {
                let message = e.to_string();
                // The loader quotes the statement; point at the file that holds it.
                let snippet = message.split(" in: ").nth(1).map(str::trim).unwrap_or("");
                let path = (!snippet.is_empty())
                    .then(|| all.iter().zip(&texts).find(|(_, t)| t.contains(snippet)))
                    .flatten()
                    .map(|(f, _)| f.path.clone());
                problems.push(Problem { path, message });
            }
        }
    }
    Ok(Build {
        problems,
        objects,
        millis: started.elapsed().as_millis(),
    })
}

/// Records a deployed script; returns its path in the project.
pub fn record_deployment(
    dir: &str,
    stamp: &str,
    target: &str,
    sql: &str,
) -> Result<String, String> {
    let safe = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    let rel = format!("{HISTORY_DIR}/{}_{}.sql", safe(stamp), safe(target));
    write(dir, &rel, sql)?;
    Ok(rel)
}

/// Writes the schema of database `url` as snapshot `name` (`<stamp>_<env>`, or
/// `<stamp>_<env>.baseline` before an environment's first deployment).
pub fn snapshot(dir: &str, name: &str, url: &str) -> Result<String, String> {
    let rel = format!("{SNAPSHOT_DIR}/{name}.sql");
    write(
        dir,
        &rel,
        &crate::live::dump_schema(url).map_err(|e| e.to_string())?,
    )?;
    Ok(rel)
}

/// Differences between a snapshot and database `url`: the changes made since it was taken.
pub fn drift(dir: &str, snapshot: &str, url: &str) -> Result<usize, String> {
    drift_nodes(dir, snapshot, url, &Default::default()).map(|n| n.len())
}

/// The differences between a snapshot and database `url`: objects whose own SQL differs (a
/// table that only holds a changed index is left out, the index is listed).
pub fn drift_nodes(
    dir: &str,
    snapshot: &str,
    url: &str,
    rules: &crate::plugins::sdk::SchemaRules,
) -> Result<Vec<crate::session::Node>, String> {
    let file = inside(Path::new(dir), snapshot)?
        .to_string_lossy()
        .into_owned();
    let opts = crate::session::Options::default();
    let (mut a, mut b) = crate::session::load(&file, url, &opts)?;
    crate::plugins::apply(rules, &mut a);
    crate::plugins::apply(rules, &mut b);
    let s = crate::session::Session::new(file, a, url.to_owned(), b, &opts);
    Ok(s.nodes()
        .into_iter()
        .filter(|n| n.change != "changed" || s.object_sql(n.id).is_ok_and(|(x, y)| x != y))
        .collect())
}

fn list(dir: &str, sub: &str) -> Result<Vec<String>, String> {
    let root = Path::new(dir);
    require_project(root)?;
    let h = root.join(sub);
    if !h.is_dir() {
        return Ok(Vec::new());
    }
    let mut names: Vec<String> = fs::read_dir(&h)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".sql"))
        .map(|n| format!("{sub}/{n}"))
        .collect();
    names.sort_unstable_by(|a, b| b.cmp(a));
    Ok(names)
}

/// Recorded deployments, newest first.
pub fn deployments(dir: &str) -> Result<Vec<String>, String> {
    list(dir, HISTORY_DIR)
}

/// Arguments of the workspace calls, as the UI sends them.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Args {
    pub dir: String,
    pub path: String,
    pub text: String,
    pub kind: String,
    pub schema: String,
    pub name: String,
    pub stamp: String,
    pub target: String,
    /// Commits to compare (`gitBehind`).
    pub from: String,
    pub to: String,
    /// A running query, a terminal or an assistant.
    pub id: String,
    /// An assistant's permission question and the option chosen.
    pub key: String,
    pub option: String,
    pub cols: u16,
    pub rows: u16,
    /// A data migration: `{ plan, sql }`, and `source` and `target` to run it.
    pub data: serde_json::Value,
}

#[derive(serde::Deserialize)]
struct DataRun {
    #[serde(default)]
    source: String,
    #[serde(default)]
    target: String,
    plan: crate::datamove::Plan,
    sql: String,
    /// The caller's notes, given back by `dataCurrent`.
    #[serde(default)]
    meta: serde_json::Value,
}

/// The workspace calls the desktop and web shells share; `None` for an unknown command.
/// Slow (touches the disk): call off the UI thread.
pub fn call(cmd: &str, a: Args) -> Option<Result<serde_json::Value, String>> {
    use serde_json::{json, to_value};
    let v = |r: Result<serde_json::Value, serde_json::Error>| r.map_err(|e| e.to_string());
    Some(match cmd {
        "projectFiles" => files(&a.dir).and_then(|f| v(to_value(f))),
        "readFile" => read(&a.dir, &a.path).map(|t| json!({ "text": t })),
        "writeFile" => write(&a.dir, &a.path, &a.text).map(|_| json!({})),
        "deleteFile" => delete(&a.dir, &a.path).map(|_| json!({})),
        "createProject" => create(&a.dir).map(|_| json!({})),
        "newObject" => {
            new_object(&a.dir, &a.kind, &a.schema, &a.name, &a.path).map(|p| json!({ "path": p }))
        }
        "dbObjects" => crate::dbtools::objects(&a.target).and_then(|x| v(to_value(x))),
        "runQuery" => crate::dbtools::query(&a.target, &a.text, &a.id).and_then(|x| v(to_value(x))),
        "cancelQuery" => crate::dbtools::cancel(&a.id).map(|_| json!({})),
        "gitStatus" => crate::git::status(&a.dir).and_then(|x| v(to_value(x))),
        "gitHead" => crate::git::head_text(&a.dir, &a.path).map(|t| json!({ "text": t })),
        "gitCommit" => crate::git::commit(&a.dir, &a.text).map(|t| json!({ "text": t })),
        "gitLog" => crate::git::log(&a.dir, &a.path).and_then(|x| v(to_value(x))),
        "gitShow" => crate::git::show(&a.dir, &a.stamp).map(|t| json!({ "text": t })),
        "gitInit" => crate::git::init(&a.dir).map(|t| json!({ "text": t })),
        "gitPull" => crate::git::pull(&a.dir).map(|t| json!({ "text": t })),
        "gitPush" => crate::git::push(&a.dir).map(|t| json!({ "text": t })),
        "gitBranches" => crate::git::branches(&a.dir).and_then(|x| v(to_value(x))),
        "gitSwitch" => crate::git::switch(&a.dir, &a.name).map(|t| json!({ "text": t })),
        "gitNewBranch" => crate::git::new_branch(&a.dir, &a.name).map(|t| json!({ "text": t })),
        "gitDiscard" => crate::git::discard(&a.dir, &a.path).map(|t| json!({ "text": t })),
        "pgTools" => v(to_value(crate::pgtools::status())),
        "pgToolsInstall" => {
            crate::pgtools::install(false).and_then(|_| v(to_value(crate::pgtools::status())))
        }
        "termOpen" => crate::terminal::open(&a.dir, a.cols, a.rows).map(|id| json!({ "id": id })),
        "termWrite" => crate::terminal::write(&a.id, &a.text).map(|_| json!({})),
        "termRead" => crate::terminal::read(&a.id).map(|(t, c)| json!({ "text": t, "closed": c })),
        "termResize" => crate::terminal::resize(&a.id, a.cols, a.rows).map(|_| json!({})),
        "agentStart" => crate::agent::start(&a.dir, &a.kind).map(|id| json!({ "id": id })),
        "agentSend" => crate::agent::send(&a.id, &a.text).map(|_| json!({})),
        "agentRead" => crate::agent::read(&a.id).map(|(e, c)| json!({ "events": e, "closed": c })),
        "agentAnswer" => crate::agent::answer(&a.id, &a.key, &a.option).map(|_| json!({})),
        "agentCancel" => crate::agent::cancel(&a.id).map(|_| json!({})),
        "agentClose" => {
            crate::agent::close(&a.id);
            Ok(json!({}))
        }
        "termClose" => {
            crate::terminal::close(&a.id);
            Ok(json!({}))
        }
        "dataScript" => serde_json::from_value::<DataRun>(a.data)
            .map_err(|e| e.to_string())
            .map(|d| json!({ "text": crate::datamove::shell_script(&d.plan, &d.sql) })),
        "dataRun" => serde_json::from_value::<DataRun>(a.data)
            .map_err(|e| e.to_string())
            .and_then(|d| crate::datamove::start(&d.source, &d.target, d.plan, &d.sql, d.meta))
            .map(|id| json!({ "id": id })),
        "dataProgress" => crate::datamove::progress(&a.id).and_then(|p| v(to_value(p))),
        "dataStop" => crate::datamove::stop(&a.id).map(|_| json!({})),
        "dataCurrent" => Ok(json!({ "run": crate::datamove::current() })),
        "buildProject" => build(&a.dir).and_then(|b| v(to_value(b))),
        "recordDeployment" => {
            record_deployment(&a.dir, &a.stamp, &a.target, &a.text).map(|p| json!({ "path": p }))
        }
        "deployments" => deployments(&a.dir).map(|d| json!(d)),
        "snapshots" => list(&a.dir, SNAPSHOT_DIR).map(|d| json!(d)),
        "snapshot" => snapshot(&a.dir, &a.name, &a.target).map(|p| json!({ "path": p })),
        "drift" => drift(&a.dir, &a.path, &a.target).map(|n| json!({ "differences": n })),
        // What a script would lose: each object, and its rows when `target` is a database.
        "losses" => crate::danger::losses(&a.text).map(|mut l| {
            if crate::live::is_url(&a.target) {
                crate::danger::count_rows(&a.target, &mut l);
            }
            json!(l)
        }),
        "gitHeadCommit" => Ok(match crate::git::head(&a.dir) {
            Some((hash, dirty)) => json!({ "hash": hash, "dirty": dirty }),
            None => json!(null),
        }),
        "schemaDocs" => crate::load_source(&a.target, &Settings::default())
            .map_err(|e| e.to_string())
            .map(|db| {
                let d = crate::docs::docs(&db);
                json!({ "markdown": crate::docs::markdown(&d, &a.name), "docs": d })
            }),
        "gitBehind" => Ok(json!(crate::git::behind(&a.dir, &a.from, &a.to))),
        "hasIgnoreList" => Ok(json!(project::has_ignore_list(Path::new(&a.dir)))),
        "isProject" => Ok(json!(project::is_project(Path::new(&a.dir)))),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_lifecycle() {
        let tmp = std::env::temp_dir().join(format!("tw-ws-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let dir = tmp.to_str().unwrap();
        create(dir).unwrap();
        assert!(build(dir).unwrap().problems.is_empty());

        assert_eq!(
            new_object(dir, "SCHEMA", "", "app", "").unwrap(),
            "SCHEMA/app/app.sql"
        );
        let t = new_object(dir, "TABLE", "app", "item", "").unwrap();
        assert_eq!(t, "SCHEMA/app/TABLE/item.sql");
        assert!(new_object(dir, "TABLE", "app", "item", "").is_err());
        assert_eq!(
            new_object(dir, "MATERIALIZED VIEW", "app", "totals", "").unwrap(),
            "SCHEMA/app/VIEW/totals.sql"
        );
        assert_eq!(
            new_object(dir, "EXTENSION", "app", "pg_trgm", "").unwrap(),
            "EXTENSION/pg_trgm.sql"
        );
        for k in ["INDEX", "CONSTRAINT", "TRIGGER", "POLICY"] {
            assert_eq!(
                new_object(dir, k, "app", &format!("item_{}", k.to_lowercase()), &t).unwrap(),
                t
            );
        }
        assert!(
            read(dir, "SCHEMA/app/FUNCTION/item_trigger_fn.sql")
                .unwrap()
                .contains("RETURNS trigger")
        );
        assert!(read(dir, &t).unwrap().contains("ENABLE ROW LEVEL SECURITY"));
        let b = build(dir).unwrap();
        assert!(b.problems.is_empty(), "{:?}", b.problems);
        assert!(b.objects >= 3);

        let listed = files(dir).unwrap();
        let item = listed.iter().find(|f| f.path == t).unwrap();
        assert_eq!(
            (
                item.schema.as_deref(),
                item.kind.as_str(),
                item.name.as_str()
            ),
            (Some("app"), "TABLE", "item")
        );

        write(dir, &t, "CREATE TABLE app.item (id integer").unwrap();
        let b = build(dir).unwrap();
        assert_eq!(b.problems[0].path.as_deref(), Some(t.as_str()));

        assert!(read(dir, "../x.sql").is_err() && write(dir, "/etc/x", "").is_err());
        let rec = record_deployment(dir, "2026-12-03T10:00:00Z", "shop", "SELECT 1;").unwrap();
        assert_eq!(deployments(dir).unwrap(), vec![rec]);
        assert!(!files(dir).unwrap().iter().any(|f| f.path.starts_with('.')));
        fs::remove_dir_all(&tmp).unwrap();
    }
}
