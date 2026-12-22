//! `tuskwright mcp`: a project as tools for an AI agent (Devin CLI, Claude Code, Codex, Cursor…)
//! over MCP on stdio, with guardrails (ADR-026):
//! - it reads the project, builds it, compares it with an environment and writes docs freely;
//! - it edits only the project's `.sql` files (never `.tuskwright/` or `.git/`), so every change
//!   is a git change a person reviews; `--read-only` takes those tools away;
//! - it queries only in a read-only transaction: one SELECT, EXPLAIN or SHOW, 10 s, 200 rows;
//! - it never deploys, promotes or rolls back: a person does, in the app or with `tuskwright env`;
//! - it connects only to the environments it is given (default: all but the last), and never
//!   sees a password: connections come from the project and the variables of `tuskwright env`;
//! - every call is logged in `.tuskwright/agent-log.jsonl`.

use crate::{Settings, danger, dbtools, envs, workspace};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::Path;

/// Rows a query returns to the agent.
const ROWS: usize = 200;

const INSTRUCTIONS: &str = "Tuskwright keeps a PostgreSQL schema as a project: one .sql file per \
object (SCHEMA/<schema>/<KIND>/<name>.sql). Change the schema by editing those files, check with \
build, and use compare to show the migration script an environment would get. You cannot deploy: \
tell the person to review the git changes and publish them (Publish in the app, or `tuskwright env \
deploy`). Queries are read-only.";

pub struct Guard {
    dir: String,
    /// Environments the agent may connect to.
    envs: Vec<String>,
    read_only: bool,
}

impl Guard {
    /// `allowed` empty: every environment but the last (the only one when there is one).
    pub fn new(dir: &str, allowed: Vec<String>, read_only: bool) -> Result<Guard, String> {
        let all: Vec<String> = envs::load(dir)
            .unwrap_or_default()
            .into_iter()
            .map(|e| e.name)
            .collect();
        for a in &allowed {
            if !all.contains(a) {
                return Err(format!(
                    "no environment {a}: the project has {}",
                    all.join(", ")
                ));
            }
        }
        let envs = match allowed.is_empty() {
            false => allowed,
            true if all.len() > 1 => all[..all.len() - 1].to_vec(),
            true => all,
        };
        Ok(Guard {
            dir: dir.to_owned(),
            envs,
            read_only,
        })
    }

    /// Answers JSON-RPC messages on stdin, one per line, until stdin closes.
    pub fn serve(&self) -> Result<(), String> {
        let mut out = std::io::stdout().lock();
        for line in std::io::stdin().lock().lines() {
            let line = line.map_err(|e| e.to_string())?;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(reply) = self.handle(&line) {
                writeln!(out, "{reply}")
                    .and_then(|_| out.flush())
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    /// The reply to one message; none for a notification.
    pub fn handle(&self, line: &str) -> Option<Value> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                let error = json!({"code": -32700, "message": e.to_string()});
                return Some(json!({"jsonrpc": "2.0", "id": null, "error": error}));
            }
        };
        let id = msg.get("id")?.clone();
        let p = &msg["params"];
        let reply = match msg["method"].as_str().unwrap_or("") {
            "initialize" => Ok(json!({
                "protocolVersion": p["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "tuskwright", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": self.tools()})),
            "tools/call" => Ok(self.call(p["name"].as_str().unwrap_or(""), &p["arguments"])),
            m => Err(json!({"code": -32601, "message": format!("no method {m}")})),
        };
        Some(match reply {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        })
    }

    fn tools(&self) -> Vec<Value> {
        let env =
            json!({"type": "string", "description": format!("One of: {}", self.envs.join(", "))});
        let path = json!({"type": "string", "description": "Path in the project, e.g. SCHEMA/sales/TABLE/customer.sql"});
        let mut t = vec![
            tool(
                "files",
                "List the project's SQL files, one object each; filter: a substring.",
                json!({"filter": {"type": "string"}}),
                &[],
                true,
            ),
            tool(
                "read_file",
                "Read a project file.",
                json!({"path": path}),
                &["path"],
                true,
            ),
            tool(
                "build",
                "Check the project: every file's syntax, then loading it the way compare does.",
                json!({}),
                &[],
                true,
            ),
            tool(
                "environments",
                "The project's environments in promotion order: last deployment, its commit, and which ones you may use.",
                json!({}),
                &[],
                true,
            ),
            tool(
                "compare",
                "The migration script that would bring an environment to the project, and the data it would lose (with row counts). Nothing is deployed: a person does that.",
                json!({"env": env}),
                &["env"],
                true,
            ),
            tool(
                "drift",
                "Changes made in an environment by hand since its last deployment.",
                json!({"env": env}),
                &["env"],
                true,
            ),
            tool(
                "query",
                "Run one SELECT, EXPLAIN or SHOW on an environment, in a read-only transaction (10 s limit, first 200 rows).",
                json!({"env": env, "sql": {"type": "string"}}),
                &["env", "sql"],
                true,
            ),
            tool(
                "docs",
                "The project's schema docs as Markdown, with a Mermaid ER diagram.",
                json!({}),
                &[],
                true,
            ),
        ];
        if !self.read_only {
            t.push(tool("write_file", "Create or replace a project .sql file (one object per file), then build. The change shows in git for a person to review.", json!({"path": path, "sql": {"type": "string"}}), &["path", "sql"], false));
            t.push(tool(
                "delete_file",
                "Delete a project .sql file (drops the object at the next deploy), then build.",
                json!({"path": path}),
                &["path"],
                false,
            ));
        }
        t
    }

    fn call(&self, name: &str, args: &Value) -> Value {
        let r = self.run(name, args);
        self.log(name, args, r.is_ok());
        let (text, is_error) = match r {
            Ok(t) => (t, false),
            Err(e) => (e, true),
        };
        json!({"content": [{"type": "text", "text": text}], "isError": is_error})
    }

    fn run(&self, name: &str, args: &Value) -> Result<String, String> {
        let arg = |k: &str| args[k].as_str().unwrap_or("").to_owned();
        let dir = self.dir.as_str();
        let writes = !self.read_only;
        match name {
            "files" => {
                let f = arg("filter").to_lowercase();
                let paths: Vec<String> = workspace::files(dir)?
                    .into_iter()
                    .map(|x| x.path)
                    .filter(|p| p.to_lowercase().contains(&f))
                    .collect();
                Ok(paths.join("\n"))
            }
            "read_file" => workspace::read(dir, &arg("path")),
            "build" => build(dir),
            "write_file" if writes => {
                let p = arg("path");
                let p = editable(&p)?;
                workspace::write(dir, p, &arg("sql"))?;
                Ok(format!("wrote {p}\n{}", build(dir)?))
            }
            "delete_file" if writes => {
                let p = arg("path");
                let p = editable(&p)?;
                workspace::delete(dir, p)?;
                Ok(format!("deleted {p}\n{}", build(dir)?))
            }
            "environments" => {
                let head = crate::git::head(dir).map(|(h, _)| h);
                let mut out = String::new();
                for e in envs::load(dir)? {
                    let off = if self.envs.contains(&e.name) {
                        ""
                    } else {
                        " (not available to you)"
                    };
                    let s = envs::summary(dir, &e.name, head.as_deref())?;
                    out.push_str(&format!("{}{off}\n  {s}\n", e.name));
                }
                Ok(out)
            }
            "compare" => self.on(&arg("env"), |l| {
                let (url, s) = (l.url.as_str(), Settings::default());
                let mut target = crate::live::load(url, &s).map_err(|e| e.to_string())?;
                let mut wanted = crate::load_source(dir, &s).map_err(|e| e.to_string())?;
                crate::plugins::apply(&l.rules, &mut target);
                crate::plugins::apply(&l.rules, &mut wanted);
                let script = crate::diff_dbs(&target, &wanted, &s);
                if script.trim().is_empty() {
                    return Ok("up to date: nothing to deploy".into());
                }
                let mut losses = danger::losses(&script)?;
                danger::count_rows(url, &mut losses);
                let mut out = script;
                for l in losses {
                    out.push_str(&format!("\n-- loses data: {l}"));
                }
                Ok(out)
            }),
            "drift" => {
                let env = arg("env");
                self.on(&env, |l| {
                    let c = envs::drift(dir, &env, l)?;
                    Ok(match c.is_empty() {
                        true => format!("{env} matches its last deployment"),
                        false => c.join("\n"),
                    })
                })
            }
            "query" => {
                let sql = arg("sql");
                let sql = sql.trim().trim_end_matches(';');
                let parsed = pg_query::parse(sql, 0).map_err(|e| e.to_string())?;
                if !matches!(
                    parsed.statement_types().as_slice(),
                    ["SelectStmt" | "ExplainStmt" | "VariableShowStmt"]
                ) {
                    return Err("query runs one SELECT, EXPLAIN or SHOW. Change the schema in the project files; a person deploys it.".into());
                }
                self.on(&arg("env"), |l| {
                    let q = format!("BEGIN READ ONLY;\nSET LOCAL statement_timeout = '10s';\n{sql}\n;\nROLLBACK;");
                    let run = dbtools::query(&l.url, &q, "")?;
                    if let Some(e) = run.error {
                        return Err(e);
                    }
                    let set = run.sets.into_iter().find(|s| !s.columns.is_empty());
                    let Some(set) = set else { return Ok("no rows".into()) };
                    let mut out = set.columns.join(" | ");
                    for r in set.rows.iter().take(ROWS) {
                        let cells: Vec<&str> = r.iter().map(|c| c.as_deref().unwrap_or("NULL")).collect();
                        out.push_str(&format!("\n{}", cells.join(" | ")));
                    }
                    if set.count as usize > ROWS {
                        out.push_str(&format!("\n({} rows, the first {ROWS} shown)", set.count));
                    }
                    Ok(out)
                })
            }
            "docs" => {
                let db =
                    crate::load_source(dir, &Settings::default()).map_err(|e| e.to_string())?;
                let name = Path::new(dir)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned());
                let title = format!("{} schema", name.unwrap_or_default());
                Ok(crate::docs::markdown(&crate::docs::docs(&db), &title))
            }
            _ => Err(format!("no tool {name}")),
        }
    }

    /// Runs `f` on environment `env`'s connection, if the agent may use it; the URL, which can
    /// hold a password, is masked in whatever comes back.
    fn on(
        &self,
        env: &str,
        f: impl FnOnce(&envs::Link) -> Result<String, String>,
    ) -> Result<String, String> {
        if !self.envs.iter().any(|e| e == env) {
            return Err(format!(
                "{env} is not available: use one of {}",
                self.envs.join(", ")
            ));
        }
        let l = envs::link(&envs::find(&envs::load(&self.dir)?, env)?, None)?;
        let hide = |t: String| crate::plugins::redact(&t.replace(&l.url, &envs::mask(&l.url)));
        f(&l).map(hide).map_err(hide)
    }

    fn log(&self, tool: &str, args: &Value, ok: bool) {
        let d = Path::new(&self.dir).join(".tuskwright");
        let line = json!({"at": envs::stamp(), "tool": tool, "arguments": args, "ok": ok});
        let _ = std::fs::create_dir_all(&d).and_then(|_| {
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(d.join("agent-log.jsonl"))?;
            writeln!(f, "{}", crate::plugins::redact(&line.to_string()))
        });
    }
}

fn tool(name: &str, description: &str, props: Value, required: &[&str], read_only: bool) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": props, "required": required},
        "annotations": {"readOnlyHint": read_only},
    })
}

/// A path the agent may write: a `.sql` file, not in a dot folder (`.tuskwright`, `.git`).
fn editable(p: &str) -> Result<&str, String> {
    if !p.ends_with(".sql") || p.split(['/', '\\']).any(|c| c.starts_with('.')) {
        return Err(format!("{p}: only the project's .sql files can be changed"));
    }
    Ok(p)
}

fn build(dir: &str) -> Result<String, String> {
    let b = workspace::build(dir)?;
    if b.problems.is_empty() {
        return Ok(format!("build OK: {} objects", b.objects));
    }
    let lines: Vec<String> = b
        .problems
        .iter()
        .map(|p| format!("{}: {}", p.path.as_deref().unwrap_or("project"), p.message))
        .collect();
    Ok(format!("build failed:\n{}", lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(g: &Guard, name: &str, args: Value) -> (bool, String) {
        let m = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}});
        let r = g.handle(&m.to_string()).unwrap();
        let r = &r["result"];
        (
            r["isError"] == true,
            r["content"][0]["text"].as_str().unwrap().to_owned(),
        )
    }

    #[test]
    fn tools_with_guardrails() {
        let dir = std::env::temp_dir().join(format!("tw-mcp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir = dir.to_string_lossy().into_owned();
        workspace::create(&dir).unwrap();
        let g = Guard::new(&dir, vec![], false).unwrap();

        let init = g.handle(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert!(
            g.handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
                .is_none()
        );
        let list = g
            .handle(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
            .unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 10);

        call(
            &g,
            "write_file",
            json!({"path": "SCHEMA/public/public.sql", "sql": "CREATE SCHEMA public;"}),
        );
        let (err, text) = call(
            &g,
            "write_file",
            json!({"path": "SCHEMA/public/TABLE/t.sql", "sql": "CREATE TABLE public.t (id int);"}),
        );
        assert!(!err && text.contains("build OK"), "{text}");
        assert_eq!(
            call(&g, "files", json!({"filter": "TABLE"})).1,
            "SCHEMA/public/TABLE/t.sql"
        );
        for bad in [
            ".tuskwright/environments.sql",
            "../x.sql",
            ".git/x.sql",
            "SCHEMA/public/TABLE/t.txt",
        ] {
            assert!(
                call(&g, "write_file", json!({"path": bad, "sql": ""})).0,
                "{bad}"
            );
        }
        for bad in [
            "DELETE FROM t",
            "SELECT 1; DROP TABLE t",
            "COMMIT",
            "SET TRANSACTION READ WRITE",
        ] {
            let (err, text) = call(&g, "query", json!({"env": "x", "sql": bad}));
            assert!(err && text.contains("one SELECT"), "{bad}: {text}");
        }
        let (err, text) = call(&g, "query", json!({"env": "prod", "sql": "SELECT 1"}));
        assert!(err && text.contains("not available"), "{text}");

        let ro = Guard::new(&dir, vec![], true).unwrap();
        assert!(
            call(
                &ro,
                "write_file",
                json!({"path": "SCHEMA/public/TABLE/u.sql", "sql": ""})
            )
            .0
        );
        let log =
            std::fs::read_to_string(Path::new(&dir).join(".tuskwright/agent-log.jsonl")).unwrap();
        assert!(log.lines().count() >= 10);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
