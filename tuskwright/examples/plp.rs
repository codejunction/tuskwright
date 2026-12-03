fn main() {
    let a: Vec<String> = std::env::args().collect();
    let sql = std::fs::read_to_string(&a[1]).expect("read");
    match pg_query::parse_plpgsql(&sql) {
        Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
        Err(e) => println!("ERR {e}"),
    }
}
