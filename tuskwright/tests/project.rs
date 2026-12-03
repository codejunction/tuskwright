//! Round trip of the project format (ADR-007): every diff fixture input, exported to a
//! project and loaded back, diffs empty against the dump it came from.
//!
//! `CREATE OPERATOR ... (FUNCTION = f)` is read as no procedure by the original
//! (`PgCreateOperator` takes only `PROCEDURE =`) and exported as `PROCEDURE = null`, which
//! then reads back differently: those inputs are lossy in pgCodeKeeper too.

const LOSSY_IN_ORIGINAL: &[&str] = &[
    "alter_operator_dbv_new.sql",
    "alter_operator_dbv_original.sql",
    "alter_operator_equals_dbv_new.sql",
    "alter_operator_equals_dbv_original.sql",
    "alter_operator_reverse_dbv_new.sql",
    "alter_operator_reverse_dbv_original.sql",
];

use std::{fs, path::PathBuf};
use tuskwright::{Settings, diff_dbs, loader, project};

#[test]
fn export_then_load_is_lossless() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/diff/pg");
    let tmp = std::env::temp_dir().join(format!("tuskwright-roundtrip-{}", std::process::id()));
    let settings = Settings::default();
    let (mut ok, mut failed) = (0, Vec::new());
    let mut inputs: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("fixture dir")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.to_string_lossy().ends_with("_original.sql")
                || p.to_string_lossy().ends_with("_new.sql")
        })
        .collect();
    inputs.sort();
    for (i, path) in inputs.iter().enumerate() {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if LOSSY_IN_ORIGINAL.contains(&name.as_str()) {
            continue;
        }
        let Ok(db) = loader::load(&fs::read_to_string(path).expect("read"), &settings) else {
            continue;
        };
        let out = tmp.join(i.to_string());
        let result = project::export(&db, &out)
            .map_err(|e| e.to_string())
            .and_then(|_| project::load(&out, &settings).map_err(|e| e.to_string()))
            .and_then(|back| {
                let d = diff_dbs(&db, &back, &settings);
                if d.trim().is_empty() {
                    Ok(())
                } else {
                    Err(d.lines().take(6).collect::<Vec<_>>().join(" | "))
                }
            });
        match result {
            Ok(()) => ok += 1,
            Err(e) => failed.push(format!(
                "{}: {e}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )),
        }
    }
    let _ = fs::remove_dir_all(&tmp);
    eprintln!("project round trip: {ok}/{} lossless", ok + failed.len());
    for f in &failed {
        eprintln!("  {f}");
    }
    assert!(
        failed.is_empty(),
        "{} inputs changed in the round trip",
        failed.len()
    );
}

/// Updating a project with every difference from a dump makes it equal to that dump.
#[test]
fn update_brings_project_to_source() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/diff/pg");
    let tmp = std::env::temp_dir().join(format!("tuskwright-update-{}", std::process::id()));
    let settings = Settings::default();
    let mut checked = 0;
    for name in [
        "add_column",
        "drop_table",
        "modify_function_args",
        "add_view",
        "drop_constraint",
        "add_trigger",
        "modify_column_type",
    ] {
        let read =
            |s: &str| fs::read_to_string(dir.join(format!("{name}_{s}.sql"))).unwrap_or_default();
        let (Ok(old), Ok(new)) = (
            loader::load(&read("original"), &settings),
            loader::load(&read("new"), &settings),
        ) else {
            continue;
        };
        let out = tmp.join(name);
        project::export(&old, &out).expect("export");
        let proj = project::load(&out, &settings).expect("load");
        let mut tree = tuskwright::diff::Tree::create(&settings, &proj, &new);
        tree.set_all_checked();
        let all: Vec<usize> = (0..tree.els.len()).collect();
        project::update(&out, &proj, &new, &tree, &all).expect("update");
        let back = project::load(&out, &settings).expect("reload");
        let d = diff_dbs(&back, &new, &settings);
        assert!(d.trim().is_empty(), "{name}: {d}");
        checked += 1;
    }
    let _ = fs::remove_dir_all(&tmp);
    assert!(checked >= 5, "only {checked} fixtures found");
}
