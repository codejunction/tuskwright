//! Aiven for PostgreSQL (https://api.aiven.io/doc) for Tuskwright. A resource is
//! `<project>/<service>[/<database>]`. A branch is a service of its own, forked from the latest
//! backup and paid for while it is there.

use serde_json::{Value, json};
use tuskwright_providers::*;

struct Aiven(Api);

fn place(resource: &str) -> Reply<(String, &str, Option<&str>)> {
    let mut parts = resource.splitn(3, '/').filter(|p| !p.is_empty());
    match (parts.next(), parts.next(), parts.next()) {
        (Some(p), Some(s), d) => Ok((format!("/project/{}/service", encode(p)), s, d)),
        _ => Err(invalid("name it <project>/<service>")),
    }
}

impl Aiven {
    fn call(&self, c: &Credentials, method: &str, path: &str, body: Option<Value>) -> Reply<Value> {
        let auth = format!("aivenv1 {}", given(c, "token"));
        self.0.call(("Authorization", &auth), method, path, body)
    }

    fn service(&self, c: &Credentials, path: &str) -> Reply<Value> {
        let s = self.call(c, "GET", path, None)?["service"].take();
        match s["service_type"].as_str() {
            Some("pg") => Ok(s),
            _ => Err(invalid("the service is not PostgreSQL")),
        }
    }
}

impl Provider for Aiven {
    fn manifest(&self) -> Manifest {
        use capability::*;
        manifest(
            "aiven",
            "Aiven",
            &[AUTH, INSTANCES, CONNECTION, RULES, BRANCHES],
            vec![token("API token", "AIVEN_TOKEN")],
        )
    }

    fn validate(&self, c: &Credentials) -> Reply<Account> {
        self.call(c, "GET", "/project", None)?;
        Ok(Account {
            valid: true,
            ..Default::default()
        })
    }

    fn instances(&self, c: &Credentials) -> Reply<Vec<Instance>> {
        let mut found = Vec::new();
        for p in list(&self.call(c, "GET", "/project", None)?["projects"]) {
            let project = text(&p["project_name"]);
            let path = format!("/project/{}/service", encode(&project));
            let all = list(&self.call(c, "GET", &path, None)?["services"]);
            let pg = all.iter().filter(|s| s["service_type"] == "pg");
            found.extend(pg.map(|s| Instance {
                resource_id: format!("{project}/{}", text(&s["service_name"])),
                name: format!("{} ({project})", text(&s["service_name"])),
                region: some(&s["cloud_name"]),
                pg_version: some(&s["user_config"]["pg_version"]),
                status: some(&s["state"]),
                ..Default::default()
            }));
        }
        Ok(found)
    }

    fn connection(&self, c: &Credentials, resource: &str, purpose: Purpose) -> Reply<Connection> {
        let (all, name, database) = place(resource)?;
        // Aiven leaves passwords out of its replies unless asked for them.
        let path = format!("{all}/{}?include_secrets=true", encode(name));
        let s = self.service(c, &path)?;
        let primary = some(&s["service_uri"]);
        let primary = primary.ok_or_else(|| internal("Aiven gave no connection"))?;
        if purpose == Purpose::Query {
            let wanted = database.unwrap_or("defaultdb");
            let pools = list(&s["connection_pools"]);
            let pool = pools.iter().find(|p| p["database"] == wanted);
            // The pool stands for its database, and has a name of its own.
            if let Some(to) = pool.and_then(|p| some(&p["connection_uri"])) {
                return Ok(connection(to));
            }
        }
        let replica = some(&s["connection_info"]["pg_replica_uri"]);
        let to = replica
            .filter(|_| purpose == Purpose::BulkRead)
            .unwrap_or(primary);
        Ok(connection(with_database(&to, database)))
    }

    fn rules(&self, _: &str) -> Reply<SchemaRules> {
        Ok(SchemaRules {
            exclude_schemas: names(&["_aiven"]),
            exclude_roles: names(&["_aiven", "avnadmin", "postgres"]),
            ..Default::default()
        })
    }

    fn create_branch(&self, c: &Credentials, source: &str, name: &str) -> Reply<Branch> {
        let (all, service, database) = place(source)?;
        let of = self.service(c, &format!("{all}/{}", encode(service)))?;
        let mut config = json!({ "service_to_fork_from": service });
        // Without `ip_filter` the fork is open to every address, and it holds the same data.
        for same in ["pg_version", "ip_filter"] {
            if !of["user_config"][same].is_null() {
                config[same] = of["user_config"][same].clone();
            }
        }
        let body = json!({
            "service_name": name, "service_type": "pg", "plan": of["plan"],
            "cloud": of["cloud_name"], "project_vpc_id": of["project_vpc_id"],
            "termination_protection": false, "user_config": config,
        });
        self.call(c, "POST", &all, Some(body))?;
        let path = format!("{all}/{}", encode(name));
        let ready = wait("the fork", || {
            Ok((self.service(c, &path)?["state"] == "RUNNING").then_some(()))
        });
        let project = split(source).0;
        let database = database.map(|d| format!("/{d}")).unwrap_or_default();
        branch(format!("{project}/{name}{database}"), ready, |r| {
            self.delete_branch(c, r)
        })
    }

    fn delete_branch(&self, c: &Credentials, resource: &str) -> Reply<()> {
        let (all, name, _) = place(resource)?;
        made_for_a_test(name)?;
        self.call(c, "DELETE", &format!("{all}/{}", encode(name)), None)
            .map(drop)
    }
}

fn main() -> std::io::Result<()> {
    serve(&Aiven(Api::new(
        "Aiven",
        "AIVEN_API_URL",
        "https://api.aiven.io/v1",
    )))
}
