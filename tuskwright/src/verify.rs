//! `tuskwright env test-migrate`: a deployment tried out on a copy of the target's schema (ADR-032).
//! The copy is a database of its own on another server, gone afterwards.

use crate::plugins::{self, sdk::SchemaRules};
use crate::{Db, Settings, diff_dbs, live};

/// `url` with another database.
fn with_database(url: &str, name: &str) -> String {
    let host = url
        .find('@')
        .or_else(|| url.find("//"))
        .map_or(0, |i| i + 1);
    let host = if url[host..].starts_with('/') {
        host + 1
    } else {
        host
    };
    let end = url[host..].find(['/', '?']).map_or(url.len(), |i| host + i);
    let params = url[end..].find('?').map_or("", |i| &url[end + i..]);
    format!("{}/{name}{params}", &url[..end])
}

/// A database that is dropped again however the test ends.
struct Scratch<'a> {
    server: &'a str,
    name: String,
}

impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        let sql = format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", self.name);
        if let Err(e) = live::run_sql(self.server, &sql) {
            eprintln!(
                "warning: {} is left on the sandbox: {}",
                self.name,
                plugins::redact(&e.to_string())
            );
        }
    }
}

/// Deploys `wanted` on a copy of `target` on the server at `server`, checks that nothing is left to
/// deploy, and runs the statements of `asserts`: none may fail or return false.
pub fn verify(
    target: &Db,
    wanted: &Db,
    rules: &SchemaRules,
    settings: &Settings,
    server: &str,
    asserts: Option<&str>,
) -> Result<String, String> {
    let script = diff_dbs(target, wanted, settings);
    if script.trim().is_empty() {
        return Ok("nothing to deploy".into());
    }
    let since = std::time::SystemTime::UNIX_EPOCH.elapsed();
    let scratch = Scratch {
        server,
        name: format!(
            "tw_verify_{}_{}",
            std::process::id(),
            since.unwrap_or_default().as_millis()
        ),
    };
    // From template0, which has nothing in it that the server's owner may have added.
    let create = format!("CREATE DATABASE {} TEMPLATE template0", scratch.name);
    live::run_sql(server, &create).map_err(|e| format!("the sandbox: {e}"))?;
    let url = with_database(server, &scratch.name);
    let load = || {
        let mut db = live::load(&url, settings).map_err(|e| format!("the sandbox: {e}"))?;
        plugins::apply(rules, &mut db);
        Ok::<_, String>(db)
    };
    let copy = diff_dbs(&load()?, target, settings);
    live::run_sql(&url, &copy)
        .map_err(|e| format!("the target's schema could not be copied to the sandbox: {e}"))?;
    live::run_sql(&url, &script).map_err(|e| format!("the script fails: {e}"))?;
    let left = diff_dbs(&load()?, wanted, settings);
    if !left.trim().is_empty() {
        return Err(format!("the script runs, and leaves this undone:\n{left}"));
    }
    let mut passed = 0;
    if let Some(sql) = asserts {
        let run = crate::dbtools::query(&url, sql, "")?;
        if let Some(e) = run.error {
            return Err(format!("assertion {}: {e}", run.sets.len() + 1));
        }
        for (i, s) in run.sets.iter().enumerate() {
            if s.rows.iter().flatten().any(|c| c.as_deref() == Some("f")) {
                return Err(format!("assertion {} is false", i + 1));
            }
        }
        passed = run.sets.len();
    }
    Ok(format!(
        "the script runs and leaves nothing undone; {passed} assertion(s) hold"
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn another_database_on_the_same_server() {
        for (url, other) in [
            ("postgres://a:b@h:1/db", "postgres://a:b@h:1/x"),
            (
                "postgres://a@h/db?sslmode=require",
                "postgres://a@h/x?sslmode=require",
            ),
            ("postgres://h/db", "postgres://h/x"),
            ("postgres://h?a=/b", "postgres://h/x?a=/b"),
            ("postgres://a@h", "postgres://a@h/x"),
        ] {
            assert_eq!(super::with_database(url, "x"), other);
        }
    }
}
