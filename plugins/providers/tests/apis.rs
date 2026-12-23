//! The plugins that call an API, each against a stand-in with replies shaped as the provider's own
//! API description or client library has them.

mod common;
use common::{Plugin, api, changes, unknown};
use serde_json::{Value, json};

macro_rules! plugin {
    ($name:literal, $var:literal, $url:expr, $credentials:tt) => {
        Plugin::start(
            env!(concat!("CARGO_BIN_EXE_tuskwright-plugin-", $name)),
            &[($var, $url)],
            json!($credentials),
        )
    };
}

fn ok(v: Value) -> (u16, Value) {
    (200, v)
}

const BEARER: (&str, &str) = ("authorization", "Bearer k3y");

fn valid(p: &mut Plugin) {
    assert_eq!(p.call("auth.validate", json!({}))["valid"], true);
    let good = std::mem::replace(&mut p.credentials, json!({"token": "bad"}));
    let code = p.call("auth.validate", json!({}))["error"]["code"].clone();
    assert_eq!(code, -32001);
    p.credentials = good;
}

// ---------------------------------------------------------------------------- Supabase

fn supabase(call: &str, body: &Value, seen: usize) -> (u16, Value) {
    let branch = |name: &str, r: &str, main: bool| json!({"id": format!("id-{r}"), "name": name, "project_ref": r, "parent_project_ref": "prod", "is_default": main, "persistent": false, "preview_project_status": "ACTIVE_HEALTHY"});
    let pooler = |kind: &str, user: &str| {
        let host = "aws-0-eu.pooler.supabase.com";
        json!({"identifier": "prod", "database_type": kind, "db_user": user, "db_host": host, "db_port": 6543, "db_name": "postgres", "pool_mode": "transaction",
            "connection_string": format!("postgresql://{user}:[YOUR-PASSWORD]@{host}:6543/postgres")})
    };
    match call {
        "GET /v1/projects" => ok(json!([
            {"id": "prod", "ref": "prod", "organization_slug": "acme", "name": "shop", "region": "eu-west-1", "status": "ACTIVE_HEALTHY", "database": {"host": "db.prod.supabase.co", "version": "17.4.1"}},
            {"id": "x", "ref": "x", "organization_slug": "other", "name": "x", "region": "eu", "status": "INACTIVE", "database": {"version": "15"}},
        ])),
        "GET /v1/projects/prod" => ok(json!({"ref": "prod", "status": "ACTIVE_HEALTHY"})),
        "GET /v1/projects/x" => ok(json!({"ref": "x", "status": "INACTIVE"})),
        // A project without branches has no list of them.
        "GET /v1/projects/x/branches" => {
            (422, json!({"message": "Preview branching is not enabled"}))
        }
        "GET /v1/projects/prod/branches" => ok(json!([
            branch("main", "prod", true),
            branch("dev", "devref", false),
            branch("tw-test-1", "newref", false)
        ])),
        "GET /v1/projects/prod/config/database/pooler" => ok(json!([
            pooler("READ_REPLICA", "postgres.prod-rr-1"),
            pooler("PRIMARY", "postgres.prod")
        ])),
        "GET /v1/projects/newref/config/database/pooler" => {
            ok(json!([pooler("PRIMARY", "postgres.newref")]))
        }
        "GET /v1/projects/x/config/database/pooler" => ok(json!([])),
        "GET /v1/branches/newref" => {
            let status = if seen == 1 {
                "COMING_UP"
            } else {
                "ACTIVE_HEALTHY"
            };
            ok(json!({"ref": "newref", "status": status, "db_pass": "p@ss"}))
        }
        "POST /v1/projects/prod/branches" => {
            assert_eq!(
                *body,
                json!({"branch_name": "tw-test-1", "persistent": false, "with_data": false})
            );
            (201, branch("tw-test-1", "newref", false))
        }
        "POST /v1/projects/prod/database/query" => {
            assert_eq!(*body, json!({"query": "NOTIFY pgrst, 'reload schema'"}));
            (201, json!([]))
        }
        "DELETE /v1/branches/id-newref" => ok(json!({"message": "ok"})),
        _ => unknown(call),
    }
}

#[test]
fn supabase_plugin() {
    let (url, calls) = api(BEARER, supabase);
    let mut p = plugin!("supabase", "SUPABASE_API_URL", &url, {"token": "k3y"});
    valid(&mut p);
    assert_eq!(p.resources(), ["prod", "prod/devref*", "prod/newref*", "x"]);
    p.credentials["org_slug"] = "other".into();
    assert_eq!(p.resources(), ["x"]);

    let session = "postgresql://postgres.prod:[DB_PASS]@aws-0-eu.pooler.supabase.com:5432/postgres?sslmode=require";
    for purpose in ["ddl", "dump", "query"] {
        assert_eq!(p.url("prod", purpose), session);
    }
    assert!(
        p.url("prod", "bulk_read")
            .contains("//postgres.prod-rr-1:[DB_PASS]@")
    );
    assert!(p.url("x", "ddl").contains("@db.x.supabase.co:5432/"));
    // A branch's password comes with it.
    assert!(
        p.url("prod/newref", "ddl")
            .contains("//postgres.newref:p%40ss@")
    );

    let r = p.call("schema.rules", json!({"resource_id": "prod"}));
    for (list, name) in [
        ("exclude_schemas", "auth"),
        ("exclude_schemas", "storage"),
        ("exclude_schemas", "supabase_migrations"),
        ("exclude_extensions", "supabase_vault"),
        ("exclude_roles", "service_role"),
    ] {
        assert!(
            r[list].as_array().unwrap().contains(&json!(name)),
            "{name}: {r}"
        );
    }

    assert!(p.hook("pre", "prod")["messages"].is_array());
    assert!(p.hook("pre", "x").to_string().contains("INACTIVE"));
    assert!(p.hook("post", "prod")["messages"][0].is_string());
    assert_eq!(p.branch("prod")["resource_id"], "prod/newref");
    assert_eq!(p.delete("prod/newref"), "ok");
    for other in ["prod", "prod/prod", "prod/devref"] {
        assert_ne!(p.delete(other), "ok", "{other}");
    }
    assert_eq!(
        changes(&calls),
        [
            "POST /v1/projects/prod/database/query",
            "POST /v1/projects/prod/branches",
            "DELETE /v1/branches/id-newref"
        ]
    );
}

// ---------------------------------------------------------------------------- Prisma Postgres

fn prisma(call: &str, body: &Value, seen: usize) -> (u16, Value) {
    let database = |id: &str, name: &str, status: &str| json!({"id": id, "type": "database", "name": name, "status": status, "isDefault": true, "project": {"id": "proj_1", "name": "shop"}, "region": {"id": "eu-west-3", "name": "Paris"}, "source": null});
    let connection = |id: &str, name: &str| json!({"id": id, "type": "connection", "name": name, "kind": "postgres", "endpoints": {}});
    match call {
        "GET /v1/databases" | "GET /v1/databases?limit=1" => ok(
            json!({"data": [database("db_1", "main", "ready")], "pagination": {"nextCursor": "c 2", "hasMore": true}}),
        ),
        "GET /v1/databases?cursor=c%202" => ok(
            json!({"data": [database("db_2", "tw-test-1", "ready")], "pagination": {"nextCursor": null, "hasMore": false}}),
        ),
        "GET /v1/databases/db_1" => ok(json!({"data": database("db_1", "main", "ready")})),
        "GET /v1/databases/db_2" => {
            let status = if seen == 1 { "provisioning" } else { "ready" };
            ok(json!({"data": database("db_2", "tw-test-1", status)}))
        }
        "GET /v1/databases/db_1/connections" => ok(
            json!({"data": [connection("con_app", "app"), connection("con_old", "tuskwright-1000"), connection("con_new", "tuskwright-99999999999")], "pagination": {"nextCursor": null, "hasMore": false}}),
        ),
        "DELETE /v1/connections/con_old" | "DELETE /v1/databases/db_2" => (204, Value::Null),
        "POST /v1/databases/db_1/connections" => {
            assert!(body["name"].as_str().unwrap().starts_with("tuskwright-"));
            ok(
                json!({"data": {"id": "con_x", "connectionString": "prisma+postgres://no", "endpoints": {
                "direct": {"host": "db.prisma.io", "port": 5432, "connectionString": "postgres://u:s3cret@db.prisma.io:5432/postgres?sslmode=require"},
                "pooled": {"host": "pooled.db.prisma.io", "port": 5432, "connectionString": "postgres://u:s3cret@pooled.db.prisma.io:5432/postgres?sslmode=require"}}}}),
            )
        }
        "POST /v1/projects/proj_1/databases" => {
            assert_eq!(
                *body,
                json!({"name": "tw-test-1", "region": "inherit", "isDefault": false, "source": {"type": "database", "databaseId": "db_1"}})
            );
            (
                201,
                json!({"data": database("db_2", "tw-test-1", "provisioning")}),
            )
        }
        _ => unknown(call),
    }
}

#[test]
fn prisma_plugin() {
    let (url, calls) = api(BEARER, prisma);
    let mut p = plugin!("prisma", "PRISMA_API_URL", &url, {"token": "k3y"});
    valid(&mut p);
    assert_eq!(p.resources(), ["db_1", "db_2"]);
    for direct in ["ddl", "dump", "bulk_read"] {
        assert!(p.url("db_1", direct).contains("@db.prisma.io:5432/"));
    }
    assert!(p.url("db_1", "query").contains("@pooled.db.prisma.io"));
    assert_eq!(p.url("db_9", "ddl"), "-32002");
    let r = p.call("schema.rules", json!({"resource_id": "db_1"}));
    assert_eq!(r["exclude_tables"], json!(["_prisma_migrations"]));
    // Only connections of ours that are old go.
    let made = changes(&calls);
    assert_eq!(
        made[..2],
        [
            "DELETE /v1/connections/con_old",
            "POST /v1/databases/db_1/connections"
        ]
    );
    assert!(
        !made
            .iter()
            .any(|c| c.contains("con_app") || c.contains("con_new"))
    );
    assert_eq!(p.branch("db_1")["resource_id"], "db_2");
    assert_eq!(p.delete("db_2"), "ok");
    assert_eq!(p.delete("db_1"), "-32602");
    assert!(!changes(&calls).contains(&"DELETE /v1/databases/db_1".to_owned()));
}

// ---------------------------------------------------------------------------- PlanetScale

fn planetscale(call: &str, body: &Value, seen: usize) -> (u16, Value) {
    let branch = |name: &str, ready: bool, production: bool| json!({"id": "b", "name": name, "state": "ready", "ready": ready, "production": production, "replicas": 2, "parent_branch": if production { Value::Null } else { json!("main") }, "kind": "postgresql", "region": {"slug": "eu-west"}});
    let role = |user: &str, password: Value| json!({"id": "r1", "name": "x", "access_host_url": "eu.pg.psdb.cloud", "database_name": "postgres", "username": user, "password": password, "ready": true});
    let at = "/v1/organizations/acme/databases/shop/branches";
    let Some(path) = call.split_once(' ') else {
        return unknown(call);
    };
    match (path.0, path.1.strip_prefix(at).unwrap_or(path.1)) {
        ("GET", "/v1/organizations?page=1&per_page=1")
        | ("GET", "/v1/organizations?page=1&per_page=100") => {
            ok(json!({"data": [{"name": "acme"}], "next_page": null}))
        }
        ("GET", "/v1/organizations/acme/databases?page=1&per_page=100") => ok(
            json!({"data": [{"name": "shop", "kind": "postgresql", "default_branch": "main"}], "next_page": 2}),
        ),
        ("GET", "/v1/organizations/acme/databases?page=2&per_page=100") => {
            ok(json!({"data": [{"name": "old", "kind": "mysql"}], "next_page": null}))
        }
        ("GET", "/v1/organizations/acme/databases/shop") => {
            ok(json!({"name": "shop", "default_branch": "main"}))
        }
        ("GET", "?page=1&per_page=100") => ok(
            json!({"data": [branch("main", true, true), branch("dev", true, false)], "next_page": null}),
        ),
        ("GET", "/main") => ok(branch("main", true, true)),
        ("GET", "/dev") => ok(branch("dev", true, false)),
        ("GET", "/tw-test-1") => ok(branch("tw-test-1", seen > 1, false)),
        ("GET", "/main/roles/default") => ok(role("postgres.abc", Value::Null)),
        ("POST", "/main/roles") => {
            assert_eq!(body["inherited_roles"], json!(["pg_read_all_data"]));
            assert_eq!(body["ttl"], 3600);
            (201, role("pscale_api_1.abc", json!("t0k")))
        }
        ("POST", "/tw-test-1/roles/reset-default") => ok(role("postgres.new", json!("fresh"))),
        ("POST", "") => {
            assert_eq!(*body, json!({"name": "tw-test-1", "parent_branch": "main"}));
            (201, branch("tw-test-1", false, false))
        }
        ("POST", "/main/backups") => (
            201,
            json!({"id": "bk1", "name": body["name"], "state": "pending"}),
        ),
        ("GET", "/main/backups/bk1") => ok(json!({"id": "bk1", "state": "success"})),
        ("DELETE", "/tw-test-1") => (204, Value::Null),
        _ => unknown(call),
    }
}

#[test]
fn planetscale_plugin() {
    let (url, calls) = api(("authorization", "id:k3y"), planetscale);
    let mut p = plugin!("planetscale", "PLANETSCALE_API_URL", &url, {"token": "id:k3y"});
    valid(&mut p);
    p.credentials = json!({"token": "k3y", "token_id": "id"});
    valid(&mut p);
    assert_eq!(p.resources(), ["acme/shop/main", "acme/shop/dev*"]);
    // What a deployment creates has to belong to a role that stays, and only the user knows
    // that one's password.
    let owner =
        "postgresql://postgres.abc:[DB_PASS]@eu.pg.psdb.cloud:5432/postgres?sslmode=require";
    assert_eq!(p.url("acme/shop/main", "ddl"), owner);
    assert_eq!(p.url("acme/shop", "ddl"), owner);
    assert!(
        p.url("acme/shop/main", "dump")
            .contains("//pscale_api_1.abc:t0k@")
    );
    assert!(
        p.url("acme/shop/main", "bulk_read")
            .contains("//pscale_api_1.abc%7Creplica:t0k@")
    );
    assert_eq!(p.url("acme", "ddl"), "-32602");
    assert_eq!(p.backup("acme/shop/main")["status"], "success");
    assert_eq!(p.branch("acme/shop")["resource_id"], "acme/shop/tw-test-1");
    assert!(
        p.url("acme/shop/tw-test-1", "ddl")
            .contains("//postgres.new:fresh@")
    );
    assert_eq!(p.delete("acme/shop/tw-test-1"), "ok");
    for other in ["acme/shop", "acme/shop/main", "acme/shop/dev"] {
        assert_eq!(p.delete(other), "-32602");
    }
    let made = changes(&calls);
    assert_eq!(made.iter().filter(|c| c.starts_with("DELETE")).count(), 1);
    // Never the password of a branch that is not ours.
    assert!(
        !made
            .iter()
            .any(|c| c.ends_with("/main/roles/reset-default"))
    );
}

// ---------------------------------------------------------------------------- Railway

fn railway(call: &str, body: &Value, seen: usize) -> (u16, Value) {
    assert_eq!(call, "POST /graphql/v2");
    let q = body["query"].as_str().unwrap();
    let v = &body["variables"];
    let nodes = |all: Value| json!({"edges": all.as_array().unwrap().iter().map(|n| json!({"node": n})).collect::<Vec<_>>()});
    let environment = json!({
        "id": "e1", "name": "production",
        "serviceInstances": nodes(json!([
            {"serviceId": "s1", "serviceName": "Postgres", "source": {"image": "ghcr.io/railwayapp-templates/postgres-ssl:17"}},
            {"serviceId": "s2", "serviceName": "web", "source": {"image": null}},
            {"serviceId": "s3", "serviceName": "cron", "source": null}])),
        "volumeInstances": nodes(json!([
            {"id": "v2", "serviceId": "s2", "state": "READY"}, {"id": "v1", "serviceId": "s1", "state": "READY"}])),
    });
    let project =
        json!({"id": "p1", "name": "shop", "environments": nodes(json!([environment.clone()]))});
    let has = |word: &str| q.contains(word);
    ok(if has("volumeInstanceBackupCreate") {
        assert_eq!(v["volume"], "v1");
        json!({"data": {"volumeInstanceBackupCreate": {"workflowId": "w1"}}})
    } else if has("workflowStatus") {
        let done = seen > 5;
        json!({"data": {"workflowStatus": {"status": if done { "Complete" } else { "Running" }, "error": null}}})
    } else if has("variables(") {
        match v["service"].as_str() {
            Some("s1") => {
                json!({"data": {"variables": {"DATABASE_PUBLIC_URL": "postgresql://postgres:pw@x.proxy.rlwy.net:1234/railway", "DATABASE_URL": "postgresql://postgres:pw@postgres.railway.internal:5432/railway"}}})
            }
            Some("s2") => {
                json!({"data": {"variables": {"DATABASE_URL": "postgresql://postgres:pw@postgres.railway.internal:5432/railway"}}})
            }
            _ => json!({"data": null, "errors": [{"message": "Service not found"}]}),
        }
    } else if has("projectToken") {
        json!({"data": {"projectToken": {"projectId": "p1", "environmentId": "e1"}}})
    } else if has("environment(") {
        json!({"data": {"environment": environment}})
    } else if has("project(") {
        json!({"data": {"project": project}})
    } else if has("projects") {
        json!({"data": {"projects": nodes(json!([project]))}})
    } else {
        panic!("{q}")
    })
}

#[test]
fn railway_plugin() {
    let (base, _) = api(BEARER, railway);
    let url = format!("{base}/graphql/v2");
    let mut p = plugin!("railway", "RAILWAY_API_URL", &url, {"api_token": "k3y"});
    assert_eq!(p.call("auth.validate", json!({}))["valid"], true);
    assert_eq!(p.resources(), ["p1/e1/s1"]);
    let public = "postgresql://postgres:pw@x.proxy.rlwy.net:1234/railway";
    assert_eq!(p.url("p1/e1/s1", "ddl"), public);
    // Nothing outside Railway reaches its private network.
    assert_eq!(p.url("p1/e1/s2", "ddl"), "-32603");
    assert_eq!(p.url("p1/e1/s9", "ddl"), "-32002");
    assert_eq!(p.url("p1", "ddl"), "-32602");
    assert_eq!(p.backup("p1/e1/s1")["status"], "completed");
    assert_eq!(p.backup("p1/e1/s3")["error"]["code"], -32002);
    p.credentials = json!({});
    assert_eq!(p.call("auth.validate", json!({}))["error"]["code"], -32001);

    // A project's own token goes in a header of its own.
    let (base, _) = api(("project-access-token", "k3y"), railway);
    let url = format!("{base}/graphql/v2");
    let mut p = plugin!("railway", "RAILWAY_API_URL", &url, {"token": "k3y"});
    assert_eq!(p.call("auth.validate", json!({}))["valid"], true);
    assert_eq!(p.resources(), ["p1/e1/s1"]);
    assert_eq!(p.url("p1/e1/s1", "dump"), public);
}

// ---------------------------------------------------------------------------- Render

fn render(call: &str, _: &Value, seen: usize) -> (u16, Value) {
    let postgres = |id: &str, replicas: Value| json!({"id": id, "name": id, "region": "frankfurt", "version": "17", "status": "available", "suspended": "not_suspended", "role": "primary", "readReplicas": replicas});
    match call {
        "GET /postgres?limit=1" => ok(json!([])),
        "GET /postgres?limit=100" => {
            ok(json!([{"cursor": "c1", "postgres": postgres("dpg-1", json!([]))}]))
        }
        "GET /postgres?limit=100&cursor=c1" => ok(json!([])),
        "GET /postgres/dpg-1" => ok(postgres("dpg-1", json!([{"id": "dpg-r", "name": "r"}]))),
        "GET /postgres/dpg-2" => ok(postgres("dpg-2", json!([]))),
        "GET /postgres/dpg-1/connection-info"
        | "GET /postgres/dpg-2/connection-info"
        | "GET /postgres/dpg-r/connection-info" => {
            let id = call.split('/').nth(2).unwrap();
            ok(
                json!({"password": "pw", "internalConnectionString": format!("postgresql://u:pw@{id}/d"), "externalConnectionString": format!("postgresql://u:pw@{id}.frankfurt-postgres.render.com/d"), "psqlCommand": ""}),
            )
        }
        "GET /postgres/dpg-1/export" => {
            let old = json!({"id": "old", "createdAt": "2026-01-01T00:00:00Z", "url": "https://x"});
            ok(match seen {
                1 => json!([old]),
                2 => json!([{"id": "new", "createdAt": "2026-12-23T00:00:00Z"}, old]),
                _ => {
                    json!([{"id": "new", "createdAt": "2026-12-23T00:00:00Z", "url": "https://y"}, old])
                }
            })
        }
        "POST /postgres/dpg-1/export" => (202, Value::Null),
        _ => unknown(call),
    }
}

#[test]
fn render_plugin() {
    let (url, calls) = api(BEARER, render);
    let mut p = plugin!("render", "RENDER_API_URL", &url, {"token": "k3y"});
    valid(&mut p);
    assert_eq!(p.resources(), ["dpg-1"]);
    let external = "postgresql://u:pw@dpg-1.frankfurt-postgres.render.com/d?sslmode=require";
    assert_eq!(p.url("dpg-1", "ddl"), external);
    assert!(p.url("dpg-1/x", "ddl").contains(".com/x?"));
    assert!(p.url("dpg-1", "bulk_read").contains("@dpg-r.frankfurt"));
    assert!(p.url("dpg-2", "bulk_read").contains("@dpg-2.frankfurt"));
    let b = p.backup("dpg-1");
    assert_eq!(b, json!({"backup_id": "new", "status": "completed"}));
    assert_eq!(changes(&calls), ["POST /postgres/dpg-1/export"]);
}

// ---------------------------------------------------------------------------- DigitalOcean

fn digitalocean(call: &str, body: &Value, seen: usize) -> (u16, Value) {
    let c = |host: &str| json!({"uri": format!("postgresql://doadmin:pw@{host}:25060/defaultdb?sslmode=require"), "host": host, "port": 25060, "user": "doadmin", "password": "pw", "database": "defaultdb", "ssl": true});
    let cluster = |id: &str, name: &str, engine: &str, status: &str| json!({"id": id, "name": name, "engine": engine, "version": "17", "status": status, "region": "fra1", "num_nodes": 2, "size": "db-s-2vcpu-4gb", "storage_size_mib": 61440, "private_network_uuid": "net", "connection": c(id)});
    match call {
        "GET /v2/databases?page=1&per_page=1" => ok(json!({"databases": []})),
        "GET /v2/databases?page=1&per_page=200" => ok(
            json!({"databases": [cluster("d1", "shop", "pg", "online"), cluster("d2", "cache", "valkey", "online")], "links": {"pages": {"next": "https://x?page=2"}}}),
        ),
        "GET /v2/databases?page=2&per_page=200" => {
            ok(json!({"databases": [cluster("d3", "blog", "pg", "online")], "links": {}}))
        }
        "GET /v2/databases/d1" => ok(json!({"database": cluster("d1", "shop", "pg", "online")})),
        "GET /v2/databases/d3" => ok(json!({"database": cluster("d3", "blog", "pg", "online")})),
        "GET /v2/databases/new" => {
            let status = if seen == 1 { "creating" } else { "online" };
            ok(json!({"database": cluster("new", "tw-test-1", "pg", status)}))
        }
        "GET /v2/databases/d1/replicas" => ok(
            json!({"replicas": [{"id": "r0", "status": "creating", "connection": c("r0")}, {"id": "r1", "status": "online", "connection": c("r1")}]}),
        ),
        "GET /v2/databases/d3/replicas" => ok(json!({"replicas": []})),
        "GET /v2/databases/d1/firewall" => ok(
            json!({"rules": [{"uuid": "u", "cluster_uuid": "d1", "type": "ip_addr", "value": "1.2.3.4"}]}),
        ),
        "POST /v2/databases" => {
            assert_eq!(
                *body,
                json!({"name": "tw-test-1", "engine": "pg", "version": "17", "region": "fra1", "size": "db-s-2vcpu-4gb", "num_nodes": 1, "storage_size_mib": 61440, "private_network_uuid": "net",
                    "rules": [{"type": "ip_addr", "value": "1.2.3.4"}], "backup_restore": {"database_name": "shop"}})
            );
            (
                201,
                json!({"database": cluster("new", "tw-test-1", "pg", "creating")}),
            )
        }
        "DELETE /v2/databases/new" => (204, Value::Null),
        _ => unknown(call),
    }
}

#[test]
fn digitalocean_plugin() {
    let (url, calls) = api(BEARER, digitalocean);
    let mut p = plugin!("digitalocean", "DIGITALOCEAN_API_URL", &url, {"token": "k3y"});
    valid(&mut p);
    assert_eq!(p.resources(), ["d1", "d3"]);
    let primary = "postgresql://doadmin:pw@d1:25060/defaultdb?sslmode=require";
    assert_eq!(p.url("d1", "ddl"), primary);
    assert!(p.url("d1/shop", "ddl").contains("@d1:25060/shop?"));
    assert!(p.url("d1/shop", "bulk_read").contains("@r1:25060/shop?"));
    assert!(p.url("d3", "bulk_read").contains("@d3:25060/"));
    let r = p.call("schema.rules", json!({"resource_id": "d1"}));
    assert_eq!(r["exclude_schemas"], json!(["_dodb"]));
    assert_eq!(p.branch("d1/shop")["resource_id"], "new/shop");
    assert_eq!(p.delete("new/shop"), "ok");
    assert_eq!(p.delete("d1"), "-32602");
    assert_eq!(
        changes(&calls),
        ["POST /v2/databases", "DELETE /v2/databases/new"]
    );
}

// ---------------------------------------------------------------------------- Aiven

fn aiven(call: &str, body: &Value, seen: usize) -> (u16, Value) {
    let uri = |port: u16, db: &str| {
        format!("postgres://avnadmin:pw@h.aivencloud.com:{port}/{db}?sslmode=require")
    };
    let service = |name: &str, kind: &str, state: &str| {
        json!({"service_name": name, "service_type": kind, "state": state, "cloud_name": "aws-eu-west-1", "plan": "business-4", "project_vpc_id": null, "service_uri": uri(1, "defaultdb"),
        "user_config": {"pg_version": "17", "ip_filter": ["1.2.3.4/32"], "backup_hour": 3}, "metadata": {"pg_version": "17.2"},
        "connection_info": {"pg_replica_uri": uri(2, "defaultdb")},
        "connection_pools": [{"pool_name": "p", "database": "shop", "pool_mode": "transaction", "connection_uri": uri(3, "p")}]})
    };
    match call {
        "GET /project" => ok(json!({"projects": [{"project_name": "acme"}]})),
        "GET /project/acme/service" => ok(
            json!({"services": [service("pg1", "pg", "RUNNING"), service("k", "kafka", "RUNNING")]}),
        ),
        "GET /project/acme/service/pg1?include_secrets=true" | "GET /project/acme/service/pg1" => {
            ok(json!({"service": service("pg1", "pg", "RUNNING")}))
        }
        "GET /project/acme/service/k" => ok(json!({"service": service("k", "kafka", "RUNNING")})),
        "GET /project/acme/service/tw-test-1" => {
            let state = if seen == 1 { "REBUILDING" } else { "RUNNING" };
            ok(json!({"service": service("tw-test-1", "pg", state)}))
        }
        "POST /project/acme/service" => {
            assert_eq!(
                *body,
                json!({"service_name": "tw-test-1", "service_type": "pg", "plan": "business-4", "cloud": "aws-eu-west-1", "project_vpc_id": null, "termination_protection": false,
                    "user_config": {"service_to_fork_from": "pg1", "pg_version": "17", "ip_filter": ["1.2.3.4/32"]}})
            );
            ok(json!({"service": service("tw-test-1", "pg", "REBUILDING")}))
        }
        "DELETE /project/acme/service/tw-test-1" => ok(json!({"message": "deleted"})),
        _ => unknown(call),
    }
}

#[test]
fn aiven_plugin() {
    let (url, calls) = api(("authorization", "aivenv1 k3y"), aiven);
    let mut p = plugin!("aiven", "AIVEN_API_URL", &url, {"token": "k3y"});
    valid(&mut p);
    assert_eq!(p.resources(), ["acme/pg1"]);
    assert!(p.url("acme/pg1", "ddl").contains(":1/defaultdb?"));
    assert!(p.url("acme/pg1/shop", "dump").contains(":1/shop?"));
    assert!(p.url("acme/pg1/shop", "bulk_read").contains(":2/shop?"));
    // The pool is one database's.
    assert!(p.url("acme/pg1/shop", "query").contains(":3/p?"));
    assert!(p.url("acme/pg1", "query").contains(":1/defaultdb?"));
    let r = p.call("schema.rules", json!({"resource_id": "acme/pg1"}));
    assert_eq!(r["exclude_schemas"], json!(["_aiven"]));
    assert_eq!(
        p.branch("acme/pg1/shop")["resource_id"],
        "acme/tw-test-1/shop"
    );
    assert_eq!(p.delete("acme/tw-test-1/shop"), "ok");
    assert_eq!(p.delete("acme/pg1"), "-32602");
    assert_eq!(p.delete("acme"), "-32602");
    assert_eq!(
        changes(&calls),
        [
            "POST /project/acme/service",
            "DELETE /project/acme/service/tw-test-1"
        ]
    );
}
