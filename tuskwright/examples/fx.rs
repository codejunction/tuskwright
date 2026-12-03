//! Shows one fixture: `cargo run --example fx -- <name> [mode]`.
use std::fs;
use tuskwright::{Settings, diff_sql};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let name = &args[1];
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixtures/diff/pg/");
    let read = |s: &str| fs::read_to_string(format!("{dir}{name}_{s}.sql")).unwrap_or_default();
    let mut st = Settings::default();
    match args.get(2).map(String::as_str) {
        Some("comments_to_end") => st.comments_to_end = true,
        Some("exist_do_block") => st.generate_exist_do_block = true,
        Some("drop_before_create") => st.drop_before_create = true,
        Some(m) if m.starts_with("version_syntax:") => {
            st.generate_constraint_not_valid = true;
            st.actual_version_syntax = true;
            if let Some(v) = tuskwright::PgVersion::from_constant(&m["version_syntax:".len()..]) {
                st.set_version(v);
            }
        }
        _ => {}
    }
    let stem = args.get(3).cloned().unwrap_or_else(|| name.clone());
    let (old, new) = (read("original"), read("new"));
    for (l, s) in [("original", &old), ("new", &new)] {
        match diff_sql(s, s, &st) {
            Ok(d) if d.trim().is_empty() => {}
            Ok(d) => println!("=== {l} self-diff not empty:\n{d}"),
            Err(e) => println!("=== {l}: {e}"),
        }
    }
    let actual = diff_sql(&old, &new, &st).map_err(|e| e.to_string());
    let expected = fs::read_to_string(format!("{dir}{stem}_diff.sql")).unwrap_or_default();
    println!(
        "=== expected
{}
=== actual
{}",
        expected.trim(),
        actual.unwrap_or_else(|e| e).trim()
    );
}
