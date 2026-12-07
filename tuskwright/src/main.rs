//! `tuskwright`: PostgreSQL schema-as-code from the command line.

use clap::{Args, Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use tuskwright::{Settings, danger, datamove, envs, live, project};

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
    /// The project's environments: list them, deploy, promote, check for changes made by
    /// hand, roll back. Records the same history and snapshots as the app.
    ///
    /// Passwords: TUSKWRIGHT_<ENV>_PASSWORD or PGPASSWORD; a whole URL: TUSKWRIGHT_<ENV>_URL
    /// (<ENV> in capitals, other characters as _).
    Env {
        #[command(subcommand)]
        cmd: EnvCmd,
    },
    /// Write schema docs as Markdown, with a Mermaid ER diagram: tables, columns, keys,
    /// views, functions and their comments.
    Docs {
        /// A project folder, a database URL or a dump.
        source: String,
        /// The document's title (default: the source's name).
        #[arg(long)]
        title: Option<String>,
    },
}

#[derive(Subcommand)]
enum EnvCmd {
    /// Each environment's connection, last deployment and commit.
    List { project: String },
    /// Deploy the project to an environment.
    Deploy {
        project: String,
        env: String,
        #[command(flatten)]
        run: RunOpts,
        #[command(flatten)]
        opts: ScriptOpts,
    },
    /// Deploy what environment FROM has to environment TO: the schema, and the rows with --data.
    Promote {
        project: String,
        from: String,
        to: String,
        /// Also copy FROM's rows: schema, rows, then new indexes, keys and triggers.
        #[arg(long)]
        data: bool,
        /// Only copy FROM's rows into TO's tables as they are; no schema change.
        #[arg(long, conflicts_with = "data")]
        data_only: bool,
        /// Connections to each database copying at the same time.
        #[arg(long, default_value_t = 4)]
        workers: usize,
        /// Empty the copied tables in TO first (TRUNCATE).
        #[arg(long)]
        truncate: bool,
        #[command(flatten)]
        run: RunOpts,
        #[command(flatten)]
        opts: ScriptOpts,
    },
    /// Compare an environment with the snapshot of its last deployment; exits 1 when it was
    /// changed outside Tuskwright.
    Drift { project: String, env: String },
    /// Return an environment to its schema from before a deployment (default: its latest);
    /// `--before now` undoes changes made by hand. Restores the schema, not rows.
    Rollback {
        project: String,
        env: String,
        /// The deployment (part of its file name, e.g. its time), or `now`.
        #[arg(long)]
        before: Option<String>,
        #[command(flatten)]
        run: RunOpts,
    },
}

#[derive(Args)]
struct RunOpts {
    /// Print the script and what it would lose, without running it.
    #[arg(long)]
    dry_run: bool,
    /// Dangerous statements to allow (DROP_TABLE, ALTER_COLUMN, DROP_COLUMN, RESTART_WITH, UPDATE).
    #[arg(long, value_delimiter = ',')]
    allow: Vec<String>,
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

/// What `env_deploy` deploys besides the schema, and how it is recorded.
struct Deploy<'a> {
    wanted: Option<&'a tuskwright::model::Db>,
    data: Option<(String, datamove::DataOptions)>,
    note: String,
    /// `None`: the project's HEAD.
    commit: Option<String>,
}

/// Deploys to environment `e`, refusing data loss that `run.allow` does not name, then
/// records it like the app (ADR-025).
fn env_deploy(
    dir: &str,
    e: &envs::Env,
    mut s: Settings,
    run: &RunOpts,
    d: Deploy,
) -> Result<ExitCode, String> {
    let url = envs::connect_url(e)?;
    s.defer_post_data = d.data.is_some() && d.wanted.is_some();
    let target = live::load(&url, &s).map_err(|e| e.to_string())?;
    let script = match d.wanted {
        Some(w) => tuskwright::diff_dbs(&target, w, &s),
        None => String::new(),
    };
    let plan = match &d.data {
        Some((from, o)) => {
            let p = datamove::plan(from, &url, d.wanted.unwrap_or(&target), o)?;
            print_plan(&p);
            Some(p)
        }
        None => None,
    };
    if script.trim().is_empty() && plan.is_none() {
        eprintln!("{} is up to date", e.name);
        return Ok(ExitCode::SUCCESS);
    }
    if !script.trim().is_empty() {
        println!("{script}");
    }
    let mut losses = danger::losses(&script)?;
    danger::count_rows(&url, &mut losses);
    for l in &losses {
        let rows = match l.rows {
            Some(n) if n > danger::COUNT_LIMIT => {
                format!(": over {} rows hold data", danger::COUNT_LIMIT)
            }
            Some(n) => format!(": {n} row(s) hold data"),
            None => String::new(),
        };
        eprintln!(
            "loses data: {} {}{rows}",
            l.danger.replacen('_', " ", 1),
            l.object
        );
    }
    let dangers = danger::check(&script, &allowed(&run.allow)?)?;
    if !dangers.is_empty() {
        let names: Vec<&str> = dangers.iter().map(|d| d.name()).collect();
        return Err(format!(
            "not deployed: the script has {} (allow with --allow)",
            names.join(", ")
        ));
    }
    if run.dry_run {
        eprintln!("dry run: nothing changed");
        return Ok(ExitCode::SUCCESS);
    }
    envs::ensure_baseline(dir, &e.name, &url)?;
    let mut body = format!("{}{script}", d.note);
    match (plan, d.data) {
        (Some(p), Some((from, _))) => {
            let tables = p.tables.len();
            run_data(&from, &url, p, &script)?;
            body.push_str(&format!(
                "\n\n-- Data copied from {}: {tables} table(s)\n",
                envs::mask(&from)
            ));
        }
        _ => live::run_sql(&url, &script).map_err(|e| e.to_string())?,
    }
    let path = envs::record(dir, e, &url, &body, &script, d.commit)?;
    eprintln!("deployed to {}; recorded {path}", e.name);
    Ok(ExitCode::SUCCESS)
}

fn env_cmd(cmd: EnvCmd) -> Result<ExitCode, String> {
    match cmd {
        EnvCmd::List { project: dir } => {
            let head = tuskwright::git::head(&dir).map(|(h, _)| h);
            for e in envs::load(&dir)? {
                let url = if e.url.is_empty() {
                    "(no connection)".to_owned()
                } else {
                    e.url.clone()
                };
                println!("{}  {url}", e.name);
                match envs::deployments(&dir, &e.name)?.first() {
                    Some(d) => {
                        let commit = envs::commit_of(&dir, d);
                        let behind = match (&commit, &head) {
                            (Some(c), Some(h)) => match tuskwright::git::behind(&dir, c, h) {
                                Some(0) => ", up to date".to_owned(),
                                Some(n) => format!(", {n} commit(s) behind"),
                                None => String::new(),
                            },
                            _ => String::new(),
                        };
                        let commit = commit.map(|c| format!(" (commit {c})")).unwrap_or_default();
                        println!("  last deployed: {d}{commit}{behind}");
                    }
                    None => println!("  nothing deployed yet"),
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        EnvCmd::Deploy {
            project: dir,
            env,
            run,
            opts,
        } => {
            let e = envs::find(&envs::load(&dir)?, &env)?;
            let s = opts.settings();
            let wanted = tuskwright::load_source(&dir, &s).map_err(|e| e.to_string())?;
            let d = Deploy {
                wanted: Some(&wanted),
                data: None,
                note: String::new(),
                commit: None,
            };
            env_deploy(&dir, &e, s, &run, d)
        }
        EnvCmd::Promote {
            project: dir,
            from,
            to,
            data,
            data_only,
            workers,
            truncate,
            run,
            opts,
        } => {
            let all = envs::load(&dir)?;
            let (f, t) = (envs::find(&all, &from)?, envs::find(&all, &to)?);
            let s = opts.settings();
            let from_url = envs::connect_url(&f)?;
            let rows = (data || data_only).then(|| {
                let o = datamove::DataOptions {
                    workers,
                    truncate,
                    as_is: data_only,
                    ..Default::default()
                };
                (from_url.clone(), o)
            });
            let wanted = if data_only {
                None
            } else {
                Some(live::load(&from_url, &s).map_err(|e| e.to_string())?)
            };
            let d = Deploy {
                wanted: wanted.as_ref(),
                data: rows,
                note: format!("-- Promoted from {}\n\n", f.name),
                commit: Some(envs::current_commit(&dir, &f.name).unwrap_or_default()),
            };
            env_deploy(&dir, &t, s, &run, d)
        }
        EnvCmd::Drift { project: dir, env } => {
            let e = envs::find(&envs::load(&dir)?, &env)?;
            let Some(snap) = envs::snapshots(&dir, &e.name)?.into_iter().next() else {
                return Err(format!(
                    "{env} has no snapshot yet: deploy to it with Tuskwright first"
                ));
            };
            let nodes = tuskwright::workspace::drift_nodes(&dir, &snap, &envs::connect_url(&e)?)?;
            if nodes.is_empty() {
                println!("{env} matches its last deployment");
                return Ok(ExitCode::SUCCESS);
            }
            println!(
                "{env} has {} change(s) made outside Tuskwright since its last deployment:",
                nodes.len()
            );
            for n in nodes {
                // The snapshot is A, the database B: "added" means added by hand.
                let name = n
                    .schema
                    .map(|s| format!("{s}.{}", n.name))
                    .unwrap_or(n.name);
                println!("  {} {} {name}", n.change, n.kind);
            }
            eprintln!("undo them: tuskwright env rollback {dir} {env} --before now");
            Ok(ExitCode::FAILURE)
        }
        EnvCmd::Rollback {
            project: dir,
            env,
            before,
            run,
        } => {
            let e = envs::find(&envs::load(&dir)?, &env)?;
            let deps = envs::deployments(&dir, &e.name)?;
            let (snap, before) = if before.as_deref() == Some("now") {
                (envs::snapshots(&dir, &e.name)?.into_iter().next(), None)
            } else {
                let d = match &before {
                    Some(b) => deps.iter().find(|d| d.contains(b.as_str())).cloned(),
                    None => deps.first().cloned(),
                }
                .ok_or_else(|| format!("no such deployment of {env}"))?;
                (envs::snapshot_before(&dir, &e.name, &d)?, Some(d))
            };
            let snap = snap.ok_or(
                "no snapshot from before it: it was deployed before Tuskwright kept snapshots",
            )?;
            let file = Path::new(&dir).join(&snap);
            let wanted = tuskwright::load_source(&file.to_string_lossy(), &Settings::default())
                .map_err(|e| e.to_string())?;
            // Back at a snapshot, the environment has the commit of the deployment that made it.
            let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_owned();
            let commit = deps
                .iter()
                .find(|d| !snap.ends_with(".baseline.sql") && name(d) == name(&snap))
                .and_then(|d| envs::commit_of(&dir, d))
                .unwrap_or_default();
            let note = format!(
                "-- Rolled back to {snap}{}\n\n",
                before.map(|b| format!(" (before {b})")).unwrap_or_default()
            );
            let d = Deploy {
                wanted: Some(&wanted),
                data: None,
                note,
                commit: Some(commit),
            };
            env_deploy(&dir, &e, Settings::default(), &run, d)
        }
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
        Cmd::Env { cmd } => return env_cmd(cmd),
        Cmd::Docs { source, title } => {
            let db = tuskwright::load_source(&source, &Settings::default())
                .map_err(|e| e.to_string())?;
            let title = title.unwrap_or_else(|| {
                let name = Path::new(&source).file_name().and_then(|n| n.to_str());
                format!("{} schema", name.unwrap_or("Database"))
            });
            print!(
                "{}",
                tuskwright::docs::markdown(&tuskwright::docs::docs(&db), &title)
            );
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
