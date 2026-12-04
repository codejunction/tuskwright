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

use crate::pgtools::pg_dump;

/// A command that opens no console window (the desktop app has none to share).
pub(crate) fn command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// The hint the UI looks for to offer the download (`tuskwright pg-tools --install`).
pub const PG_DUMP_MISSING: &str = "Reading a database needs pg_dump: install the PostgreSQL client tools, run `tuskwright pg-tools --install`, or set TUSKWRIGHT_PG_DUMP";

/// The schema of a live database as `pg_dump --schema-only` writes it, without psql
/// meta-commands (`\restrict`, `\unrestrict`).
pub fn dump_schema(url: &str) -> Result<String, Error> {
    let out = command(&pg_dump())
        .args(["--schema-only", "--no-password", "--dbname", url])
        .output()
        .map_err(|e| Error::Load(format!("cannot run {}: {e}. {PG_DUMP_MISSING}", pg_dump())))?;
    if !out.status.success() {
        return Err(Error::Load(format!(
            "pg_dump failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let text = String::from_utf8(out.stdout).map_err(|e| Error::Load(e.to_string()))?;
    let text = text
        .lines()
        .filter(|l| !l.starts_with('\\'))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(fold_view_placeholders(&text))
}

/// pg_dump breaks a view's dependency on a primary key (`GROUP BY` on it) by creating a
/// placeholder view first and `CREATE OR REPLACE VIEW` with the real query after the
/// constraint. The loader, like pgCodeKeeper's, rejects the second as a duplicate, so the real
/// query takes the placeholder's place (before the view's OWNER and COMMENT statements).
fn fold_view_placeholders(sql: &str) -> String {
    if !sql.contains("CREATE OR REPLACE VIEW") {
        return sql.to_owned();
    }
    let Ok(parts) = pg_query::split_with_parser(sql) else {
        return sql.to_owned();
    };
    let mut out: Vec<String> = parts.iter().map(|s| s.to_string()).collect();
    let mut first = std::collections::HashMap::new();
    for i in 0..out.len() {
        let Some((name, replace)) = view_of(&out[i]) else {
            continue;
        };
        match first.get(&name) {
            Some(&j) if replace => out[j] = std::mem::take(&mut out[i]),
            None => {
                first.insert(name, i);
            }
            _ => {}
        }
    }
    let mut text = String::new();
    for s in out.iter().filter(|s| !s.trim().is_empty()) {
        text.push_str(s.trim());
        text.push_str(";\n\n");
    }
    text
}

/// The qualified name of a `CREATE [OR REPLACE] VIEW` statement and whether it replaces.
fn view_of(stmt: &str) -> Option<((String, String), bool)> {
    if !stmt.contains("VIEW") {
        return None;
    }
    let parsed = pg_query::parse(stmt, 0).ok()?;
    let node = parsed
        .protobuf
        .stmts
        .first()?
        .stmt
        .as_ref()?
        .node
        .as_ref()?;
    let pg_query::NodeEnum::ViewStmt(v) = node else {
        return None;
    };
    let rv = v.view.as_ref()?;
    Some(((rv.schemaname.clone(), rv.relname.clone()), v.replace))
}

/// Loads a live database's schema into the model.
pub fn load(url: &str, settings: &Settings) -> Result<Db, Error> {
    crate::loader::load(&dump_schema(url)?, settings)
}

pub(crate) fn tls() -> Result<tokio_postgres_rustls::MakeRustlsConnect, Error> {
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
pub(crate) fn describe(e: &tokio_postgres::Error) -> String {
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

#[cfg(test)]
mod tests {
    #[test]
    fn folds_pg_dump_view_placeholders() {
        let dump = "CREATE SCHEMA s;\nCREATE TABLE s.t (id integer NOT NULL, n integer);\n\
            CREATE VIEW s.v AS\n SELECT NULL::integer AS id,\n    NULL::bigint AS total;\n\
            ALTER VIEW s.v OWNER TO postgres;\n\
            ALTER TABLE ONLY s.t ADD CONSTRAINT t_pkey PRIMARY KEY (id);\n\
            CREATE OR REPLACE VIEW s.v AS\n SELECT t.id, sum(t.n) AS total FROM s.t GROUP BY t.id;\n";
        let folded = super::fold_view_placeholders(dump);
        assert!(!folded.contains("NULL::integer"), "{folded}");
        assert!(
            folded.find("sum(t.n)") < folded.find("OWNER TO"),
            "{folded}"
        );
        let db = crate::loader::load(&folded, &crate::Settings::default()).expect("loads");
        assert!(db.st(0).descendants().iter().any(|s| s.bare_name() == "v"));
    }
}
