//! Supabase (https://supabase.com/docs/reference/api) for Tuskwright. A resource is `<project>` or
//! `<project>/<branch>`, both by their reference. Supabase does not give out a project's database
//! password, so Tuskwright needs it; a preview branch's comes with the branch.

use serde_json::{Value, json};
use tuskwright_providers::*;

struct Supabase(Api);

impl Supabase {
    fn call(&self, c: &Credentials, method: &str, path: &str, body: Option<Value>) -> Reply<Value> {
        let auth = format!("Bearer {}", given(c, "token"));
        self.0.call(("Authorization", &auth), method, path, body)
    }

    fn get(&self, c: &Credentials, path: &str) -> Reply<Value> {
        self.call(c, "GET", path, None)
    }

    fn branches(&self, c: &Credentials, project: &str) -> Reply<Vec<Value>> {
        let all = self.get(c, &format!("/v1/projects/{}/branches", encode(project)))?;
        let mut all = list(&all);
        all.retain(|b| b["is_default"] != true);
        Ok(all)
    }
}

impl Provider for Supabase {
    fn manifest(&self) -> Manifest {
        use capability::*;
        manifest(
            "supabase",
            "Supabase",
            &[AUTH, INSTANCES, CONNECTION, RULES, BRANCHES, HOOKS],
            vec![
                token("access token", "SUPABASE_ACCESS_TOKEN"),
                optional("org_slug", "organization", Some("SUPABASE_ORG_SLUG")),
            ],
        )
    }

    fn validate(&self, c: &Credentials) -> Reply<Account> {
        self.get(c, "/v1/projects")?;
        Ok(Account {
            valid: true,
            account_label: some(&c.get("org_slug").cloned().unwrap_or_default()),
            expires_at: None,
        })
    }

    fn instances(&self, c: &Credentials) -> Reply<Vec<Instance>> {
        let org = given(c, "org_slug");
        let mut found = Vec::new();
        for p in list(&self.get(c, "/v1/projects")?) {
            if !org.is_empty() && p["organization_slug"] != org {
                continue;
            }
            let id = text(&p["ref"]);
            found.push(Instance {
                resource_id: id.clone(),
                name: text(&p["name"]),
                region: some(&p["region"]),
                pg_version: some(&p["database"]["version"]),
                status: some(&p["status"]),
                ..Default::default()
            });
            // An error where the project's plan has no branches: no reason to show nothing.
            for b in self.branches(c, &id).unwrap_or_default() {
                found.push(Instance {
                    resource_id: format!("{id}/{}", text(&b["project_ref"])),
                    name: format!("{} ({})", text(&p["name"]), text(&b["name"])),
                    region: some(&p["region"]),
                    status: some(&b["preview_project_status"]),
                    is_branch: true,
                    parent_resource_id: Some(id.clone()),
                    ..Default::default()
                });
            }
        }
        Ok(found)
    }

    fn connection(&self, c: &Credentials, resource: &str, purpose: Purpose) -> Reply<Connection> {
        let (project, branch) = split(resource);
        let id = branch.unwrap_or(project);
        let password = match branch {
            Some(b) => some(&self.get(c, &format!("/v1/branches/{}", encode(b)))?["db_pass"]),
            None => None,
        };
        let path = format!("/v1/projects/{}/config/database/pooler", encode(id));
        let poolers = list(&self.get(c, &path)?);
        let of = |kind: &str| poolers.iter().find(|p| p["database_type"] == kind);
        let replica = of("READ_REPLICA").filter(|_| purpose == Purpose::BulkRead);
        let to = match replica.or_else(|| of("PRIMARY")) {
            // The pooler by session, on 5432. The one by transaction, on 6543, breaks both
            // pg_dump and scripts.
            Some(p) => url(
                &text(&p["db_user"]),
                password.as_deref(),
                &text(&p["db_host"]),
                "5432",
                &text(&p["db_name"]),
            ),
            None => {
                let host = format!("db.{id}.supabase.co");
                url("postgres", password.as_deref(), &host, "5432", "postgres")
            }
        };
        Ok(connection(to))
    }

    /// What every project comes with, from the list in Supabase's own command-line program
    /// (`supabase-managed.ts`).
    fn rules(&self, _: &str) -> Reply<SchemaRules> {
        Ok(SchemaRules {
            exclude_schemas: names(&[
                "_analytics",
                "_realtime",
                "_supavisor",
                "auth",
                "etl",
                "extensions",
                "graphql",
                "graphql_public",
                "pgbouncer",
                "pgsodium",
                "pgsodium_masks",
                "realtime",
                "storage",
                "supabase_functions",
                "supabase_migrations",
                "vault",
            ]),
            exclude_extensions: names(&[
                "pg_graphql",
                "pg_stat_statements",
                "pgcrypto",
                "pgjwt",
                "pgsodium",
                "supabase_vault",
                "uuid-ossp",
            ]),
            exclude_roles: names(&[
                "anon",
                "authenticated",
                "authenticator",
                "dashboard_user",
                "pgbouncer",
                "service_role",
                "supabase_*",
            ]),
            ignore_owners: true,
            ..Default::default()
        })
    }

    fn create_branch(&self, c: &Credentials, source: &str, name: &str) -> Reply<Branch> {
        let (project, _) = split(source);
        let path = format!("/v1/projects/{}/branches", encode(project));
        let body = json!({ "branch_name": name, "persistent": false, "with_data": false });
        let made = self.call(c, "POST", &path, Some(body))?;
        let id = some(&made["project_ref"]).ok_or_else(|| internal("Supabase named no branch"))?;
        let ready = wait("the branch", || {
            let b = self.get(c, &format!("/v1/branches/{}", encode(&id)))?;
            match b["status"].as_str().unwrap_or_default() {
                "ACTIVE_HEALTHY" => Ok(Some(())),
                s @ ("INIT_FAILED" | "REMOVED" | "RESTORE_FAILED") => {
                    Err(invalid(format!("the branch failed: {s}")))
                }
                _ => Ok(None),
            }
        });
        branch(format!("{project}/{id}"), ready, |r| {
            self.delete_branch(c, r)
        })
    }

    fn delete_branch(&self, c: &Credentials, resource: &str) -> Reply<()> {
        let (project, Some(id)) = split(resource) else {
            return Err(invalid(format!("{resource} is not a branch")));
        };
        let all = self.branches(c, project)?;
        let b = all.iter().find(|b| b["project_ref"] == id);
        let b = b.ok_or_else(|| not_found(format!("{project} has no branch {id}")))?;
        made_for_a_test(&text(&b["name"]))?;
        let path = format!("/v1/branches/{}", encode(&text(&b["id"])));
        self.call(c, "DELETE", &path, None).map(drop)
    }

    fn before_deploy(&self, c: &Credentials, d: &Deployment) -> Reply<Messages> {
        let path = match split(&d.resource_id) {
            (_, Some(b)) => format!("/v1/branches/{}", encode(b)),
            (p, None) => format!("/v1/projects/{}", encode(p)),
        };
        match text(&self.get(c, &path)?["status"]).as_str() {
            "ACTIVE_HEALTHY" => Ok(Messages::default()),
            s => Err(internal(format!("the project is {s}"))),
        }
    }

    /// Without it Supabase's API goes on with the schema it knew.
    fn after_deploy(&self, c: &Credentials, d: &Deployment) -> Reply<Messages> {
        let (project, branch) = split(&d.resource_id);
        let id = encode(branch.unwrap_or(project));
        let path = format!("/v1/projects/{id}/database/query");
        let body = json!({ "query": "NOTIFY pgrst, 'reload schema'" });
        self.call(c, "POST", &path, Some(body))?;
        Ok(Messages {
            messages: names(&["told Supabase's API to reload the schema"]),
        })
    }
}

fn main() -> std::io::Result<()> {
    serve(&Supabase(Api::new(
        "Supabase",
        "SUPABASE_API_URL",
        "https://api.supabase.com",
    )))
}
