//! Prisma Postgres (https://api.prisma.io) for Tuskwright. A resource is a database's id. Prisma
//! shows a password only when it makes a connection, so each use makes one, named
//! `tuskwright-<time>`, and removes those of ours that are more than a day old.

use serde_json::{Value, json};
use tuskwright_providers::*;

const MADE: &str = "tuskwright-";
const DAY: u64 = 24 * 60 * 60;

struct Prisma(Api);

impl Prisma {
    fn call(&self, c: &Credentials, method: &str, path: &str, body: Option<Value>) -> Reply<Value> {
        let auth = format!("Bearer {}", given(c, "token"));
        self.0.call(("Authorization", &auth), method, path, body)
    }

    fn all(&self, c: &Credentials, path: &str) -> Reply<Vec<Value>> {
        let mut found = Vec::new();
        let mut query = String::new();
        loop {
            let page = self.call(c, "GET", &format!("{path}{query}"), None)?;
            found.extend(list(&page["data"]));
            match some(&page["pagination"]["nextCursor"]) {
                Some(next) if page["pagination"]["hasMore"] == true => {
                    query = format!("?cursor={}", encode(&next));
                }
                _ => return Ok(found),
            }
        }
    }

    fn database(&self, c: &Credentials, id: &str) -> Reply<Value> {
        let path = format!("/v1/databases/{}", encode(id));
        Ok(self.call(c, "GET", &path, None)?["data"].take())
    }
}

impl Provider for Prisma {
    fn manifest(&self) -> Manifest {
        use capability::*;
        manifest(
            "prisma",
            "Prisma Postgres",
            &[AUTH, INSTANCES, CONNECTION, RULES, BRANCHES],
            vec![token("service token", "PRISMA_TOKEN")],
        )
    }

    fn validate(&self, c: &Credentials) -> Reply<Account> {
        self.call(c, "GET", "/v1/databases?limit=1", None)?;
        Ok(Account {
            valid: true,
            ..Default::default()
        })
    }

    fn instances(&self, c: &Credentials) -> Reply<Vec<Instance>> {
        let all = self.all(c, "/v1/databases")?;
        let of = |d: &Value| Instance {
            resource_id: text(&d["id"]),
            name: format!("{} ({})", text(&d["project"]["name"]), text(&d["name"])),
            region: some(&d["region"]["id"]),
            status: some(&d["status"]),
            ..Default::default()
        };
        Ok(all.iter().map(of).collect())
    }

    fn connection(&self, c: &Credentials, resource: &str, purpose: Purpose) -> Reply<Connection> {
        let path = format!("/v1/databases/{}/connections", encode(resource));
        for old in self.all(c, &path)? {
            let name = text(&old["name"]);
            let made = name.strip_prefix(MADE).and_then(|t| t.parse::<u64>().ok());
            if made.is_some_and(|t| t + DAY < now()) {
                let path = format!("/v1/connections/{}", encode(&text(&old["id"])));
                // Left for the next time.
                let _ = self.call(c, "DELETE", &path, None);
            }
        }
        let body = json!({ "name": format!("{MADE}{}", now()) });
        let made = self.call(c, "POST", &path, Some(body))?;
        let to = &made["data"]["endpoints"];
        // The pooler works by transaction.
        let pooled = some(&to["pooled"]["connectionString"]).filter(|_| purpose == Purpose::Query);
        let direct = pooled.or_else(|| some(&to["direct"]["connectionString"]));
        let direct = direct.ok_or_else(|| internal("Prisma gave no direct connection"))?;
        Ok(Connection {
            ttl_seconds: Some(DAY),
            ..connection(direct)
        })
    }

    fn rules(&self, _: &str) -> Reply<SchemaRules> {
        Ok(SchemaRules {
            // Where `prisma migrate` keeps its history.
            exclude_tables: names(&["_prisma_migrations"]),
            // Every credential is the one user Prisma makes for a database, named at random.
            ignore_owners: true,
            ..Default::default()
        })
    }

    fn create_branch(&self, c: &Credentials, source: &str, name: &str) -> Reply<Branch> {
        let of = self.database(c, source)?;
        let project = encode(&text(&of["project"]["id"]));
        let body = json!({
            "name": name, "region": "inherit", "isDefault": false,
            "source": { "type": "database", "databaseId": source },
        });
        let path = format!("/v1/projects/{project}/databases");
        let made = self.call(c, "POST", &path, Some(body))?;
        let id = some(&made["data"]["id"]).ok_or_else(|| internal("Prisma named no database"))?;
        let ready = wait("the copy", || {
            match self.database(c, &id)?["status"].as_str() {
                Some("ready") => Ok(Some(())),
                Some("failure") => Err(invalid("the copy failed")),
                _ => Ok(None),
            }
        });
        branch(id, ready, |id| self.delete_branch(c, id))
    }

    fn delete_branch(&self, c: &Credentials, resource: &str) -> Reply<()> {
        made_for_a_test(&text(&self.database(c, resource)?["name"]))?;
        let path = format!("/v1/databases/{}", encode(resource));
        self.call(c, "DELETE", &path, None).map(drop)
    }
}

fn main() -> std::io::Result<()> {
    serve(&Prisma(Api::new(
        "Prisma",
        "PRISMA_API_URL",
        "https://api.prisma.io",
    )))
}
