//! Tuskwright desktop: Tauri commands over `tuskwright::session`, the same session the
//! web server (`tuskwright serve`) exposes as `/api/<command>`.

use std::sync::Mutex;
use tauri::State;
use tuskwright::session::{self, Compared, Options, Script, Session};

type Shared = Mutex<Option<Session>>;

fn with<T>(
    state: &State<'_, Shared>,
    f: impl FnOnce(&Session) -> Result<T, String>,
) -> Result<T, String> {
    let guard = state.lock().map_err(|e| e.to_string())?;
    f(guard.as_ref().ok_or("compare first")?)
}

#[tauri::command]
fn info() -> serde_json::Value {
    serde_json::json!({ "mode": "desktop", "version": env!("CARGO_PKG_VERSION"), "terminal": true })
}

#[tauri::command]
async fn compare(
    a: String,
    b: String,
    options: Option<Options>,
    state: State<'_, Shared>,
) -> Result<Compared, String> {
    let options = options.unwrap_or_default();
    let started = std::time::Instant::now();
    let (sa, sb, o) = (a.clone(), b.clone(), options.clone());
    let (da, db) = tauri::async_runtime::spawn_blocking(move || session::load(&sa, &sb, &o))
        .await
        .map_err(|e| e.to_string())??;
    let s = Session::new(a.clone(), da, b.clone(), db, &options);
    let out = Compared {
        nodes: s.nodes(),
        a_kind: session::source_kind(&a),
        b_kind: session::source_kind(&b),
        millis: started.elapsed().as_millis(),
    };
    *state.lock().map_err(|e| e.to_string())? = Some(s);
    Ok(out)
}

#[tauri::command]
fn object_sql(id: usize, state: State<'_, Shared>) -> Result<serde_json::Value, String> {
    with(&state, |s| {
        let (a, b) = s.object_sql(id)?;
        Ok(serde_json::json!({ "a": a, "b": b }))
    })
}

#[tauri::command]
fn script(
    ids: Vec<usize>,
    options: Option<Options>,
    state: State<'_, Shared>,
) -> Result<Script, String> {
    with(&state, |s| s.script(&ids, &options.unwrap_or_default()))
}

#[tauri::command]
async fn deploy(sql: String, state: State<'_, Shared>) -> Result<serde_json::Value, String> {
    let url = with(&state, |s| s.deploy_target())?;
    let unfinished =
        tauri::async_runtime::spawn_blocking(move || tuskwright::live::deploy(&url, &sql))
            .await
            .map_err(|e| e.to_string())??;
    Ok(serde_json::json!({ "unfinished": unfinished }))
}

#[tauri::command]
async fn data_plan(
    source: String,
    options: Option<tuskwright::datamove::DataOptions>,
    state: State<'_, Shared>,
) -> Result<tuskwright::datamove::Plan, String> {
    // Planning reads both databases; the desired schema comes from the session.
    let options = options.unwrap_or_default();
    let (target, desired) = with(&state, |s| {
        Ok((s.deploy_target()?, s.desired(&options).clone()))
    })?;
    tauri::async_runtime::spawn_blocking(move || {
        tuskwright::datamove::plan(&source, &target, &desired, &options)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn update_project(ids: Vec<usize>, state: State<'_, Shared>) -> Result<serde_json::Value, String> {
    with(&state, |s| {
        Ok(serde_json::json!({ "files": s.update_project(&ids)? }))
    })
}

#[tauri::command]
async fn export_project(source: String, dir: String) -> Result<serde_json::Value, String> {
    let files =
        tauri::async_runtime::spawn_blocking(move || session::export_project(&source, &dir))
            .await
            .map_err(|e| e.to_string())??;
    Ok(serde_json::json!({ "files": files }))
}

/// Project management calls (`tuskwright::workspace::call`).
#[tauri::command]
async fn workspace(
    cmd: String,
    args: tuskwright::workspace::Args,
) -> Result<serde_json::Value, String> {
    let name = cmd.clone();
    tauri::async_runtime::spawn_blocking(move || tuskwright::workspace::call(&name, args))
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no such command: {cmd}"))?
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
            info,
            compare,
            object_sql,
            script,
            deploy,
            data_plan,
            update_project,
            export_project,
            save_text,
            workspace
        ])
        .run(tauri::generate_context!())
        .expect("error while running tuskwright");
}
