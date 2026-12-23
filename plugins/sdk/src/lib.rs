//! The protocol between Tuskwright and its provider plugins (ADR-031): JSON-RPC 2.0, one message
//! per line, on the plugin's standard input and output. A plugin is a program named
//! `tuskwright-plugin-<provider>`, in any language; one in Rust implements [`Provider`] and calls
//! [`serve`]. Standard error is for people: Tuskwright shows its last lines when a call fails.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};

pub const PROTOCOL_VERSION: &str = "1.0";

/// The values of the manifest's `auth_schema`, by key.
pub type Credentials = Map<String, Value>;

/// Capabilities a manifest can name; without one, Tuskwright does not make the calls it stands for.
pub mod capability {
    pub const AUTH: &str = "auth";
    pub const INSTANCES: &str = "discover_instances";
    pub const CONNECTION: &str = "resolve_connection";
    pub const RULES: &str = "schema_rules";
    pub const BRANCHES: &str = "branching";
    pub const BACKUPS: &str = "backups";
    pub const HOOKS: &str = "deploy_hooks";
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub name: String,
    pub display_name: String,
    pub version: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub auth_schema: Vec<AuthField>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthField {
    pub key: String,
    pub label: String,
    /// `secret` or `string`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub env_var: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Account {
    pub valid: bool,
    #[serde(default)]
    pub account_label: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Instance {
    pub resource_id: String,
    pub name: String,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub pg_version: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub is_branch: bool,
    #[serde(default)]
    pub parent_resource_id: Option<String>,
    #[serde(default)]
    pub metadata: Value,
}

/// What a connection is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// Scripts, in transactions: not through a transaction pooler.
    #[default]
    Ddl,
    /// `pg_dump`.
    Dump,
    /// Copying rows out: a read replica when there is one.
    BulkRead,
    /// Queries people and agents run.
    Query,
}

/// Where the database's password goes in [`Connection::postgres_url`].
pub const PASSWORD_PLACEHOLDER: &str = "[DB_PASS]";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Connection {
    pub postgres_url: String,
    /// The URL has [`PASSWORD_PLACEHOLDER`] for Tuskwright to fill in.
    #[serde(default)]
    pub requires_db_password: bool,
    #[serde(default)]
    pub ttl_seconds: Option<u64>,
    #[serde(default)]
    pub supports_replication_role: bool,
    #[serde(default)]
    pub recommended_max_workers: Option<usize>,
}

/// What of a database is the provider's own, and so left out of comparisons. A name can end in `*`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SchemaRules {
    /// When not empty, only these.
    pub include_schemas: Vec<String>,
    pub exclude_schemas: Vec<String>,
    /// Tables, by name in any schema.
    pub exclude_tables: Vec<String>,
    pub exclude_extensions: Vec<String>,
    /// Roles whose privileges are left out, and which are not shown as owners.
    pub exclude_roles: Vec<String>,
    pub ignore_owners: bool,
    pub ignore_privileges: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Branch {
    pub resource_id: String,
    pub status: String,
    #[serde(default)]
    pub expires_in_seconds: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Backup {
    pub backup_id: String,
    pub status: String,
}

/// The database a deployment went to, and what it changed there.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Deployment {
    pub resource_id: String,
    pub postgres_url: String,
    #[serde(default)]
    pub applied_objects: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Messages {
    #[serde(default)]
    pub messages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Error {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl Error {
    pub const AUTH_REQUIRED: i64 = -32001;
    pub const NOT_FOUND: i64 = -32002;
    pub const UNSUPPORTED: i64 = -32003;
    pub const RATE_LIMITED: i64 = -32004;
    pub const POOLER_INCOMPATIBLE: i64 = -32005;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL: i64 = -32603;

    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// Too many requests; Tuskwright tries again after `ms`.
    pub fn rate_limited(ms: u64) -> Self {
        Self {
            data: Some(json!({ "retry_after_ms": ms })),
            ..Self::new(Self::RATE_LIMITED, "too many requests")
        }
    }
}

type Reply<T> = Result<T, Error>;

fn unsupported<T>(what: &str) -> Reply<T> {
    let why = format!("this plugin has no {what}");
    Err(Error::new(Error::UNSUPPORTED, why))
}

/// A provider. Implement what its manifest names; the rest answers that it is not supported.
#[allow(unused_variables)]
pub trait Provider {
    fn manifest(&self) -> Manifest;
    fn validate(&self, c: &Credentials) -> Reply<Account> {
        unsupported("credentials to check")
    }
    fn instances(&self, c: &Credentials) -> Reply<Vec<Instance>> {
        unsupported("list of databases")
    }
    fn connection(&self, c: &Credentials, resource: &str, purpose: Purpose) -> Reply<Connection> {
        unsupported("connections")
    }
    fn rules(&self, resource: &str) -> Reply<SchemaRules> {
        unsupported("schema rules")
    }
    fn create_branch(&self, c: &Credentials, source: &str, name: &str) -> Reply<Branch> {
        unsupported("branches")
    }
    /// Deletes a branch. Tuskwright only asks for ones it has created itself.
    fn delete_branch(&self, c: &Credentials, resource: &str) -> Reply<()> {
        unsupported("branches")
    }
    fn backup(&self, c: &Credentials, resource: &str, label: &str) -> Reply<Backup> {
        unsupported("backups")
    }
    fn before_deploy(&self, c: &Credentials, d: &Deployment) -> Reply<Messages> {
        unsupported("deploy hooks")
    }
    fn after_deploy(&self, c: &Credentials, d: &Deployment) -> Reply<Messages> {
        unsupported("deploy hooks")
    }
}

fn field<T: DeserializeOwned>(params: &Value, name: &str) -> Reply<T> {
    serde_json::from_value(params[name].clone())
        .map_err(|e| Error::new(Error::INVALID_PARAMS, format!("{name}: {e}")))
}

fn answer(p: &dyn Provider, method: &str, params: &Value) -> Reply<Value> {
    let credentials = || {
        params["credentials"]
            .as_object()
            .cloned()
            .unwrap_or_default()
    };
    let resource = || field::<String>(params, "resource_id");
    let deployment = || {
        serde_json::from_value::<Deployment>(params.clone())
            .map_err(|e| Error::new(Error::INVALID_PARAMS, e.to_string()))
    };
    let value = |v: Result<Value, serde_json::Error>| {
        v.map_err(|e| Error::new(Error::INTERNAL, e.to_string()))
    };
    use serde_json::to_value;
    match method {
        "plugin.manifest" => value(to_value(p.manifest())),
        "auth.validate" => value(to_value(p.validate(&credentials())?)),
        "instances.list" => Ok(json!({ "instances": p.instances(&credentials())? })),
        "connection.resolve" => value(to_value(p.connection(
            &credentials(),
            &resource()?,
            field(params, "purpose")?,
        )?)),
        "schema.rules" => value(to_value(p.rules(&resource()?)?)),
        "branch.create" => value(to_value(p.create_branch(
            &credentials(),
            &field::<String>(params, "source_resource_id")?,
            &field::<String>(params, "branch_name")?,
        )?)),
        "branch.delete" => p
            .delete_branch(&credentials(), &resource()?)
            .map(|()| json!({})),
        "backup.create" => value(to_value(p.backup(
            &credentials(),
            &resource()?,
            &field::<String>(params, "label")?,
        )?)),
        "deploy.pre_hook" => value(to_value(p.before_deploy(&credentials(), &deployment()?)?)),
        "deploy.post_hook" => value(to_value(p.after_deploy(&credentials(), &deployment()?)?)),
        m => Err(Error::new(-32601, format!("no method {m}"))),
    }
}

/// Answers Tuskwright's calls until it says `plugin.shutdown` or closes standard input.
pub fn serve(p: &dyn Provider) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        let id = msg["id"].clone();
        let method = msg["method"].as_str().unwrap_or("");
        let reply = match method {
            "plugin.shutdown" => Ok(json!({})),
            _ => answer(p, method, &msg["params"]),
        };
        if !id.is_null() {
            let (key, value) = match reply {
                Ok(v) => ("result", v),
                Err(e) => ("error", json!(e)),
            };
            writeln!(out, "{}", json!({ "jsonrpc": "2.0", "id": id, key: value }))?;
            out.flush()?;
        }
        if method == "plugin.shutdown" {
            break;
        }
    }
    Ok(())
}
