//! `tuskwright`: PostgreSQL schema-as-code from the command line.

use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;
use tuskwright::{Settings, danger, datamove, live, project};

#[derive(Parser)]
#[command(
    name = "tuskwright",
    version,
    about = "PostgreSQL schema-as-code: projects, compare, migrate"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Write the migration script that turns FROM into TO.
    ///
    /// FROM and TO are each a dump file, a project directory or a postgres:// URL.
    Diff {
        from: String,
        to: String,
        /// Write the script here instead of to standard output.
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[command(flatten)]
        opts: ScriptOpts,
    },
    /// Export a dump, project or database into a new project directory.
    Export { source: String, project: PathBuf },
    /// Create an empty project directory.
    Init { project: PathBuf },
    /// Bring a database up to a project (or dump): diff, check, then run the script.
    Deploy {
        source: String,
        /// The database to change.
        #[arg(long)]
        db: String,
        /// Print the script without running it.
        #[arg(long)]
        dry_run: bool,
        /// Dangerous statements to allow (DROP_TABLE, ALTER_COLUMN, DROP_COLUMN, RESTART_WITH, UPDATE).
        #[arg(long, value_delimiter = ',')]
        allow: Vec<String>,
        #[command(flatten)]
        opts: ScriptOpts,
        #[command(flatten)]
        data: DataOpts,
    },
    /// Run a SQL script on a database.
    Apply {
        script: PathBuf,
        #[arg(long)]
        db: String,
    },
    /// Open the Tuskwright UI in a browser: serves it on this machine.
    Serve {
        /// Address to listen on. Anything but loopback lets other machines in.
        #[arg(long, default_value = "127.0.0.1")]
        host: std::net::IpAddr,
        #[arg(long, default_value_t = 7070)]
        port: u16,
        /// Fixed access token (default: a new random one each run).
        #[arg(long, env = "TUSKWRIGHT_TOKEN")]
        token: Option<String>,
    },
    /// Show which pg_dump Tuskwright uses; `--install` downloads the PostgreSQL client tools.
    ///
    /// The tools (pg_dump, psql, pg_restore, ...) go into Tuskwright's data folder and are used
    /// when TUSKWRIGHT_PG_DUMP is not set. The terminal in the UI has them on its PATH.
    PgTools {
        /// Download (or download again) the portable PostgreSQL client tools.
        #[arg(long)]
        install: bool,
    },
    /// List the data-losing statements in a script; exits 1 when there are any.
    CheckDanger {
        script: PathBuf,
        #[arg(long, value_delimiter = ',')]
        allow: Vec<String>,
    },
}

#[derive(Args)]
struct ScriptOpts {
    /// Wrap the script in START TRANSACTION / COMMIT.
    #[arg(long)]
    transaction: bool,
    /// Add IF EXISTS / IF NOT EXISTS.
    #[arg(long)]
    if_exists: bool,
    /// Wrap DDL that may already exist in DO blocks that skip it.
    #[arg(long)]
    exist_do_block: bool,
    /// Drop functions, views and triggers before creating them.
    #[arg(long)]
    drop_before_create: bool,
    /// Put COMMENT statements at the end.
    #[arg(long)]
    comments_to_end: bool,
    /// Add constraints NOT VALID, then validate them.
    #[arg(long)]
    not_valid: bool,
    /// Build indexes CONCURRENTLY.
    #[arg(long)]
    concurrently: bool,
    /// SET check_function_bodies = false.
    #[arg(long)]
    no_check_bodies: bool,
    /// Ignore column order when comparing tables.
    #[arg(long)]
    ignore_column_order: bool,
    /// Leave out privileges and owners.
    #[arg(long)]
    ignore_privileges: bool,
    /// SET TIMEZONE TO this.
    #[arg(long)]
    time_zone: Option<String>,
}

/// Copying rows along with the schema (`deploy --data-from`).
#[derive(Args)]
struct DataOpts {
    /// Also copy the rows of this database: the schema first, then the data in parallel
    /// batches, then new indexes, foreign keys and triggers, sequences and ANALYZE.
    #[arg(long, value_name = "URL")]
    data_from: Option<String>,
    /// Only these tables (schema.table, comma-separated). Default: every table both have.
    #[arg(long, value_delimiter = ',', requires = "data_from")]
    tables: Vec<String>,
    /// Connections to each database copying at the same time.
    #[arg(long, default_value_t = 4, requires = "data_from")]
    workers: usize,
    /// Rows per batch, estimated from the source's statistics.
    #[arg(long, default_value_t = 50_000, requires = "data_from")]
    batch_rows: u64,
    /// Empty the copied tables in the target first (TRUNCATE).
    #[arg(long, requires = "data_from")]
    truncate: bool,
    /// Run without triggers and foreign key checks (session_replication_role = replica;
    /// needs a superuser or that privilege).
    #[arg(long, requires = "data_from")]
    skip_triggers: bool,
    /// Write the migration as a bash script for psql instead of running it.
    #[arg(long, value_name = "FILE", requires = "data_from")]
    script: Option<PathBuf>,
}

impl DataOpts {
    fn options(&self) -> datamove::DataOptions {
        datamove::DataOptions {
            tables: self.tables.clone(),
            workers: self.workers,
            batch_rows: self.batch_rows,
            truncate: self.truncate,
            skip_triggers: self.skip_triggers,
            as_is: false,
        }
    }
}

fn print_plan(plan: &datamove::Plan) {
    eprintln!(
        "data: {} table(s), {} batch(es), {} level(s), {} worker(s)",
        plan.tables.len(),
        plan.batch_count(),
        plan.levels(),
        plan.options.workers
    );
    for t in &plan.tables {
        let rows = if t.rows < 0 {
            "?".to_owned()
        } else {
            format!("~{}", t.rows)
        };
        eprintln!(
            "  level {}  {}  {rows} rows  {} batch(es)",
            t.level + 1,
            t.key(),
            t.batches.len()
        );
        for n in &t.notes {
            eprintln!("    note: {n}");
        }
    }
    for w in &plan.warnings {
        eprintln!("warning: {w}");
    }
    for s in &plan.skipped {
        eprintln!("skipped: {s}");
    }
}

/// Runs a planned migration, printing progress until it ends.
fn run_data(source: &str, target: &str, plan: datamove::Plan, sql: &str) -> Result<(), String> {
    let batches = plan.batch_count();
    let id = datamove::start(source, target, plan, sql, serde_json::Value::Null)?;
    let mut last = String::new();
    loop {
        let p = datamove::progress(&id)?;
        let done: usize = p.tables.iter().map(|t| t.done).sum();
        let rows: u64 = p.tables.iter().map(|t| t.rows).sum();
        let line = format!("{}: {done}/{batches} batches, {rows} rows", p.phase);
        if line != last {
            eprintln!("{line}");
            last = line;
        }
        if p.finished {
            return match p.error {
                Some(e) => Err(e),
                None => {
                    eprintln!("migrated in {:.1}s", p.millis as f64 / 1000.0);
                    Ok(())
                }
            };
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

impl ScriptOpts {
    fn settings(&self) -> Settings {
        let mut s = Settings::default();
        s.add_transaction = self.transaction;
        s.generate_exists = self.if_exists;
        s.generate_exist_do_block = self.exist_do_block;
        s.drop_before_create = self.drop_before_create;
        s.comments_to_end = self.comments_to_end;
        s.generate_constraint_not_valid = self.not_valid;
        s.concurrently_mode = self.concurrently;
        s.disable_check_function_bodies = self.no_check_bodies;
        s.ignore_column_order = self.ignore_column_order;
        s.ignore_privileges = self.ignore_privileges;
        s.time_zone = self.time_zone.clone();
        s
    }
}

fn allowed(names: &[String]) -> Result<Vec<danger::Danger>, String> {
    names
        .iter()
        .map(|n| danger::Danger::from_name(n).ok_or_else(|| format!("unknown danger {n}")))
        .collect()
}

fn run(cli: Cli) -> Result<ExitCode, String> {
    match cli.cmd {
        Cmd::Diff {
            from,
            to,
            output,
            opts,
        } => {
            let s = opts.settings();
            let old = tuskwright::load_source(&from, &s).map_err(|e| e.to_string())?;
            let new = tuskwright::load_source(&to, &s).map_err(|e| e.to_string())?;
            let script = tuskwright::diff_dbs(&old, &new, &s);
            match output {
                Some(p) => {
                    std::fs::write(&p, script).map_err(|e| format!("{}: {e}", p.display()))?
                }
                None => println!("{script}"),
            }
        }
        Cmd::Export {
            source,
            project: dir,
        } => {
            let db = tuskwright::load_source(&source, &Settings::default())
                .map_err(|e| e.to_string())?;
            let files = project::export(&db, &dir).map_err(|e| e.to_string())?;
            eprintln!("exported {} files to {}", files.len(), dir.display());
        }
        Cmd::Init { project: dir } => {
            if project::is_project(&dir) {
                return Err(format!("{} is already a project", dir.display()));
            }
            project::export(&tuskwright::model::Db::new(), &dir).map_err(|e| e.to_string())?;
            eprintln!("created project {}", dir.display());
        }
        Cmd::Deploy {
            source,
            db,
            dry_run,
            allow,
            opts,
            data,
        } => {
            let mut s = opts.settings();
            s.defer_post_data = data.data_from.is_some();
            let target = live::load(&db, &s).map_err(|e| e.to_string())?;
            let wanted = tuskwright::load_source(&source, &s).map_err(|e| e.to_string())?;
            let script = tuskwright::diff_dbs(&target, &wanted, &s);
            if let Some(from) = &data.data_from {
                let plan = datamove::plan(from, &db, &wanted, &data.options())?;
                print_plan(&plan);
                if let Some(p) = &data.script {
                    std::fs::write(p, datamove::shell_script(&plan, &script))
                        .map_err(|e| format!("{}: {e}", p.display()))?;
                    eprintln!("wrote {}", p.display());
                    return Ok(ExitCode::SUCCESS);
                }
                println!("{script}");
                let dangers = danger::check(&script, &allowed(&allow)?)?;
                if !dangers.is_empty() {
                    let names: Vec<&str> = dangers.iter().map(|d| d.name()).collect();
                    return Err(format!(
                        "not deployed: the script has {} (allow with --allow)",
                        names.join(", ")
                    ));
                }
                if !dry_run {
                    run_data(from, &db, plan, &script)?;
                }
                return Ok(ExitCode::SUCCESS);
            }
            if script.trim().is_empty() {
                eprintln!("the database is up to date");
                return Ok(ExitCode::SUCCESS);
            }
            println!("{script}");
            let dangers = danger::check(&script, &allowed(&allow)?)?;
            if !dangers.is_empty() {
                let names: Vec<&str> = dangers.iter().map(|d| d.name()).collect();
                return Err(format!(
                    "not deployed: the script has {} (allow with --allow)",
                    names.join(", ")
                ));
            }
            if !dry_run {
                live::run_sql(&db, &script).map_err(|e| e.to_string())?;
                eprintln!("deployed");
            }
        }
        Cmd::Apply { script, db } => {
            let sql = std::fs::read_to_string(&script)
                .map_err(|e| format!("{}: {e}", script.display()))?;
            live::run_sql(&db, &sql).map_err(|e| e.to_string())?;
        }
        Cmd::Serve { host, port, token } => {
            tuskwright::server::serve(std::net::SocketAddr::new(host, port), token)
                .map_err(|e| e.to_string())?;
        }
        Cmd::PgTools { install } => {
            use tuskwright::pgtools;
            if install {
                eprintln!(
                    "Downloading the PostgreSQL {} client tools",
                    pgtools::VERSION
                );
                let bin = pgtools::install(true)?;
                eprintln!("Installed to {}", bin.display());
            }
            let s = pgtools::status();
            match &s.version {
                Some(v) => println!("{v} ({})", s.pg_dump),
                None => {
                    println!(
                        "pg_dump not found. Run `tuskwright pg-tools --install` to download it."
                    );
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
        Cmd::CheckDanger { script, allow } => {
            let sql = std::fs::read_to_string(&script)
                .map_err(|e| format!("{}: {e}", script.display()))?;
            let found = danger::check(&sql, &allowed(&allow)?)?;
            for d in &found {
                println!("{}", d.name());
            }
            if !found.is_empty() {
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}
