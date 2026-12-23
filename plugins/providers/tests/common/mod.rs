//! A stand-in for a provider's API, and a plugin to run against it.
#![allow(dead_code)]

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

pub type Calls = Arc<Mutex<Vec<String>>>;

/// What was called, without the calls that only ask.
pub fn changes(calls: &Calls) -> Vec<String> {
    let all = calls.lock().unwrap();
    all.iter()
        .filter(|c| !c.starts_with("GET "))
        .cloned()
        .collect()
}

/// Serves `reply(call, body, how often it was called)`; every request needs the header `auth`.
pub fn api(
    auth: (&'static str, &'static str),
    reply: impl Fn(&str, &Value, usize) -> (u16, Value) + Send + 'static,
) -> (String, Calls) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let calls = Calls::default();
    let log = calls.clone();
    std::thread::spawn(move || {
        for s in listener.incoming() {
            let mut s = BufReader::new(s.unwrap());
            let (mut first, mut length, mut signed) = (String::new(), 0, false);
            s.read_line(&mut first).unwrap();
            loop {
                let mut h = String::new();
                s.read_line(&mut h).unwrap();
                let h = h.trim();
                if h.is_empty() {
                    break;
                }
                let (k, v) = h.split_once(": ").unwrap();
                let k = k.to_lowercase();
                signed |= k == auth.0 && v == auth.1;
                if k == "content-length" {
                    length = v.parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            s.read_exact(&mut body).unwrap();
            let body = serde_json::from_slice(&body).unwrap_or_default();
            let call = first.rsplit_once(' ').unwrap().0.to_owned();
            let seen = {
                let mut all = log.lock().unwrap();
                all.push(call.clone());
                all.iter().filter(|c| **c == call).count()
            };
            let (status, v) = match signed {
                true => reply(&call, &body, seen),
                false => (401, json!({"message": "no"})),
            };
            let v = v.to_string();
            write!(s.get_mut(), "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{v}", v.len()).unwrap();
        }
    });
    (url, calls)
}

pub fn unknown(call: &str) -> (u16, Value) {
    (404, json!({"message": format!("not there: {call}")}))
}

pub struct Plugin {
    child: Child,
    out: BufReader<ChildStdout>,
    pub credentials: Value,
}

impl Plugin {
    pub fn start(program: &str, vars: &[(&str, &str)], credentials: Value) -> Self {
        let mut child = Command::new(program)
            .envs(vars.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Plugin {
            child,
            out,
            credentials,
        }
    }

    pub fn call(&mut self, method: &str, mut params: Value) -> Value {
        params["credentials"] = self.credentials.clone();
        let line = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
        writeln!(self.child.stdin.as_mut().unwrap(), "{line}").unwrap();
        let mut line = String::new();
        self.out.read_line(&mut line).unwrap();
        let mut v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["id"], 7);
        match v["error"].is_null() {
            true => v["result"].take(),
            false => v,
        }
    }

    /// The URL to connect with, or the error's code.
    pub fn url(&mut self, resource: &str, purpose: &str) -> String {
        let r = self.call(
            "connection.resolve",
            json!({"resource_id": resource, "purpose": purpose}),
        );
        match r["postgres_url"].as_str() {
            Some(u) => {
                assert_eq!(r["requires_db_password"], u.contains("[DB_PASS]"));
                u.to_owned()
            }
            None => r["error"]["code"].to_string(),
        }
    }

    /// The ids of what there is, those of branches with a star.
    pub fn resources(&mut self) -> Vec<String> {
        let r = self.call("instances.list", json!({}));
        let all = r["instances"].as_array().unwrap_or_else(|| panic!("{r}"));
        all.iter()
            .map(|i| {
                let star = if i["is_branch"] == true { "*" } else { "" };
                format!("{}{star}", i["resource_id"].as_str().unwrap())
            })
            .collect()
    }

    pub fn branch(&mut self, source: &str) -> Value {
        self.call(
            "branch.create",
            json!({"source_resource_id": source, "branch_name": "tw-test-1", "ephemeral": true}),
        )
    }

    /// `ok`, or the error's code.
    pub fn delete(&mut self, resource: &str) -> String {
        let r = self.call("branch.delete", json!({ "resource_id": resource }));
        match r["error"].is_null() {
            true => "ok".into(),
            false => r["error"]["code"].to_string(),
        }
    }

    pub fn backup(&mut self, resource: &str) -> Value {
        let label = "tuskwright-2026-12-23T10:00:00Z";
        self.call(
            "backup.create",
            json!({"resource_id": resource, "label": label}),
        )
    }

    pub fn hook(&mut self, when: &str, resource: &str) -> Value {
        self.call(
            &format!("deploy.{when}_hook"),
            json!({"resource_id": resource, "postgres_url": "postgres://x"}),
        )
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let ended = self.child.wait().unwrap().success();
        assert!(ended || std::thread::panicking());
    }
}
