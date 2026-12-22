//! The live database view: its objects as project-style files (read through `pg_dump` and the
//! loader, so they look like the project's own files) and a query runner.

use crate::conn::Target;
use crate::live::describe;
use crate::{Settings, project};
use futures_util::StreamExt;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use tokio_postgres::{CancelToken, SimpleQueryMessage};
use tokio_postgres_rustls::MakeRustlsConnect;

/// Rows kept per result set; the rest are read and dropped.
pub const MAX_ROWS: usize = 2000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbObject {
    /// Where the object would live in a project (`SCHEMA/s/TABLE/t.sql`).
    pub path: String,
    pub schema: Option<String>,
    pub kind: String,
    pub name: String,
    pub sql: String,
}

/// Every object of a live database, grouped into project files.
pub fn objects(url: &str) -> Result<Vec<DbObject>, String> {
    let db = crate::live::load(url, &Settings::default()).map_err(|e| e.to_string())?;
    let dirs = project::WorkDirs::new(None);
    Ok(project::file_texts(&db, &dirs, Path::new(""))
        .into_iter()
        .map(|(p, sql)| {
            let path = p
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let f = crate::workspace::describe(&path);
            DbObject {
                path,
                schema: f.schema,
                kind: f.kind,
                name: f.name,
                sql,
            }
        })
        .collect())
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ResultSet {
    /// Empty for a statement that returns no rows.
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    /// Rows returned or changed.
    pub count: u64,
    /// More than `MAX_ROWS` rows came back.
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryRun {
    /// One per statement that finished.
    pub sets: Vec<ResultSet>,
    pub error: Option<String>,
    /// 1-based character position of the error in the query, when the server gives one.
    pub position: Option<u32>,
    pub millis: u128,
}

/// What cancelling a run takes: its token, and the TLS settings it connected with.
type Cancel = (CancelToken, MakeRustlsConnect);

/// Runs that can be cancelled; `None`: cancelled while it was still connecting.
fn running() -> std::sync::MutexGuard<'static, HashMap<String, Option<Cancel>>> {
    static RUNNING: OnceLock<Mutex<HashMap<String, Option<Cancel>>>> = OnceLock::new();
    let m = RUNNING.get_or_init(Default::default);
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Asks the server to cancel the query run `id`. A run still connecting stops once connected.
pub fn cancel(id: &str) -> Result<(), String> {
    let (token, tls) = {
        let mut r = running();
        match r.get(id) {
            Some(Some(t)) => t.clone(),
            _ => {
                // ponytail: an id cancelled after its run finished stays here; ids are unique.
                r.insert(id.to_owned(), None);
                return Ok(());
            }
        }
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(token.cancel_query(tls))
        .map_err(|e| format!("cancel: {}", describe(&e)))
}

/// Runs `sql` (one or more statements) on a new connection with the simple query protocol:
/// values come back as text, and statements without an explicit transaction run in one.
/// ponytail: a connection per run, so session state (temp tables, SET) does not carry over;
/// keep a connection per query tab if that matters.
/// `id` (when not empty) lets `cancel` stop the run.
pub fn query(url: &str, sql: &str, id: &str) -> Result<QueryRun, String> {
    let started = std::time::Instant::now();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let failed = |e| format!("connect: {e}");
        let target = Target::new(url).map_err(failed)?;
        let (client, conn) = target.connect().await.map_err(failed)?;
        if !id.is_empty() {
            let mut r = running();
            if let Some(None) = r.get(id) {
                r.remove(id);
                return Ok(QueryRun {
                    sets: vec![],
                    error: Some("Cancelled before the query started.".into()),
                    position: None,
                    millis: started.elapsed().as_millis(),
                });
            }
            r.insert(id.to_owned(), Some((client.cancel_token(), target.tls)));
        }
        let mut sets = Vec::new();
        let mut cur = ResultSet::default();
        let mut failure = None;
        match client.simple_query_raw(sql).await {
            Err(e) => failure = Some(e),
            Ok(stream) => {
                let mut stream = std::pin::pin!(stream);
                while let Some(m) = stream.next().await {
                    match m {
                        Ok(SimpleQueryMessage::RowDescription(cols)) => {
                            cur.columns = cols.iter().map(|c| c.name().to_owned()).collect();
                        }
                        Ok(SimpleQueryMessage::Row(r)) => {
                            if cur.rows.len() < MAX_ROWS {
                                cur.rows.push(
                                    (0..r.len()).map(|i| r.get(i).map(str::to_owned)).collect(),
                                );
                            } else {
                                cur.truncated = true;
                            }
                        }
                        Ok(SimpleQueryMessage::CommandComplete(n)) => {
                            cur.count = n;
                            sets.push(std::mem::take(&mut cur));
                        }
                        Ok(_) => {}
                        Err(e) => {
                            failure = Some(e);
                            break;
                        }
                    }
                }
            }
        }
        running().remove(id);
        drop(client);
        let _ = conn.await;
        Ok(QueryRun {
            sets,
            position: failure
                .as_ref()
                .and_then(|e| e.as_db_error())
                .and_then(|d| match d.position() {
                    Some(tokio_postgres::error::ErrorPosition::Original(p)) => Some(*p),
                    _ => None,
                }),
            error: failure.as_ref().map(describe),
            millis: started.elapsed().as_millis(),
        })
    })
}

#[cfg(test)]
mod tests {
    /// Needs a server: `TUSKWRIGHT_TEST_DB=postgres://... cargo test -- --ignored cancel`.
    #[test]
    #[ignore]
    fn cancel_stops_a_running_query() {
        let url = std::env::var("TUSKWRIGHT_TEST_DB").expect("TUSKWRIGHT_TEST_DB");
        let u = url.clone();
        let run = std::thread::spawn(move || super::query(&u, "SELECT pg_sleep(20)", "t1"));
        std::thread::sleep(std::time::Duration::from_millis(1500));
        super::cancel("t1").unwrap();
        let r = run.join().unwrap().unwrap();
        assert!(r.millis < 10_000, "{r:?}");
        assert!(
            r.error
                .unwrap_or_default()
                .to_lowercase()
                .contains("cancel")
        );
        // Once connected, the server cancels the statement itself.
        let u = url.clone();
        let run = std::thread::spawn(move || super::query(&u, "SELECT pg_sleep(20)", "t2"));
        while !matches!(super::running().get("t2"), Some(Some(_))) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        super::cancel("t2").unwrap();
        let r = run.join().unwrap().unwrap();
        assert!(r.millis < 10_000, "{r:?}");
        assert!(r.error.unwrap_or_default().contains("canceling statement"));
    }
}
