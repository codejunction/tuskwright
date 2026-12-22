//! A project's environments from the command line (ADR-025): the same file, deployment history
//! and schema snapshots as the app (ADR-022, ADR-023), so CI and the UI share one record.
//!
//! Connections come from `.tuskwright/environments.json`, which has no passwords. In CI give one
//! with `TUSKWRIGHT_<ENV>_PASSWORD` (or `PGPASSWORD`), or the whole URL with `TUSKWRIGHT_<ENV>_URL`;
//! `<ENV>` is the name in capitals with anything but letters and digits as `_`.

use crate::plugins::{self, Plugin, sdk::Purpose, sdk::SchemaRules};
use crate::workspace::SNAPSHOT_DIR;
use std::path::Path;

#[derive(Debug, Clone, serde::Deserialize)]
pub struct Env {
    pub name: String,
    /// As saved in the project: without a password, possibly empty.
    #[serde(default)]
    pub url: String,
    /// The plugin that knows where the database is, in place of `url` (ADR-031).
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub provider_resource_id: String,
    #[serde(default)]
    pub connection_purpose: Purpose,
    #[serde(default)]
    pub hooks: Hooks,
    /// Goes before the provider's own rules, field by field.
    #[serde(default)]
    pub schema_rules_override: serde_json::Map<String, serde_json::Value>,
}

/// What the provider does around a deployment.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct Hooks {
    pub pre_deploy_backup: bool,
    pub pre_deploy: bool,
    pub post_deploy: bool,
}

impl Env {
    /// Where the database is, for people: no secret in it.
    pub fn place(&self) -> String {
        match &self.provider {
            Some(p) => format!("{p}: {}", self.provider_resource_id),
            None => mask(&self.url),
        }
    }
}

/// An environment ready to use.
pub struct Link {
    pub url: String,
    pub rules: SchemaRules,
    pub plugin: Option<Plugin>,
    /// The connections the provider advises to stay under.
    pub max_workers: Option<usize>,
}

#[derive(serde::Deserialize)]
struct File {
    environments: Vec<Env>,
}

/// The project's environments, in promotion order.
pub fn load(dir: &str) -> Result<Vec<Env>, String> {
    let path = Path::new(dir).join(".tuskwright/environments.json");
    let text = std::fs::read_to_string(&path).map_err(|_| {
        format!("{dir} has no environments yet: add them in the app (Environments → Edit)")
    })?;
    let f: File = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(f.environments)
}

/// Adds an environment at a provider to the project's file, after the others.
pub fn add_provider(dir: &str, name: &str, provider: &str, resource: &str) -> Result<(), String> {
    if !crate::project::is_project(Path::new(dir)) {
        return Err(format!("{dir} is not a project"));
    }
    let path = Path::new(dir).join(".tuskwright/environments.json");
    // As JSON, to keep what is in there and not known here.
    let mut file: serde_json::Value = match std::fs::read_to_string(&path) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{}: {e}", path.display()))?,
        Err(_) => serde_json::json!({ "environments": [] }),
    };
    let list = file["environments"]
        .as_array_mut()
        .ok_or("no environments in the file")?;
    if list.iter().any(|e| e["name"] == name) {
        return Err(format!("the project has a {name} already"));
    }
    list.push(serde_json::json!({
        "name": name, "provider": provider, "provider_resource_id": resource
    }));
    file["version"] = 2.into();
    let text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    let written = std::fs::create_dir_all(Path::new(dir).join(".tuskwright"))
        .and_then(|()| std::fs::write(&path, text + "\n"));
    written.map_err(|e| format!("{}: {e}", path.display()))
}

pub fn find(envs: &[Env], name: &str) -> Result<Env, String> {
    envs.iter()
        .find(|e| e.name == name)
        .cloned()
        .ok_or_else(|| {
            let names: Vec<&str> = envs.iter().map(|e| e.name.as_str()).collect();
            format!(
                "no environment {name}: the project has {}",
                names.join(", ")
            )
        })
}

fn var_name(env: &str) -> String {
    env.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// Connects the dots for environment `e`: its URL, and what its provider says about it.
/// `purpose`: `None` for the one the project gives.
pub fn link(e: &Env, purpose: Option<Purpose>) -> Result<Link, String> {
    let mut link = Link {
        url: String::new(),
        rules: SchemaRules::default(),
        plugin: None,
        max_workers: None,
    };
    let v = var_name(&e.name);
    let given = std::env::var(format!("TUSKWRIGHT_{v}_URL")).ok();
    if let Some(p) = &e.provider {
        // Also with a URL given: without the rules, a deploy would drop what is the provider's.
        let mut plugin = Plugin::open(p)?;
        link.rules = plugin.rules(&e.provider_resource_id)?;
        if given.is_none() {
            let purpose = purpose.unwrap_or(e.connection_purpose);
            let c = plugin.connect(
                &e.provider_resource_id,
                purpose,
                password(&e.name).as_deref(),
            );
            let c = c.map_err(|why| format!("{}: {why}", e.name))?;
            (link.url, link.max_workers) = (c.postgres_url, c.recommended_max_workers);
        }
        link.plugin = Some(plugin);
    }
    if !e.schema_rules_override.is_empty() {
        let mut all = serde_json::json!(link.rules);
        for (k, v) in &e.schema_rules_override {
            all[k] = v.clone();
        }
        let bad = |why| format!("{}: schema_rules_override: {why}", e.name);
        link.rules = serde_json::from_value(all).map_err(bad)?;
    }
    if link.url.is_empty() {
        link.url = match given {
            Some(url) => url,
            None => saved_url(e, &v)?,
        };
    }
    Ok(link)
}

/// `TUSKWRIGHT_<ENV>_PASSWORD` or `PGPASSWORD`.
pub fn password(env: &str) -> Option<String> {
    let own = std::env::var(format!("TUSKWRIGHT_{}_PASSWORD", var_name(env)));
    own.or_else(|_| std::env::var("PGPASSWORD")).ok()
}

/// The URL in the project, with the password put in when it has none.
fn saved_url(e: &Env, v: &str) -> Result<String, String> {
    if e.url.trim().is_empty() {
        return Err(format!(
            "{} has no connection: set it in the app or with TUSKWRIGHT_{v}_URL",
            e.name
        ));
    }
    Ok(with_password(&e.url, password(&e.name).as_deref()))
}

/// `postgres://user@host/db` with the password put in (percent-encoded), unless it has one.
fn with_password(url: &str, password: Option<&str>) -> String {
    let Some(p) = password else {
        return url.to_owned();
    };
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let Some((user, host)) = rest.split_once('@') else {
        return url.to_owned();
    };
    if user.contains(':') {
        return url.to_owned();
    }
    format!("{scheme}://{user}:{}@{host}", encode(p))
}

/// `s` percent-encoded, as in the user and password of a URL.
pub fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// A URL with its password hidden, for records and messages.
pub fn mask(url: &str) -> String {
    match url
        .split_once("://")
        .and_then(|(s, r)| Some((s, r.split_once('@')?)))
    {
        Some((scheme, (user, host))) => match user.split_once(':') {
            Some((u, _)) => format!("{scheme}://{u}:•••@{host}"),
            None => url.to_owned(),
        },
        None => url.to_owned(),
    }
}

fn safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Now in UTC as `2026-12-07T15:33:54Z`, the stamp the app writes.
pub fn stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// `<stamp>_<env>` of a deployment or snapshot path.
fn stamp_of(path: &str) -> &str {
    let f = path.rsplit('/').next().unwrap_or(path);
    let f = f.strip_suffix(".sql").unwrap_or(f);
    f.strip_suffix(".baseline").unwrap_or(f)
}

fn of_env(all: Vec<String>, env: &str) -> Vec<String> {
    let tail = format!("_{}", safe(env));
    all.into_iter()
        .filter(|p| stamp_of(p).ends_with(&tail))
        .collect()
}

/// The environment's deployments, newest first.
pub fn deployments(dir: &str, env: &str) -> Result<Vec<String>, String> {
    Ok(of_env(crate::workspace::deployments(dir)?, env))
}

/// The environment's snapshots, newest first.
pub fn snapshots(dir: &str, env: &str) -> Result<Vec<String>, String> {
    let root = Path::new(dir).join(SNAPSHOT_DIR);
    let mut all: Vec<String> = std::fs::read_dir(&root)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| format!("{SNAPSHOT_DIR}/{}", e.file_name().to_string_lossy()))
                .filter(|n| n.ends_with(".sql"))
                .collect()
        })
        .unwrap_or_default();
    all.sort_unstable_by(|a, b| b.cmp(a));
    Ok(of_env(all, env))
}

/// The snapshot from just before `deployment`: the newest older one, or its baseline.
pub fn snapshot_before(dir: &str, env: &str, deployment: &str) -> Result<Option<String>, String> {
    let d = stamp_of(deployment);
    Ok(snapshots(dir, env)?
        .into_iter()
        .find(|s| stamp_of(s) < d || (stamp_of(s) == d && s.ends_with(".baseline.sql"))))
}

/// The `-- Commit:` a deployment record names.
pub fn commit_of(dir: &str, deployment: &str) -> Option<String> {
    let text = std::fs::read_to_string(Path::new(dir).join(deployment)).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("-- Commit: "))
        .and_then(|c| c.split_whitespace().next())
        .map(str::to_owned)
}

/// The commit an environment last got.
pub fn current_commit(dir: &str, env: &str) -> Option<String> {
    commit_of(dir, deployments(dir, env).ok()?.first()?)
}

/// `last deployed: <record> (commit c), up to date` or `nothing deployed yet`.
pub fn summary(dir: &str, env: &str, head: Option<&str>) -> Result<String, String> {
    let Some(d) = deployments(dir, env)?.into_iter().next() else {
        return Ok("nothing deployed yet".into());
    };
    let commit = commit_of(dir, &d);
    let behind = match (&commit, head) {
        (Some(c), Some(h)) => match crate::git::behind(dir, c, h) {
            Some(0) => ", up to date".to_owned(),
            Some(n) => format!(", {n} commit(s) behind"),
            None => String::new(),
        },
        _ => String::new(),
    };
    let commit = commit.map(|c| format!(" (commit {c})")).unwrap_or_default();
    Ok(format!("last deployed: {d}{commit}{behind}"))
}

/// Changes made in `env` by hand since its last snapshot, as `changed TABLE s.t` lines.
pub fn drift(dir: &str, env: &str, l: &Link) -> Result<Vec<String>, String> {
    let Some(snap) = snapshots(dir, env)?.into_iter().next() else {
        return Err(format!(
            "{env} has no snapshot yet: deploy to it with Tuskwright first"
        ));
    };
    // The snapshot is A, the database B: "added" means added by hand.
    Ok(crate::workspace::drift_nodes(dir, &snap, &l.url, &l.rules)?
        .into_iter()
        .map(|n| {
            let name = n
                .schema
                .map(|s| format!("{s}.{}", n.name))
                .unwrap_or(n.name);
            format!("{} {} {name}", n.change, n.kind)
        })
        .collect())
}

/// Keeps the schema an environment had before its first deployment.
pub fn ensure_baseline(dir: &str, env: &str, url: &str) -> Result<(), String> {
    if snapshots(dir, env)?.is_empty() {
        crate::workspace::snapshot(
            dir,
            &format!("{}_{}.baseline", safe(&stamp()), safe(env)),
            url,
        )?;
    }
    Ok(())
}

/// Records a deployment as the app does (header with commit and losses), then snapshots the
/// environment. `commit`: `None` for the project's HEAD. Returns the record's path.
pub fn record(
    dir: &str,
    e: &Env,
    url: &str,
    body: &str,
    script: &str,
    commit: Option<String>,
) -> Result<String, String> {
    let at = stamp();
    let commit = commit.unwrap_or_else(|| match crate::git::head(dir) {
        Some((h, true)) => format!("{h} (with changes not committed)"),
        Some((h, false)) => h,
        None => String::new(),
    });
    let project = Path::new(dir)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let shown = if e.url.is_empty() && e.provider.is_none() {
        mask(url)
    } else {
        e.place()
    };
    let mut header = format!(
        "-- Deployed by Tuskwright\n-- Project: {project}\n-- Target: {} ({shown})\n-- At: {at}\n",
        e.name
    );
    if !commit.is_empty() {
        header.push_str(&format!("-- Commit: {commit}\n"));
    }
    for l in crate::danger::losses(script).unwrap_or_default() {
        header.push_str(&format!(
            "-- Lost: {} {}\n",
            l.danger.replacen('_', " ", 1),
            l.object
        ));
    }
    let path = crate::workspace::record_deployment(
        dir,
        &at,
        &e.name,
        &plugins::redact(&format!("{header}\n{body}")),
    )?;
    crate::workspace::snapshot(dir, &format!("{}_{}", safe(&at), safe(&e.name)), url)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_and_names() {
        assert_eq!(
            with_password("postgres://app@db:5432/shop", Some("p@ss w")),
            "postgres://app:p%40ss%20w@db:5432/shop"
        );
        assert_eq!(
            with_password("postgres://app:x@db/shop", Some("y")),
            "postgres://app:x@db/shop"
        );
        assert_eq!(
            mask("postgres://app:secret@db/shop"),
            "postgres://app:•••@db/shop"
        );
        assert_eq!(var_name("pre-prod"), "PRE_PROD");
        assert_eq!(
            stamp_of(".tuskwright/snapshots/2026-12-07T15_33_54Z_develop.baseline.sql"),
            "2026-12-07T15_33_54Z_develop"
        );
        let s = stamp();
        assert!(
            s.len() == 20 && s.ends_with('Z') && s.starts_with("20"),
            "{s}"
        );
    }
}
