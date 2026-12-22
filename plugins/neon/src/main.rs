//! Neon (https://neon.com/docs/reference/api) for Tuskwright. A resource is `<project>`,
//! `<project>/<branch>` or `<project>/<branch>/<database>`; what is left out is the project's
//! default branch and the branch's first database. Neon gives out connection URLs with the role's
//! password in them, so no database password is needed.

use serde_json::{Value, json};
use std::time::Duration;
use tuskwright_plugin_sdk::*;

struct Neon {
    agent: ureq::Agent,
    /// `NEON_API_URL`: for tests.
    base: String,
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}

/// An id or name for a path or query.
fn encode(s: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.~".contains(&b);
    s.bytes()
        .map(|b| {
            if plain(b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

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
        let key = c.get("api_key").and_then(Value::as_str).unwrap_or_default();
        let url = format!("{}{path}", self.base);
        let auth = format!("Bearer {key}");
        let sent = match (method, body) {
            ("POST", b) => self
                .agent
                .post(&url)
                .header("Authorization", &auth)
                .send_json(b.unwrap_or(json!({}))),
            ("DELETE", _) => self
                .agent
                .delete(&url)
                .header("Authorization", &auth)
                .call(),
            _ => self.agent.get(&url).header("Authorization", &auth).call(),
        };
        let failed = |e: ureq::Error| Error::new(Error::INTERNAL, format!("the Neon API: {e}"));
        let mut r = sent.map_err(failed)?;
        let status = r.status().as_u16();
        let wait = r
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
        let body: Value = r.body_mut().read_json().unwrap_or_default();
        let why = body["message"].as_str().unwrap_or("no reason given");
        match status {
            200..=299 => Ok(body),
            401 => Err(Error::new(
                Error::AUTH_REQUIRED,
                "Neon does not know this API key",
            )),
            404 => Err(Error::new(Error::NOT_FOUND, why)),
            // 423: another change to the project is under way. Neon calls these safe to repeat.
            423 | 429 | 503 => Err(Error::rate_limited(wait.map_or(2000, |s| s * 1000))),
            _ => Err(Error::new(
                Error::INTERNAL,
                format!("the Neon API: {status}, {why}"),
            )),
        }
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
        let project =
            project.ok_or_else(|| Error::new(Error::INVALID_PARAMS, "no project named"))?;
        let branch = match parts.next() {
            Some(b) => b,
            None => {
                let all = self.branches(c, &project)?;
                let main = all
                    .iter()
                    .find(|b| b["default"] == true)
                    .and_then(|b| text(&b["id"]));
                main.ok_or_else(|| {
                    Error::new(Error::NOT_FOUND, format!("{project} has no default branch"))
                })?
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
        let field = |key: &str, label: &str, kind: &str, required, var: &str| AuthField {
            key: key.into(),
            label: label.into(),
            kind: kind.into(),
            required,
            env_var: Some(var.into()),
        };
        Manifest {
            name: "neon".into(),
            display_name: "Neon".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: [AUTH, INSTANCES, CONNECTION, RULES, BRANCHES]
                .map(str::to_owned)
                .to_vec(),
            auth_schema: vec![
                field("api_key", "API key", "secret", true, "NEON_API_KEY"),
                field("org_id", "organization ID", "string", false, "NEON_ORG_ID"),
            ],
        }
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
            let id = text(&p["id"]).unwrap_or_default();
            let branches = self.branches(c, &id)?;
            let named = |b: &Value| format!("{id}/{}", b["id"].as_str().unwrap_or_default());
            for b in branches {
                let main = b["default"] == true;
                let name = |v: &Value| v["name"].as_str().unwrap_or_default().to_owned();
                found.push(Instance {
                    resource_id: named(&b),
                    name: format!("{} ({})", name(&p), name(&b)),
                    region: text(&p["region_id"]),
                    pg_version: p["pg_version"].as_u64().map(|v| v.to_string()),
                    status: text(&b["current_state"]),
                    is_branch: !main,
                    parent_resource_id: text(&b["parent_id"]).map(|x| format!("{id}/{x}")),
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
        let database = database
            .ok_or_else(|| Error::new(Error::NOT_FOUND, format!("no database at {resource}")))?;
        let part = |k: &str| encode(database[k].as_str().unwrap_or_default());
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
        let postgres_url = text(&r["uri"]);
        Ok(Connection {
            postgres_url: postgres_url
                .ok_or_else(|| Error::new(Error::INTERNAL, "Neon gave no connection URI"))?,
            requires_db_password: false,
            ttl_seconds: None,
            supports_replication_role: false,
            recommended_max_workers: None,
        })
    }

    fn rules(&self, _: &str) -> Result<SchemaRules, Error> {
        let names = |n: &[&str]| n.iter().map(|s| (*s).to_owned()).collect();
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
        let id = text(&made["branch"]["id"]);
        let id = id.ok_or_else(|| Error::new(Error::INTERNAL, "Neon named no branch"))?;
        let mut resource_id = format!("{}/{id}", at.project);
        if let Some(d) = at.database {
            resource_id = format!("{resource_id}/{d}");
        }
        let mut state = text(&made["branch"]["current_state"]).unwrap_or_default();
        for _ in 0..120 {
            if state == "ready" {
                return Ok(Branch {
                    resource_id,
                    status: state,
                    expires_in_seconds: None,
                });
            }
            std::thread::sleep(Duration::from_secs(1));
            // One bad reply is no reason to give up on a branch that exists.
            if let Ok(b) = self.call(c, "GET", &format!("{project}/branches/{id}"), None) {
                state = text(&b["branch"]["current_state"]).unwrap_or_default();
            }
        }
        let gone = self.delete_branch(c, &resource_id);
        let left = if gone.is_err() {
            format!("; {id} is left to delete")
        } else {
            String::new()
        };
        Err(Error::new(
            Error::INTERNAL,
            format!("the branch did not get ready ({state}){left}"),
        ))
    }

    fn delete_branch(&self, c: &Credentials, resource: &str) -> Result<(), Error> {
        let mut parts = resource.split('/');
        let (Some(project), Some(id)) = (parts.next(), parts.next()) else {
            return Err(Error::new(
                Error::INVALID_PARAMS,
                format!("{resource} is not a branch"),
            ));
        };
        let path = format!("/projects/{}/branches/{}", encode(project), encode(id));
        let b = self.call(c, "GET", &path, None)?;
        if b["branch"]["default"] != false || b["branch"]["protected"] == true {
            return Err(Error::new(
                Error::INVALID_PARAMS,
                format!("{id} is the default or a protected branch: not deleted"),
            ));
        }
        self.call(c, "DELETE", &path, None).map(drop)
    }
}

fn main() -> std::io::Result<()> {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent(concat!(
            "tuskwright-plugin-neon/",
            env!("CARGO_PKG_VERSION")
        ))
        .build();
    serve(&Neon {
        agent: config.into(),
        base: std::env::var("NEON_API_URL").unwrap_or("https://console.neon.tech/api/v2".into()),
    })
}
