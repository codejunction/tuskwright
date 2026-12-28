//! `tuskwright`: PostgreSQL schema-as-code from the command line.

use clap::{Args, Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use tuskwright::plugins::{self, Plugin, sdk};
use tuskwright::{Settings, danger, datamove, envs, install, live, project};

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
        /// Dangerous statements to allow (DROP_TABLE, ALTER_COLUMN, DROP_COLUMN, RESTART_WITH,
        /// UPDATE), or IGNORE_LIST to deploy a project that has a .pgcodekeeperignore.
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
    /// List what there is to install: `tuskwright list plugins`.
    #[command(subcommand)]
    List(ListCmd),
    /// Install a plugin for hosted PostgreSQL: `tuskwright install plugin supabase`.
    #[command(subcommand)]
    Install(InstallCmd),
    /// Remove a plugin: `tuskwright uninstall plugin supabase`.
    #[command(subcommand)]
    Uninstall(UninstallCmd),
    /// Use the installed plugins: what they can do, whether they can sign in, what they find.
    ///
    /// Credentials: the variable each plugin names, or TUSKWRIGHT_PLUGIN_<PROVIDER>_<KEY>.
    Plugin {
        #[command(subcommand)]
        cmd: PluginCmd,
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
    /// Serve a project to an AI agent (Devin CLI, Claude Code, Codex, Cursor…) over MCP on stdio.
    ///
    /// The agent reads, builds, compares, writes docs and runs read-only queries; it edits only
    /// the project's .sql files, so its changes are git changes you review. It never deploys.
    /// Example: devin mcp add tuskwright -- tuskwright mcp ./shop
    Mcp {
        project: String,
        /// An environment the agent may connect to; repeat for more. Default: all but the last.
        #[arg(long = "env")]
        envs: Vec<String>,
        /// No file changes: the agent only reads, compares and queries.
        #[arg(long)]
        read_only: bool,
    },
}

#[derive(Subcommand)]
enum ListCmd {
    /// The plugins for hosted PostgreSQL (Neon, Supabase, ...), installed or not.
    #[command(alias = "plugin")]
    Plugins,
}

#[derive(Subcommand)]
enum InstallCmd {
    /// Download the plugin of this version of Tuskwright, in place of the one there is.
    #[command(alias = "plugins")]
    Plugin {
        /// Which, as `tuskwright list plugins` names them; one or more.
        #[arg(required = true, value_name = "NAME")]
        names: Vec<String>,
    },
}

#[derive(Subcommand)]
enum UninstallCmd {
    /// Remove a plugin that `tuskwright install plugin` installed.
    #[command(alias = "plugins")]
    Plugin {
        /// Which, as `tuskwright list plugins` names them; one or more.
        #[arg(required = true, value_name = "NAME")]
        names: Vec<String>,
    },
}

#[derive(Subcommand)]
enum PluginCmd {
    /// The plugins installed, and what each can do.
    List,
    /// Checks a plugin's credentials with its provider (default: every plugin's).
    Status { provider: Option<String> },
    /// The databases a provider has for you; `--import-as` makes one an environment.
    Discover {
        provider: String,
        /// The new environment's name. It goes last, after what is there.
        #[arg(long, value_name = "ENV", requires = "resource")]
        import_as: Option<String>,
        /// Which database to import, as listed; `/<database>` after it for another one there.
        #[arg(long)]
        resource: Option<String>,
        /// The project to import it into.
        #[arg(long, default_value = ".")]
        project: String,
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
    Drift {
        project: String,
        #[arg(required_unless_present = "all")]
        env: Option<String>,
        /// Every environment that has been deployed to.
        #[arg(long, conflicts_with = "env")]
        all: bool,
    },
    /// Try a deployment on a copy of the target's schema, in a sandbox: another environment, or
    /// PROVIDER:RESOURCE. The copy is a new database there, on a new branch if the provider has
    /// branches; both go afterwards. A password for PROVIDER:RESOURCE: TUSKWRIGHT_SANDBOX_PASSWORD.
    TestMigrate {
        project: String,
        /// The environment the deployment is for. It is only read.
        #[arg(long)]
        target: String,
        #[arg(long)]
        sandbox: String,
        /// SQL to run afterwards: no statement may fail or return false.
        #[arg(long, value_name = "FILE")]
        assert: Option<PathBuf>,
    },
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
    /// Dangerous statements to allow (DROP_TABLE, ALTER_COLUMN, DROP_COLUMN, RESTART_WITH,
    /// UPDATE), or IGNORE_LIST to deploy a project that has a .pgcodekeeperignore.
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
    /// Build indexes CONCURRENTLY: one at a time after the rest, outside its transaction.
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
    let mut l = envs::link(e, None)?;
    let url = l.url.clone();
    s.defer_post_data = d.data.is_some() && d.wanted.is_some();
    let mut target = live::load(&url, &s).map_err(|e| e.to_string())?;
    plugins::apply(&l.rules, &mut target);
    let wanted = d.wanted.map(|w| {
        let mut w = w.clone();
        plugins::apply(&l.rules, &mut w);
        w
    });
    let script = match &wanted {
        Some(w) => tuskwright::diff_dbs(&target, w, &s),
        None => String::new(),
    };
    let plan = match &d.data {
        Some((from, o)) => {
            let mut o = o.clone();
            o.workers = o.workers.min(l.max_workers.unwrap_or(o.workers)).max(1);
            let p = datamove::plan(from, &url, wanted.as_ref().unwrap_or(&target), &o)?;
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
        eprintln!("loses data: {l}");
    }
    danger::refuse(&script, dir, &allowed(&run.allow)?)?;
    if run.dry_run {
        eprintln!("dry run: nothing changed");
        return Ok(ExitCode::SUCCESS);
    }
    before_deploy(e, &mut l)?;
    envs::ensure_baseline(dir, &e.name, &url)?;
    let mut body = format!("{}{script}", d.note);
    let mut result = Ok(ExitCode::SUCCESS);
    match (plan, d.data) {
        (Some(p), Some((from, _))) => {
            let tables = p.tables.len();
            run_data(&from, &url, p, &script)?;
            body.push_str(&format!(
                "\n\n-- Data copied from {}: {tables} table(s)\n",
                envs::mask(&from)
            ));
        }
        _ => match live::run_sql(&url, &script) {
            Ok(()) => {}
            // Part of it is deployed, so it is recorded too.
            Err(why @ tuskwright::Error::Unfinished(_)) => {
                body.push_str(&live::unfinished_note(&why.to_string()));
                result = Err(why.to_string());
            }
            Err(why) => return Err(why.to_string()),
        },
    }
    let path = envs::record(dir, e, &url, &body, &script, d.commit)?;
    if e.hooks.post_deploy
        && let Some(p) = &mut l.plugin
    {
        let changed = danger::objects(&script);
        // The deployment stands whatever comes of this.
        match p.hook("deploy.post_hook", &deployment(e, &url, changed)) {
            Ok(said) => said.iter().for_each(|m| eprintln!("{}: {m}", e.name)),
            Err(why) => eprintln!("warning: after the deployment: {why}"),
        }
    }
    let part = if result.is_err() { " in part" } else { "" };
    eprintln!("deployed{part} to {}; recorded {path}", e.name);
    result
}

fn deployment(e: &envs::Env, url: &str, applied_objects: Vec<String>) -> sdk::Deployment {
    sdk::Deployment {
        resource_id: e.provider_resource_id.clone(),
        postgres_url: url.to_owned(),
        applied_objects,
    }
}

/// The provider's backup and check; nothing is deployed when one fails.
fn before_deploy(e: &envs::Env, l: &mut envs::Link) -> Result<(), String> {
    let h = &e.hooks;
    if !(h.pre_deploy_backup || h.pre_deploy || h.post_deploy) {
        return Ok(());
    }
    let Some(p) = &mut l.plugin else {
        return Err(format!("{} has hooks and no provider to run them", e.name));
    };
    if h.pre_deploy_backup {
        eprintln!("{}: backing up", e.name);
        let b = p.backup(
            &e.provider_resource_id,
            &format!("tuskwright-{}", envs::stamp()),
        );
        let b = b.map_err(|why| format!("not deployed, for want of a backup: {why}"))?;
        eprintln!("{}: backup {} ({})", e.name, b.backup_id, b.status);
    }
    if h.pre_deploy {
        let said = p.hook("deploy.pre_hook", &deployment(e, &l.url, vec![]));
        for m in said.map_err(|why| format!("not deployed: {why}"))? {
            eprintln!("{}: {m}", e.name);
        }
    }
    Ok(())
}

/// Deletes the branch a test made, however it ends.
struct Branch<'a> {
    plugin: &'a mut Plugin,
    resource: String,
}

impl Drop for Branch<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.plugin.delete_branch(&self.resource) {
            eprintln!("warning: branch {} is left to delete: {e}", self.resource);
        }
    }
}

fn test_migrate(
    dir: &str,
    target: &str,
    sandbox: &str,
    asserts: Option<&Path>,
) -> Result<ExitCode, String> {
    let asserts = asserts
        .map(|p| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display())))
        .transpose()?;
    let all = envs::load(dir)?;
    let e = envs::find(&all, target)?;
    if e.name == sandbox {
        return Err("the sandbox has to be another environment than the target".into());
    }
    let l = envs::link(&e, Some(sdk::Purpose::Dump))?;
    // Roles are the server's, and the sandbox is another one.
    let mut s = Settings::default();
    s.ignore_privileges = true;
    let mut now = live::load(&l.url, &s).map_err(|e| e.to_string())?;
    let mut wanted = tuskwright::load_source(dir, &s).map_err(|e| e.to_string())?;
    plugins::apply(&l.rules, &mut now);
    plugins::apply(&l.rules, &mut wanted);
    let verify = |url: &str| {
        tuskwright::verify::verify(&now, &wanted, &l.rules, &s, url, asserts.as_deref())
    };
    let place = match (
        all.iter().find(|x| x.name == sandbox),
        sandbox.split_once(':'),
    ) {
        (Some(x), _) => x
            .provider
            .clone()
            .map(|p| (p, x.provider_resource_id.clone())),
        (None, Some((p, r))) => Some((p.to_owned(), r.to_owned())),
        (None, None) => return Err(envs::find(&all, sandbox).err().unwrap_or_default()),
    };
    let password_of = if sandbox.contains(':') {
        "sandbox"
    } else {
        sandbox
    };
    let said = match place {
        None => verify(&envs::link(&envs::find(&all, sandbox)?, None)?.url)?,
        Some((provider, source)) => {
            let mut plugin = Plugin::open(&provider)?;
            if !plugin.can(sdk::capability::BRANCHES) {
                return Err(format!("{provider} has no branches to test on"));
            }
            let name = format!("tw-test-{}", envs::stamp().replace(':', "").to_lowercase());
            eprintln!("sandbox: branch {name} of {source}");
            let b = plugin.create_branch(&source, &name)?;
            let branch = Branch {
                plugin: &mut plugin,
                resource: b.resource_id,
            };
            let to = {
                let password = envs::password(password_of);
                let p = password.as_deref();
                branch
                    .plugin
                    .connect(&branch.resource, sdk::Purpose::Ddl, p)?
            };
            verify(&to.postgres_url)?
        }
    };
    println!("{target}: {said}");
    Ok(ExitCode::SUCCESS)
}

fn list_plugins() {
    let all = install::list();
    let wide = |f: fn(&install::Listed) -> &str| all.iter().map(|p| f(p).chars().count()).max();
    let (a, b) = (
        wide(|p| &p.name).unwrap_or(0),
        wide(|p| &p.provider).unwrap_or(0),
    );
    for p in &all {
        println!("{:a$}  {:b$}  {}", p.name, p.provider, p.state);
    }
}

fn plugin_cmd(cmd: PluginCmd) -> Result<ExitCode, String> {
    match cmd {
        PluginCmd::List => {
            let all = plugins::installed();
            if all.is_empty() {
                eprintln!("no plugins installed");
            }
            for (name, path) in all {
                match Plugin::start(&path) {
                    Ok(p) => {
                        let m = &p.manifest;
                        println!(
                            "{name}  {} {}  {}",
                            m.display_name,
                            m.version,
                            path.display()
                        );
                        println!("  {}", m.capabilities.join(", "));
                    }
                    Err(e) => println!("{name}  {}\n  does not work: {e}", path.display()),
                }
            }
        }
        PluginCmd::Status { provider } => {
            let names = match provider {
                Some(p) => vec![p],
                None => plugins::installed().into_keys().collect(),
            };
            let mut good = true;
            for n in names {
                match Plugin::open(&n).and_then(|mut p| p.account()) {
                    Ok(a) if a.valid => println!("{n}  {}", a.account_label.unwrap_or_default()),
                    r => {
                        good = false;
                        let why = r.err().unwrap_or("the credentials are not valid".into());
                        println!("{n}  {why}");
                    }
                }
            }
            if !good {
                return Ok(ExitCode::FAILURE);
            }
        }
        PluginCmd::Discover {
            provider,
            import_as,
            resource,
            project: dir,
        } => {
            let found = Plugin::open(&provider)?.instances()?;
            if let (Some(name), Some(r)) = (import_as, resource) {
                // Or one database of a server that is listed.
                let within = |id: &str| r.strip_prefix(id).is_some_and(|d| d.starts_with('/'));
                if !found
                    .iter()
                    .any(|i| i.resource_id == r || within(&i.resource_id))
                {
                    return Err(format!("{provider} has no {r} for you"));
                }
                envs::add_provider(&dir, &name, &provider, &r)?;
                eprintln!("{name} is {provider}: {r}");
                return Ok(ExitCode::SUCCESS);
            }
            for i in found {
                let more = [
                    i.region,
                    i.pg_version.map(|v| format!("PostgreSQL {v}")),
                    i.status,
                ];
                let more: Vec<String> = more.into_iter().flatten().collect();
                let branch = if i.is_branch { "  " } else { "" };
                println!("{branch}{}  {}  {}", i.resource_id, i.name, more.join(", "));
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn env_cmd(cmd: EnvCmd) -> Result<ExitCode, String> {
    match cmd {
        EnvCmd::List { project: dir } => {
            let head = tuskwright::git::head(&dir).map(|(h, _)| h);
            for e in envs::load(&dir)? {
                let url = if e.url.is_empty() && e.provider.is_none() {
                    "(no connection)".to_owned()
                } else {
                    e.place()
                };
                println!("{}  {url}", e.name);
                println!("  {}", envs::summary(&dir, &e.name, head.as_deref())?);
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
            let from_url = envs::link(&f, None)?.url;
            let rows = (data || data_only).then(|| {
                let o = datamove::DataOptions {
                    workers,
                    truncate,
                    as_is: data_only,
                    ..Default::default()
                };
                // From a read replica, when the provider has one.
                let rows = envs::link(&f, Some(sdk::Purpose::BulkRead))?.url;
                Ok::<_, String>((rows, o))
            });
            let rows = rows.transpose()?;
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
        EnvCmd::Drift {
            project: dir, env, ..
        } => {
            let all = envs::load(&dir)?;
            let Some(env) = env else {
                return drift_all(&dir, &all);
            };
            let e = envs::find(&all, &env)?;
            let changes = envs::drift(&dir, &e.name, &envs::link(&e, None)?)?;
            if changes.is_empty() {
                println!("{env} matches its last deployment");
                return Ok(ExitCode::SUCCESS);
            }
            print_drift(&env, &changes);
            eprintln!("undo them: tuskwright env rollback {dir} {env} --before now");
            Ok(ExitCode::FAILURE)
        }
        EnvCmd::TestMigrate {
            project: dir,
            target,
            sandbox,
            assert,
        } => test_migrate(&dir, &target, &sandbox, assert.as_deref()),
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

fn print_drift(env: &str, changes: &[String]) {
    println!(
        "{env} has {} change(s) made outside Tuskwright since its last deployment:",
        changes.len()
    );
    for c in changes {
        println!("  {c}");
    }
}

/// One that cannot be reached does not keep the others from being checked, and is no match.
fn drift_all(dir: &str, all: &[envs::Env]) -> Result<ExitCode, String> {
    let mut good = true;
    for e in all {
        if envs::snapshots(dir, &e.name)?.is_empty() {
            println!("{} has nothing to compare with yet", e.name);
            continue;
        }
        match envs::link(e, None).and_then(|l| envs::drift(dir, &e.name, &l)) {
            Ok(c) if c.is_empty() => println!("{} matches its last deployment", e.name),
            Ok(c) => {
                good = false;
                print_drift(&e.name, &c);
            }
            Err(why) => {
                good = false;
                println!("{} could not be checked: {}", e.name, plugins::redact(&why));
            }
        }
    }
    Ok(if good {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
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
                danger::refuse(&script, &source, &allowed(&allow)?)?;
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
            danger::refuse(&script, &source, &allowed(&allow)?)?;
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
        Cmd::Plugin { cmd } => return plugin_cmd(cmd),
        Cmd::List(ListCmd::Plugins) => list_plugins(),
        Cmd::Install(InstallCmd::Plugin { names }) => {
            for (name, version) in install::install(&names, true)? {
                println!("{name} is installed ({version})");
            }
        }
        Cmd::Uninstall(UninstallCmd::Plugin { names }) => {
            for name in names {
                let other = install::uninstall(&name)?;
                println!("{name} is uninstalled");
                if let Some(path) = other {
                    println!("  another copy is used from now on: {}", path.display());
                }
            }
        }
        Cmd::Mcp {
            project: dir,
            envs,
            read_only,
        } => tuskwright::mcp::Guard::new(&dir, envs, read_only)?.serve()?,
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
            eprintln!("error: {}", plugins::redact(&e));
            ExitCode::from(2)
        }
    }
}
