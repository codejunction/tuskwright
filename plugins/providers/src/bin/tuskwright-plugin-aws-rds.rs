//! Amazon RDS and Aurora PostgreSQL for Tuskwright, through the `aws` program: profiles, single
//! sign-on and roles work as they do there. A resource is `<region>/db:<instance>[/<database>]` or
//! `<region>/cluster:<cluster>[/<database>]`.
//!
//! Where a database has IAM sign-in on, that is used: as the master user, or as `db_user`, which has
//! to have the role `rds_iam`. `db_auth=password` turns it off; then Tuskwright needs the password.
//! A branch is an Aurora clone, which shares its storage with the original until one of them changes.

use serde_json::Value;
use tuskwright_providers::*;

struct Rds;

/// Where a resource is.
struct Place<'a> {
    region: &'a str,
    cluster: bool,
    id: &'a str,
    database: Option<&'a str>,
}

fn place(resource: &str) -> Reply<Place<'_>> {
    let wrong = || invalid("name it <region>/db:<instance> or <region>/cluster:<cluster>");
    let (region, rest) = split(resource);
    let (what, database) = split(rest.ok_or_else(wrong)?);
    let (cluster, id) = match what.split_once(':') {
        Some(("db", id)) => (false, id),
        Some(("cluster", id)) => (true, id),
        _ => return Err(wrong()),
    };
    Ok(Place {
        region: argument(region)?,
        cluster,
        id: argument(id)?,
        database,
    })
}

/// `aws <args>`, as the profile and in the region asked for.
fn aws(c: &Credentials, region: &str, args: &[&str]) -> Reply<String> {
    let mut all = args.to_vec();
    for (option, value) in [("--region", region), ("--profile", given(c, "profile"))] {
        if !value.is_empty() {
            all.extend([option, argument(value)?]);
        }
    }
    run("aws", &all)
}

fn ask(c: &Credentials, region: &str, args: &[&str]) -> Reply<Value> {
    let said = aws(c, region, &[args, &["--output", "json"]].concat())?;
    serde_json::from_str(&said).map_err(|e| internal(format!("aws {}: {e}", args[..2].join(" "))))
}

fn instance(c: &Credentials, region: &str, id: &str) -> Reply<Value> {
    let args = [
        "rds",
        "describe-db-instances",
        "--db-instance-identifier",
        id,
    ];
    Ok(ask(c, region, &args)?["DBInstances"][0].take())
}

fn cluster(c: &Credentials, region: &str, id: &str) -> Reply<Value> {
    let args = ["rds", "describe-db-clusters", "--db-cluster-identifier", id];
    Ok(ask(c, region, &args)?["DBClusters"][0].take())
}

fn is_postgres(v: &Value) -> bool {
    v["Engine"] == "postgres" || v["Engine"] == "aurora-postgresql"
}

/// The region, from the resource's ARN.
fn region_of(arn: &Value) -> String {
    text(arn).split(':').nth(3).unwrap_or_default().to_owned()
}

impl Provider for Rds {
    fn manifest(&self) -> Manifest {
        use capability::*;
        manifest(
            "aws-rds",
            "Amazon RDS and Aurora",
            &[AUTH, INSTANCES, CONNECTION, RULES, BRANCHES, BACKUPS],
            vec![
                optional("profile", "profile", Some("AWS_PROFILE")),
                optional("region", "region", Some("AWS_REGION")),
                optional("db_user", "database user", None),
                optional("db_auth", "iam or password", None),
            ],
        )
    }

    fn validate(&self, c: &Credentials) -> Reply<Account> {
        let me = ask(c, given(c, "region"), &["sts", "get-caller-identity"])?;
        Ok(Account {
            valid: true,
            account_label: some(&me["Arn"]),
            expires_at: None,
        })
    }

    fn instances(&self, c: &Credentials) -> Reply<Vec<Instance>> {
        let region = given(c, "region");
        let mut found = Vec::new();
        let all = ask(c, region, &["rds", "describe-db-clusters"])?;
        for x in list(&all["DBClusters"]).iter().filter(|x| is_postgres(x)) {
            let (id, region) = (
                text(&x["DBClusterIdentifier"]),
                region_of(&x["DBClusterArn"]),
            );
            found.push(Instance {
                resource_id: format!("{region}/cluster:{id}"),
                name: id,
                region: Some(region),
                pg_version: some(&x["EngineVersion"]),
                status: some(&x["Status"]),
                ..Default::default()
            });
        }
        let all = ask(c, region, &["rds", "describe-db-instances"])?;
        for x in list(&all["DBInstances"]).iter().filter(|x| is_postgres(x)) {
            // Those of a cluster are reached through it.
            if some(&x["DBClusterIdentifier"]).is_some() {
                continue;
            }
            let (id, region) = (
                text(&x["DBInstanceIdentifier"]),
                region_of(&x["DBInstanceArn"]),
            );
            found.push(Instance {
                resource_id: format!("{region}/db:{id}"),
                name: id,
                region: Some(region),
                pg_version: some(&x["EngineVersion"]),
                status: some(&x["DBInstanceStatus"]),
                ..Default::default()
            });
        }
        Ok(found)
    }

    fn connection(&self, c: &Credentials, resource: &str, purpose: Purpose) -> Reply<Connection> {
        let at = place(resource)?;
        let read = purpose == Purpose::BulkRead;
        let (of, host, port, database) = if at.cluster {
            let of = cluster(c, at.region, at.id)?;
            let reader = some(&of["ReaderEndpoint"]).filter(|_| read);
            let host = reader.or_else(|| some(&of["Endpoint"]));
            let (port, database) = (some(&of["Port"]), some(&of["DatabaseName"]));
            (of, host, port, database)
        } else {
            let mut of = instance(c, at.region, at.id)?;
            let replica = some(&of["ReadReplicaDBInstanceIdentifiers"][0]);
            // One in another region is named by its ARN, and far from here.
            let replica = replica.filter(|r| read && argument(r).is_ok() && !r.contains(':'));
            if let Some(r) = replica {
                of = instance(c, at.region, &r)?;
            }
            let to = &of["Endpoint"];
            let (host, port) = (some(&to["Address"]), some(&to["Port"]));
            let database = some(&of["DBName"]);
            (of, host, port, database)
        };
        if !is_postgres(&of) {
            return Err(invalid(format!("{} is not PostgreSQL", at.id)));
        }
        let host = host.ok_or_else(|| not_found(format!("{} has no address yet", at.id)))?;
        let port = port.unwrap_or("5432".into());
        let user = match given(c, "db_user") {
            "" => text(&of["MasterUsername"]),
            u => u.to_owned(),
        };
        let iam = of["IAMDatabaseAuthenticationEnabled"] == true;
        let mut password = None;
        if iam && given(c, "db_auth") != "password" {
            password = Some(aws(
                c,
                at.region,
                &[
                    "rds",
                    "generate-db-auth-token",
                    "--hostname",
                    &host,
                    "--port",
                    &port,
                    "--username",
                    &user,
                ],
            )?);
        }
        let database = at.database.map(str::to_owned).or(database);
        let database = database.unwrap_or("postgres".into());
        let to = url(&user, password.as_deref(), &host, &port, &database);
        Ok(Connection {
            ttl_seconds: password.map(|_| 900),
            ..connection(to)
        })
    }

    fn rules(&self, _: &str) -> Reply<SchemaRules> {
        let own = ["aws_commons", "aws_lambda", "aws_s3"];
        Ok(SchemaRules {
            exclude_schemas: [names(&own), names(&["rdsadmin"])].concat(),
            exclude_extensions: names(&own),
            exclude_roles: names(&[
                "rds_*",
                "rdsadmin",
                "rdsproxyadmin",
                "rdsrepladmin",
                "rdstopmgr",
            ]),
            ..Default::default()
        })
    }

    fn create_branch(&self, c: &Credentials, source: &str, name: &str) -> Reply<Branch> {
        let at = place(source)?;
        if !at.cluster {
            return Err(Error::new(
                Error::UNSUPPORTED,
                "only Aurora clusters have clones: name another server as the sandbox",
            ));
        }
        let name = argument(name)?;
        let of = cluster(c, at.region, at.id)?;
        let members = list(&of["DBClusterMembers"]);
        let writer = members.iter().find(|m| m["IsClusterWriter"] == true);
        let writer = writer.and_then(|w| some(&w["DBInstanceIdentifier"]));
        let writer = writer.ok_or_else(|| not_found(format!("{} has no writer", at.id)))?;
        let writer = instance(c, at.region, argument(&writer)?)?;
        // In the original's network, behind its firewall and with its settings.
        let mut args = names(&[
            "rds",
            "restore-db-cluster-to-point-in-time",
            "--db-cluster-identifier",
            name,
            "--source-db-cluster-identifier",
            at.id,
            "--restore-type",
            "copy-on-write",
            "--use-latest-restorable-time",
            "--no-deletion-protection",
        ]);
        let mut same = |option: &str, value: Option<String>| {
            if let Some(v) = value {
                args.extend([option.to_owned(), v]);
            }
        };
        same("--db-subnet-group-name", some(&of["DBSubnetGroup"]));
        same(
            "--db-cluster-parameter-group-name",
            some(&of["DBClusterParameterGroup"]),
        );
        let scaling = &of["ServerlessV2ScalingConfiguration"];
        let (min, max) = (some(&scaling["MinCapacity"]), some(&scaling["MaxCapacity"]));
        same(
            "--serverless-v2-scaling-configuration",
            min.zip(max)
                .map(|(a, b)| format!("MinCapacity={a},MaxCapacity={b}")),
        );
        let groups = list(&of["VpcSecurityGroups"]);
        if !groups.is_empty() {
            args.push("--vpc-security-group-ids".into());
            args.extend(groups.iter().map(|g| text(&g["VpcSecurityGroupId"])));
        }
        if of["IAMDatabaseAuthenticationEnabled"] == true {
            args.push("--enable-iam-database-authentication".into());
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        ask(c, at.region, &args)?;

        let ready = wait("the clone", || {
            Ok((cluster(c, at.region, name)?["Status"] == "available").then_some(()))
        });
        let ready = ready.and_then(|()| {
            let public = match writer["PubliclyAccessible"] == true {
                true => "--publicly-accessible",
                false => "--no-publicly-accessible",
            };
            let class = text(&writer["DBInstanceClass"]);
            let args = [
                "rds",
                "create-db-instance",
                "--db-instance-identifier",
                name,
                "--db-cluster-identifier",
                name,
                "--db-instance-class",
                argument(&class)?,
                "--engine",
                "aurora-postgresql",
                public,
            ];
            ask(c, at.region, &args)?;
            wait("the clone's instance", || {
                let i = instance(c, at.region, name)?;
                Ok((i["DBInstanceStatus"] == "available").then_some(()))
            })
        });
        let database = at.database.map(|d| format!("/{d}")).unwrap_or_default();
        branch(
            format!("{}/cluster:{name}{database}", at.region),
            ready,
            |r| self.delete_branch(c, r),
        )
    }

    fn delete_branch(&self, c: &Credentials, resource: &str) -> Reply<()> {
        let at = place(resource)?;
        made_for_a_test(at.id)?;
        if !at.cluster {
            return Err(invalid(format!("{resource} is not a clone")));
        }
        let args = [
            "rds",
            "delete-db-instance",
            "--db-instance-identifier",
            at.id,
            "--skip-final-snapshot",
        ];
        match ask(c, at.region, &args) {
            // The clone failed before it had one.
            Err(e) if e.code != Error::NOT_FOUND => return Err(e),
            _ => {}
        }
        let args = [
            "rds",
            "delete-db-cluster",
            "--db-cluster-identifier",
            at.id,
            "--skip-final-snapshot",
        ];
        ask(c, at.region, &args).map(drop)
    }

    fn backup(&self, c: &Credentials, resource: &str, label: &str) -> Reply<Backup> {
        let at = place(resource)?;
        let id = slug(label);
        let (create, describe, name, of, all) = if at.cluster {
            (
                "create-db-cluster-snapshot",
                "describe-db-cluster-snapshots",
                "--db-cluster-snapshot-identifier",
                "--db-cluster-identifier",
                "DBClusterSnapshots",
            )
        } else {
            (
                "create-db-snapshot",
                "describe-db-snapshots",
                "--db-snapshot-identifier",
                "--db-instance-identifier",
                "DBSnapshots",
            )
        };
        ask(c, at.region, &["rds", create, name, &id, of, at.id])?;
        wait("the snapshot", || {
            let s = ask(c, at.region, &["rds", describe, name, &id])?;
            match s[all][0]["Status"].as_str() {
                Some("available") => Ok(Some(())),
                Some("failed") => Err(invalid("the snapshot failed")),
                _ => Ok(None),
            }
        })?;
        Ok(Backup {
            backup_id: id,
            status: "available".into(),
        })
    }
}

fn main() -> std::io::Result<()> {
    serve(&Rds)
}
