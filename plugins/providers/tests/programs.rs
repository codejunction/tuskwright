//! The plugins that work through the provider's own command-line program, against a stand-in for it:
//! a script that knows a few commands and writes down what it was asked.
#![cfg(unix)]

mod common;
use common::Plugin;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

struct Fake {
    dir: PathBuf,
    path: String,
}

impl Fake {
    /// `program`, with `cases`: a shell pattern for its arguments, and what it does then.
    fn new(program: &str, test: &str, cases: &[(&str, &str)]) -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{program}-{test}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut sh = format!(
            "#!/bin/sh\ncd '{}'\necho \"$*\" >> calls\ncase \"$*\" in\n",
            dir.display()
        );
        for (pattern, does) in cases {
            sh.push_str(&format!("{pattern}) {does} ;;\n"));
        }
        sh.push_str("*) echo \"unexpected: $*\" >&2; exit 9 ;;\nesac\n");
        let file = dir.join(program);
        std::fs::write(&file, sh).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
        Fake { dir, path }
    }
    fn calls(&self) -> String {
        std::fs::read_to_string(self.dir.join("calls")).unwrap_or_default()
    }
}

/// Says `v`.
fn say(v: Value) -> String {
    format!("cat <<'END'\n{v}\nEND\n")
}

/// Says `first` once and `then` after that.
fn say_in_turn(mark: &str, first: Value, then: Value) -> String {
    format!(
        "if [ -f {mark} ]; then {}else touch {mark}; {}fi",
        say(then),
        say(first)
    )
}

#[test]
fn aws_plugin() {
    let endpoint = |h: &str| json!({"Address": h, "Port": 5432});
    let instance = |id: &str, more: Value| {
        let mut v = json!({"DBInstanceIdentifier": id, "DBInstanceClass": "db.r8g.large", "Engine": "postgres", "EngineVersion": "17.4", "DBInstanceStatus": "available", "MasterUsername": "admin1", "DBName": "app", "Endpoint": endpoint(&format!("{id}.rds.amazonaws.com")), "PubliclyAccessible": false,
            "DBInstanceArn": format!("arn:aws:rds:eu-west-1:123456789012:db:{id}"), "IAMDatabaseAuthenticationEnabled": false, "ReadReplicaDBInstanceIdentifiers": []});
        for (k, x) in more.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    };
    let cluster = |id: &str, status: &str| json!({"DBClusterIdentifier": id, "DBClusterArn": format!("arn:aws:rds:eu-west-1:123456789012:cluster:{id}"), "Engine": "aurora-postgresql", "EngineVersion": "17.4", "Status": status, "MasterUsername": "boss", "DatabaseName": null, "Port": 5433, "Endpoint": "shop.cluster-x.rds.amazonaws.com", "ReaderEndpoint": "shop.cluster-ro-x.rds.amazonaws.com", "IAMDatabaseAuthenticationEnabled": true, "DBSubnetGroup": "private", "VpcSecurityGroups": [{"VpcSecurityGroupId": "sg-1", "Status": "active"}], "DBClusterParameterGroup": "pg17", "ServerlessV2ScalingConfiguration": {"MinCapacity": 0.5, "MaxCapacity": 8.0}, "DBClusterMembers": [{"DBInstanceIdentifier": "shop-r", "IsClusterWriter": false}, {"DBInstanceIdentifier": "shop-w", "IsClusterWriter": true}]});
    let one = |v: Value| say(json!({"DBInstances": [v]}));
    let of = |v: Value| say(json!({"DBClusters": [v]}));
    let all_instances = say(json!({"DBInstances": [
        instance("plain", json!({})), instance("shop-w", json!({"Engine": "aurora-postgresql", "DBClusterIdentifier": "shop"})), instance("my", json!({"Engine": "mysql"}))]}));
    let snapshot = |status: &str| json!({"DBSnapshots": [{"Status": status}]});
    let plain = one(instance(
        "plain",
        json!({"ReadReplicaDBInstanceIdentifiers": ["plain-r"]}),
    ));
    let creating = json!({"DBInstances": [{"DBInstanceStatus": "creating"}]});
    let available = json!({"DBInstances": [{"DBInstanceStatus": "available"}]});
    let (made, pending) = (
        say_in_turn("instance", creating, available),
        say_in_turn("snapshot", snapshot("creating"), snapshot("available")),
    );
    let f = Fake::new(
        "aws",
        "test",
        &[
            (
                "*'--profile gone'*",
                "echo 'Error loading SSO Token: run aws sso login' >&2; exit 255",
            ),
            (
                "'sts get-caller-identity '*",
                &say(
                    json!({"Account": "123456789012", "Arn": "arn:aws:iam::123456789012:user/me"}),
                ),
            ),
            ("'rds describe-db-instances --output json'*", &all_instances),
            (
                "'rds describe-db-clusters --output json'*",
                &say(json!({"DBClusters": [cluster("shop", "available")]})),
            ),
            (
                "*'describe-db-instances --db-instance-identifier plain-r '*",
                &one(instance("plain-r", json!({}))),
            ),
            (
                "*'describe-db-instances --db-instance-identifier plain '*",
                &plain,
            ),
            (
                "*'describe-db-instances --db-instance-identifier shop-w '*",
                &one(instance(
                    "shop-w",
                    json!({"DBInstanceClass": "db.serverless"}),
                )),
            ),
            (
                "*'describe-db-instances --db-instance-identifier tw-test-1 '*",
                &made,
            ),
            (
                "*'describe-db-clusters --db-cluster-identifier shop '*",
                &of(cluster("shop", "available")),
            ),
            (
                "*'describe-db-clusters --db-cluster-identifier tw-test-1 '*",
                &of(cluster("tw-test-1", "available")),
            ),
            (
                "*' --db-'*'-identifier none '*",
                "echo 'An error occurred (DBInstanceNotFound)' >&2; exit 254",
            ),
            (
                "'rds generate-db-auth-token '*",
                "echo 'host:5433/?Action=connect&X-Amz=a%2Fb'",
            ),
            ("'rds create-db-snapshot '*", "echo '{}'"),
            ("'rds describe-db-snapshots '*", &pending),
            ("'rds restore-db-cluster-to-point-in-time '*", "echo '{}'"),
            ("'rds create-db-instance '*", "echo '{}'"),
            ("'rds delete-db-instance '*", "echo '{}'"),
            ("'rds delete-db-cluster '*", "echo '{}'"),
        ],
    );
    let mut p = Plugin::start(
        env!("CARGO_BIN_EXE_tuskwright-plugin-aws-rds"),
        &[("PATH", &f.path)],
        json!({"region": "eu-west-1"}),
    );
    assert_eq!(
        p.call("auth.validate", json!({}))["account_label"],
        "arn:aws:iam::123456789012:user/me"
    );
    p.credentials = json!({"profile": "gone"});
    let r = p.call("auth.validate", json!({}));
    assert_eq!(r["error"]["code"], -32001);
    p.credentials = json!({"region": "eu-west-1"});
    assert_eq!(
        p.resources(),
        ["eu-west-1/cluster:shop", "eu-west-1/db:plain"]
    );

    // Without IAM sign-in the password is the user's to give.
    let plain = "postgresql://admin1:[DB_PASS]@plain.rds.amazonaws.com:5432/app?sslmode=require";
    assert_eq!(p.url("eu-west-1/db:plain", "ddl"), plain);
    assert!(
        p.url("eu-west-1/db:plain/x", "bulk_read")
            .contains("@plain-r.rds.amazonaws.com:5432/x?")
    );
    let r = p.call(
        "connection.resolve",
        json!({"resource_id": "eu-west-1/cluster:shop", "purpose": "ddl"}),
    );
    assert_eq!(r["ttl_seconds"], 900);
    assert_eq!(
        r["postgres_url"],
        "postgresql://boss:host%3A5433%2F%3FAction%3Dconnect%26X-Amz%3Da%252Fb@shop.cluster-x.rds.amazonaws.com:5433/postgres?sslmode=require"
    );
    assert!(
        p.url("eu-west-1/cluster:shop", "bulk_read")
            .contains("@shop.cluster-ro-x.")
    );
    p.credentials["db_user"] = "deployer".into();
    assert!(
        p.url("eu-west-1/cluster:shop", "ddl")
            .contains("//deployer:host")
    );
    p.credentials["db_auth"] = "password".into();
    assert!(
        p.url("eu-west-1/cluster:shop", "ddl")
            .contains("//deployer:[DB_PASS]@")
    );
    assert_eq!(p.url("eu-west-1/db:none", "ddl"), "-32002");
    for bad in [
        "plain",
        "eu-west-1/plain",
        "eu-west-1/db:--debug",
        "--x/db:plain",
    ] {
        assert_eq!(p.url(bad, "ddl"), "-32602", "{bad}");
    }

    let b = p.backup("eu-west-1/db:plain");
    assert_eq!(
        b,
        json!({"backup_id": "tuskwright-2026-12-23t10-00-00z", "status": "available"})
    );

    assert_eq!(p.branch("eu-west-1/db:plain")["error"]["code"], -32003);
    assert_eq!(
        p.branch("eu-west-1/cluster:shop")["resource_id"],
        "eu-west-1/cluster:tw-test-1"
    );
    let calls = f.calls();
    for part in [
        "--restore-type copy-on-write --use-latest-restorable-time",
        "--db-subnet-group-name private",
        "--vpc-security-group-ids sg-1",
        "--serverless-v2-scaling-configuration MinCapacity=0.5,MaxCapacity=8.0",
        "--db-instance-class db.serverless",
        "--no-publicly-accessible",
    ] {
        assert!(calls.contains(part), "{part}\n{calls}");
    }
    assert_eq!(p.delete("eu-west-1/cluster:tw-test-1"), "ok");
    for other in [
        "eu-west-1/cluster:shop",
        "eu-west-1/db:plain",
        "eu-west-1/db:tw-test-1",
    ] {
        assert_eq!(p.delete(other), "-32602");
    }
    let calls = f.calls();
    let deleted: Vec<&str> = calls.lines().filter(|l| l.contains("delete-")).collect();
    assert_eq!(deleted.len(), 2, "{calls}");
    assert!(
        deleted
            .iter()
            .all(|l| l.contains("tw-test-1") && l.contains("--skip-final-snapshot"))
    );
}

#[test]
fn gcp_plugin() {
    let sql = |name: &str, flags: Value, replicas: Value| {
        json!({"name": name, "databaseVersion": "POSTGRES_17", "state": "RUNNABLE", "region": "europe-west1", "replicaNames": replicas, "instanceType": "CLOUD_SQL_INSTANCE",
        "ipAddresses": [{"type": "PRIVATE", "ipAddress": "10.0.0.1"}, {"type": "PRIMARY", "ipAddress": format!("{name}.ip")}], "settings": {"databaseFlags": flags}})
    };
    let iam = json!([{"name": "cloudsql.iam_authentication", "value": "on"}]);
    let state = |s: &str| json!({"name": "tw-test-1", "state": s, "databaseVersion": "POSTGRES_17", "settings": {"deletionProtectionEnabled": true}});
    let alloy = |id: &str, kind: &str, public: Value| json!({"name": format!("projects/p1/locations/europe-west1/clusters/main/instances/{id}"), "instanceType": kind, "ipAddress": "10.1.0.1", "publicIpAddress": public, "databaseFlags": {"alloydb.iam_authentication": "on"}, "state": "READY"});
    let made = say_in_turn("clone", state("PENDING_CREATE"), state("RUNNABLE"));
    let f = Fake::new(
        "gcloud",
        "test",
        &[
            (
                "'auth list '*",
                &say(json!([{"account": "bot@p1.iam.gserviceaccount.com", "status": "ACTIVE"}])),
            ),
            ("'auth print-access-token'*", "echo t0k/en"),
            ("'config get-value project'*", "echo p1"),
            (
                "'sql instances list --project=p1 '*",
                &say(
                    json!([sql("shop", iam.clone(), json!(["shop-r"])), {"name": "m", "databaseVersion": "MYSQL_8_0"}]),
                ),
            ),
            (
                "'alloydb clusters list --project=p1 '*",
                &say(
                    json!([{"name": "projects/p1/locations/europe-west1/clusters/main", "databaseVersion": "POSTGRES_16", "state": "READY"}]),
                ),
            ),
            (
                "'sql instances describe shop --project=p1 '*",
                &say(sql("shop", iam, json!(["shop-r"]))),
            ),
            (
                "'sql instances describe shop-r '*",
                &say(sql("shop-r", json!([]), Value::Null)),
            ),
            (
                "'sql instances describe plain '*",
                &say(sql("plain", json!([]), Value::Null)),
            ),
            ("'sql instances describe tw-test-1 '*", &made),
            (
                "'sql instances describe '*",
                "echo 'HTTPError 404: The Cloud SQL instance does not exist.' >&2; exit 1",
            ),
            ("'sql generate-login-token'*", "echo l0gin"),
            (
                "'alloydb instances list --cluster=main --region=europe-west1 --project=p1 '*",
                &say(json!([
                    alloy("pool", "READ_POOL", json!("5.5.5.6")),
                    alloy("one", "PRIMARY", json!("5.5.5.5"))
                ])),
            ),
            ("'sql backups create '*", "echo '{}'"),
            (
                "'sql backups list '*",
                &say(
                    json!([{"id": "1766484000000", "description": "tuskwright-2026-12-23T10:00:00Z", "status": "SUCCESSFUL"}, {"id": "1", "status": "SUCCESSFUL"}]),
                ),
            ),
            ("'alloydb backups create '*", "echo '{}'"),
            ("'sql instances clone shop tw-test-1 '*", "echo '{}'"),
            ("'sql instances patch tw-test-1 '*", "echo '{}'"),
            ("'sql instances delete tw-test-1 '*", "echo '{}'"),
        ],
    );
    let mut p = Plugin::start(
        env!("CARGO_BIN_EXE_tuskwright-plugin-gcp-sql"),
        &[("PATH", &f.path)],
        json!({}),
    );
    assert_eq!(
        p.call("auth.validate", json!({}))["account_label"],
        "bot@p1.iam.gserviceaccount.com"
    );
    assert_eq!(
        p.resources(),
        ["p1/sql:shop", "p1/alloydb:europe-west1:main"]
    );
    assert_eq!(
        p.url("p1/sql:shop", "ddl"),
        "postgresql://bot%40p1.iam:l0gin@shop.ip:5432/postgres?sslmode=require"
    );
    assert!(
        p.url("p1/sql:shop/app", "bulk_read")
            .contains("@shop-r.ip:5432/app?")
    );
    assert!(
        p.url("p1/sql:plain", "ddl")
            .contains("//postgres:[DB_PASS]@")
    );
    assert_eq!(p.url("p1/sql:none", "ddl"), "-32002");
    let alloy = "p1/alloydb:europe-west1:main";
    assert!(
        p.url(alloy, "ddl")
            .contains("//bot%40p1.iam:t0k%2Fen@5.5.5.5:5432/postgres?")
    );
    assert!(p.url(alloy, "bulk_read").contains("@5.5.5.6:"));
    p.credentials["ip"] = "private".into();
    assert!(p.url("p1/sql:shop", "ddl").contains("@10.0.0.1:"));
    assert!(p.url(alloy, "ddl").contains("@10.1.0.1:"));
    p.credentials["db_user"] = "owner".into();
    assert!(p.url("p1/sql:shop", "ddl").contains("//owner:[DB_PASS]@"));
    for bad in [
        "p1",
        "p1/shop",
        "p1/sql:--quiet",
        "--x/sql:shop",
        "p1/alloydb:main",
    ] {
        assert_eq!(p.url(bad, "ddl"), "-32602", "{bad}");
    }
    assert_eq!(p.backup("p1/sql:shop")["backup_id"], "1766484000000");
    assert_eq!(
        p.backup(alloy)["backup_id"],
        "tuskwright-2026-12-23t10-00-00z"
    );
    assert_eq!(p.branch(alloy)["error"]["code"], -32003);
    assert_eq!(
        p.branch("p1/sql:shop/app")["resource_id"],
        "p1/sql:tw-test-1/app"
    );
    assert_eq!(p.delete("p1/sql:tw-test-1/app"), "ok");
    for other in ["p1/sql:shop", alloy] {
        assert_eq!(p.delete(other), "-32602");
    }
    let calls = f.calls();
    assert_eq!(calls.matches("instances delete").count(), 1, "{calls}");
    assert!(calls.contains("instances patch tw-test-1 --no-deletion-protection"));
}
