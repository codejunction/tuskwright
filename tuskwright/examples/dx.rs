//! Shows one selected-object fixture: `cargo run --example dx -- <name> <usr|-> <selection>`.
use std::fs;
use tuskwright::model::{Kind, ObjRef};
use tuskwright::{Settings, convert, diff, loader};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (name, usr, sel) = (&a[1], &a[2], &a[3]);
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixtures/depcies/pg/");
    let read = |s: &str| fs::read_to_string(format!("{dir}{s}.sql")).unwrap_or_default();
    let mut st = Settings::default();
    st.enable_function_bodies_dependencies = a.get(4).is_some_and(|m| m == "bodies");
    let old = loader::load(&read(&format!("{name}_original")), &st).expect("old");
    let new = loader::load(&read(&format!("{name}_new")), &st).expect("new");
    let mut tree = diff::Tree::create(&st, &old, &new);
    if sel == "ALL" {
        tree.set_all_checked();
    } else if sel != "NONE" {
        for item in sel.split(';') {
            let (key, kind) = item.rsplit_once('=').expect("sel");
            let mut p = key.splitn(3, '-');
            let r = ObjRef::new(
                p.next(),
                p.next(),
                p.next(),
                Kind::from_name(kind).expect("kind"),
            );
            let (db, id) = match new.statement(&r) {
                Some(id) => (&new, id),
                None => (&old, old.statement(&r).expect("found")),
            };
            let el = tree.find_element(db.st(id)).expect("in tree");
            tree.els[el].selected = true;
        }
    }
    let stem = if usr == "-" {
        name.clone()
    } else {
        format!("{name}_{usr}")
    };
    println!(
        "=== expected\n{}\n=== actual\n{}",
        read(&format!("{stem}_diff")).trim(),
        convert::create_script(&mut tree, &old, &new, &st).trim()
    );
}
