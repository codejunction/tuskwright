//! `tuskwright serve`: the Tuskwright UI in a browser.
//!
//! The server embeds the built UI (`tuskwright-app/build`) and exposes the session as a JSON
//! API under `/api/<command>`. It is single-user: one compare session at a time. Every API
//! call needs the per-run token printed at start (`x-tuskwright-token` header), and the
//! default address is loopback only.

use crate::session::{self, Options, Session};
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

#[derive(rust_embed::RustEmbed)]
#[folder = "../tuskwright-app/build"]
#[allow_missing = true]
struct Ui;

struct AppState {
    token: String,
    session: Mutex<Option<Session>>,
    /// The terminal runs shells on this machine: only offered when serving on loopback.
    terminal: bool,
}

type Shared = Arc<AppState>;

/// A token from the operating system's random source, as 32 hex digits.
fn new_token() -> String {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).expect("system random source");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn error(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompareArgs {
    a: String,
    b: String,
    #[serde(default)]
    options: Options,
}

#[derive(Deserialize)]
struct IdArgs {
    id: usize,
}

#[derive(Deserialize)]
struct ScriptArgs {
    ids: Vec<usize>,
    #[serde(default)]
    options: Options,
}

#[derive(Deserialize)]
struct DeployArgs {
    sql: String,
}

#[derive(Deserialize)]
struct IdsArgs {
    ids: Vec<usize>,
}

#[derive(Deserialize)]
struct DataPlanArgs {
    source: String,
    #[serde(default)]
    options: crate::datamove::DataOptions,
}

#[derive(Deserialize)]
struct ExportArgs {
    source: String,
    dir: String,
}

fn parse<T: for<'de> Deserialize<'de>>(body: Value) -> Result<T, Response> {
    serde_json::from_value(body).map_err(|e| error(StatusCode::BAD_REQUEST, e.to_string()))
}

async fn api(
    State(st): State<Shared>,
    Path(cmd): Path<String>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    let token_ok = headers
        .get("x-tuskwright-token")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t == st.token);
    if !token_ok {
        return error(StatusCode::UNAUTHORIZED, "missing or wrong token");
    }
    let body = body.map(|Json(v)| v).unwrap_or(Value::Null);
    match run(&st, &cmd, body).await {
        Ok(v) => Json(v).into_response(),
        Err(r) => r,
    }
}

async fn run(st: &Shared, cmd: &str, body: Value) -> Result<Value, Response> {
    let bad = |e: String| error(StatusCode::UNPROCESSABLE_ENTITY, e);
    match cmd {
        "info" => Ok(
            json!({ "mode": "web", "version": env!("CARGO_PKG_VERSION"), "terminal": st.terminal }),
        ),
        _ if (cmd.starts_with("term") || cmd.starts_with("agent")) && !st.terminal => Err(error(
            StatusCode::FORBIDDEN,
            "the terminal and the assistant are only available when `tuskwright serve` listens on this machine only",
        )),
        _ if !matches!(
            cmd,
            "compare"
                | "objectSql"
                | "script"
                | "deploy"
                | "dataPlan"
                | "updateProject"
                | "exportProject"
        ) =>
        {
            let args: crate::workspace::Args = parse(body)?;
            let cmd = cmd.to_owned();
            tokio::task::spawn_blocking(move || crate::workspace::call(&cmd, args))
                .await
                .map_err(|e| bad(e.to_string()))?
                .ok_or_else(|| error(StatusCode::NOT_FOUND, "no such command"))?
                .map_err(bad)
        }
        "compare" => {
            let args: CompareArgs = parse(body)?;
            let started = std::time::Instant::now();
            let (a, b, opts) = (args.a.clone(), args.b.clone(), args.options.clone());
            let (da, db) = tokio::task::spawn_blocking(move || session::load(&a, &b, &opts))
                .await
                .map_err(|e| bad(e.to_string()))?
                .map_err(bad)?;
            let s = Session::new(args.a.clone(), da, args.b.clone(), db, &args.options);
            let out = session::Compared {
                nodes: s.nodes(),
                a_kind: session::source_kind(&args.a),
                b_kind: session::source_kind(&args.b),
                millis: started.elapsed().as_millis(),
            };
            *st.session.lock().map_err(|e| bad(e.to_string()))? = Some(s);
            serde_json::to_value(out).map_err(|e| bad(e.to_string()))
        }
        "objectSql" => {
            let args: IdArgs = parse(body)?;
            let guard = st.session.lock().map_err(|e| bad(e.to_string()))?;
            let s = guard.as_ref().ok_or_else(|| bad("compare first".into()))?;
            let (a, b) = s.object_sql(args.id).map_err(bad)?;
            Ok(json!({ "a": a, "b": b }))
        }
        "script" => {
            let args: ScriptArgs = parse(body)?;
            let guard = st.session.lock().map_err(|e| bad(e.to_string()))?;
            let s = guard.as_ref().ok_or_else(|| bad("compare first".into()))?;
            serde_json::to_value(s.script(&args.ids, &args.options).map_err(bad)?)
                .map_err(|e| bad(e.to_string()))
        }
        "deploy" => {
            let args: DeployArgs = parse(body)?;
            let url = {
                let guard = st.session.lock().map_err(|e| bad(e.to_string()))?;
                let s = guard.as_ref().ok_or_else(|| bad("compare first".into()))?;
                s.deploy_target().map_err(bad)?
            };
            let unfinished =
                tokio::task::spawn_blocking(move || crate::live::deploy(&url, &args.sql))
                    .await
                    .map_err(|e| bad(e.to_string()))?
                    .map_err(bad)?;
            Ok(json!({ "unfinished": unfinished }))
        }
        "dataPlan" => {
            let args: DataPlanArgs = parse(body)?;
            let st = st.clone();
            tokio::task::spawn_blocking(move || {
                let guard = st.session.lock().map_err(|e| e.to_string())?;
                let s = guard.as_ref().ok_or("compare first")?;
                s.data_plan(&args.source, &args.options)
            })
            .await
            .map_err(|e| bad(e.to_string()))?
            .map_err(bad)
            .and_then(|p| serde_json::to_value(p).map_err(|e| bad(e.to_string())))
        }
        "updateProject" => {
            let args: IdsArgs = parse(body)?;
            let guard = st.session.lock().map_err(|e| bad(e.to_string()))?;
            let s = guard.as_ref().ok_or_else(|| bad("compare first".into()))?;
            Ok(json!({ "files": s.update_project(&args.ids).map_err(bad)? }))
        }
        "exportProject" => {
            let args: ExportArgs = parse(body)?;
            let files = tokio::task::spawn_blocking(move || {
                session::export_project(&args.source, &args.dir)
            })
            .await
            .map_err(|e| bad(e.to_string()))?
            .map_err(bad)?;
            Ok(json!({ "files": files }))
        }
        _ => Err(error(StatusCode::NOT_FOUND, format!("no command {cmd}"))),
    }
}

/// Serves an embedded UI file, falling back to `index.html` for the app's routes.
async fn ui(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let file = Ui::get(path)
        .map(|f| (path, f))
        .or_else(|| Ui::get("index.html").map(|f| ("index.html", f)));
    match file {
        Some((p, f)) => {
            let mime = mime_guess::from_path(p).first_or_octet_stream();
            Response::builder()
                .header(header::CONTENT_TYPE, mime.as_ref())
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(Body::from(f.data.into_owned()))
                .unwrap_or_else(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "response"))
        }
        None => error(
            StatusCode::NOT_FOUND,
            "the UI is not built into this binary: run `npm run build` in tuskwright-app, then rebuild",
        ),
    }
}

/// `terminal`: offer shells (only when the server is reachable from this machine alone).
pub fn router(token: String, terminal: bool) -> Router {
    let state = Arc::new(AppState {
        token,
        session: Mutex::new(None),
        terminal,
    });
    Router::new()
        .route("/api/{cmd}", post(api))
        .fallback(get(ui))
        .with_state(state)
}

/// Runs the server until interrupted. `token` defaults to a fresh random one.
pub fn serve(addr: SocketAddr, token: Option<String>) -> std::io::Result<()> {
    let token = token.unwrap_or_else(new_token);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        let local = listener.local_addr()?;
        let host = if local.ip().is_unspecified() { "localhost".to_owned() } else { local.ip().to_string() };
        eprintln!("Tuskwright is serving on http://{host}:{}/?token={token}", local.port());
        if !local.ip().is_loopback() {
            eprintln!("warning: listening beyond this machine; anyone with the token can deploy to databases you name");
        }
        axum::serve(listener, router(token, local.ip().is_loopback())).await
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use tower::ServiceExt;

    #[test]
    fn api_needs_the_token_and_compares() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let app = router("t0k".into(), false);
            let call = |token: &str, cmd: &str, body: Value| {
                Request::post(format!("/api/{cmd}"))
                    .header("content-type", "application/json")
                    .header("x-tuskwright-token", token)
                    .body(Body::from(body.to_string()))
                    .unwrap()
            };
            let r = app
                .clone()
                .oneshot(call("nope", "info", json!({})))
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
            let r = app
                .clone()
                .oneshot(call("t0k", "termOpen", json!({ "dir": "." })))
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::FORBIDDEN);
            let dir = std::env::temp_dir().join(format!("tusk-serve-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let (a, b) = (dir.join("a.sql"), dir.join("b.sql"));
            std::fs::write(&a, "CREATE TABLE public.t (a integer);").unwrap();
            std::fs::write(&b, "CREATE TABLE public.t (a integer, b text);").unwrap();
            let body = json!({ "a": a.to_string_lossy(), "b": b.to_string_lossy() });
            let r = app
                .clone()
                .oneshot(call("t0k", "compare", body))
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
                .await
                .unwrap();
            let v: Value = serde_json::from_slice(&bytes).unwrap();
            let ids: Vec<u64> = v["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n["id"].as_u64().unwrap())
                .collect();
            let r = app
                .clone()
                .oneshot(call("t0k", "script", json!({ "ids": ids })))
                .await
                .unwrap();
            let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
                .await
                .unwrap();
            let v: Value = serde_json::from_slice(&bytes).unwrap();
            assert!(v["sql"].as_str().unwrap().contains("ADD COLUMN b text"));
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
