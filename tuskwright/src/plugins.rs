//! Provider plugins (ADR-031): programs named `tuskwright-plugin-<provider>` that know a hosted
//! PostgreSQL's own API. The protocol is in `plugins/sdk`; this finds them, talks to them and puts
//! what they say to use. A project names a provider in `.tuskwright/environments.json`.

use crate::model::{Db, Id, Kind};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};
pub use tuskwright_plugin_sdk as sdk;
use tuskwright_plugin_sdk::{Connection, Credentials, Manifest, Purpose, SchemaRules, capability};

pub(crate) const PREFIX: &str = "tuskwright-plugin-";
/// The plugins that come with Tuskwright (`plugins/providers`): name and provider.
pub const OURS: [(&str, &str); 10] = [
    ("aiven", "Aiven"),
    ("aws-rds", "Amazon RDS, Aurora"),
    ("digitalocean", "DigitalOcean"),
    ("gcp-sql", "Google Cloud SQL, AlloyDB"),
    ("neon", "Neon"),
    ("planetscale", "PlanetScale"),
    ("prisma", "Prisma Postgres"),
    ("railway", "Railway"),
    ("render", "Render"),
    ("supabase", "Supabase"),
];
const START: Duration = Duration::from_secs(5);
const CALL: Duration = Duration::from_secs(60);
/// Copying a database for a branch or a backup takes a provider minutes.
const LONG_CALL: Duration = Duration::from_secs(15 * 60);
const STOP: Duration = Duration::from_secs(2);

// ---------------------------------------------------------------------------- secrets

fn secrets() -> std::sync::MutexGuard<'static, Vec<String>> {
    static SECRETS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    let m = SECRETS.get_or_init(Default::default);
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps `s` out of everything `redact` goes over.
fn keep_secret(s: &str) {
    // A short one would blank out ordinary text, and is no secret worth the name.
    if s.len() >= 6 {
        let mut all = secrets();
        if !all.iter().any(|x| x == s) {
            all.push(s.to_owned());
            all.sort_unstable_by_key(|x| std::cmp::Reverse(x.len()));
        }
    }
}

/// `text` without the tokens and passwords plugins were given or gave.
pub fn redact(text: &str) -> String {
    let all = secrets();
    all.iter().fold(text.to_owned(), |t, s| t.replace(s, "•••"))
}

// ---------------------------------------------------------------------------- finding them

/// Whether `s` can name a provider: it comes from a file in the project and ends up in a path.
fn is_name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Where plugins are looked for, first match first. Only absolute folders: a relative one in PATH
/// would let the project folder supply the program.
fn folders() -> Vec<PathBuf> {
    let split = |name| {
        let v = std::env::var_os(name).unwrap_or_default();
        std::env::split_paths(&v).collect::<Vec<_>>()
    };
    let own = crate::pgtools::data("plugins");
    let mut all = split("TUSKWRIGHT_PLUGIN_PATH");
    all.extend(own);
    all.extend(split("PATH"));
    all.retain(|d| d.is_absolute());
    all
}

/// The plugins there are: provider and program.
pub fn installed() -> BTreeMap<String, PathBuf> {
    let mut found = BTreeMap::new();
    for dir in folders() {
        for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let file = f.file_name().to_string_lossy().into_owned();
            let name = file.strip_suffix(std::env::consts::EXE_SUFFIX);
            let name = name.and_then(|n| n.strip_prefix(PREFIX));
            if let Some(n) = name.filter(|n| is_name(n))
                && f.path().is_file()
            {
                found.entry(n.to_owned()).or_insert(f.path());
            }
        }
    }
    found
}

// ---------------------------------------------------------------------------- talking to one

/// A plugin at work. One call at a time; it is told to stop when this is dropped.
pub struct Plugin {
    pub manifest: Manifest,
    child: Child,
    stdin: Option<ChildStdin>,
    replies: Receiver<String>,
    /// The last lines it wrote to standard error.
    said: Arc<Mutex<VecDeque<String>>>,
    /// Ends when standard error does.
    listening: Option<std::thread::JoinHandle<()>>,
    calls: u64,
}

impl Plugin {
    /// Starts the plugin for `provider`.
    pub fn open(provider: &str) -> Result<Plugin, String> {
        if !is_name(provider) {
            return Err(format!("{provider:?} is not the name of a provider"));
        }
        let path = installed().remove(provider).ok_or_else(|| {
            if OURS.iter().any(|(n, _)| *n == provider) {
                format!(
                    "the {provider} plugin is not installed: tuskwright install plugin {provider}"
                )
            } else {
                format!(
                    "no plugin for {provider}: put {PREFIX}{provider} in a folder of \
                     TUSKWRIGHT_PLUGIN_PATH or PATH"
                )
            }
        })?;
        Self::start(&path)
    }

    pub fn start(path: &Path) -> Result<Plugin, String> {
        let mut c = crate::live::command(&path.to_string_lossy());
        // What other environments connect with is no business of this one.
        for (name, _) in std::env::vars_os() {
            let n = name.to_string_lossy();
            if n.starts_with("TUSKWRIGHT_") || n == "PGPASSWORD" {
                c.env_remove(&name);
            }
        }
        let mut child = c
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let (send, replies) = channel();
        let said = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(out) = child.stdout.take() {
            std::thread::spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if send.send(line).is_err() {
                        break;
                    }
                }
            });
        }
        let listening = child.stderr.take().map(|err| {
            let said = said.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    let mut s = said.lock().unwrap_or_else(PoisonError::into_inner);
                    s.push_back(line);
                    if s.len() > 5 {
                        s.pop_front();
                    }
                }
            })
        });
        let mut p = Plugin {
            manifest: Manifest {
                name: String::new(),
                display_name: path.display().to_string(),
                version: String::new(),
                capabilities: vec![],
                auth_schema: vec![],
            },
            stdin: child.stdin.take(),
            child,
            replies,
            said,
            listening,
            calls: 0,
        };
        let me = json!({
            "host_version": env!("CARGO_PKG_VERSION"),
            "protocol_version": sdk::PROTOCOL_VERSION,
        });
        p.manifest = p.call("plugin.manifest", me, START)?;
        Ok(p)
    }

    pub fn can(&self, capability: &str) -> bool {
        self.manifest.capabilities.iter().any(|c| c == capability)
    }

    /// One call, tried again when the provider says there were too many.
    pub fn call<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> Result<T, String> {
        let end = Instant::now() + limit;
        loop {
            let e = match self.call_once(method, &params, end)? {
                Ok(v) => {
                    return serde_json::from_value(v)
                        .map_err(|e| self.failed(method, &format!("unexpected reply: {e}")));
                }
                Err(e) => e,
            };
            if e.code == sdk::Error::RATE_LIMITED {
                let ms = e.data.as_ref().and_then(|d| d["retry_after_ms"].as_u64());
                let wait = Duration::from_millis(ms.unwrap_or(1000).max(10));
                if Instant::now() + wait < end {
                    std::thread::sleep(wait);
                    continue;
                }
            }
            let hint = match e.code {
                sdk::Error::AUTH_REQUIRED => self.how_to_sign_in(),
                _ => String::new(),
            };
            return Err(self.failed(method, &format!("{}{hint}", e.message)));
        }
    }

    fn call_once(
        &mut self,
        method: &str,
        params: &Value,
        end: Instant,
    ) -> Result<Result<Value, sdk::Error>, String> {
        self.calls += 1;
        let id = self.calls;
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if let Some(i) = &mut self.stdin {
            // A plugin that is gone shows below, with what it said last.
            let _ = writeln!(i, "{line}").and_then(|()| i.flush());
        }
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.replies.recv_timeout(left) {
                Ok(line) => {
                    // Not a reply to this call: noise, or one that came too late.
                    let Ok(mut v) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if v["id"] != id {
                        continue;
                    }
                    if v["error"].is_object() {
                        return serde_json::from_value(v["error"].take())
                            .map(Err)
                            .map_err(|e| self.failed(method, &e.to_string()));
                    }
                    return Ok(Ok(v["result"].take()));
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(self.failed(method, "no reply in time"));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    // Its last words, unless a program it started keeps standard error open.
                    let end = Instant::now() + STOP;
                    while self.listening.as_ref().is_some_and(|l| !l.is_finished())
                        && Instant::now() < end
                    {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    return Err(self.failed(method, "the plugin stopped"));
                }
            }
        }
    }

    fn failed(&self, method: &str, why: &str) -> String {
        let said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        let said: String = said.iter().map(|l| format!("\n  {l}")).collect();
        redact(&format!(
            "{} ({method}): {why}{said}",
            self.manifest.display_name
        ))
    }

    /// The variables that hold `field`, first match first.
    fn variables(&self, field: &sdk::AuthField) -> Vec<String> {
        let upper = |s: &str| s.to_ascii_uppercase().replace('-', "_");
        let own = format!(
            "TUSKWRIGHT_PLUGIN_{}_{}",
            upper(&self.manifest.name),
            upper(&field.key)
        );
        std::iter::once(own).chain(field.env_var.clone()).collect()
    }

    /// ` (set …)`: what the plugin needs, else what secrets it takes. One that works through the
    /// provider's own program has neither, and says itself what to do.
    fn how_to_sign_in(&self) -> String {
        let names = |wanted: fn(&sdk::AuthField) -> bool| {
            let fields = self.manifest.auth_schema.iter().filter(|f| wanted(f));
            fields
                .filter_map(|f| self.variables(f).pop())
                .collect::<Vec<_>>()
        };
        match (names(|f| f.required), names(|f| f.kind == "secret")) {
            (all, _) if !all.is_empty() => format!(" (set {})", all.join(" and ")),
            (_, any) if !any.is_empty() => format!(" (set {})", any.join(" or ")),
            _ => String::new(),
        }
    }

    /// The credentials in the environment, or which are missing.
    pub fn credentials(&self) -> Result<Credentials, String> {
        let mut found = Credentials::new();
        for f in &self.manifest.auth_schema {
            let vars = self.variables(f);
            let value = vars.iter().find_map(|v| std::env::var(v).ok());
            match value.filter(|v| !v.is_empty()) {
                Some(v) => {
                    if f.kind == "secret" {
                        keep_secret(&v);
                    }
                    found.insert(f.key.clone(), v.into());
                }
                None if f.required => {
                    return Err(format!(
                        "{} needs its {}: set {}",
                        self.manifest.display_name,
                        f.label,
                        vars.last().map_or("", String::as_str)
                    ));
                }
                None => {}
            }
        }
        Ok(found)
    }

    /// A call that takes the credentials.
    pub fn signed<T: DeserializeOwned>(
        &mut self,
        method: &str,
        mut params: Value,
        limit: Duration,
    ) -> Result<T, String> {
        params["credentials"] = Value::Object(self.credentials()?);
        self.call(method, params, limit)
    }

    pub fn account(&mut self) -> Result<sdk::Account, String> {
        self.signed("auth.validate", json!({}), CALL)
    }

    pub fn instances(&mut self) -> Result<Vec<sdk::Instance>, String> {
        #[derive(serde::Deserialize)]
        struct List {
            instances: Vec<sdk::Instance>,
        }
        let l: List = self.signed("instances.list", json!({}), CALL)?;
        Ok(l.instances)
    }

    /// The URL to reach `resource` with. `password` goes where the provider does not know it.
    pub fn connect(
        &mut self,
        resource: &str,
        purpose: Purpose,
        password: Option<&str>,
    ) -> Result<Connection, String> {
        let params = json!({ "resource_id": resource, "purpose": purpose });
        let mut c: Connection = self.signed("connection.resolve", params, CALL)?;
        if !crate::live::is_url(&c.postgres_url) {
            return Err(self.failed("connection.resolve", "not a postgres:// URL"));
        }
        if c.requires_db_password || c.postgres_url.contains(sdk::PASSWORD_PLACEHOLDER) {
            let Some(p) = password else {
                return Err(format!(
                    "{} does not give out the password of {resource}: set \
                     TUSKWRIGHT_<ENV>_PASSWORD, or TUSKWRIGHT_SANDBOX_PASSWORD for a sandbox \
                     named by its provider",
                    self.manifest.display_name
                ));
            };
            keep_secret(p);
            c.postgres_url = c
                .postgres_url
                .replace(sdk::PASSWORD_PLACEHOLDER, &crate::envs::encode(p));
        }
        // As it is in the URL, and as an error may repeat it.
        let user = c
            .postgres_url
            .split_once("://")
            .and_then(|(_, r)| r.split_once('@'));
        if let Some((_, p)) = user.and_then(|(u, _)| u.split_once(':')) {
            keep_secret(p);
            keep_secret(&percent_encoding::percent_decode_str(p).decode_utf8_lossy());
        }
        Ok(c)
    }

    pub fn rules(&mut self, resource: &str) -> Result<SchemaRules, String> {
        if !self.can(capability::RULES) {
            return Ok(SchemaRules::default());
        }
        self.call("schema.rules", json!({ "resource_id": resource }), CALL)
    }

    pub fn create_branch(&mut self, source: &str, name: &str) -> Result<sdk::Branch, String> {
        let params = json!({
            "source_resource_id": source, "branch_name": name, "ephemeral": true
        });
        self.signed("branch.create", params, LONG_CALL)
    }

    pub fn delete_branch(&mut self, resource: &str) -> Result<(), String> {
        let done: Value = self.signed(
            "branch.delete",
            json!({ "resource_id": resource }),
            LONG_CALL,
        )?;
        drop(done);
        Ok(())
    }

    pub fn backup(&mut self, resource: &str, label: &str) -> Result<sdk::Backup, String> {
        let params = json!({ "resource_id": resource, "label": label });
        self.signed("backup.create", params, LONG_CALL)
    }

    /// `deploy.pre_hook` or `deploy.post_hook`.
    pub fn hook(&mut self, method: &str, d: &sdk::Deployment) -> Result<Vec<String>, String> {
        let m: sdk::Messages = self.signed(method, json!(d), CALL)?;
        Ok(m.messages.iter().map(|m| redact(m)).collect())
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        if let Some(mut i) = self.stdin.take() {
            let bye =
                json!({ "jsonrpc": "2.0", "id": self.calls + 1, "method": "plugin.shutdown" });
            let _ = writeln!(i, "{bye}").and_then(|()| i.flush());
        }
        let end = Instant::now() + STOP;
        while Instant::now() < end {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------------------------------------------------------------------- schema rules

fn matches(patterns: &[String], name: &str) -> bool {
    patterns.iter().any(|p| match p.strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => p == name,
    })
}

/// Takes what is the provider's own out of `db`. Done to both sides of a comparison, it is
/// neither shown nor changed.
pub fn apply(rules: &SchemaRules, db: &mut Db) {
    let children: Vec<Id> = db.obj(0).children.clone();
    for id in children {
        let o = db.obj(id);
        let gone = match o.kind {
            Kind::Schema => {
                matches(&rules.exclude_schemas, &o.name)
                    || !rules.include_schemas.is_empty()
                        && !matches(&rules.include_schemas, &o.name)
            }
            Kind::Extension => matches(&rules.exclude_extensions, &o.name),
            _ => false,
        };
        if gone {
            db.remove_child(0, id);
            if db.default_schema == Some(id) {
                db.default_schema = None;
            }
            continue;
        }
        for table in db.obj(id).children.clone() {
            let o = db.obj(table);
            if o.kind == Kind::Table && matches(&rules.exclude_tables, &o.name) {
                db.remove_child(id, table);
            }
        }
    }
    let of = |role: &str| matches(&rules.exclude_roles, role.trim_matches('"'));
    for o in &mut db.objs {
        if rules.ignore_owners || o.owner.as_deref().is_some_and(of) {
            o.owner = None;
        }
        if rules.ignore_privileges {
            o.privileges.clear();
        }
        o.privileges.retain(|p| !of(&p.role));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_leave_out_what_is_the_providers() {
        let sql = "CREATE SCHEMA auth; CREATE TABLE auth.users (id uuid);
            CREATE SCHEMA internal_a; CREATE SCHEMA internals;
            CREATE TABLE public.t (id integer);
            ALTER TABLE public.t OWNER TO boss;
            GRANT SELECT ON TABLE public.t TO anon; GRANT SELECT ON TABLE public.t TO app;";
        let left = |rules: &SchemaRules| {
            let mut db = crate::loader::load(sql, &Default::default()).unwrap();
            apply(rules, &mut db);
            crate::diff_dbs(&Db::new(), &db, &Default::default())
        };
        let all = left(&SchemaRules::default());
        for s in ["auth.users", "internal_a", "boss", "anon", "TO app"] {
            assert!(all.contains(s), "{s}: {all}");
        }
        let names = |n: &[&str]| n.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let some = left(&SchemaRules {
            exclude_schemas: names(&["auth", "internal_*"]),
            exclude_roles: names(&["anon"]),
            ignore_owners: true,
            ..Default::default()
        });
        for s in ["auth", "internal_a", "boss", "anon"] {
            assert!(!some.contains(s), "{s}: {some}");
        }
        for s in ["SCHEMA internals", "TABLE public.t", "TO app"] {
            assert!(some.contains(s), "{s}: {some}");
        }
        // A provider's role as the owner says nothing about the project; another does.
        let sql = "CREATE TABLE public.t (id integer); ALTER TABLE public.t OWNER TO avnadmin;
            CREATE TABLE public.mine (id integer); ALTER TABLE public.mine OWNER TO app;
            CREATE TABLE public._prisma_migrations (id integer);";
        let mut db = crate::loader::load(sql, &Default::default()).unwrap();
        let rules = SchemaRules {
            exclude_roles: names(&["avnadmin"]),
            exclude_tables: names(&["_prisma_*"]),
            ..Default::default()
        };
        apply(&rules, &mut db);
        let some_owners = crate::diff_dbs(&Db::new(), &db, &Default::default());
        assert!(
            some_owners.contains("OWNER TO app")
                && some_owners.contains("CREATE TABLE public.t")
                && !some_owners.contains("avnadmin")
                && !some_owners.contains("_prisma_migrations"),
            "{some_owners}"
        );
        let only = left(&SchemaRules {
            include_schemas: names(&["public"]),
            ignore_privileges: true,
            ..Default::default()
        });
        assert!(
            only.contains("public.t")
                && !only.contains("auth")
                && !only.contains("internal")
                && !only.contains("GRANT"),
            "{only}"
        );
    }

    #[test]
    fn a_provider_is_named_by_a_plain_word() {
        assert!(is_name("aws-rds"));
        for n in ["", "../x", "a/b", "a b", "Neon", "a\\b", "x.exe"] {
            assert!(!is_name(n) && Plugin::open(n).is_err(), "{n}");
        }
    }
}
