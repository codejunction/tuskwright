//! Prints every statement's dependencies: `cargo run --example deps -- <file.sql> [bodies]`.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let sql = std::fs::read_to_string(&a[1]).expect("read");
    let mut st = tuskwright::Settings::default();
    st.enable_function_bodies_dependencies = a.get(2).is_some();
    let db = tuskwright::loader::load(&sql, &st).expect("load");
    for (i, o) in db.objs.iter().enumerate() {
        if !o.deps.is_empty() {
            println!("{:?}", db.st(i));
            for d in &o.deps {
                println!("    {d:?}");
            }
        }
    }
}
