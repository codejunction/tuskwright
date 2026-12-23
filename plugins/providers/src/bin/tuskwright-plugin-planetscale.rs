//! PlanetScale for Postgres (https://planetscale.com/docs/api) for Tuskwright. A resource is
//! `<organization>/<database>[/<branch>]`, without a branch the default one.
//!
//! To read, a role is made that ends after an hour. A deployment is not run as such a role: what it
//! creates would belong to one that goes away. It runs as the branch's `postgres`, whose password
//! PlanetScale does not tell, so Tuskwright needs it.

use serde_json::{Value, json};
use tuskwright_providers::*;

const HOUR: u64 = 60 * 60;

struct PlanetScale(Api);

impl PlanetScale {
    fn call(&self, c: &Credentials, method: &str, path: &str, body: Option<Value>) -> Reply<Value> {
        let (id, token) = (given(c, "token_id"), given(c, "token"));
        let auth = match id {
            // Service tokens are `<id>:<token>`.
            "" if token.contains(':') => token.to_owned(),
            "" => format!("Bearer {token}"),
            id => format!("{id}:{token}"),
        };
        self.0.call(("Authorization", &auth), method, path, body)
    }

    fn get(&self, c: &Credentials, path: &str) -> Reply<Value> {
        self.call(c, "GET", path, None)
    }

    fn all(&self, c: &Credentials, path: &str) -> Reply<Vec<Value>> {
        let mut found = Vec::new();
        let mut page = 1;
        loop {
            let p = self.get(c, &format!("{path}?page={page}&per_page=100"))?;
            found.extend(list(&p["data"]));
            match p["next_page"].as_u64() {
                Some(next) if next > page => page = next,
                _ => return Ok(found),
            }
        }
    }

    /// The path of a branch.
    fn place(&self, c: &Credentials, resource: &str) -> Reply<(String, String)> {
        let parts: Vec<&str> = resource.split('/').collect();
        let (org, database, branch) = match parts[..] {
            [o, d] => (o, d, None),
            [o, d, b] => (o, d, Some(b.to_owned())),
            _ => return Err(invalid("name it <organization>/<database>/<branch>")),
        };
        let database = format!("{}/{}", databases(org), encode(database));
        let branch = match branch {
            Some(b) => b,
            None => some(&self.get(c, &database)?["default_branch"])
                .ok_or_else(|| not_found(format!("{resource} has no default branch")))?,
        };
        Ok((format!("{database}/branches/{}", encode(&branch)), branch))
    }
}

fn databases(org: &str) -> String {
    format!("/v1/organizations/{}/databases", encode(org))
}

impl Provider for PlanetScale {
    fn manifest(&self) -> Manifest {
        use capability::*;
        manifest(
            "planetscale",
            "PlanetScale",
            &[AUTH, INSTANCES, CONNECTION, RULES, BRANCHES, BACKUPS],
            vec![
                token("service token (<id>:<token>)", "PLANETSCALE_TOKEN"),
                optional("token_id", "the token's ID", Some("PLANETSCALE_TOKEN_ID")),
            ],
        )
    }

    fn validate(&self, c: &Credentials) -> Reply<Account> {
        let all = self.get(c, "/v1/organizations?page=1&per_page=1")?;
        Ok(Account {
            valid: true,
            account_label: some(&all["data"][0]["name"]),
            expires_at: None,
        })
    }

    fn instances(&self, c: &Credentials) -> Reply<Vec<Instance>> {
        let mut found = Vec::new();
        for org in self.all(c, "/v1/organizations")? {
            let org = text(&org["name"]);
            for d in self.all(c, &databases(&org))? {
                if d["kind"] != "postgresql" {
                    continue;
                }
                let name = text(&d["name"]);
                let path = format!("{}/{}/branches", databases(&org), encode(&name));
                for b in self.all(c, &path)? {
                    let parent = some(&b["parent_branch"]);
                    found.push(Instance {
                        resource_id: format!("{org}/{name}/{}", text(&b["name"])),
                        name: format!("{name} ({})", text(&b["name"])),
                        region: some(&b["region"]["slug"]),
                        status: some(&b["state"]),
                        is_branch: b["production"] != true,
                        parent_resource_id: parent.map(|p| format!("{org}/{name}/{p}")),
                        ..Default::default()
                    });
                }
            }
        }
        Ok(found)
    }

    fn connection(&self, c: &Credentials, resource: &str, purpose: Purpose) -> Reply<Connection> {
        let (at, name) = self.place(c, resource)?;
        let b = self.get(c, &at)?;
        let roles = format!("{at}/roles");
        let mut ttl_seconds = None;
        let role = match purpose {
            // A branch made for a test is nobody else's, so its password can be set anew.
            Purpose::Ddl if name.starts_with(TEST_BRANCH) && b["production"] == false => {
                self.call(c, "POST", &format!("{roles}/reset-default"), None)?
            }
            Purpose::Ddl => self.get(c, &format!("{roles}/default"))?,
            _ => {
                ttl_seconds = Some(HOUR);
                let body = json!({
                    "name": format!("tuskwright-{}", now()), "ttl": HOUR,
                    "inherited_roles": ["pg_read_all_data"],
                });
                self.call(c, "POST", &roles, Some(body))?
            }
        };
        let mut user = text(&role["username"]);
        if purpose == Purpose::BulkRead && b["replicas"].as_u64().unwrap_or(0) > 0 {
            user.push_str("|replica");
        }
        let password = some(&role["password"]);
        let to = url(
            &user,
            password.as_deref(),
            &text(&role["access_host_url"]),
            "5432",
            &text(&role["database_name"]),
        );
        Ok(Connection {
            ttl_seconds,
            ..connection(to)
        })
    }

    fn rules(&self, _: &str) -> Reply<SchemaRules> {
        Ok(SchemaRules {
            exclude_roles: names(&["pscale_*"]),
            ..Default::default()
        })
    }

    fn create_branch(&self, c: &Credentials, source: &str, name: &str) -> Reply<Branch> {
        let (at, parent) = self.place(c, source)?;
        let (all, _) = at.rsplit_once('/').unwrap_or_default();
        let body = json!({ "name": name, "parent_branch": parent });
        self.call(c, "POST", all, Some(body))?;
        let path = format!("{all}/{}", encode(name));
        let ready = wait("the branch", || {
            Ok((self.get(c, &path)?["ready"] == true).then_some(()))
        });
        let place: Vec<&str> = source.split('/').take(2).collect();
        branch(format!("{}/{name}", place.join("/")), ready, |r| {
            self.delete_branch(c, r)
        })
    }

    fn delete_branch(&self, c: &Credentials, resource: &str) -> Reply<()> {
        let (at, name) = self.place(c, resource)?;
        made_for_a_test(&name)?;
        if self.get(c, &at)?["production"] != false {
            return Err(invalid(format!(
                "{name} is a production branch: not deleted"
            )));
        }
        self.call(c, "DELETE", &at, None).map(drop)
    }

    fn backup(&self, c: &Credentials, resource: &str, label: &str) -> Reply<Backup> {
        let (at, _) = self.place(c, resource)?;
        let path = format!("{at}/backups");
        let made = self.call(c, "POST", &path, Some(json!({ "name": label })))?;
        let id = some(&made["id"]).ok_or_else(|| internal("PlanetScale named no backup"))?;
        wait("the backup", || {
            let b = self.get(c, &format!("{path}/{}", encode(&id)))?;
            match b["state"].as_str().unwrap_or_default() {
                "success" => Ok(Some(())),
                s @ ("failed" | "canceled" | "ignored") => Err(invalid(format!("the backup {s}"))),
                _ => Ok(None),
            }
        })?;
        Ok(Backup {
            backup_id: id,
            status: "success".into(),
        })
    }
}

fn main() -> std::io::Result<()> {
    serve(&PlanetScale(Api::new(
        "PlanetScale",
        "PLANETSCALE_API_URL",
        "https://api.planetscale.com",
    )))
}
