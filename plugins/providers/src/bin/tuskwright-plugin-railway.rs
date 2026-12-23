//! Railway (https://docs.railway.com/reference/public-api) for Tuskwright. A resource is
//! `<project>/<environment>/<service>`, by their ids. The database's URL is the service's variable
//! `DATABASE_PUBLIC_URL`, which it has when its TCP proxy is on.

use serde_json::{Value, json};
use tuskwright_providers::*;

struct Railway(Api);

/// The images of PostgreSQL and its best-known variants.
const IMAGES: [&str; 4] = ["postgres", "postgis", "pgvector", "timescale"];

const ENVIRONMENT: &str = "id name \
    serviceInstances { edges { node { serviceId serviceName source { image } } } }";

fn nodes(v: &Value) -> Vec<Value> {
    let all = list(&v["edges"]);
    all.into_iter().map(|mut e| e["node"].take()).collect()
}

fn place(resource: &str) -> Reply<[&str; 3]> {
    match resource.split('/').collect::<Vec<_>>()[..] {
        [p, e, s] if !s.is_empty() => Ok([p, e, s]),
        _ => Err(invalid("name it <project>/<environment>/<service>")),
    }
}

impl Railway {
    fn ask(&self, c: &Credentials, query: &str, variables: Value) -> Reply<Value> {
        let project = given(c, "token");
        let bearer = format!("Bearer {}", given(c, "api_token"));
        // Railway's names: RAILWAY_TOKEN is one project's, RAILWAY_API_TOKEN a person's or team's.
        let auth = match (project, given(c, "api_token")) {
            ("", "") => {
                return Err(Error::new(Error::AUTH_REQUIRED, "no token"));
            }
            (_, t) if !t.is_empty() => ("Authorization", bearer.as_str()),
            _ => ("Project-Access-Token", project),
        };
        let body = json!({ "query": query, "variables": variables });
        let mut r = self.0.call(auth, "POST", "", Some(body))?;
        let Some(why) = some(&r["errors"][0]["message"]) else {
            return Ok(r["data"].take());
        };
        Err(match why.to_lowercase() {
            w if w.contains("not authorized") || w.contains("unauthorized") => {
                Error::new(Error::AUTH_REQUIRED, format!("Railway: {why}"))
            }
            w if w.contains("not found") => not_found(format!("Railway: {why}")),
            _ => internal(format!("Railway: {why}")),
        })
    }

    /// The projects the token is for, each with its environments.
    fn projects(&self, c: &Credentials) -> Reply<Vec<Value>> {
        if given(c, "api_token").is_empty() {
            let t = self.ask(
                c,
                "query { projectToken { projectId environmentId } }",
                json!({}),
            )?;
            let t = &t["projectToken"];
            let query =
                format!("query($id: String!) {{ environment(id: $id) {{ {ENVIRONMENT} }} }}");
            let e = self.ask(c, &query, json!({ "id": t["environmentId"] }))?;
            return Ok(vec![json!({
                "id": t["projectId"], "name": "",
                "environments": { "edges": [{ "node": e["environment"] }] },
            })]);
        }
        let query = format!(
            "query($after: String) {{ projects(first: 50, after: $after) {{ \
             pageInfo {{ hasNextPage endCursor }} edges {{ node {{ id name \
             environments {{ edges {{ node {{ {ENVIRONMENT} }} }} }} }} }} }} }}"
        );
        let mut found = Vec::new();
        let mut after = Value::Null;
        loop {
            let page = self.ask(c, &query, json!({ "after": after }))?;
            let page = &page["projects"];
            found.extend(nodes(page));
            after = page["pageInfo"]["endCursor"].clone();
            if page["pageInfo"]["hasNextPage"] != true || after.is_null() {
                return Ok(found);
            }
        }
    }
}

impl Provider for Railway {
    fn manifest(&self) -> Manifest {
        use capability::*;
        manifest(
            "railway",
            "Railway",
            &[AUTH, INSTANCES, CONNECTION, BACKUPS],
            vec![
                optional_secret("token", "project token", "RAILWAY_TOKEN"),
                optional_secret(
                    "api_token",
                    "account or workspace token",
                    "RAILWAY_API_TOKEN",
                ),
            ],
        )
    }

    fn validate(&self, c: &Credentials) -> Reply<Account> {
        let query = match given(c, "api_token") {
            "" => "query { projectToken { projectId } }",
            _ => "query { projects(first: 1) { edges { node { id } } } }",
        };
        self.ask(c, query, json!({}))?;
        Ok(Account {
            valid: true,
            ..Default::default()
        })
    }

    fn instances(&self, c: &Credentials) -> Reply<Vec<Instance>> {
        let mut found = Vec::new();
        for p in self.projects(c)? {
            for e in nodes(&p["environments"]) {
                for s in nodes(&e["serviceInstances"]) {
                    let image = text(&s["source"]["image"]);
                    if !IMAGES.iter().any(|i| image.contains(i)) {
                        continue;
                    }
                    let id = |v: &Value, key: &str| text(&v[key]);
                    let parts = [id(&p, "name"), id(&e, "name"), id(&s, "serviceName")];
                    let named = parts.iter().filter(|n| !n.is_empty());
                    found.push(Instance {
                        resource_id: [id(&p, "id"), id(&e, "id"), id(&s, "serviceId")].join("/"),
                        name: named.cloned().collect::<Vec<_>>().join(" / "),
                        pg_version: image.rsplit_once(':').map(|(_, tag)| tag.to_owned()),
                        ..Default::default()
                    });
                }
            }
        }
        Ok(found)
    }

    fn connection(&self, c: &Credentials, resource: &str, _: Purpose) -> Reply<Connection> {
        let [project, environment, service] = place(resource)?;
        let query = "query($project: String!, $environment: String!, $service: String) { \
             variables(projectId: $project, environmentId: $environment, serviceId: $service) }";
        let at = json!({ "project": project, "environment": environment, "service": service });
        let v = self.ask(c, query, at)?;
        let v = &v["variables"];
        let own = some(&v["DATABASE_URL"]).filter(|u| !u.contains(".railway.internal"));
        let to = some(&v["DATABASE_PUBLIC_URL"]).or(own);
        let to = to.ok_or_else(|| {
            internal(
                "the service has no DATABASE_PUBLIC_URL: turn on its TCP proxy in Railway, \
                 under Settings, Networking",
            )
        })?;
        Ok(connection(to))
    }

    fn backup(&self, c: &Credentials, resource: &str, label: &str) -> Reply<Backup> {
        let [_, environment, service] = place(resource)?;
        let query = "query($id: String!) { environment(id: $id) { \
             volumeInstances { edges { node { id serviceId } } } } }";
        let e = self.ask(c, query, json!({ "id": environment }))?;
        let all = nodes(&e["environment"]["volumeInstances"]);
        let volume = all.iter().find(|v| v["serviceId"] == service);
        let volume = volume.ok_or_else(|| not_found("the service has no volume to back up"))?;
        let query = "mutation($volume: String!, $name: String) { \
             volumeInstanceBackupCreate(volumeInstanceId: $volume, name: $name) { workflowId } }";
        let made = self.ask(c, query, json!({ "volume": volume["id"], "name": label }))?;
        let id = some(&made["volumeInstanceBackupCreate"]["workflowId"]);
        let id = id.ok_or_else(|| internal("Railway started no backup"))?;
        wait("the backup", || {
            let query = "query($id: String!) { workflowStatus(workflowId: $id) { status error } }";
            let w = self.ask(c, query, json!({ "id": id }))?;
            let w = &w["workflowStatus"];
            match w["status"].as_str() {
                Some("Complete") => Ok(Some(())),
                Some("Error") => Err(invalid(format!("the backup failed: {}", text(&w["error"])))),
                _ => Ok(None),
            }
        })?;
        Ok(Backup {
            backup_id: label.into(),
            status: "completed".into(),
        })
    }
}

fn main() -> std::io::Result<()> {
    serve(&Railway(Api::new(
        "Railway",
        "RAILWAY_API_URL",
        "https://backboard.railway.com/graphql/v2",
    )))
}
