//! The app's assistant chat (ADR-027): an AI agent in the project folder, with Tuskwright's MCP
//! tools (ADR-026) given to it. Devin speaks ACP (`devin acp`); Claude Code its stream-json mode
//! (`claude -p --input-format stream-json …`). Both come out as the same events, read by long
//! polling like the terminal:
//! `{type:"ready"}`, `{type:"text",text}`, `{type:"tool",id,title?,status?}`,
//! `{type:"ask",key,title,options:[{optionId,name,kind}]}`, `{type:"done",error?}`, `{type:"exit",text?}`.
//!
//! Guardrails: Tuskwright's own tools are allowed without asking (they carry their own); anything
//! else the agent asks permission for goes to the user, who allows or denies it.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// How long `read` waits for events before it returns none.
const POLL: Duration = Duration::from_secs(20);
/// Tuskwright's tools as agents name them.
const OURS: &str = "mcp__tuskwright__";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Acp,
    Claude,
}

struct State {
    kind: Kind,
    stdin: Box<dyn Write + Send>,
    events: Vec<Value>,
    closed: bool,
    /// The ACP session, once the agent made one.
    session: String,
    next: u64,
    /// Open permission questions: key → what the answer needs (ACP: the request id; Claude:
    /// the tool's input).
    asks: HashMap<String, Value>,
    /// Tool call id → (name, title).
    tools: HashMap<String, (String, String)>,
}

impl State {
    fn new(kind: Kind, stdin: Box<dyn Write + Send>) -> State {
        State {
            kind,
            stdin,
            events: Vec::new(),
            closed: false,
            session: String::new(),
            next: 1,
            asks: HashMap::new(),
            tools: HashMap::new(),
        }
    }

    fn write(&mut self, v: Value) {
        let _ = writeln!(self.stdin, "{v}").and_then(|_| self.stdin.flush());
    }

    fn push(&mut self, v: Value) {
        self.events.push(v);
    }
}

type Shared = Arc<(Mutex<State>, Condvar)>;

struct Agent {
    child: Child,
    state: Shared,
}

// ponytail: an agent whose page closed without `agentClose` runs until the app exits.
fn agents() -> MutexGuard<'static, HashMap<String, Agent>> {
    static AGENTS: OnceLock<Mutex<HashMap<String, Agent>>> = OnceLock::new();
    let m = AGENTS.get_or_init(Default::default);
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn lock(m: &Mutex<State>) -> MutexGuard<'_, State> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn with<T>(id: &str, f: impl FnOnce(&mut State) -> Result<T, String>) -> Result<T, String> {
    let st = agents()
        .get(id)
        .map(|a| a.state.clone())
        .ok_or("the assistant has stopped")?;
    f(&mut lock(&st.0))
}

/// Starts `devin` or `claude` in project `dir`; returns its id.
pub fn start(dir: &str, which: &str) -> Result<String, String> {
    // The desktop app and the CLI both answer `<exe> mcp <project>` (ADR-026).
    let exe = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .into_owned();
    let (kind, mut cmd) = match which {
        "devin" => {
            let mut c = Command::new("devin");
            c.arg("acp");
            (Kind::Acp, c)
        }
        "claude" => {
            let mcp = json!({"mcpServers": {"tuskwright": {"command": exe, "args": ["mcp", dir]}}});
            let mut c = Command::new("claude");
            c.args([
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
            ])
            .args([
                "--verbose",
                "--permission-prompt-tool",
                "stdio",
                "--mcp-config",
            ])
            .arg(mcp.to_string());
            (Kind::Claude, c)
        }
        _ => return Err(format!("no assistant {which}: devin or claude")),
    };
    let mut child = cmd
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start {which}: {e}. Is it installed and on the PATH?"))?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(format!("cannot talk to {which}"));
    };
    let mut s = State::new(kind, Box::new(stdin));
    match kind {
        Kind::Acp => s.write(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": 1,
            "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
        }})),
        Kind::Claude => s.push(json!({"type": "ready"})),
    }
    let state: Shared = Arc::new((Mutex::new(s), Condvar::new()));
    let (st, dir) = (state.clone(), dir.to_owned());
    std::thread::spawn(move || {
        let (m, cv) = &*st;
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let mut s = lock(m);
            match s.kind {
                Kind::Acp => acp(&mut s, &msg, &exe, &dir),
                Kind::Claude => claude(&mut s, &msg),
            }
            cv.notify_all();
        }
        let mut s = lock(m);
        s.closed = true;
        s.push(json!({"type": "exit"}));
        cv.notify_all();
    });
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = format!("a{}", NEXT.fetch_add(1, Ordering::Relaxed));
    agents().insert(id.clone(), Agent { child, state });
    Ok(id)
}

/// One message from an ACP agent.
fn acp(s: &mut State, m: &Value, exe: &str, dir: &str) {
    let id = m.get("id");
    match (m["method"].as_str(), id) {
        (None, Some(id)) => {
            let err = m["error"]["message"].as_str().map(str::to_owned);
            match (id.as_u64(), err) {
                (Some(0 | 1), Some(e)) => s.push(json!({"type": "exit", "text": e})),
                (Some(0), None) => s.write(json!({"jsonrpc": "2.0", "id": 1, "method": "session/new", "params": {
                    "cwd": dir,
                    "mcpServers": [{"name": "tuskwright", "command": exe, "args": ["mcp", dir], "env": []}],
                }})),
                (Some(1), None) => {
                    s.session = m["result"]["sessionId"].as_str().unwrap_or("").to_owned();
                    s.push(json!({"type": "ready"}));
                }
                (_, err) => s.push(json!({"type": "done", "error": err})),
            }
        }
        (Some("session/request_permission"), Some(id)) => {
            let p = &m["params"];
            let call = p["toolCall"]["toolCallId"].as_str().unwrap_or("");
            let (name, title) = s.tools.get(call).cloned().unwrap_or_default();
            let key = id.to_string();
            let once = p["options"].as_array().into_iter().flatten().find(|o| o["kind"] == "allow_once");
            if let Some(o) = once.and_then(|o| o["optionId"].as_str()).filter(|_| name.starts_with(OURS)) {
                s.write(reply(Kind::Acp, &key, id, Some(o)));
                return;
            }
            let title = p["toolCall"]["title"].as_str().map(str::to_owned).unwrap_or(title);
            s.asks.insert(key.clone(), id.clone());
            // Allow once, for this session, or reject: no "always" rules written into the agent's
            // settings, and no switch to a mode that stops asking.
            let options: Vec<&Value> = p["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|o| {
                    let kind = o["kind"].as_str().unwrap_or("");
                    let id = o["optionId"].as_str().unwrap_or("");
                    kind == "allow_once" || kind.starts_with("reject") || id.contains("session")
                })
                .collect();
            s.push(json!({"type": "ask", "key": key, "title": title, "options": options}));
        }
        // fs and terminal requests: not offered in `initialize`.
        (Some(_), Some(id)) => s.write(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "not supported"}})),
        (Some("session/update"), None) => {
            let u = &m["params"]["update"];
            let call = u["toolCallId"].as_str().unwrap_or("").to_owned();
            match u["sessionUpdate"].as_str().unwrap_or("") {
                "agent_message_chunk" => {
                    if let Some(t) = u["content"]["text"].as_str() {
                        s.push(json!({"type": "text", "text": t}));
                    }
                }
                "tool_call" => {
                    let title = u["title"].as_str().unwrap_or("Tool").to_owned();
                    let name = u["_meta"]["cognition.ai/toolName"].as_str().unwrap_or(&title).to_owned();
                    s.tools.insert(call.clone(), (name, title.clone()));
                    let status = u["status"].as_str().unwrap_or("pending");
                    s.push(json!({"type": "tool", "id": call, "title": title, "status": status}));
                }
                "tool_call_update" => {
                    s.push(json!({"type": "tool", "id": call, "title": u["title"], "status": u["status"]}))
                }
                _ => {}
            }
        }
        _ => {}
    }
}

/// One message from Claude Code's stream-json output.
fn claude(s: &mut State, m: &Value) {
    let content = || {
        m["message"]["content"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    match m["type"].as_str().unwrap_or("") {
        "assistant" => {
            for c in content() {
                match c["type"].as_str() {
                    Some("text") => s.push(json!({"type": "text", "text": c["text"]})),
                    Some("tool_use") => {
                        let name = c["name"].as_str().unwrap_or("Tool");
                        let title = describe(name, &c["input"]);
                        let id = c["id"].as_str().unwrap_or("").to_owned();
                        s.tools.insert(id.clone(), (name.to_owned(), title.clone()));
                        s.push(json!({"type": "tool", "id": id, "title": title, "status": "in_progress"}));
                    }
                    _ => {}
                }
            }
        }
        "user" => {
            for c in content().iter().filter(|c| c["type"] == "tool_result") {
                let status = if c["is_error"] == true {
                    "failed"
                } else {
                    "completed"
                };
                s.push(json!({"type": "tool", "id": c["tool_use_id"], "status": status}));
            }
        }
        "result" => {
            let error = (m["is_error"] == true).then(|| m["result"].clone());
            s.push(json!({"type": "done", "error": error}));
        }
        "control_request" if m["request"]["subtype"] == "can_use_tool" => {
            let r = &m["request"];
            let key = m["request_id"].as_str().unwrap_or("").to_owned();
            let name = r["tool_name"].as_str().unwrap_or("");
            if name.starts_with(OURS) {
                s.write(reply(Kind::Claude, &key, &r["input"], Some("allow")));
                return;
            }
            let shown = r["display_name"].as_str().unwrap_or(name);
            s.asks.insert(key.clone(), r["input"].clone());
            s.push(json!({"type": "ask", "key": key, "title": describe(shown, &r["input"]), "options": [
                {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                {"optionId": "deny", "name": "Deny", "kind": "reject_once"},
            ]}));
        }
        _ => {}
    }
}

/// `Bash: git status`, `Tuskwright · query: SELECT …`: the tool and what it touches.
fn describe(name: &str, input: &Value) -> String {
    let name = match name.strip_prefix(OURS) {
        Some(t) => format!("Tuskwright · {t}"),
        None => name.to_owned(),
    };
    match ["command", "file_path", "path", "pattern", "url", "sql"]
        .iter()
        .find_map(|k| input[*k].as_str())
    {
        Some(d) => format!("{name}: {d}"),
        None => name,
    }
}

/// The answer to a permission question: `option` chosen, or `None` to cancel.
fn reply(kind: Kind, key: &str, v: &Value, option: Option<&str>) -> Value {
    match kind {
        Kind::Acp => {
            let outcome = match option {
                Some(o) => json!({"outcome": "selected", "optionId": o}),
                None => json!({"outcome": "cancelled"}),
            };
            json!({"jsonrpc": "2.0", "id": v, "result": {"outcome": outcome}})
        }
        Kind::Claude => {
            let r = match option {
                Some(o) if o.starts_with("allow") => {
                    json!({"behavior": "allow", "updatedInput": v})
                }
                _ => {
                    json!({"behavior": "deny", "message": "The user declined this in Tuskwright."})
                }
            };
            json!({"type": "control_response", "response": {"subtype": "success", "request_id": key, "response": r}})
        }
    }
}

fn answer_in(s: &mut State, key: &str, option: &str) -> Result<(), String> {
    let v = s.asks.remove(key).ok_or("already answered")?;
    let r = reply(s.kind, key, &v, Some(option));
    s.write(r);
    Ok(())
}

fn send_in(s: &mut State, text: &str) -> Result<(), String> {
    let msg = match s.kind {
        Kind::Acp if s.session.is_empty() => return Err("the assistant is still starting".into()),
        Kind::Acp => {
            s.next += 1;
            json!({"jsonrpc": "2.0", "id": s.next, "method": "session/prompt", "params": {
                "sessionId": s.session, "prompt": [{"type": "text", "text": text}],
            }})
        }
        Kind::Claude => {
            json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": text}]}})
        }
    };
    s.write(msg);
    Ok(())
}

/// Sends the user's message.
pub fn send(id: &str, text: &str) -> Result<(), String> {
    with(id, |s| send_in(s, text))
}

/// Answers permission question `key` with one of its options.
pub fn answer(id: &str, key: &str, option: &str) -> Result<(), String> {
    with(id, |s| answer_in(s, key, option))
}

/// Stops the current turn; open questions are cancelled.
pub fn cancel(id: &str) -> Result<(), String> {
    with(id, |s| {
        for (k, v) in std::mem::take(&mut s.asks) {
            let r = reply(s.kind, &k, &v, None);
            s.write(r);
        }
        s.next += 1;
        let msg = match s.kind {
            Kind::Acp => {
                json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": s.session}})
            }
            Kind::Claude => {
                json!({"type": "control_request", "request_id": format!("stop-{}", s.next), "request": {"subtype": "interrupt"}})
            }
        };
        s.write(msg);
        Ok(())
    })
}

/// Events since the last read, waiting up to `POLL` for some; `true` once the agent has exited.
pub fn read(id: &str) -> Result<(Vec<Value>, bool), String> {
    let st = agents()
        .get(id)
        .map(|a| a.state.clone())
        .ok_or("the assistant has stopped")?;
    let (m, cv) = &*st;
    let mut s = lock(m);
    if s.events.is_empty() && !s.closed {
        s = cv
            .wait_timeout_while(s, POLL, |s| s.events.is_empty() && !s.closed)
            .map(|(g, _)| g)
            .unwrap_or_else(|e| e.into_inner().0);
    }
    Ok((std::mem::take(&mut s.events), s.closed))
}

/// Ends the agent.
pub fn close(id: &str) {
    if let Some(mut a) = agents().remove(id) {
        let _ = a.child.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Sink {
        fn take(&self) -> Vec<Value> {
            let b = std::mem::take(&mut *self.0.lock().unwrap());
            String::from_utf8(b)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect()
        }
    }

    #[test]
    fn acp_allows_our_tools_and_asks_for_the_rest() {
        let out = Sink::default();
        let mut s = State::new(Kind::Acp, Box::new(out.clone()));
        acp(
            &mut s,
            &json!({"jsonrpc": "2.0", "id": 0, "result": {}}),
            "tw",
            "/p",
        );
        let w = out.take();
        assert_eq!(w[0]["method"], "session/new");
        assert_eq!(
            w[0]["params"]["mcpServers"][0]["args"],
            json!(["mcp", "/p"])
        );
        acp(
            &mut s,
            &json!({"jsonrpc": "2.0", "id": 1, "result": {"sessionId": "s1"}}),
            "tw",
            "/p",
        );
        send_in(&mut s, "hi").unwrap();
        assert_eq!(out.take()[0]["params"]["sessionId"], "s1");

        let update = |id: &str, name: &str| {
            json!({"jsonrpc": "2.0", "method": "session/update", "params": {"update": {
            "sessionUpdate": "tool_call", "toolCallId": id, "title": format!("Run {name}"), "_meta": {"cognition.ai/toolName": name}}}})
        };
        let ask = |rid: &str, call: &str| {
            json!({"jsonrpc": "2.0", "id": rid, "method": "session/request_permission", "params": {
            "toolCall": {"toolCallId": call},
            "options": [{"optionId": "yes", "kind": "allow_once", "name": "Allow"},
                {"optionId": "allow_session", "kind": "allow_always", "name": "This session"},
                {"optionId": "allow_always", "kind": "allow_always", "name": "Always"},
                {"optionId": "bypass", "kind": "allow_always", "name": "Bypass mode"},
                {"optionId": "no", "kind": "reject_once", "name": "No"}]}})
        };
        acp(&mut s, &update("c1", "mcp__tuskwright__query"), "tw", "/p");
        acp(&mut s, &ask("r1", "c1"), "tw", "/p");
        assert_eq!(out.take()[0]["result"]["outcome"]["optionId"], "yes");
        acp(&mut s, &update("c2", "exec"), "tw", "/p");
        acp(&mut s, &ask("r2", "c2"), "tw", "/p");
        assert!(out.take().is_empty());
        let asked = s.events.iter().find(|e| e["type"] == "ask").unwrap();
        assert_eq!(asked["title"], "Run exec");
        let ids: Vec<&str> = asked["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["optionId"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["yes", "allow_session", "no"]);
        answer_in(&mut s, "\"r2\"", "no").unwrap();
        let w = out.take();
        assert_eq!(
            (
                w[0]["id"].clone(),
                w[0]["result"]["outcome"]["optionId"].clone()
            ),
            (json!("r2"), json!("no"))
        );
    }

    #[test]
    fn claude_allows_our_tools_and_asks_for_the_rest() {
        let out = Sink::default();
        let mut s = State::new(Kind::Claude, Box::new(out.clone()));
        let can = |rid: &str, name: &str| {
            json!({"type": "control_request", "request_id": rid,
            "request": {"subtype": "can_use_tool", "tool_name": name, "input": {"command": "rm -rf x"}}})
        };
        claude(&mut s, &can("q1", "mcp__tuskwright__write_file"));
        assert_eq!(out.take()[0]["response"]["response"]["behavior"], "allow");
        claude(&mut s, &can("q2", "Bash"));
        assert!(out.take().is_empty());
        assert_eq!(s.events.last().unwrap()["title"], "Bash: rm -rf x");
        answer_in(&mut s, "q2", "deny").unwrap();
        assert_eq!(out.take()[0]["response"]["response"]["behavior"], "deny");
        claude(&mut s, &json!({"type": "result", "is_error": false}));
        assert_eq!(s.events.last().unwrap()["type"], "done");
    }
}
