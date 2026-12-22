//! A provider for the tests in `tests/plugins.rs`: every database it has is on the PostgreSQL
//! server `FAKE_SERVER` (`postgres://user@host:port`), a resource being the database's name.
//! Some resource names misbehave. It notes the calls it gets in the file `FAKE_LOG`.

use std::io::Write;
use tuskwright_plugin_sdk::*;

struct Fake;

fn log(what: String) {
    if let Ok(f) = std::env::var("FAKE_LOG") {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(f)
            .unwrap();
        writeln!(f, "{what}").unwrap();
    }
}

fn check(c: &Credentials) -> Result<(), Error> {
    match c.get("token").and_then(|t| t.as_str()) {
        Some("t0ps3cret") => Ok(()),
        _ => Err(Error::new(Error::AUTH_REQUIRED, "wrong token")),
    }
}

impl Provider for Fake {
    fn manifest(&self) -> Manifest {
        use capability::*;
        let all = [AUTH, INSTANCES, CONNECTION, RULES, BRANCHES, BACKUPS, HOOKS];
        Manifest {
            name: "fake".into(),
            display_name: "Fake".into(),
            version: "1.0.0".into(),
            capabilities: all.map(str::to_owned).to_vec(),
            auth_schema: vec![AuthField {
                key: "token".into(),
                label: "Token".into(),
                kind: "secret".into(),
                required: true,
                env_var: Some("FAKE_TOKEN".into()),
            }],
        }
    }
    fn validate(&self, c: &Credentials) -> Result<Account, Error> {
        check(c)?;
        Ok(Account {
            valid: true,
            account_label: Some("acme".into()),
            expires_at: None,
        })
    }
    fn instances(&self, c: &Credentials) -> Result<Vec<Instance>, Error> {
        check(c)?;
        Ok(vec![Instance {
            resource_id: "shop".into(),
            name: "shop-prod".into(),
            region: Some("here".into()),
            ..Default::default()
        }])
    }
    fn connection(&self, c: &Credentials, r: &str, p: Purpose) -> Result<Connection, Error> {
        check(c)?;
        log(format!("connect {r} {p:?}"));
        match r {
            "slow" => std::thread::sleep(std::time::Duration::from_secs(60)),
            "crash" => {
                eprintln!("the token was t0ps3cret");
                std::process::exit(3)
            }
            "noise" => println!("this is not JSON"),
            "busy"
                if std::fs::read_to_string(std::env::var("FAKE_LOG").unwrap())
                    .unwrap()
                    .lines()
                    .count()
                    == 1 =>
            {
                return Err(Error::rate_limited(50));
            }
            "gone" => return Err(Error::new(Error::NOT_FOUND, "no such database")),
            _ => {}
        }
        let server = std::env::var("FAKE_SERVER").unwrap_or("postgres://app@db.invalid".into());
        let server = server.replacen('@', &format!(":{PASSWORD_PLACEHOLDER}@"), 1);
        Ok(Connection {
            postgres_url: format!("{server}/{r}"),
            requires_db_password: true,
            ttl_seconds: None,
            supports_replication_role: false,
            recommended_max_workers: Some(2),
        })
    }
    fn rules(&self, _: &str) -> Result<SchemaRules, Error> {
        Ok(SchemaRules {
            exclude_schemas: vec!["auth".into(), "internal_*".into()],
            ignore_owners: true,
            ..Default::default()
        })
    }
    fn create_branch(&self, c: &Credentials, source: &str, name: &str) -> Result<Branch, Error> {
        check(c)?;
        log(format!("branch {source} {name}"));
        Ok(Branch {
            resource_id: "postgres".into(),
            status: "ready".into(),
            expires_in_seconds: None,
        })
    }
    fn delete_branch(&self, _: &Credentials, r: &str) -> Result<(), Error> {
        log(format!("delete {r}"));
        Ok(())
    }
    fn backup(&self, _: &Credentials, r: &str, _: &str) -> Result<Backup, Error> {
        log(format!("backup {r}"));
        if std::env::var_os("FAKE_NO_BACKUP").is_some() {
            return Err(Error::new(Error::INTERNAL, "the disk is full"));
        }
        Ok(Backup {
            backup_id: "b1".into(),
            status: "completed".into(),
        })
    }
    fn after_deploy(&self, _: &Credentials, d: &Deployment) -> Result<Messages, Error> {
        log(format!(
            "after {} {}",
            d.resource_id,
            d.applied_objects.join(",")
        ));
        Ok(Messages {
            messages: vec!["told the API".into()],
        })
    }
}

fn main() -> std::io::Result<()> {
    serve(&Fake)
}
