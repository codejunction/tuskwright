// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The assistant's agents start the app as `<app> mcp <project>` for Tuskwright's tools (ADR-026).
    let args: Vec<String> = std::env::args().collect();
    if let [_, cmd, dir] = args.as_slice()
        && cmd == "mcp"
    {
        if let Err(e) = tuskwright::mcp::Guard::new(dir, vec![], false).and_then(|g| g.serve()) {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
        return;
    }
    tuskwright_app_lib::run()
}
