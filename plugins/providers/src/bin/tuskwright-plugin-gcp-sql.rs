//! Google Cloud SQL for PostgreSQL and AlloyDB for Tuskwright, through the `gcloud` program and the
//! account signed in there. A resource is `<project>/sql:<instance>[/<database>]` or
//! `<project>/alloydb:<region>:<cluster>[/<database>]`.
//!
//! Where a database has IAM sign-in on, that is used, as the account. Else, or with a `db_user`, it
//! is `postgres` or that user, whose password Tuskwright needs. Connections go to the public address, if there
//! is one, which has to let this computer in; `ip=private` takes the other.

use serde_json::Value;
use tuskwright_providers::*;

struct Google;

enum Place<'a> {
    Sql(&'a str),
    AlloyDb { region: &'a str, cluster: &'a str },
}

fn place(resource: &str) -> Reply<(&str, Place<'_>, Option<&str>)> {
    let wrong =
        || invalid("name it <project>/sql:<instance> or <project>/alloydb:<region>:<cluster>");
    let (project, rest) = split(resource);
    let (what, database) = split(rest.ok_or_else(wrong)?);
    let at = match what.split(':').collect::<Vec<_>>()[..] {
        ["sql", i] => Place::Sql(argument(i)?),
        ["alloydb", r, c] => Place::AlloyDb {
            region: argument(r)?,
            cluster: argument(c)?,
        },
        _ => return Err(wrong()),
    };
    Ok((argument(project)?, at, database))
}

fn ask(args: &[&str]) -> Reply<Value> {
    let said = run("gcloud", &[args, &["--format=json", "--quiet"]].concat())?;
    if said.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&said)
        .map_err(|e| internal(format!("gcloud {}: {e}", args[..2].join(" "))))
}

/// The account signed in.
fn account() -> Reply<String> {
    let all = ask(&["auth", "list", "--filter=status:ACTIVE"])?;
    some(&all[0]["account"]).ok_or_else(|| {
        Error::new(
            Error::AUTH_REQUIRED,
            "no account is signed in: run gcloud auth login",
        )
    })
}

fn sql(project: &str, id: &str) -> Reply<Value> {
    let project = format!("--project={project}");
    ask(&["sql", "instances", "describe", id, &project])
}

fn is_postgres(v: &Value) -> bool {
    text(&v["databaseVersion"]).starts_with("POSTGRES_")
}

fn version(v: &Value) -> Option<String> {
    let v = text(&v["databaseVersion"]);
    v.strip_prefix("POSTGRES_").map(str::to_owned)
}

impl Provider for Google {
    fn manifest(&self) -> Manifest {
        use capability::*;
        manifest(
            "gcp-sql",
            "Google Cloud SQL and AlloyDB",
            &[AUTH, INSTANCES, CONNECTION, RULES, BRANCHES, BACKUPS],
            vec![
                optional("db_user", "database user", None),
                optional("ip", "public or private", None),
            ],
        )
    }

    fn validate(&self, _: &Credentials) -> Reply<Account> {
        let account = account()?;
        // Fails when the sign-in has ended.
        run("gcloud", &["auth", "print-access-token", "--quiet"])?;
        Ok(Account {
            valid: true,
            account_label: Some(account),
            expires_at: None,
        })
    }

    fn instances(&self, _: &Credentials) -> Reply<Vec<Instance>> {
        let project = run("gcloud", &["config", "get-value", "project", "--quiet"])?;
        if project.is_empty() || project == "(unset)" {
            return Err(internal(
                "no project: run gcloud config set project <project>",
            ));
        }
        let of = format!("--project={}", argument(&project)?);
        let sql = ask(&["sql", "instances", "list", &of]);
        let alloydb = ask(&["alloydb", "clusters", "list", &of]);
        // Many a project uses only one of them, and has the other turned off.
        let (sql, alloydb) = match (sql, alloydb) {
            (Err(e), Err(_)) => return Err(e),
            (a, b) => (a.unwrap_or_default(), b.unwrap_or_default()),
        };
        let mut found = Vec::new();
        for i in list(&sql).iter().filter(|i| is_postgres(i)) {
            let id = text(&i["name"]);
            found.push(Instance {
                resource_id: format!("{project}/sql:{id}"),
                name: id,
                region: some(&i["region"]),
                pg_version: version(i),
                status: some(&i["state"]),
                ..Default::default()
            });
        }
        for x in list(&alloydb) {
            // projects/<project>/locations/<region>/clusters/<cluster>
            let path = text(&x["name"]);
            let parts: Vec<&str> = path.split('/').collect();
            let [_, _, _, region, _, id] = parts[..] else {
                continue;
            };
            found.push(Instance {
                resource_id: format!("{project}/alloydb:{region}:{id}"),
                name: format!("{id} (AlloyDB)"),
                region: Some(region.into()),
                pg_version: version(&x),
                status: some(&x["state"]),
                ..Default::default()
            });
        }
        Ok(found)
    }

    fn connection(&self, c: &Credentials, resource: &str, purpose: Purpose) -> Reply<Connection> {
        let (project, at, database) = place(resource)?;
        let read = purpose == Purpose::BulkRead;
        let private = given(c, "ip") == "private";
        let (public_ip, private_ip, iam, token) = match at {
            Place::Sql(id) => {
                let mut of = sql(project, id)?;
                if !is_postgres(&of) {
                    return Err(invalid(format!("{id} is not PostgreSQL")));
                }
                let flags = list(&of["settings"]["databaseFlags"]);
                let iam = flags
                    .iter()
                    .any(|f| f["name"] == "cloudsql.iam_authentication" && f["value"] == "on");
                if let Some(r) = some(&of["replicaNames"][0]).filter(|_| read) {
                    of = sql(project, argument(&r)?)?;
                }
                let all = list(&of["ipAddresses"]);
                let ip = |kind: &str| {
                    let found = all.iter().find(|a| a["type"] == kind);
                    found.and_then(|a| some(&a["ipAddress"]))
                };
                (
                    ip("PRIMARY"),
                    ip("PRIVATE"),
                    iam,
                    ["sql", "generate-login-token"],
                )
            }
            Place::AlloyDb { region, cluster } => {
                let all = list(&ask(&[
                    "alloydb",
                    "instances",
                    "list",
                    &format!("--cluster={cluster}"),
                    &format!("--region={region}"),
                    &format!("--project={project}"),
                ])?);
                let of = |kind: &str| all.iter().find(|i| i["instanceType"] == kind);
                let of = of("READ_POOL")
                    .filter(|_| read)
                    .or_else(|| of("PRIMARY"))
                    .ok_or_else(|| not_found(format!("{cluster} has no primary instance")))?;
                (
                    some(&of["publicIpAddress"]),
                    some(&of["ipAddress"]),
                    of["databaseFlags"]["alloydb.iam_authentication"] == "on",
                    ["auth", "print-access-token"],
                )
            }
        };
        let host = match private {
            true => private_ip,
            false => public_ip.or(private_ip),
        };
        let host = host.ok_or_else(|| not_found("the database has no such address"))?;
        let own = Some(given(c, "db_user")).filter(|u| !u.is_empty());
        let (user, password) = if iam && own.is_none() {
            let account = account()?;
            // How a service account is named in the database.
            let short = account.strip_suffix(".gserviceaccount.com");
            let token = run("gcloud", &[&token[..], &["--quiet"]].concat())?;
            (short.unwrap_or(&account).to_owned(), Some(token))
        } else {
            (own.unwrap_or("postgres").to_owned(), None)
        };
        let database = database.unwrap_or("postgres");
        let to = url(&user, password.as_deref(), &host, "5432", database);
        Ok(Connection {
            // For as long as Google's access tokens are.
            ttl_seconds: password.map(|_| 3600),
            ..connection(to)
        })
    }

    fn rules(&self, _: &str) -> Reply<SchemaRules> {
        Ok(SchemaRules {
            exclude_schemas: names(&["google_*"]),
            exclude_extensions: names(&["google_*"]),
            exclude_roles: names(&["alloydb*", "cloudsql*"]),
            ..Default::default()
        })
    }

    fn create_branch(&self, c: &Credentials, source: &str, name: &str) -> Reply<Branch> {
        let (project, Place::Sql(id), database) = place(source)? else {
            return Err(Error::new(
                Error::UNSUPPORTED,
                "AlloyDB clusters are not cloned: name another server as the sandbox",
            ));
        };
        let of = format!("--project={project}");
        let name = argument(name)?;
        ask(&["sql", "instances", "clone", id, name, "--async", &of])?;
        let ready = wait("the clone", || {
            match sql(project, name)?["state"].as_str() {
                Some("RUNNABLE") => Ok(Some(())),
                Some("FAILED") => Err(invalid("the clone failed")),
                _ => Ok(None),
            }
        });
        let database = database.map(|d| format!("/{d}")).unwrap_or_default();
        branch(format!("{project}/sql:{name}{database}"), ready, |r| {
            self.delete_branch(c, r)
        })
    }

    fn delete_branch(&self, _: &Credentials, resource: &str) -> Reply<()> {
        let (project, Place::Sql(id), _) = place(resource)? else {
            return Err(invalid(format!("{resource} is not a clone")));
        };
        made_for_a_test(id)?;
        let of = format!("--project={project}");
        // A clone is protected if the original is.
        if sql(project, id)?["settings"]["deletionProtectionEnabled"] == true {
            let off = "--no-deletion-protection";
            ask(&["sql", "instances", "patch", id, off, &of])?;
        }
        ask(&["sql", "instances", "delete", id, "--async", &of]).map(drop)
    }

    fn backup(&self, _: &Credentials, resource: &str, label: &str) -> Reply<Backup> {
        let (project, at, _) = place(resource)?;
        let project = format!("--project={project}");
        // Both wait until it is done.
        match at {
            Place::Sql(id) => {
                let of = format!("--instance={id}");
                let called = format!("--description={label}");
                ask(&["sql", "backups", "create", &of, &called, &project])?;
                let all = list(&ask(&["sql", "backups", "list", &of, &project])?);
                let made = all.iter().find(|b| b["description"] == label);
                match made.map(|b| (text(&b["id"]), text(&b["status"]))) {
                    Some((backup_id, status)) if status == "SUCCESSFUL" => {
                        Ok(Backup { backup_id, status })
                    }
                    Some((_, status)) => Err(internal(format!("the backup is {status}"))),
                    None => Err(internal("the backup is not there")),
                }
            }
            Place::AlloyDb { region, cluster } => {
                let backup_id = slug(label);
                let (cluster, region) =
                    (format!("--cluster={cluster}"), format!("--region={region}"));
                ask(&[
                    "alloydb", "backups", "create", &backup_id, &cluster, &region, &project,
                ])?;
                Ok(Backup {
                    backup_id,
                    status: "ready".into(),
                })
            }
        }
    }
}

fn main() -> std::io::Result<()> {
    serve(&Google)
}
