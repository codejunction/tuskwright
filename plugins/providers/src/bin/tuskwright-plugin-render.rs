//! Render (https://api-docs.render.com) for Tuskwright. A resource is `<database id>[/<database>]`;
//! connections are from outside Render, which the database's access control has to allow.

use serde_json::Value;
use tuskwright_providers::*;

struct Render(Api);

impl Render {
    fn call(&self, c: &Credentials, method: &str, path: &str) -> Reply<Value> {
        let auth = format!("Bearer {}", given(c, "token"));
        self.0.call(("Authorization", &auth), method, path, None)
    }
}

impl Provider for Render {
    fn manifest(&self) -> Manifest {
        use capability::*;
        manifest(
            "render",
            "Render",
            &[AUTH, INSTANCES, CONNECTION, RULES, BACKUPS],
            vec![token("API key", "RENDER_API_KEY")],
        )
    }

    fn validate(&self, c: &Credentials) -> Reply<Account> {
        self.call(c, "GET", "/postgres?limit=1")?;
        Ok(Account {
            valid: true,
            ..Default::default()
        })
    }

    fn instances(&self, c: &Credentials) -> Reply<Vec<Instance>> {
        let mut found = Vec::new();
        let mut cursor = String::new();
        loop {
            let page = list(&self.call(c, "GET", &format!("/postgres?limit=100{cursor}"))?);
            let Some(last) = page.last().map(|p| text(&p["cursor"])) else {
                return Ok(found);
            };
            cursor = format!("&cursor={}", encode(&last));
            found.extend(page.iter().map(|p| &p["postgres"]).map(|p| Instance {
                resource_id: text(&p["id"]),
                name: text(&p["name"]),
                region: some(&p["region"]),
                pg_version: some(&p["version"]),
                status: some(&p["status"]),
                ..Default::default()
            }));
        }
    }

    fn connection(&self, c: &Credentials, resource: &str, purpose: Purpose) -> Reply<Connection> {
        let (id, database) = split(resource);
        let mut id = id.to_owned();
        if purpose == Purpose::BulkRead {
            let p = self.call(c, "GET", &format!("/postgres/{}", encode(&id)))?;
            if let Some(replica) = some(&p["readReplicas"][0]["id"]) {
                id = replica;
            }
        }
        let path = format!("/postgres/{}/connection-info", encode(&id));
        let to = some(&self.call(c, "GET", &path)?["externalConnectionString"]);
        let mut to = to.ok_or_else(|| internal("Render gave no external connection"))?;
        // Render refuses connections from outside without TLS.
        if !to.contains("sslmode=") {
            to.push_str(if to.contains('?') { "&" } else { "?" });
            to.push_str("sslmode=require");
        }
        Ok(connection(with_database(&to, database)))
    }

    fn rules(&self, _: &str) -> Reply<SchemaRules> {
        Ok(SchemaRules {
            // The superuser is Render's: the user's own role cannot grant or take what is its.
            exclude_roles: names(&["postgres", "render_*"]),
            ..Default::default()
        })
    }

    /// A logical backup ("export"), which Render keeps for a week.
    fn backup(&self, c: &Credentials, resource: &str, _: &str) -> Reply<Backup> {
        let path = format!("/postgres/{}/export", encode(split(resource).0));
        let exports = || Ok::<_, Error>(list(&self.call(c, "GET", &path)?));
        let before: Vec<String> = exports()?.iter().map(|e| text(&e["id"])).collect();
        self.call(c, "POST", &path)?;
        let backup_id = wait("the backup", || {
            let all = exports()?;
            let new = all.iter().find(|e| !before.contains(&text(&e["id"])));
            // It has a URL once it is done.
            Ok(new
                .filter(|e| some(&e["url"]).is_some())
                .map(|e| text(&e["id"])))
        })?;
        Ok(Backup {
            backup_id,
            status: "completed".into(),
        })
    }
}

fn main() -> std::io::Result<()> {
    serve(&Render(Api::new(
        "Render",
        "RENDER_API_URL",
        "https://api.render.com/v1",
    )))
}
