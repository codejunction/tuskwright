//! Provider plugins from the command line, with the one in `examples/tuskwright-plugin-fake.rs`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tuskwright::plugins::Plugin;

const TOKEN: &str = "t0ps3cret";
const PASSWORD: &str = "p@ss-w0rd";

/// Cargo builds the examples along with the tests, in a folder next to the program.
fn plugin_folder() -> PathBuf {
    let program = Path::new(env!("CARGO_BIN_EXE_tuskwright"));
    let dir = program.parent().unwrap().join("examples");
    let exe = format!("tuskwright-plugin-fake{}", std::env::consts::EXE_SUFFIX);
    // `cargo test` builds it, `cargo test --test plugins` does not.
    assert!(
        dir.join(exe).is_file(),
        "run `cargo build --examples` first"
    );
    dir
}

/// A project of its own per test, gone afterwards.
struct Project(PathBuf);

impl Project {
    fn new(name: &str, environments: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("tw-plugins-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = Project(dir);
        assert!(p.run(&["init", p.dir()], &[]).2, "init");
        std::fs::create_dir_all(p.0.join(".tuskwright")).unwrap();
        p.write(
            ".tuskwright/environments.json",
            &format!("{{\"version\": 2, \"environments\": [{environments}]}}"),
        );
        p
    }
    fn dir(&self) -> &str {
        self.0.to_str().unwrap()
    }
    fn write(&self, file: &str, text: &str) {
        let f = self.0.join(file);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }
    fn log(&self) -> String {
        std::fs::read_to_string(self.0.join("calls")).unwrap_or_default()
    }
    /// Runs `tuskwright`: what it printed, what it said on standard error, and whether it went well.
    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> (String, String, bool) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_tuskwright"));
        c.args(args)
            .env_remove("PGPASSWORD")
            .env("TUSKWRIGHT_PLUGIN_PATH", plugin_folder())
            .env("FAKE_TOKEN", TOKEN)
            .env("TUSKWRIGHT_PROD_PASSWORD", PASSWORD)
            .env("TUSKWRIGHT_SANDBOX_PASSWORD", PASSWORD)
            .env("FAKE_LOG", self.0.join("calls"))
            .envs(env.iter().copied());
        let o = c.output().unwrap();
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
        let (out, err) = (text(o.stdout), text(o.stderr));
        for secret in [TOKEN, PASSWORD, "p%40ss"] {
            assert!(
                !out.contains(secret) && !err.contains(secret),
                "{args:?} shows {secret}:\n{out}\n{err}"
            );
        }
        (out, err, o.status.success())
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn at(resource: &str) -> String {
    format!(r#"{{"name": "prod", "provider": "fake", "provider_resource_id": "{resource}"}}"#)
}

#[test]
fn finds_plugins_and_checks_credentials() {
    let p = Project::new("list", "");
    let (out, _, ok) = p.run(&["plugin", "list"], &[]);
    assert!(
        ok && out.contains("fake  Fake 1.0.0") && out.contains("branching"),
        "{out}"
    );
    let (out, _, ok) = p.run(&["plugin", "status", "fake"], &[]);
    assert!(ok && out.contains("fake  acme"), "{out}");
    // The plugin's own variable goes before the provider's.
    let own = [("TUSKWRIGHT_PLUGIN_FAKE_TOKEN", "another")];
    let (out, _, ok) = p.run(&["plugin", "status", "fake"], &own);
    assert!(!ok && out.contains("wrong token (set FAKE_TOKEN)"), "{out}");
    let (out, _, ok) = p.run(&["plugin", "status", "fake"], &[("FAKE_TOKEN", "")]);
    assert!(
        !ok && out.contains("needs its Token: set FAKE_TOKEN"),
        "{out}"
    );
    let (_, err, ok) = p.run(&["plugin", "discover", "nowhere"], &[]);
    assert!(!ok && err.contains("tuskwright-plugin-nowhere"), "{err}");
}

#[test]
fn a_relative_folder_in_the_path_gives_no_plugin() {
    let p = Project::new("relative", "");
    let mut c = Command::new(env!("CARGO_BIN_EXE_tuskwright"));
    c.args(["plugin", "list"]).current_dir(plugin_folder());
    c.env("TUSKWRIGHT_PLUGIN_PATH", ".").env("PATH", ".");
    let o = c.output().unwrap();
    assert!(
        !String::from_utf8_lossy(&o.stdout).contains("fake"),
        "{}",
        p.dir()
    );
}

#[test]
fn imports_an_instance_as_an_environment() {
    let p = Project::new(
        "import",
        r#"{"name": "dev", "url": "postgres://a@h/d", "note": "kept"}"#,
    );
    let (out, _, _) = p.run(&["plugin", "discover", "fake"], &[]);
    assert!(out.contains("shop  shop-prod  here"), "{out}");
    let import = |name, resource| {
        p.run(
            &[
                "plugin",
                "discover",
                "fake",
                "--import-as",
                name,
                "--resource",
                resource,
                "--project",
                p.dir(),
            ],
            &[],
        )
    };
    assert!(import("prod", "shop").2);
    assert!(import("prod", "shop").1.contains("already"));
    assert!(import("other", "nothing").1.contains("no nothing"));
    assert!(import("other", "shopping").1.contains("no shopping"));
    // One database of what is listed: plugins list servers.
    let (_, said, ok) = import("shop-app", "shop/app");
    assert!(ok, "{said}");
    let (out, _, ok) = p.run(&["env", "list", p.dir()], &[]);
    assert!(
        ok && out.contains("prod  fake: shop") && out.contains("dev  postgres://a@h/d"),
        "{out}"
    );
    let file = std::fs::read_to_string(p.0.join(".tuskwright/environments.json")).unwrap();
    assert!(file.contains("\"note\": \"kept\""), "{file}");
}

#[test]
fn a_plugin_that_misbehaves_is_reported() {
    let deploy = |resource: &str, env: &[(&str, &str)]| {
        let p = Project::new(resource, &at(resource));
        let (_, err, ok) = p.run(&["env", "deploy", p.dir(), "prod"], env);
        assert!(!ok);
        (err, p.log())
    };
    let (err, _) = deploy("crash", &[]);
    assert!(
        err.contains("the plugin stopped") && err.contains("the token was •••"),
        "{err}"
    );
    let (err, _) = deploy("gone", &[]);
    assert!(err.contains("no such database"), "{err}");
    // These two come as far as reading the database, which is not there.
    for (resource, calls) in [("noise", 1), ("busy", 2)] {
        let (err, log) = deploy(resource, &[]);
        assert!(err.contains("pg_dump"), "{resource}: {err}");
        assert_eq!(log.lines().count(), calls, "{log}");
    }
    let p = Project::new("nopass", &at("shop"));
    let mut c = Command::new(env!("CARGO_BIN_EXE_tuskwright"));
    c.args(["env", "deploy", p.dir(), "prod"])
        .env_remove("PGPASSWORD");
    c.env("TUSKWRIGHT_PLUGIN_PATH", plugin_folder())
        .env("FAKE_TOKEN", TOKEN);
    let err = String::from_utf8(c.output().unwrap().stderr).unwrap();
    assert!(err.contains("does not give out the password"), "{err}");
}

#[test]
fn a_plugin_that_hangs_is_given_up_and_stopped() {
    let exe = format!("tuskwright-plugin-fake{}", std::env::consts::EXE_SUFFIX);
    let mut plugin = Plugin::start(Path::new(&plugin_folder().join(exe))).unwrap();
    let params = serde_json::json!({
        "resource_id": "slow", "purpose": "ddl", "credentials": { "token": TOKEN }
    });
    let started = Instant::now();
    let r: Result<serde_json::Value, _> =
        plugin.call("connection.resolve", params, Duration::from_millis(200));
    assert!(r.unwrap_err().contains("no reply in time"));
    drop(plugin);
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// `TUSKWRIGHT_TEST_DB=postgres://user@host:port/postgres cargo test --test plugins -- --ignored`
#[test]
#[ignore = "needs a PostgreSQL server"]
fn deploys_checks_and_tries_out_at_a_provider() {
    let db = std::env::var("TUSKWRIGHT_TEST_DB").expect("TUSKWRIGHT_TEST_DB");
    let server = db.rsplit_once('/').unwrap().0.to_owned();
    let at_db = |name: &str, sql: &str| {
        let r = tuskwright::dbtools::query(&format!("{server}/{name}"), sql, "").unwrap();
        assert_eq!(r.error, None, "{sql}");
        let last = r.sets.last().and_then(|s| s.rows.first()?.first()?.clone());
        last.unwrap_or_default()
    };
    at_db("postgres", "DROP DATABASE IF EXISTS tw_plugin WITH (FORCE)");
    at_db("postgres", "CREATE DATABASE tw_plugin");
    at_db(
        "tw_plugin",
        "CREATE SCHEMA auth; CREATE TABLE auth.users (id int PRIMARY KEY); CREATE TABLE public.t (a int)",
    );
    let prod = r#"{"name": "prod", "provider": "fake", "provider_resource_id": "tw_plugin",
        "hooks": {"pre_deploy_backup": true, "post_deploy": true}}"#;
    let local = format!(r#"{{"name": "local", "url": "{server}/postgres"}}"#);
    let p = Project::new("live", &format!("{prod}, {local}"));
    p.write("SCHEMA/public/public.sql", "CREATE SCHEMA public;\n");
    let table = "SCHEMA/public/TABLE/t.sql";
    let env = [("FAKE_SERVER", server.as_str())];
    let with = |more: (&'static str, &'static str)| [env[0], more];
    let test = |sandbox: &str, assert: &str| {
        p.write("assert.sql", assert);
        let file = p.0.join("assert.sql");
        let args = [
            "env",
            "test-migrate",
            p.dir(),
            "--target",
            "prod",
            "--sandbox",
            sandbox,
            "--assert",
            file.to_str().unwrap(),
        ];
        p.run(&args, &env)
    };
    let left = || {
        at_db(
            "postgres",
            "SELECT count(*) FROM pg_database WHERE datname LIKE 'tw_verify%'",
        )
    };

    // Tried out, on a branch and on a plain server: nothing stays, and prod is as it was.
    p.write(
        table,
        "CREATE TABLE public.t (\n\ta integer,\n\tb integer DEFAULT 7\n);\n",
    );
    for sandbox in ["local", "fake:base"] {
        let (out, err, ok) = test(sandbox, "INSERT INTO t VALUES (1); SELECT b = 7 FROM t;");
        assert!(ok && out.contains("2 assertion(s) hold"), "{out}{err}");
        let (_, err, ok) = test(sandbox, "SELECT true; SELECT 1 = 2;");
        assert!(!ok && err.contains("assertion 2 is false"), "{err}");
        assert_eq!(left(), "0");
    }
    assert_eq!(
        p.log().matches("branch base tw-test-").count(),
        2,
        "{}",
        p.log()
    );
    assert_eq!(p.log().matches("delete postgres").count(), 2, "{}", p.log());
    let columns = "SELECT count(*) FROM information_schema.columns WHERE table_name = 't'";
    assert_eq!(at_db("tw_plugin", columns), "1");

    // No backup, no deployment.
    let deploy = ["env", "deploy", p.dir(), "prod"];
    let (_, err, ok) = p.run(&deploy, &with(("FAKE_NO_BACKUP", "1")));
    assert!(!ok && err.contains("the disk is full"), "{err}");
    assert_eq!(at_db("tw_plugin", columns), "1");

    // Deployed, with the provider's own schema neither shown nor touched.
    let (out, err, ok) = p.run(&deploy, &env);
    assert!(
        ok && !out.contains("auth") && err.contains("told the API"),
        "{out}{err}"
    );
    assert_eq!(at_db("tw_plugin", columns), "2");
    assert_eq!(at_db("tw_plugin", "SELECT count(*) FROM auth.users"), "0");
    assert!(p.log().contains("after tw_plugin public.t"), "{}", p.log());
    let record = std::fs::read_dir(p.0.join(".tuskwright/deployments"))
        .unwrap()
        .next()
        .unwrap();
    let record = std::fs::read_to_string(record.unwrap().path()).unwrap();
    assert!(
        record.contains("prod (fake: tw_plugin)") && !record.contains(PASSWORD),
        "{record}"
    );

    // Drift: the provider changing its own schema is none.
    let drift = ["env", "drift", p.dir(), "--all"];
    at_db("tw_plugin", "ALTER TABLE auth.users ADD email text");
    let (out, _, ok) = p.run(&drift, &env);
    assert!(
        ok && out.contains("prod matches") && out.contains("local has nothing"),
        "{out}"
    );
    at_db("tw_plugin", "ALTER TABLE t ADD c int");
    let (out, _, ok) = p.run(&drift, &env);
    assert!(!ok && out.contains("changed TABLE public.t"), "{out}");
    let (out, _, ok) = p.run(&drift, &[("FAKE_TOKEN", "x")]);
    assert!(!ok && out.contains("prod could not be checked"), "{out}");
    at_db("postgres", "DROP DATABASE tw_plugin WITH (FORCE)");
}
