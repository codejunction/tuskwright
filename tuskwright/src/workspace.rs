//! Project management for the UI: the files of a project, reading and writing them inside the
//! project only, new objects from templates, a build check, and the deployment history kept in
//! `.tuskwright/deployments/` (the project loader reads only its own folders, so it is ignored).

use crate::{Settings, project};
use serde::Serialize;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Where deployment scripts are recorded, relative to the project.
pub const HISTORY_DIR: &str = ".tuskwright/deployments";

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

fn describe(path: &str) -> ProjectFile {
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

/// Writes a new object from a template at its place in the project; returns its path.
pub fn new_object(dir: &str, kind: &str, schema: &str, name: &str) -> Result<String, String> {
    if name.trim().is_empty() || (kind != "SCHEMA" && schema.trim().is_empty()) {
        return Err("a name (and a schema) is needed".into());
    }
    let q = format!("{}.{}", quote(schema), quote(name));
    let (folder, sql) = match kind {
        "SCHEMA" => (None, format!("CREATE SCHEMA {};\n", quote(name))),
        "TABLE" => (
            Some("TABLE"),
            format!(
                "CREATE TABLE {q} (\n    id bigint GENERATED ALWAYS AS IDENTITY,\n    CONSTRAINT {} PRIMARY KEY (id)\n);\n",
                quote(&format!("{name}_pkey"))
            ),
        ),
        "VIEW" => (
            Some("VIEW"),
            format!("CREATE VIEW {q} AS\n    SELECT 1 AS id;\n"),
        ),
        "FUNCTION" => (
            Some("FUNCTION"),
            format!(
                "CREATE FUNCTION {q}() RETURNS integer\n    LANGUAGE sql STABLE\n    AS $$ SELECT 1 $$;\n"
            ),
        ),
        "PROCEDURE" => (
            Some("PROCEDURE"),
            format!("CREATE PROCEDURE {q}()\n    LANGUAGE plpgsql\n    AS $$\nBEGIN\nEND;\n$$;\n"),
        ),
        "SEQUENCE" => (Some("SEQUENCE"), format!("CREATE SEQUENCE {q};\n")),
        "TYPE" => (
            Some("TYPE"),
            format!("CREATE TYPE {q} AS ENUM ('a', 'b');\n"),
        ),
        "DOMAIN" => (Some("DOMAIN"), format!("CREATE DOMAIN {q} AS text;\n")),
        k => return Err(format!("no template for {k}")),
    };
    let s = project::valid_filename(schema);
    let n = project::valid_filename(name);
    let rel = match folder {
        None => format!("SCHEMA/{n}/{n}.sql"),
        Some(f) => format!("SCHEMA/{s}/{f}/{n}.sql"),
    };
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

/// Recorded deployments, newest first.
pub fn deployments(dir: &str) -> Result<Vec<String>, String> {
    let root = Path::new(dir);
    require_project(root)?;
    let h = root.join(HISTORY_DIR);
    if !h.is_dir() {
        return Ok(Vec::new());
    }
    let mut names: Vec<String> = fs::read_dir(&h)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".sql"))
        .map(|n| format!("{HISTORY_DIR}/{n}"))
        .collect();
    names.sort_unstable_by(|a, b| b.cmp(a));
    Ok(names)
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
            new_object(&a.dir, &a.kind, &a.schema, &a.name).map(|p| json!({ "path": p }))
        }
        "buildProject" => build(&a.dir).and_then(|b| v(to_value(b))),
        "recordDeployment" => {
            record_deployment(&a.dir, &a.stamp, &a.target, &a.text).map(|p| json!({ "path": p }))
        }
        "deployments" => deployments(&a.dir).map(|d| json!(d)),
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
            new_object(dir, "SCHEMA", "", "app").unwrap(),
            "SCHEMA/app/app.sql"
        );
        let t = new_object(dir, "TABLE", "app", "item").unwrap();
        assert_eq!(t, "SCHEMA/app/TABLE/item.sql");
        assert!(new_object(dir, "TABLE", "app", "item").is_err());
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
