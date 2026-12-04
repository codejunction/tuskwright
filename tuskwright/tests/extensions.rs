//! Schemas that use extension types, operator classes, index methods and operators: pgvector
//! (vector, halfvec, sparsevec, hnsw, ivfflat, `<=>`) and PostGIS, pg_trgm, citext, hstore,
//! uuid-ossp, pgcrypto. Expected scripts are in `tests/extensions/*_diff.sql`.

use std::{fs, path::PathBuf};
use tuskwright::{Settings, diff_dbs, diff_sql, loader, project};

fn read(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/extensions")
        .join(name);
    fs::read_to_string(p)
        .expect("fixture")
        .replace("\r\n", "\n")
}

fn check(before: &str, after: &str, expected: &str) {
    let got = diff_sql(&read(before), &read(after), &Settings::default()).expect("diff");
    assert_eq!(got.replace("\r\n", "\n").trim(), read(expected).trim());
}

#[test]
fn pgvector_columns_indexes_and_operators() {
    check("vector_before.sql", "vector_after.sql", "vector_diff.sql");
}

#[test]
fn pgvector_drops_before_the_extension() {
    let got = diff_sql(&read("vector_after.sql"), "", &Settings::default()).expect("diff");
    assert_eq!(
        got.replace("\r\n", "\n").trim(),
        read("vector_drop.sql").trim()
    );
}

#[test]
fn postgis_typmod_change() {
    check(
        "postgis_before.sql",
        "postgis_after.sql",
        "postgis_diff.sql",
    );
}

#[test]
fn extension_schemas_round_trip_through_a_project() {
    let settings = Settings::default();
    for (i, name) in ["vector_after.sql", "postgis_before.sql"]
        .iter()
        .enumerate()
    {
        let db = loader::load(&read(name), &settings).expect("load");
        let out = std::env::temp_dir().join(format!("tuskwright-ext-{}-{i}", std::process::id()));
        project::export(&db, &out).expect("export");
        let back = project::load(&out, &settings).expect("load project");
        let _ = fs::remove_dir_all(&out);
        assert_eq!(diff_dbs(&db, &back, &settings).trim(), "", "{name}");
    }
}
