//! The live database view: its objects as project-style files (read through `pg_dump` and the
//! loader, so they look like the project's own files) and a query runner.

use crate::live::{describe, tls};
use crate::{Error, Settings, project};
use futures_util::StreamExt;
use serde::Serialize;
use std::path::Path;
use tokio_postgres::SimpleQueryMessage;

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

/// Runs `sql` (one or more statements) on a new connection with the simple query protocol:
/// values come back as text, and statements without an explicit transaction run in one.
/// ponytail: a connection per run, so session state (temp tables, SET) does not carry over;
/// keep a connection per query tab if that matters.
pub fn query(url: &str, sql: &str) -> Result<QueryRun, String> {
    let started = std::time::Instant::now();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let (client, connection) =
            tokio_postgres::connect(url, tls().map_err(|e: Error| e.to_string())?)
                .await
                .map_err(|e| format!("connect: {}", describe(&e)))?;
        let conn = tokio::spawn(connection);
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
