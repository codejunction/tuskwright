//! What the plugins in `src/bin` share: calls to a provider's API or its command-line program,
//! waiting for what takes a while, and the few checks each of them needs.

use serde_json::{Value, json};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
pub use tuskwright_plugin_sdk::*;

pub type Reply<T> = Result<T, Error>;

pub fn internal(why: impl Into<String>) -> Error {
    Error::new(Error::INTERNAL, why)
}
pub fn invalid(why: impl Into<String>) -> Error {
    Error::new(Error::INVALID_PARAMS, why)
}
pub fn not_found(why: impl Into<String>) -> Error {
    Error::new(Error::NOT_FOUND, why)
}

// ---------------------------------------------------------------------------- JSON

/// A string or number as text; empty when there is none.
pub fn text(v: &Value) -> String {
    some(v).unwrap_or_default()
}

pub fn some(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub fn list(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

/// A credential; empty when it was not given.
pub fn given<'a>(c: &'a Credentials, key: &str) -> &'a str {
    c.get(key).and_then(Value::as_str).unwrap_or_default()
}

// ---------------------------------------------------------------------------- manifests

pub fn manifest(
    name: &str,
    display_name: &str,
    capabilities: &[&str],
    auth_schema: Vec<AuthField>,
) -> Manifest {
    Manifest {
        name: name.into(),
        display_name: display_name.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        capabilities: names(capabilities),
        auth_schema,
    }
}

fn field(key: &str, label: &str, kind: &str, required: bool, var: Option<&str>) -> AuthField {
    AuthField {
        key: key.into(),
        label: label.into(),
        kind: kind.into(),
        required,
        env_var: var.map(str::to_owned),
    }
}

/// The token a provider cannot do without.
pub fn token(label: &str, var: &str) -> AuthField {
    field("token", label, "secret", true, Some(var))
}
pub fn optional_secret(key: &str, label: &str, var: &str) -> AuthField {
    field(key, label, "secret", false, Some(var))
}
/// `var`: the provider's own name for it, if it has one.
pub fn optional(key: &str, label: &str, var: Option<&str>) -> AuthField {
    field(key, label, "string", false, var)
}

pub fn names(n: &[&str]) -> Vec<String> {
    n.iter().map(|s| (*s).to_owned()).collect()
}

// ---------------------------------------------------------------------------- HTTP

/// An id or name for a path, a query or a connection URL.
pub fn encode(s: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.~".contains(&b);
    s.bytes()
        .map(|b| match plain(b) {
            true => (b as char).to_string(),
            false => format!("%{b:02X}"),
        })
        .collect()
}

pub struct Api {
    /// The provider, for messages.
    name: &'static str,
    base: String,
    agent: ureq::Agent,
}

impl Api {
    /// `var` replaces the address, for tests.
    pub fn new(name: &'static str, var: &str, base: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent(concat!("tuskwright-plugins/", env!("CARGO_PKG_VERSION")))
            .build();
        Self {
            name,
            base: std::env::var(var).unwrap_or(base.into()),
            agent: config.into(),
        }
    }

    /// One request, with `auth` as its header.
    pub fn call(
        &self,
        auth: (&str, &str),
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Reply<Value> {
        let url = format!("{}{path}", self.base);
        let sent = match method {
            "POST" => self
                .agent
                .post(&url)
                .header(auth.0, auth.1)
                .send_json(body.unwrap_or(json!({}))),
            "DELETE" => self.agent.delete(&url).header(auth.0, auth.1).call(),
            _ => self.agent.get(&url).header(auth.0, auth.1).call(),
        };
        let mut r = sent.map_err(|e| internal(format!("the {} API: {e}", self.name)))?;
        let status = r.status().as_u16();
        let wait = r
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
        let body: Value = r.body_mut().read_json().unwrap_or_default();
        match status {
            200..=299 => Ok(body),
            401 => Err(Error::new(
                Error::AUTH_REQUIRED,
                format!("{} does not accept this token", self.name),
            )),
            404 => Err(not_found(format!("{}: {}", self.name, reason(&body)))),
            // Turned away before anything was done, so safe to repeat.
            423 | 429 => Err(Error::rate_limited(wait.map_or(2000, |s| s * 1000))),
            503 if method == "GET" => Err(Error::rate_limited(wait.map_or(2000, |s| s * 1000))),
            _ => Err(internal(format!(
                "the {} API: {status}, {}",
                self.name,
                reason(&body)
            ))),
        }
    }
}

/// Why a call failed, in whichever place the provider says it.
fn reason(body: &Value) -> String {
    let places = [
        "/message",
        "/error/message",
        "/errors/0/message",
        "/error",
        "/errors/0",
    ];
    let found = places.iter().find_map(|p| some(body.pointer(p)?));
    found.unwrap_or("no reason given".into())
}

// ---------------------------------------------------------------------------- programs

/// Runs a provider's own command-line program and gives what it prints.
pub fn run(program: &str, args: &[&str]) -> Reply<String> {
    // Google's is a batch file on Windows.
    let file = if cfg!(windows) && program == "gcloud" {
        "gcloud.cmd"
    } else {
        program
    };
    let out = Command::new(file)
        .args(args)
        .env("AWS_PAGER", "")
        .stdin(Stdio::null())
        .output();
    let out = out.map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => internal(format!(
            "this plugin works through {program}, which is not installed"
        )),
        _ => internal(format!("{program}: {e}")),
    })?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let why = format!("{program}: {}", said.trim());
    let has = |words: &[&str]| words.iter().any(|w| said.contains(w));
    Err(if has(&["Throttling", "Rate exceeded", "RATE_LIMIT"]) {
        Error::rate_limited(2000)
    } else if has(&[
        "Unable to locate credentials",
        "ExpiredToken",
        "InvalidClientTokenId",
        "UnrecognizedClient",
        "sso login",
        "gcloud auth login",
    ]) {
        Error::new(Error::AUTH_REQUIRED, why)
    } else if has(&["NotFound", "NOT_FOUND", "does not exist"]) {
        not_found(why)
    } else {
        internal(why)
    })
}

/// `s`, if it can be an argument: resources come from a project's file, and one that starts with
/// a dash would be an option.
pub fn argument(s: &str) -> Reply<&str> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.:".contains(&b);
    if s.is_empty() || s.starts_with('-') || !s.bytes().all(plain) {
        return Err(invalid(format!("{s:?} is not a name")));
    }
    Ok(s)
}

/// `label` as the big clouds name things: small letters, digits and single dashes.
pub fn slug(label: &str) -> String {
    let lower = label.to_ascii_lowercase();
    let words = lower.split(|c: char| !c.is_ascii_alphanumeric());
    let words: Vec<&str> = words.filter(|w| !w.is_empty()).collect();
    words.join("-")
}

// ---------------------------------------------------------------------------- connections

/// A connection URL. Without a password it has the place Tuskwright puts one in.
pub fn url(user: &str, password: Option<&str>, host: &str, port: &str, database: &str) -> String {
    let password = password.map_or(PASSWORD_PLACEHOLDER.to_owned(), encode);
    format!(
        "postgresql://{}:{password}@{host}:{port}/{}?sslmode=require",
        encode(user),
        encode(database)
    )
}

/// `url` with another database, if one is named.
pub fn with_database(url: &str, database: Option<&str>) -> String {
    let Some(d) = database else {
        return url.to_owned();
    };
    let host = url
        .rfind('@')
        .or_else(|| url.find("//").map(|i| i + 1))
        .map_or(0, |i| i + 1);
    let end = url[host..].find(['/', '?']).map_or(url.len(), |i| host + i);
    let query = url[end..].find('?').map_or("", |i| &url[end + i..]);
    format!("{}/{}{query}", &url[..end], encode(d))
}

pub fn connection(postgres_url: String) -> Connection {
    Connection {
        requires_db_password: postgres_url.contains(PASSWORD_PLACEHOLDER),
        postgres_url,
        ttl_seconds: None,
        supports_replication_role: false,
        recommended_max_workers: None,
    }
}

/// `<main>[/<rest>]`.
pub fn split(resource: &str) -> (&str, Option<&str>) {
    match resource.split_once('/') {
        Some((a, b)) if !b.is_empty() => (a, Some(b)),
        _ => (resource.trim_end_matches('/'), None),
    }
}

// ---------------------------------------------------------------------------- branches

/// What Tuskwright calls the branches it makes for a test. No other is ever deleted, whatever a
/// call asks for: with some providers a branch is a server like any other.
pub const TEST_BRANCH: &str = "tw-test-";

pub fn made_for_a_test(name: &str) -> Reply<()> {
    match name.starts_with(TEST_BRANCH) {
        true => Ok(()),
        false => Err(invalid(format!(
            "{name:?} was not made by Tuskwright: not deleted"
        ))),
    }
}

/// Less than the 15 minutes Tuskwright waits, so there is time to clean up.
const PATIENCE: Duration = Duration::from_secs(13 * 60);

/// Asks until there is an answer. `ask` gives `None` for "not yet" and an error to give up; one
/// failed call is no reason to, as what it asks for exists.
pub fn wait<T>(what: &str, mut ask: impl FnMut() -> Reply<Option<T>>) -> Reply<T> {
    let end = Instant::now() + PATIENCE;
    let mut pause = 1;
    let mut failures = 0;
    loop {
        match ask() {
            Ok(Some(v)) => return Ok(v),
            Ok(None) => failures = 0,
            Err(e) if e.code == Error::RATE_LIMITED => {}
            Err(e) if failures >= 5 || e.code == Error::INVALID_PARAMS => {
                return Err(internal(e.message));
            }
            Err(_) => failures += 1,
        }
        if Instant::now() + Duration::from_secs(pause) > end {
            return Err(internal(format!("{what} was not ready in time")));
        }
        std::thread::sleep(Duration::from_secs(pause));
        pause = (pause * 2).min(10);
    }
}

/// The branch `resource_id`, once it is `ready`; else it is deleted again.
pub fn branch(
    resource_id: String,
    ready: Reply<()>,
    delete: impl FnOnce(&str) -> Reply<()>,
) -> Reply<Branch> {
    let Err(e) = ready else {
        return Ok(Branch {
            resource_id,
            status: "ready".into(),
            expires_in_seconds: None,
        });
    };
    let left = match delete(&resource_id) {
        Ok(()) => String::new(),
        Err(_) => format!("; {resource_id} is left to delete"),
    };
    // Never one that says to try again: that would make another branch.
    Err(internal(format!("{}{left}", e.message)))
}

pub fn now() -> u64 {
    std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = url("a b", None, "h", "5432", "d");
        assert_eq!(u, "postgresql://a%20b:[DB_PASS]@h:5432/d?sslmode=require");
        assert!(connection(u).requires_db_password);
        let u = url("u", Some("p/w@"), "h", "1", "d");
        assert_eq!(
            with_database(&u, Some("x y")),
            "postgresql://u:p%2Fw%40@h:1/x%20y?sslmode=require"
        );
        assert_eq!(with_database("postgres://h", Some("x")), "postgres://h/x");
        assert_eq!(with_database(&u, None), u);
    }

    #[test]
    fn an_option_is_no_argument() {
        for s in ["", "--profile", "-x", "a b", "a;b", "a/b", "$(x)", "a=b"] {
            assert!(argument(s).is_err(), "{s}");
        }
        assert!(argument("eu-west-1").is_ok());
    }

    #[test]
    fn a_branch_that_fails_is_deleted_and_not_tried_again() {
        let mut gone = false;
        let e = branch("b".into(), Err(Error::rate_limited(1)), |_| {
            gone = true;
            Err(internal("no"))
        });
        let e = e.unwrap_err();
        assert!(gone && e.code == Error::INTERNAL && e.message.contains("b is left"));
    }
}
