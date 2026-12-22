//! The plugin against a stand-in for the Neon API, with replies shaped as its reference shows them.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

type Calls = Arc<Mutex<Vec<String>>>;

fn reply(call: &str, body: &str, seen: usize) -> (u16, Value) {
    let branch = |id: &str, state: &str, default: bool| json!({"id": id, "name": id, "parent_id": "br-main", "current_state": state, "default": default, "protected": false});
    match call {
        "GET /projects?limit=1" | "GET /projects?limit=400" => (
            200,
            json!({"projects": [{"id": "p1", "name": "shop", "region_id": "aws-eu", "pg_version": 17}], "pagination": {"cursor": "p1"}}),
        ),
        "GET /projects?limit=400&cursor=p1" => {
            (200, json!({"projects": [], "pagination": {"cursor": "p1"}}))
        }
        "GET /projects/p1/branches" => (
            200,
            json!({"branches": [branch("br-main", "ready", true)], "pagination": {"next": "n2"}}),
        ),
        "GET /projects/p1/branches?cursor=n2" => (
            200,
            json!({"branches": [branch("br-dev", "ready", false)], "pagination": {}}),
        ),
        "GET /projects/p1/branches/br-main/databases"
        | "GET /projects/p1/branches/br-new/databases" => (
            200,
            json!({"databases": [{"name": "neondb", "owner_name": "neon owner"}, {"name": "other", "owner_name": "x"}]}),
        ),
        "GET /projects/p1/branches/br-main/endpoints" => (
            200,
            json!({"endpoints": [{"id": "ep-w", "type": "read_write", "branch_id": "br-main"}, {"id": "ep-r", "type": "read_only", "branch_id": "br-main"}]}),
        ),
        c if c.starts_with("GET /projects/p1/connection_uri?") => (
            200,
            json!({"uri": format!("postgresql://u:pw@ep.neon.tech/{}?sslmode=require", c.split('?').nth(1).unwrap())}),
        ),
        // Busy once.
        "POST /projects/p1/branches" if seen == 1 => (423, json!({"message": "locked"})),
        "POST /projects/p1/branches" => {
            let b: Value = serde_json::from_str(body).unwrap();
            assert_eq!(
                b,
                json!({"branch": {"parent_id": "br-main", "name": "tw-test-1"}, "endpoints": [{"type": "read_write"}]})
            );
            (
                201,
                json!({"branch": branch("br-new", "init", false), "operations": []}),
            )
        }
        "GET /projects/p1/branches/br-new" => {
            (200, json!({"branch": branch("br-new", "ready", false)}))
        }
        "GET /projects/p1/branches/br-main" => {
            (200, json!({"branch": branch("br-main", "ready", true)}))
        }
        "DELETE /projects/p1/branches/br-new" => {
            (200, json!({"branch": branch("br-new", "ready", false)}))
        }
        _ => (
            404,
            json!({"code": "", "message": format!("not there: {call}")}),
        ),
    }
}

/// Serves the API; every request needs the key.
fn api() -> (String, Calls) {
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
                match k.to_lowercase().as_str() {
                    "content-length" => length = v.parse().unwrap(),
                    "authorization" => signed = v == "Bearer k3y",
                    _ => {}
                }
            }
            let mut body = vec![0; length];
            s.read_exact(&mut body).unwrap();
            let call = first.rsplit_once(' ').unwrap().0.to_owned();
            let mut all = log.lock().unwrap();
            all.push(call.clone());
            let seen = all.iter().filter(|c| **c == call).count();
            let (status, v) = match signed {
                true => reply(&call, std::str::from_utf8(&body).unwrap(), seen),
                false => (401, json!({"message": "no"})),
            };
            let v = v.to_string();
            write!(s.get_mut(), "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{v}", v.len()).unwrap();
        }
    });
    (url, calls)
}

struct Plugin(Child, BufReader<ChildStdout>);

impl Plugin {
    fn start(url: &str) -> Self {
        let mut c = Command::new(env!("CARGO_BIN_EXE_tuskwright-plugin-neon"));
        c.env("NEON_API_URL", url)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = c.spawn().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Plugin(child, out)
    }
    fn call(&mut self, method: &str, mut params: Value, key: &str) -> Value {
        params["credentials"] = json!({ "api_key": key });
        let line = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
        writeln!(self.0.stdin.as_mut().unwrap(), "{line}").unwrap();
        let mut line = String::new();
        self.1.read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["id"], 7);
        v
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        assert!(self.0.wait().unwrap().success());
    }
}

#[test]
fn lists_every_branch_of_every_project() {
    let mut p = Plugin::start(&api().0);
    assert_eq!(
        p.call("auth.validate", json!({}), "k3y")["result"]["valid"],
        true
    );
    assert_eq!(
        p.call("auth.validate", json!({}), "bad")["error"]["code"],
        -32001
    );
    let r = p.call("instances.list", json!({}), "k3y");
    let ids: Vec<&str> = r["result"]["instances"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["resource_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["p1/br-main", "p1/br-dev"]);
    assert_eq!(r["result"]["instances"][1]["is_branch"], true);
}

#[test]
fn connects_for_each_purpose() {
    let mut p = Plugin::start(&api().0);
    let mut url = |resource: &str, purpose: &str| {
        let r = p.call(
            "connection.resolve",
            json!({"resource_id": resource, "purpose": purpose}),
            "k3y",
        );
        r["result"]["postgres_url"]
            .as_str()
            .map_or(r.to_string(), str::to_owned)
    };
    let main = "branch_id=br-main&database_name=neondb&role_name=neon%20owner";
    for direct in ["ddl", "dump"] {
        assert!(url("p1", direct).contains(&format!("/{main}?")));
    }
    assert!(url("p1/br-main", "query").contains(&format!("{main}&pooled=true")));
    assert!(url("p1/br-main", "bulk_read").contains(&format!("{main}&endpoint_id=ep-r")));
    assert!(url("p1/br-main/other", "ddl").contains("database_name=other"));
    assert!(url("p1/br-main/none", "ddl").contains("-32002"));
    assert!(url("p2/br-x", "ddl").contains("-32002"));
}

#[test]
fn makes_a_branch_and_deletes_only_such() {
    let (base, calls) = api();
    let mut p = Plugin::start(&base);
    let make = json!({"source_resource_id": "p1", "branch_name": "tw-test-1", "ephemeral": true});
    let busy = p.call("branch.create", make.clone(), "k3y");
    assert_eq!(busy["error"]["code"], -32004);
    assert_eq!(busy["error"]["data"]["retry_after_ms"], 2000);
    let made = p.call("branch.create", make, "k3y");
    assert_eq!(
        made["result"],
        json!({"resource_id": "p1/br-new", "status": "ready", "expires_in_seconds": null})
    );
    let mut delete = |r: &str| p.call("branch.delete", json!({"resource_id": r}), "k3y");
    assert_eq!(delete("p1/br-new")["result"], json!({}));
    assert_eq!(delete("p1/br-main")["error"]["code"], -32602);
    assert_eq!(delete("p1")["error"]["code"], -32602);
    let deleted: Vec<String> = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.starts_with("DELETE"))
        .cloned()
        .collect();
    assert_eq!(deleted, ["DELETE /projects/p1/branches/br-new"]);
}
