//! Neon (https://neon.com/docs/reference/api) for Tuskwright. A resource is `<project>`,
//! `<project>/<branch>` or `<project>/<branch>/<database>`; what is left out is the project's
//! default branch and the branch's first database. Neon gives out connection URLs with the role's
//! password in them, so no database password is needed.

use serde_json::{Value, json};
use tuskwright_providers::*;

struct Neon(Api);

struct Place {
    project: String,
    branch: String,
    database: Option<String>,
}

impl Neon {
    fn call(
        &self,
        c: &Credentials,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, Error> {
        let auth = format!("Bearer {}", given(c, "api_key"));
        self.0.call(("Authorization", &auth), method, path, body)
    }

    /// Every page of a list; `next` is where its cursor for the following page is.
    fn all(
        &self,
        c: &Credentials,
        path: &str,
        list: &str,
        next: &str,
    ) -> Result<Vec<Value>, Error> {
        let mut found = Vec::new();
        let mut cursor = String::new();
        loop {
            let join = if path.contains('?') { '&' } else { '?' };
            let more = if cursor.is_empty() {
                String::new()
            } else {
                format!("{join}cursor={}", encode(&cursor))
            };
            let mut page = self.call(c, "GET", &format!("{path}{more}"), None)?;
            let items = page[list]
                .as_array_mut()
                .map(std::mem::take)
                .unwrap_or_default();
            let last = page["pagination"][next].as_str().unwrap_or_default();
            if items.is_empty() || last.is_empty() || last == cursor {
                found.extend(items);
                return Ok(found);
            }
            cursor = last.to_owned();
            found.extend(items);
        }
    }

    fn branches(&self, c: &Credentials, project: &str) -> Result<Vec<Value>, Error> {
        self.all(
            c,
            &format!("/projects/{}/branches", encode(project)),
            "branches",
            "next",
        )
    }

    fn place(&self, c: &Credentials, resource: &str) -> Result<Place, Error> {
        let mut parts = resource.splitn(3, '/').map(str::to_owned);
        let project = parts.next().filter(|p| !p.is_empty());
        let project = project.ok_or_else(|| invalid("no project named"))?;
        let branch = match parts.next() {
            Some(b) => b,
            None => {
                let all = self.branches(c, &project)?;
                let main = all
                    .iter()
                    .find(|b| b["default"] == true)
                    .and_then(|b| some(&b["id"]));
                main.ok_or_else(|| not_found(format!("{project} has no default branch")))?
            }
        };
        Ok(Place {
            project,
            branch,
            database: parts.next(),
        })
    }
}

impl Provider for Neon {
    fn manifest(&self) -> Manifest {
        use capability::*;
        manifest(
            "neon",
            "Neon",
            &[AUTH, INSTANCES, CONNECTION, RULES, BRANCHES],
            vec![
                AuthField {
                    key: "api_key".into(),
                    ..token("API key", "NEON_API_KEY")
                },
                optional("org_id", "organization ID", Some("NEON_ORG_ID")),
            ],
        )
    }

    fn validate(&self, c: &Credentials) -> Result<Account, Error> {
        // Listing works with every kind of key; asking who one is does not.
        let org = c.get("org_id").and_then(Value::as_str);
        let query = org
            .map(|o| format!("&org_id={}", encode(o)))
            .unwrap_or_default();
        self.call(c, "GET", &format!("/projects?limit=1{query}"), None)?;
        Ok(Account {
            valid: true,
            account_label: org.map(str::to_owned),
            expires_at: None,
        })
    }

    fn instances(&self, c: &Credentials) -> Result<Vec<Instance>, Error> {
        let org = c.get("org_id").and_then(Value::as_str);
        let query = org
            .map(|o| format!("&org_id={}", encode(o)))
            .unwrap_or_default();
        let mut found = Vec::new();
        for p in self.all(
            c,
            &format!("/projects?limit=400{query}"),
            "projects",
            "cursor",
        )? {
            let id = text(&p["id"]);
            let branches = self.branches(c, &id)?;
            for b in branches {
                let main = b["default"] == true;
                found.push(Instance {
                    resource_id: format!("{id}/{}", text(&b["id"])),
                    name: format!("{} ({})", text(&p["name"]), text(&b["name"])),
                    region: some(&p["region_id"]),
                    pg_version: some(&p["pg_version"]),
                    status: some(&b["current_state"]),
                    is_branch: !main,
                    parent_resource_id: some(&b["parent_id"]).map(|x| format!("{id}/{x}")),
                    metadata: Value::Null,
                });
            }
        }
        Ok(found)
    }

    fn connection(
        &self,
        c: &Credentials,
        resource: &str,
        purpose: Purpose,
    ) -> Result<Connection, Error> {
        let at = self.place(c, resource)?;
        let project = format!("/projects/{}", encode(&at.project));
        let path = format!("{project}/branches/{}/databases", encode(&at.branch));
        let list = self.call(c, "GET", &path, None)?;
        let all = list["databases"].as_array().cloned().unwrap_or_default();
        let database = match &at.database {
            Some(d) => all.iter().find(|x| x["name"] == d.as_str()),
            None => all.first(),
        };
        let database = database.ok_or_else(|| not_found(format!("no database at {resource}")))?;
        let part = |k: &str| encode(&text(&database[k]));
        let mut query = format!(
            "branch_id={}&database_name={}&role_name={}",
            encode(&at.branch),
            part("name"),
            part("owner_name")
        );
        match purpose {
            Purpose::Query => query.push_str("&pooled=true"),
            Purpose::BulkRead => {
                let e = self.call(
                    c,
                    "GET",
                    &format!("{project}/branches/{}/endpoints", encode(&at.branch)),
                    None,
                )?;
                let e = e["endpoints"].as_array().cloned().unwrap_or_default();
                let replica = e.iter().find(|e| e["type"] == "read_only");
                if let Some(id) = replica.and_then(|e| e["id"].as_str()) {
                    query.push_str(&format!("&endpoint_id={}", encode(id)));
                }
            }
            // Neon's pooler works by transaction, which neither of these can do with.
            Purpose::Ddl | Purpose::Dump => {}
        }
        let r = self.call(c, "GET", &format!("{project}/connection_uri?{query}"), None)?;
        let to = some(&r["uri"]).ok_or_else(|| internal("Neon gave no connection URI"))?;
        Ok(connection(to))
    }

    fn rules(&self, _: &str) -> Result<SchemaRules, Error> {
        Ok(SchemaRules {
            exclude_schemas: names(&["neon_auth"]),
            exclude_roles: names(&["neon_superuser", "cloud_admin"]),
            ..Default::default()
        })
    }

    fn create_branch(&self, c: &Credentials, source: &str, name: &str) -> Result<Branch, Error> {
        let at = self.place(c, source)?;
        let project = format!("/projects/{}", encode(&at.project));
        let body = json!({
            "branch": { "parent_id": at.branch, "name": name },
            "endpoints": [{ "type": "read_write" }],
        });
        let made = self.call(c, "POST", &format!("{project}/branches"), Some(body))?;
        let id = some(&made["branch"]["id"]);
        let id = id.ok_or_else(|| internal("Neon named no branch"))?;
        let ready = wait("the branch", || {
            let path = format!("{project}/branches/{}", encode(&id));
            let b = self.call(c, "GET", &path, None)?;
            Ok((b["branch"]["current_state"] == "ready").then_some(()))
        });
        let database = at.database.map(|d| format!("/{d}")).unwrap_or_default();
        branch(format!("{}/{id}{database}", at.project), ready, |r| {
            self.delete_branch(c, r)
        })
    }

    fn delete_branch(&self, c: &Credentials, resource: &str) -> Result<(), Error> {
        let mut parts = resource.split('/');
        let (Some(project), Some(id)) = (parts.next(), parts.next()) else {
            return Err(invalid(format!("{resource} is not a branch")));
        };
        let path = format!("/projects/{}/branches/{}", encode(project), encode(id));
        let b = self.call(c, "GET", &path, None)?;
        if b["branch"]["default"] != false || b["branch"]["protected"] == true {
            return Err(invalid(format!(
                "{id} is the default or a protected branch: not deleted"
            )));
        }
        made_for_a_test(&text(&b["branch"]["name"]))?;
        self.call(c, "DELETE", &path, None).map(drop)
    }
}

fn main() -> std::io::Result<()> {
    serve(&Neon(Api::new(
        "Neon",
        "NEON_API_URL",
        "https://console.neon.tech/api/v2",
    )))
}
