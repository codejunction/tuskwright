//! The plugin against a stand-in for the Neon API, with replies shaped as its reference shows them.

mod common;
use common::{Calls, Plugin, changes, unknown};
use serde_json::{Value, json};

fn reply(call: &str, body: &Value, seen: usize) -> (u16, Value) {
    let branch = |id: &str, state: &str, default: bool| json!({"id": id, "name": if id == "br-new" { "tw-test-1" } else { id }, "parent_id": "br-main", "current_state": state, "default": default, "protected": false});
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
            assert_eq!(
                *body,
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
        "GET /projects/p1/branches/br-dev" => {
            (200, json!({"branch": branch("br-dev", "ready", false)}))
        }
        _ => unknown(call),
    }
}

fn start() -> (Plugin, Calls) {
    let (url, calls) = common::api(("authorization", "Bearer k3y"), reply);
    let program = env!("CARGO_BIN_EXE_tuskwright-plugin-neon");
    let vars = [("NEON_API_URL", url.as_str())];
    (
        Plugin::start(program, &vars, json!({"api_key": "k3y"})),
        calls,
    )
}

#[test]
fn lists_every_branch_of_every_project() {
    let (mut p, _) = start();
    assert_eq!(p.call("auth.validate", json!({}))["valid"], true);
    assert_eq!(p.resources(), ["p1/br-main", "p1/br-dev*"]);
    p.credentials = json!({"api_key": "bad"});
    let no = p.call("auth.validate", json!({}));
    assert_eq!(no["error"]["code"], -32001);
}

#[test]
fn connects_for_each_purpose() {
    let (mut p, _) = start();
    let main = "branch_id=br-main&database_name=neondb&role_name=neon%20owner";
    for direct in ["ddl", "dump"] {
        assert!(p.url("p1", direct).contains(&format!("/{main}?")));
    }
    assert!(
        p.url("p1/br-main", "query")
            .contains(&format!("{main}&pooled=true"))
    );
    assert!(
        p.url("p1/br-main", "bulk_read")
            .contains(&format!("{main}&endpoint_id=ep-r"))
    );
    assert!(
        p.url("p1/br-main/other", "ddl")
            .contains("database_name=other")
    );
    assert_eq!(p.url("p1/br-main/none", "ddl"), "-32002");
    assert_eq!(p.url("p2/br-x", "ddl"), "-32002");
}

#[test]
fn makes_a_branch_and_deletes_only_such() {
    let (mut p, calls) = start();
    let busy = p.branch("p1");
    assert_eq!(busy["error"]["code"], -32004);
    assert_eq!(busy["error"]["data"]["retry_after_ms"], 2000);
    assert_eq!(
        p.branch("p1"),
        json!({"resource_id": "p1/br-new", "status": "ready", "expires_in_seconds": null})
    );
    assert_eq!(p.delete("p1/br-new"), "ok");
    for other in ["p1/br-main", "p1/br-dev", "p1"] {
        assert_eq!(p.delete(other), "-32602");
    }
    let make = "POST /projects/p1/branches";
    assert_eq!(
        changes(&calls),
        [make, make, "DELETE /projects/p1/branches/br-new"]
    );
}
