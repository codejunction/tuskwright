//! Tuskwright desktop: Tauri commands over the `tuskwright` engine.
//!
//! The window compares two sources, A ("current") and B ("desired"). The script turns A into
//! B; deploying runs it on A when A is a database, and updating writes B's version of the
//! selected objects into A when A is a project.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::State;
use tuskwright::diff::{Side, Tree};
use tuskwright::model::{Db, Kind};
use tuskwright::{Settings, convert, danger, live, project};

#[derive(Default)]
struct Session {
    a: Option<(String, Db)>,
    b: Option<(String, Db)>,
    tree: Option<Tree>,
}

type Shared = Mutex<Session>;

#[derive(Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
struct Options {
    transaction: bool,
    if_exists: bool,
    concurrently: bool,
    drop_before_create: bool,
    comments_to_end: bool,
    not_valid: bool,
    no_check_bodies: bool,
    ignore_column_order: bool,
    ignore_privileges: bool,
}

impl Options {
    fn settings(&self) -> Settings {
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
        s
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    id: usize,
    parent: Option<usize>,
    name: String,
    kind: &'static str,
    /// "added" (only in B), "removed" (only in A) or "changed".
    change: &'static str,
    schema: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Compared {
    nodes: Vec<Node>,
    a_kind: &'static str,
    b_kind: &'static str,
    millis: u128,
}

fn source_kind(s: &str) -> &'static str {
    if live::is_url(s) {
        "database"
    } else if std::path::Path::new(s).is_dir() {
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

#[tauri::command]
async fn compare(a: String, b: String, options: Options, state: State<'_, Shared>) -> Result<Compared, String> {
    let started = std::time::Instant::now();
    let settings = options.settings();
    let (sa, sb) = (a.clone(), b.clone());
    let (db_a, db_b) = tauri::async_runtime::spawn_blocking(move || {
        let x = tuskwright::load_source(&sa, &settings).map_err(|e| format!("A: {e}"))?;
        let y = tuskwright::load_source(&sb, &settings).map_err(|e| format!("B: {e}"))?;
        Ok::<_, String>((x, y))
    })
    .await
    .map_err(|e| e.to_string())??;
    let tree = Tree::create(&options.settings(), &db_a, &db_b);
    let nodes = tree
        .els
        .iter()
        .enumerate()
        .skip(1)
        .map(|(id, e)| {
            let st = tree.statement(id, if e.side == Side::Right { &db_b } else { &db_a });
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
        .collect();
    let out = Compared { nodes, a_kind: source_kind(&a), b_kind: source_kind(&b), millis: started.elapsed().as_millis() };
    let mut s = state.lock().map_err(|e| e.to_string())?;
    s.a = Some((a, db_a));
    s.b = Some((b, db_b));
    s.tree = Some(tree);
    Ok(out)
}

#[derive(Serialize)]
struct ObjectSql {
    a: Option<String>,
    b: Option<String>,
}

#[tauri::command]
fn object_sql(id: usize, state: State<'_, Shared>) -> Result<ObjectSql, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    let (Some(tree), Some((_, a)), Some((_, b))) = (&s.tree, &s.a, &s.b) else {
        return Err("compare first".into());
    };
    if id >= tree.els.len() {
        return Err("no such object".into());
    }
    Ok(ObjectSql {
        a: tree.statement(id, a).map(project::object_sql),
        b: tree.statement(id, b).map(project::object_sql),
    })
}

#[derive(Serialize)]
struct Script {
    sql: String,
    dangers: Vec<&'static str>,
}

fn build_script(s: &Session, ids: &[usize], options: &Options) -> Result<String, String> {
    let (Some(tree), Some((_, a)), Some((_, b))) = (&s.tree, &s.a, &s.b) else {
        return Err("compare first".into());
    };
    let mut tree = tree.clone();
    for e in &mut tree.els {
        e.selected = false;
    }
    for &id in ids {
        if let Some(e) = tree.els.get_mut(id) {
            e.selected = true;
        }
    }
    Ok(convert::create_script(&mut tree, a, b, &options.settings()))
}

#[tauri::command]
fn script(ids: Vec<usize>, options: Options, state: State<'_, Shared>) -> Result<Script, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    let sql = build_script(&s, &ids, &options)?;
    let dangers = if sql.trim().is_empty() {
        Vec::new()
    } else {
        danger::check(&sql, &[])?.into_iter().map(|d| d.name()).collect()
    };
    Ok(Script { sql, dangers })
}

#[tauri::command]
async fn deploy(sql: String, state: State<'_, Shared>) -> Result<(), String> {
    let url = {
        let s = state.lock().map_err(|e| e.to_string())?;
        match &s.a {
            Some((src, _)) if live::is_url(src) => src.clone(),
            _ => return Err("A is not a database".into()),
        }
    };
    tauri::async_runtime::spawn_blocking(move || live::run_sql(&url, &sql).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn update_project(ids: Vec<usize>, state: State<'_, Shared>) -> Result<usize, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    let (Some(tree), Some((dir, a)), Some((_, b))) = (&s.tree, &s.a, &s.b) else {
        return Err("compare first".into());
    };
    let dir = PathBuf::from(dir);
    if !project::is_project(&dir) {
        return Err("A is not a project".into());
    }
    project::update(&dir, a, b, tree, &ids).map(|f| f.len()).map_err(|e| e.to_string())
}

#[tauri::command]
async fn export_project(source: String, dir: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let db = tuskwright::load_source(&source, &Settings::default()).map_err(|e| e.to_string())?;
        project::export(&db, std::path::Path::new(&dir)).map(|f| f.len()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn save_text(path: String, text: String) -> Result<(), String> {
    std::fs::write(&path, text).map_err(|e| format!("{path}: {e}"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(Shared::default())
        .invoke_handler(tauri::generate_handler![
            compare,
            object_sql,
            script,
            deploy,
            update_project,
            export_project,
            save_text
        ])
        .run(tauri::generate_context!())
        .expect("error while running tuskwright");
}
