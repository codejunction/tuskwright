//! Live databases (ADR-008, ADR-016): reading a schema through `pg_dump --schema-only` and
//! running scripts through tokio-postgres, with TLS by rustls when the URL asks for it.

use crate::Error;
use crate::model::Db;
use crate::settings::Settings;
use std::process::Command;

/// Whether a source string names a database rather than a file or directory.
pub fn is_url(s: &str) -> bool {
    s.starts_with("postgres://") || s.starts_with("postgresql://")
}

/// The `pg_dump` to run: `TUSKWRIGHT_PG_DUMP`, else `pg_dump` on PATH.
fn pg_dump() -> String {
    std::env::var("TUSKWRIGHT_PG_DUMP").unwrap_or_else(|_| "pg_dump".to_owned())
}

/// The schema of a live database as `pg_dump --schema-only` writes it, without psql
/// meta-commands (`\restrict`, `\unrestrict`).
pub fn dump_schema(url: &str) -> Result<String, Error> {
    let out = Command::new(pg_dump())
        .args(["--schema-only", "--no-password", "--dbname", url])
        .output()
        .map_err(|e| {
            Error::Load(format!(
                "cannot run {}: {e} (set TUSKWRIGHT_PG_DUMP)",
                pg_dump()
            ))
        })?;
    if !out.status.success() {
        return Err(Error::Load(format!(
            "pg_dump failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let text = String::from_utf8(out.stdout).map_err(|e| Error::Load(e.to_string()))?;
    Ok(text
        .lines()
        .filter(|l| !l.starts_with('\\'))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Loads a live database's schema into the model.
pub fn load(url: &str, settings: &Settings) -> Result<Db, Error> {
    crate::loader::load(&dump_schema(url)?, settings)
}

fn tls() -> Result<tokio_postgres_rustls::MakeRustlsConnect, Error> {
    let mut roots = rustls::RootCertStore::empty();
    for cert in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(cert);
    }
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Load(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(tokio_postgres_rustls::MakeRustlsConnect::new(config))
}

/// Runs a script on a database in one batch (`PgCodeKeeperApi.runSQL`).
pub fn run_sql(url: &str, sql: &str) -> Result<(), Error> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::Load(e.to_string()))?;
    rt.block_on(async {
        let (client, connection) = tokio_postgres::connect(url, tls()?)
            .await
            .map_err(|e| Error::Load(format!("connect: {e}")))?;
        let conn = tokio::spawn(connection);
        let result = client
            .batch_execute(sql)
            .await
            .map_err(|e| Error::Load(describe(&e)));
        drop(client);
        let _ = conn.await;
        result
    })
}

/// A server error with its position and detail, as psql would show it.
fn describe(e: &tokio_postgres::Error) -> String {
    match e.as_db_error() {
        Some(d) => {
            let mut s = format!("{}: {}", d.severity(), d.message());
            if let Some(detail) = d.detail() {
                s.push_str(&format!("\nDETAIL: {detail}"));
            }
            if let Some(hint) = d.hint() {
                s.push_str(&format!("\nHINT: {hint}"));
            }
            s
        }
        None => e.to_string(),
    }
}
