//! Acceptance suite for selected-object diffs: pgCodeKeeper's `PgDiffDepciesTest`.
//!
//! Each manifest line is `fixture|user template|selection`. The selection names objects as
//! `schema-table-column=TYPE` (the test's `ObjectReference` keys), `ALL` (every element) or
//! `NONE`. Like `IntegrationTestUtils.assertEqualsDependencies`, the script is compared
//! trimmed with line endings normalized. `tests/depcies_passing.txt` is the ratchet.

use std::{fs, path::PathBuf};
use tuskwright::model::{Kind, ObjRef};
use tuskwright::{Settings, convert, diff, loader};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/depcies/pg")
}

fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n").trim().to_owned()
}

fn run(name: &str, usr: &str, sel: &str, mode: &str) -> Result<(), String> {
    let mut settings = Settings::default();
    settings.enable_function_bodies_dependencies = mode == "bodies";
    let read = |suffix: &str| {
        fs::read_to_string(dir().join(format!("{name}_{suffix}.sql"))).map_err(|e| e.to_string())
    };
    let old = loader::load(&read("original")?, &settings).map_err(|e| e.to_string())?;
    let new = loader::load(&read("new")?, &settings).map_err(|e| e.to_string())?;
    for (label, db) in [("original", &old), ("new", &new)] {
        if !tuskwright::diff_dbs(db, db, &settings).trim().is_empty() {
            return Err(format!("{label} does not diff empty against itself"));
        }
    }
    let mut tree = diff::Tree::create(&settings, &old, &new);
    match sel {
        "ALL" => tree.set_all_checked(),
        "NONE" => {}
        _ => {
            for item in sel.split(';') {
                let (key, kind) = item.rsplit_once('=').ok_or("bad selection")?;
                let kind = Kind::from_name(kind).ok_or("bad kind")?;
                let mut parts = key.splitn(3, '-');
                let r = ObjRef::new(parts.next(), parts.next(), parts.next(), kind);
                let (db, id) = match new.statement(&r) {
                    Some(id) => (&new, id),
                    None => (&old, old.statement(&r).ok_or(format!("{key} not found"))?),
                };
                let el = tree
                    .find_element(db.st(id))
                    .ok_or(format!("{key} is not in the tree"))?;
                tree.els[el].selected = true;
            }
        }
    }
    let actual = normalize(&convert::create_script(&mut tree, &old, &new, &settings));
    let stem = if usr == "-" {
        name.to_owned()
    } else {
        format!("{name}_{usr}")
    };
    let expected = normalize(
        &fs::read_to_string(dir().join(format!("{stem}_diff.sql"))).map_err(|e| e.to_string())?,
    );
    if actual == expected {
        return Ok(());
    }
    let line = expected
        .lines()
        .zip(actual.lines())
        .position(|(e, a)| e != a)
        .unwrap_or(expected.lines().count().min(actual.lines().count()));
    Err(format!("script differs at line {}", line + 1))
}

#[test]
fn pg_depcies_fixtures() {
    let passing_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/depcies_passing.txt");
    let known: Vec<String> = fs::read_to_string(&passing_path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    let (mut passed, mut failed) = (Vec::new(), Vec::new());
    for line in include_str!("depcies_manifest.txt")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let p: Vec<&str> = line.split('|').collect();
        if p.get(4).is_some_and(|s| s.starts_with("skip:")) {
            continue;
        }
        let id = format!("{}:{}", p[0], p[1]);
        match std::panic::catch_unwind(|| run(p[0], p[1], p[2], p[3])) {
            Ok(Ok(())) => passed.push(id),
            Ok(Err(why)) => failed.push((id, why)),
            Err(_) => failed.push((id, "panicked".to_owned())),
        }
    }
    eprintln!(
        "PG depcies fixtures: {}/{} pass",
        passed.len(),
        passed.len() + failed.len()
    );
    if std::env::var_os("TUSK_LIST").is_some() {
        for (id, why) in &failed {
            eprintln!("FAIL {id}: {why}");
        }
    }
    if std::env::var_os("TUSK_UPDATE_PASSING").is_some() {
        fs::write(&passing_path, passed.join("\n") + "\n")
            .expect("write tests/depcies_passing.txt");
    }
    let regressed: Vec<&String> = known.iter().filter(|k| !passed.contains(k)).collect();
    assert!(
        regressed.is_empty(),
        "fixtures that passed before now fail: {regressed:?}"
    );
}
