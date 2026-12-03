//! Acceptance suite (ADR-005, ADR-012): pgCodeKeeper's own PG diff fixtures.
//!
//! Each manifest line is `<fixture> <mode> [expected stem]`. Like the original's
//! `IntegrationTestUtils.getScript`, a fixture passes when both dumps diff empty against
//! themselves and the script equals `<stem>_diff.sql`, compared trimmed with line endings
//! normalized (`assertIgnoreNewLines`).
//!
//! Ratchet: fixtures listed in `tests/passing.txt` must keep passing. Run with
//! `TUSK_UPDATE_PASSING=1` to rewrite that list after a gain.

use std::{fs, path::PathBuf};
use tuskwright::{PgVersion, Settings, diff_sql};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/diff/pg")
}

fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n").trim().to_owned()
}

fn settings_for(mode: &str) -> Option<Settings> {
    let mut s = Settings::default();
    match mode {
        "default" | "compare" => {}
        "comments_to_end" => s.comments_to_end = true,
        "exist_do_block" => s.generate_exist_do_block = true,
        "drop_before_create" => s.drop_before_create = true,
        _ => {
            let version = mode.strip_prefix("version_syntax:")?;
            s.generate_constraint_not_valid = true;
            s.actual_version_syntax = true;
            s.set_version(PgVersion::from_constant(version)?);
        }
    }
    Some(s)
}

/// Runs one fixture; `Err` carries why it fails.
fn run(name: &str, mode: &str, stem: &str) -> Result<(), String> {
    let settings = settings_for(mode).ok_or_else(|| format!("unknown mode {mode}"))?;
    let read = |suffix: &str| {
        fs::read_to_string(dir().join(format!("{name}_{suffix}.sql"))).map_err(|e| e.to_string())
    };
    let (old, new) = (read("original")?, read("new")?);
    for (label, sql) in [("original", &old), ("new", &new)] {
        let same = diff_sql(sql, sql, &settings).map_err(|e| e.to_string())?;
        if !normalize(&same).is_empty() {
            return Err(format!("{label} does not diff empty against itself"));
        }
    }
    let actual = normalize(&diff_sql(&old, &new, &settings).map_err(|e| e.to_string())?);
    let expected = if mode == "compare" {
        String::new()
    } else {
        normalize(
            &fs::read_to_string(dir().join(format!("{stem}_diff.sql")))
                .map_err(|e| e.to_string())?,
        )
    };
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
fn pg_diff_fixtures() {
    let manifest = include_str!("manifest.txt");
    let passing_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/passing.txt");
    let known: Vec<String> = fs::read_to_string(&passing_path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();

    let (mut passed, mut failed, mut skipped) = (Vec::new(), Vec::new(), 0);
    for line in manifest
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
    {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let (name, mode) = (parts[0], parts[1]);
        if mode.starts_with("skip:") {
            skipped += 1;
            continue;
        }
        let stem = parts.get(2).copied().unwrap_or(name);
        let id = format!("{stem}:{mode}");
        match run(name, mode, stem) {
            Ok(()) => passed.push(id),
            Err(why) => failed.push((id, why)),
        }
    }

    let total = passed.len() + failed.len();
    eprintln!(
        "PG diff fixtures: {}/{} pass ({} skipped by ADR-010)",
        passed.len(),
        total,
        skipped
    );
    let mut reasons = std::collections::BTreeMap::<String, usize>::new();
    for (_, why) in &failed {
        *reasons.entry(why.clone()).or_default() += 1;
    }
    for (why, n) in &reasons {
        eprintln!("  {n:4} x {why}");
    }

    if std::env::var_os("TUSK_LIST").is_some() {
        for (id, why) in &failed {
            eprintln!("FAIL {id}: {why}");
        }
    }
    if std::env::var_os("TUSK_UPDATE_PASSING").is_some() {
        fs::write(&passing_path, passed.join("\n") + "\n").expect("write tests/passing.txt");
    }
    let regressed: Vec<&String> = known.iter().filter(|k| !passed.contains(k)).collect();
    assert!(
        regressed.is_empty(),
        "fixtures that passed before now fail: {regressed:?}"
    );
}
