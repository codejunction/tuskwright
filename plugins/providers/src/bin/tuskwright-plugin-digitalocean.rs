//! DigitalOcean Managed PostgreSQL (https://docs.digitalocean.com/reference/api) for Tuskwright. A
//! resource is `<cluster id>[/<database>]`. A branch is a cluster of its own, forked from the
//! latest backup and paid for while it is there.

use serde_json::{Value, json};
use tuskwright_providers::*;

struct DigitalOcean(Api);

impl DigitalOcean {
    fn call(&self, c: &Credentials, method: &str, path: &str, body: Option<Value>) -> Reply<Value> {
        let auth = format!("Bearer {}", given(c, "token"));
        self.0.call(("Authorization", &auth), method, path, body)
    }

    fn cluster(&self, c: &Credentials, id: &str) -> Reply<Value> {
        let path = format!("/v2/databases/{}", encode(id));
        let d = self.call(c, "GET", &path, None)?["database"].take();
        match d["engine"].as_str() {
            Some("pg") => Ok(d),
            _ => Err(invalid(format!("{id} is not a PostgreSQL cluster"))),
        }
    }
}

impl Provider for DigitalOcean {
    fn manifest(&self) -> Manifest {
        use capability::*;
        manifest(
            "digitalocean",
            "DigitalOcean",
            &[AUTH, INSTANCES, CONNECTION, RULES, BRANCHES],
            vec![token("API token", "DIGITALOCEAN_TOKEN")],
        )
    }

    fn validate(&self, c: &Credentials) -> Reply<Account> {
        self.call(c, "GET", "/v2/databases?page=1&per_page=1", None)?;
        Ok(Account {
            valid: true,
            ..Default::default()
        })
    }

    fn instances(&self, c: &Credentials) -> Reply<Vec<Instance>> {
        let mut found = Vec::new();
        for page in 1.. {
            let path = format!("/v2/databases?page={page}&per_page=200");
            let p = self.call(c, "GET", &path, None)?;
            let all = list(&p["databases"]);
            let pg = all.iter().filter(|d| d["engine"] == "pg");
            found.extend(pg.map(|d| Instance {
                resource_id: text(&d["id"]),
                name: text(&d["name"]),
                region: some(&d["region"]),
                pg_version: some(&d["version"]),
                status: some(&d["status"]),
                ..Default::default()
            }));
            if all.is_empty() || some(&p["links"]["pages"]["next"]).is_none() {
                break;
            }
        }
        Ok(found)
    }

    fn connection(&self, c: &Credentials, resource: &str, purpose: Purpose) -> Reply<Connection> {
        let (id, database) = split(resource);
        let mut to = some(&self.cluster(c, id)?["connection"]["uri"]);
        if purpose == Purpose::BulkRead {
            let path = format!("/v2/databases/{}/replicas", encode(id));
            let all = list(&self.call(c, "GET", &path, None)?["replicas"]);
            let up = all.iter().find(|r| r["status"] == "online");
            to = up.and_then(|r| some(&r["connection"]["uri"])).or(to);
        }
        let to = to.ok_or_else(|| {
            internal("DigitalOcean gave no connection: the token needs database:view_credentials")
        })?;
        Ok(connection(with_database(&to, database)))
    }

    fn rules(&self, _: &str) -> Reply<SchemaRules> {
        Ok(SchemaRules {
            exclude_schemas: names(&["_dodb"]),
            exclude_roles: names(&["_dodb", "doadmin", "postgres"]),
            ..Default::default()
        })
    }

    fn create_branch(&self, c: &Credentials, source: &str, name: &str) -> Reply<Branch> {
        let (id, database) = split(source);
        let of = self.cluster(c, id)?;
        // Without rules a new cluster is open to every address, and it holds the same data.
        let path = format!("/v2/databases/{}/firewall", encode(id));
        let rules = list(&self.call(c, "GET", &path, None)?["rules"]);
        let rules: Vec<Value> = rules
            .iter()
            .map(|r| json!({ "type": r["type"], "value": r["value"] }))
            .collect();
        let mut body = json!({
            "name": name, "engine": "pg", "num_nodes": 1, "rules": rules,
            "backup_restore": { "database_name": of["name"] },
        });
        for same in [
            "version",
            "region",
            "size",
            "storage_size_mib",
            "private_network_uuid",
        ] {
            if some(&of[same]).is_some() {
                body[same] = of[same].clone();
            }
        }
        let made = self.call(c, "POST", "/v2/databases", Some(body))?;
        let id = some(&made["database"]["id"]);
        let id = id.ok_or_else(|| internal("DigitalOcean named no cluster"))?;
        let ready = wait("the fork", || {
            Ok((self.cluster(c, &id)?["status"] == "online").then_some(()))
        });
        let database = database.map(|d| format!("/{d}")).unwrap_or_default();
        branch(format!("{id}{database}"), ready, |r| {
            self.delete_branch(c, r)
        })
    }

    fn delete_branch(&self, c: &Credentials, resource: &str) -> Reply<()> {
        let (id, _) = split(resource);
        made_for_a_test(&text(&self.cluster(c, id)?["name"]))?;
        let path = format!("/v2/databases/{}", encode(id));
        self.call(c, "DELETE", &path, None).map(drop)
    }
}

fn main() -> std::io::Result<()> {
    serve(&DigitalOcean(Api::new(
        "DigitalOcean",
        "DIGITALOCEAN_API_URL",
        "https://api.digitalocean.com",
    )))
}
