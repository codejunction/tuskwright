//! Data migration with the schema (ADR-020): a plan that splits every table into batches of
//! pages, a run that copies them with parallel workers from one snapshot of the source, and the
//! same plan as a bash script for `psql`.

use crate::convert::DATA_MARKER;
use crate::kinds::{column, table};
use crate::live::{describe, tls};
use crate::model::{Db, Kind, quote, quote_string};
use futures_util::SinkExt;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tokio_postgres::Client;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DataOptions {
    /// `schema.table` names to copy; empty: every table the source and the desired schema share.
    pub tables: Vec<String>,
    /// Connections to each database that copy batches at the same time.
    pub workers: usize,
    /// Rows per batch (estimated from the table's statistics).
    pub batch_rows: u64,
    /// Empty the target tables first (`TRUNCATE`).
    pub truncate: bool,
    /// `session_replication_role = replica` on the target: no triggers, no foreign key checks.
    pub skip_triggers: bool,
    /// Data only: copy into the target's tables as they are, with no schema change (ADR-022).
    pub as_is: bool,
}

impl Default for DataOptions {
    fn default() -> Self {
        Self {
            tables: Vec::new(),
            workers: 4,
            batch_rows: 50_000,
            truncate: false,
            skip_triggers: false,
            as_is: false,
        }
    }
}

/// Pages `from..to` of a table; `to` is open for the last batch, and `0..` is the whole table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub from: u64,
    pub to: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TablePlan {
    pub schema: String,
    pub name: String,
    pub columns: Vec<String>,
    /// Estimated rows (`reltuples`); -1 when the source has no statistics for it.
    pub rows: i64,
    pub pages: i64,
    /// Tables of one level run together; a level waits for the ones before it.
    pub level: u32,
    pub batches: Vec<Batch>,
    /// Sequences owned by its columns, quoted and qualified.
    pub sequences: Vec<String>,
    /// The table exists in the target and has rows.
    pub target_rows: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub options: DataOptions,
    /// In run order: by level, then by name.
    pub tables: Vec<TablePlan>,
    /// Source tables left out, with the reason.
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
    /// `server_version_num` of the source.
    pub source_version: i32,
}

impl TablePlan {
    pub fn key(&self) -> String {
        format!("{}.{}", self.schema, self.name)
    }

    pub fn qualified(&self) -> String {
        format!("{}.{}", quote(&self.schema), quote(&self.name))
    }

    fn column_list(&self) -> String {
        let q: Vec<String> = self.columns.iter().map(|c| quote(c)).collect();
        q.join(", ")
    }

    /// Reads one batch from the source.
    pub fn copy_out(&self, b: Batch) -> String {
        let range = match (b.from, b.to) {
            (0, None) => String::new(),
            (f, None) => format!(" WHERE ctid >= '({f},0)'::tid"),
            (f, Some(t)) => format!(" WHERE ctid >= '({f},0)'::tid AND ctid < '({t},0)'::tid"),
        };
        format!(
            "COPY (SELECT {} FROM ONLY {}{range}) TO STDOUT",
            self.column_list(),
            self.qualified()
        )
    }

    /// Writes a batch into the target.
    pub fn copy_in(&self) -> String {
        format!(
            "COPY {} ({}) FROM STDIN",
            self.qualified(),
            self.column_list()
        )
    }
}

impl Plan {
    pub fn levels(&self) -> u32 {
        self.tables.iter().map(|t| t.level + 1).max().unwrap_or(0)
    }

    pub fn batch_count(&self) -> usize {
        self.tables.iter().map(|t| t.batches.len()).sum()
    }

    fn truncate_sql(&self) -> Option<String> {
        let names: Vec<String> = self
            .tables
            .iter()
            .map(|t| format!("ONLY {}", t.qualified()))
            .collect();
        (self.options.truncate && !names.is_empty())
            .then(|| format!("TRUNCATE {}", names.join(", ")))
    }

    /// Run on the source: one `SELECT setval(...)` per used sequence, to run on the target.
    fn sequences_sql(&self) -> Option<String> {
        let seqs: Vec<String> = self
            .tables
            .iter()
            .flat_map(|t| &t.sequences)
            .map(|s| quote_string(s))
            .collect();
        (!seqs.is_empty()).then(|| {
            format!(
                "SELECT format('SELECT setval(%L, %s, true);', format('%I.%I', schemaname, sequencename), last_value) \
                 FROM pg_sequences WHERE last_value IS NOT NULL \
                 AND format('%I.%I', schemaname, sequencename) = ANY (ARRAY[{}])",
                seqs.join(", ")
            )
        })
    }

    fn analyze_sql(&self) -> Option<String> {
        let names: Vec<String> = self.tables.iter().map(TablePlan::qualified).collect();
        (!names.is_empty()).then(|| format!("ANALYZE {}", names.join(", ")))
    }
}

/// The schema script before the data copy and the statements held back until after it.
pub fn split(sql: &str) -> (&str, &str) {
    match sql.split_once(DATA_MARKER) {
        Some((pre, post)) => (pre.trim(), post.trim()),
        None => (sql.trim(), ""),
    }
}

/// Page ranges of about `batch_rows` rows; one batch when ranges are not cheap (`ranges`
/// false: a source before PostgreSQL 14 has no TID range scan) or the table is small.
fn batches(pages: i64, rows: i64, batch_rows: u64, ranges: bool) -> Vec<Batch> {
    let whole = vec![Batch { from: 0, to: None }];
    if !ranges || pages <= 1 {
        return whole;
    }
    let pages = pages as u64;
    let per = if rows > 0 {
        ((batch_rows.max(1) as f64) * pages as f64 / rows as f64).max(1.0) as u64
    } else {
        1024 // no statistics: 8 MB of pages
    };
    if per >= pages {
        return whole;
    }
    let n = pages.div_ceil(per);
    (0..n)
        .map(|i| Batch {
            from: i * per,
            to: (i + 1 < n).then(|| (i + 1) * per),
        })
        .collect()
}

/// Levels from `refs` (table → the tables it references, by index): a table comes after the
/// ones it references. Tables in a cycle go last; they are returned too.
fn levels(n: usize, refs: &[HashSet<usize>]) -> (Vec<u32>, Vec<usize>) {
    let mut level = vec![u32::MAX; n];
    let mut placed = 0;
    let mut current = 0;
    while placed < n {
        let ready: Vec<usize> = (0..n)
            .filter(|&i| level[i] == u32::MAX)
            .filter(|&i| refs[i].iter().all(|&r| r == i || level[r] < current))
            .collect();
        if ready.is_empty() {
            break;
        }
        for &i in &ready {
            level[i] = current;
        }
        placed += ready.len();
        current += 1;
    }
    let cycle: Vec<usize> = (0..n).filter(|&i| level[i] == u32::MAX).collect();
    for &i in &cycle {
        level[i] = current;
    }
    (level, cycle)
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
}

async fn connect(url: &str) -> Result<Client, String> {
    let (client, conn) = tokio_postgres::connect(url, tls().map_err(|e| e.to_string())?)
        .await
        .map_err(|e| format!("connect: {}", describe(&e)))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    Ok(client)
}

fn db_err(what: &str) -> impl Fn(tokio_postgres::Error) -> String + '_ {
    move |e| format!("{what}: {}", describe(&e))
}

const SOURCE_TABLES: &str = "\
SELECT n.nspname::text, c.relname::text, c.reltuples::float8,
       (pg_relation_size(c.oid) / current_setting('block_size')::int)::int8,
       coalesce((SELECT array_agg(a.attname::text ORDER BY a.attnum) FROM pg_attribute a
                 WHERE a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
                   AND a.attgenerated = ''), '{}'::text[])
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE c.relkind = 'r' AND n.nspname <> 'information_schema' AND n.nspname !~ '^pg_'
  AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_class'::regclass
                  AND d.objid = c.oid AND d.deptype = 'e')
ORDER BY 1, 2";

const SOURCE_SEQUENCES: &str = "\
SELECT tn.nspname::text, t.relname::text, format('%I.%I', sn.nspname, s.relname)
FROM pg_depend d
JOIN pg_class s ON s.oid = d.objid AND s.relkind = 'S'
JOIN pg_namespace sn ON sn.oid = s.relnamespace
JOIN pg_class t ON t.oid = d.refobjid
JOIN pg_namespace tn ON tn.oid = t.relnamespace
WHERE d.classid = 'pg_class'::regclass AND d.refclassid = 'pg_class'::regclass
  AND d.deptype IN ('a', 'i')";

const TARGET_TABLES: &str = "\
SELECT n.nspname::text, c.relname::text,
       EXISTS (SELECT 1 FROM pg_trigger g WHERE g.tgrelid = c.oid AND NOT g.tgisinternal)
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE c.relkind IN ('r', 'p')";

/// Foreign keys in force in the target, to the leaf tables of a partitioned table.
const TARGET_FKS: &str = "\
SELECT cn.nspname::text, c.relname::text, fn.nspname::text, f.relname::text
FROM pg_constraint k
JOIN pg_class c ON c.oid = k.conrelid
JOIN pg_namespace cn ON cn.oid = c.relnamespace
CROSS JOIN LATERAL (SELECT k.confrelid AS relid
                    UNION SELECT relid FROM pg_partition_tree(k.confrelid) WHERE isleaf) l
JOIN pg_class f ON f.oid = l.relid AND f.relkind = 'r'
JOIN pg_namespace fn ON fn.oid = f.relnamespace
WHERE k.contype = 'f' AND c.relkind = 'r'";

/// How the desired schema defines a table: `None` columns when the model does not list all of
/// them (partitions, typed tables and inheritance children get theirs from elsewhere).
struct Desired {
    foreign: bool,
    /// Column name and whether it is generated.
    columns: Option<Vec<(String, bool)>>,
}

fn desired_tables(db: &Db) -> HashMap<String, Desired> {
    db.st(0)
        .descendants()
        .into_iter()
        .filter(|st| st.kind() == Kind::Table)
        .map(|st| {
            let t = table::tbl(st);
            let foreign = matches!(
                t.tkind,
                table::TableKind::ForeignSimple { .. } | table::TableKind::ForeignPartition { .. }
            );
            let full = matches!(t.tkind, table::TableKind::Simple) && t.inherits.is_empty();
            let columns = full.then(|| {
                st.columns()
                    .map(|c| {
                        (
                            c.name().to_owned(),
                            column::col(c).generation_option.is_some(),
                        )
                    })
                    .collect()
            });
            (
                format!("{}.{}", st.schema_name(), st.name()),
                Desired { foreign, columns },
            )
        })
        .collect()
}

/// Plans copying the rows of `source` into `target`, whose schema will be `desired`.
pub fn plan(source: &str, target: &str, desired: &Db, opts: &DataOptions) -> Result<Plan, String> {
    if source.trim_end_matches('/') == target.trim_end_matches('/') {
        return Err("The data source and the target are the same database.".into());
    }
    let wanted = desired_tables(desired);
    runtime()?.block_on(async {
        let src = connect(source).await.map_err(|e| format!("source {e}"))?;
        let dst = connect(target).await.map_err(|e| format!("target {e}"))?;
        let version: i32 = src
            .query_one("SELECT current_setting('server_version_num')::int", &[])
            .await
            .map_err(db_err("source"))?
            .get(0);
        let ranges = version >= 140_000;
        let mut seqs: HashMap<String, Vec<String>> = HashMap::new();
        for r in src
            .query(SOURCE_SEQUENCES, &[])
            .await
            .map_err(db_err("source"))?
        {
            let key = format!("{}.{}", r.get::<_, String>(0), r.get::<_, String>(1));
            seqs.entry(key).or_default().push(r.get(2));
        }
        let mut in_target: HashMap<String, bool> = HashMap::new();
        for r in dst
            .query(TARGET_TABLES, &[])
            .await
            .map_err(db_err("target"))?
        {
            let key = format!("{}.{}", r.get::<_, String>(0), r.get::<_, String>(1));
            in_target.insert(key, r.get(2));
        }
        let mut tables = Vec::new();
        let mut skipped = Vec::new();
        for r in src
            .query(SOURCE_TABLES, &[])
            .await
            .map_err(db_err("source"))?
        {
            let (schema, name): (String, String) = (r.get(0), r.get(1));
            let key = format!("{schema}.{name}");
            if !opts.tables.is_empty() && !opts.tables.contains(&key) {
                continue;
            }
            let Some(d) = wanted.get(&key) else {
                skipped.push(format!("{key}: not in the target schema"));
                continue;
            };
            if d.foreign {
                skipped.push(format!("{key}: a foreign table in the target schema"));
                continue;
            }
            let source_cols: Vec<String> = r.get(4);
            let mut notes = Vec::new();
            let columns: Vec<String> = match &d.columns {
                None => source_cols,
                Some(cols) => {
                    let (keep, left): (Vec<String>, Vec<String>) =
                        source_cols.into_iter().partition(|c| {
                            cols.iter().any(|(n, generated)| n == c && !generated)
                        });
                    if !left.is_empty() {
                        notes.push(format!(
                            "Not copied (not in the target schema, or generated there): {}",
                            left.join(", ")
                        ));
                    }
                    keep
                }
            };
            if columns.is_empty() {
                skipped.push(format!("{key}: no columns to copy"));
                continue;
            }
            let rows = r.get::<_, f64>(2) as i64;
            let pages: i64 = r.get(3);
            let triggers = in_target.get(&key).copied();
            if triggers == Some(true) && !opts.skip_triggers {
                notes.push(
                    "Has triggers in the target: they run for every copied row.".to_owned(),
                );
            }
            let target_rows = match triggers {
                Some(_) => dst
                    .query_one(
                        &format!(
                            "SELECT EXISTS (SELECT 1 FROM ONLY {}.{})",
                            quote(&schema),
                            quote(&name)
                        ),
                        &[],
                    )
                    .await
                    .map_err(db_err("target"))?
                    .get(0),
                None => false,
            };
            tables.push(TablePlan {
                batches: batches(pages, rows, opts.batch_rows, ranges),
                sequences: seqs.remove(&key).unwrap_or_default(),
                schema,
                name,
                columns,
                rows,
                pages,
                level: 0,
                target_rows,
                notes,
            });
        }
        let mut warnings = Vec::new();
        if !ranges && !tables.is_empty() {
            warnings.push(format!(
                "The source runs PostgreSQL {}: each table is copied in one batch (page batches need 14 or later).",
                version / 10_000
            ));
        }
        if !opts.skip_triggers {
            let index: HashMap<String, usize> = tables
                .iter()
                .enumerate()
                .map(|(i, t)| (t.key(), i))
                .collect();
            let mut refs = vec![HashSet::new(); tables.len()];
            for r in dst.query(TARGET_FKS, &[]).await.map_err(db_err("target"))? {
                let from = format!("{}.{}", r.get::<_, String>(0), r.get::<_, String>(1));
                let to = format!("{}.{}", r.get::<_, String>(2), r.get::<_, String>(3));
                if let (Some(&a), Some(&b)) = (index.get(&from), index.get(&to)) {
                    refs[a].insert(b);
                }
            }
            let (level, cycle) = levels(tables.len(), &refs);
            for (i, t) in tables.iter_mut().enumerate() {
                t.level = level[i];
                if refs[i].contains(&i) {
                    t.batches = vec![Batch { from: 0, to: None }];
                    t.notes.push(
                        "References itself: copied in one batch. If rows refer to rows stored after them, turn on Skip triggers and foreign key checks (--skip-triggers).".to_owned(),
                    );
                }
            }
            if !cycle.is_empty() {
                let names: Vec<String> = cycle.iter().map(|&i| tables[i].key()).collect();
                warnings.push(format!(
                    "Foreign keys in the target form a cycle between {}: they are copied last, and need Skip triggers and foreign key checks (--skip-triggers) if rows refer to each other.",
                    names.join(", ")
                ));
            }
        }
        let filled = tables.iter().filter(|t| t.target_rows).count();
        if filled > 0 && !opts.truncate {
            warnings.push(format!(
                "{filled} target table(s) already have rows: copied rows are added to them, and a duplicate key fails its batch. Turn on Empty the target tables first (--truncate) to replace them."
            ));
        }
        tables.sort_by(|a, b| (a.level, &a.schema, &a.name).cmp(&(b.level, &b.schema, &b.name)));
        Ok(Plan {
            options: opts.clone(),
            tables,
            skipped,
            warnings,
            source_version: version,
        })
    })
}

// ------------------------------------------------------------------------------ the run

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableProgress {
    pub table: String,
    pub rows: u64,
    pub batches: usize,
    pub done: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// `schema`, `data`, `post-data`, `finish`, then `done`.
    pub phase: String,
    pub tables: Vec<TableProgress>,
    pub finished: bool,
    pub error: Option<String>,
    pub millis: u128,
}

struct Run {
    seq: usize,
    /// What the run is, for a client that attaches later: source, target, plan and the
    /// caller's `meta`.
    info: serde_json::Value,
    progress: Mutex<Progress>,
    stop: AtomicBool,
    started: std::time::Instant,
}

impl Run {
    fn progress(&self) -> std::sync::MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn update(&self, f: impl FnOnce(&mut Progress)) {
        let mut p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut p);
        p.millis = self.started.elapsed().as_millis();
    }
}

fn runs() -> std::sync::MutexGuard<'static, HashMap<String, Arc<Run>>> {
    static RUNS: OnceLock<Mutex<HashMap<String, Arc<Run>>>> = OnceLock::new();
    RUNS.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Refuses while a migration runs: deploys and new runs wait until it finishes or is stopped.
pub fn ensure_idle() -> Result<(), String> {
    idle(&runs())
}

fn idle(all: &HashMap<String, Arc<Run>>) -> Result<(), String> {
    match all.values().find(|r| !r.progress().finished) {
        Some(r) => {
            // The database name only: the URL can hold a password.
            let url = r.info["target"].as_str().unwrap_or_default();
            let db = url.split('?').next().unwrap_or_default().rsplit('/').next();
            Err(format!(
                "A data migration into {} is running. Wait for it to finish or stop it first.",
                db.unwrap_or("the target")
            ))
        }
        None => Ok(()),
    }
}

/// The latest run, running or finished: `{ id, source, target, plan, meta, progress }`.
pub fn current() -> Option<serde_json::Value> {
    let (id, run) = runs()
        .iter()
        .max_by_key(|(_, r)| r.seq)
        .map(|(id, r)| (id.clone(), r.clone()))?;
    let mut v = run.info.clone();
    v["progress"] = serde_json::to_value(progress(&id).ok()?).ok()?;
    v["id"] = id.into();
    Some(v)
}

/// Starts the migration in the background: `sql` is the schema script, split at
/// `DATA_MARKER`. Returns the run's id for `progress` and `stop`. `meta` is kept for
/// `current`. One run at a time.
pub fn start(
    source: &str,
    target: &str,
    plan: Plan,
    sql: &str,
    meta: serde_json::Value,
) -> Result<String, String> {
    if source.trim_end_matches('/') == target.trim_end_matches('/') {
        return Err("The data source and the target are the same database.".into());
    }
    let mut all = runs();
    idle(&all)?;
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let id = format!("data{seq}");
    let info =
        serde_json::json!({ "source": source, "target": target, "plan": &plan, "meta": meta });
    let run = Arc::new(Run {
        seq,
        info,
        progress: Mutex::new(Progress {
            phase: "schema".into(),
            tables: plan
                .tables
                .iter()
                .map(|t| TableProgress {
                    table: t.key(),
                    rows: 0,
                    batches: t.batches.len(),
                    done: 0,
                })
                .collect(),
            ..Default::default()
        }),
        stop: AtomicBool::new(false),
        started: std::time::Instant::now(),
    });
    all.insert(id.clone(), run.clone());
    drop(all);
    let (source, target, sql) = (source.to_owned(), target.to_owned(), sql.to_owned());
    std::thread::spawn(move || {
        let result =
            runtime().and_then(|rt| rt.block_on(execute(&source, &target, &plan, &sql, &run)));
        run.update(|p| {
            p.finished = true;
            match result {
                Ok(()) => p.phase = "done".into(),
                Err(e) => p.error = Some(e),
            }
        });
    });
    Ok(id)
}

/// Where run `id` is.
pub fn progress(id: &str) -> Result<Progress, String> {
    let run = runs().get(id).cloned().ok_or("no such data run")?;
    let mut p = run
        .progress
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if !p.finished {
        p.millis = run.started.elapsed().as_millis();
    }
    Ok(p)
}

/// Stops run `id` after the batches in progress.
pub fn stop(id: &str) -> Result<(), String> {
    let run = runs().get(id).cloned().ok_or("no such data run")?;
    run.stop.store(true, Ordering::Relaxed);
    Ok(())
}

async fn copy_batch(src: &Client, dst: &Client, t: &TablePlan, b: Batch) -> Result<u64, String> {
    let what = || {
        format!(
            "{} pages {}..{}",
            t.key(),
            b.from,
            b.to.map(|x| x.to_string()).unwrap_or_default()
        )
    };
    let out = src
        .copy_out(&t.copy_out(b))
        .await
        .map_err(|e| format!("reading {}: {}", what(), describe(&e)))?;
    let sink = dst
        .copy_in(&t.copy_in())
        .await
        .map_err(|e| format!("writing {}: {}", what(), describe(&e)))?;
    let mut out = std::pin::pin!(out);
    let mut sink = std::pin::pin!(sink);
    sink.send_all(&mut out)
        .await
        .map_err(|e| format!("copying {}: {}", what(), describe(&e)))?;
    sink.as_mut()
        .finish()
        .await
        .map_err(|e| format!("writing {}: {}", what(), describe(&e)))
}

async fn execute(
    source: &str,
    target: &str,
    plan: &Plan,
    sql: &str,
    run: &Run,
) -> Result<(), String> {
    let (pre, post) = split(sql);
    let dst = connect(target).await.map_err(|e| format!("target {e}"))?;
    if !pre.is_empty() {
        dst.batch_execute(pre).await.map_err(db_err("schema"))?;
    }
    // One snapshot of the source for every worker, held until the copy is done.
    let coordinator = connect(source).await.map_err(|e| format!("source {e}"))?;
    coordinator
        .batch_execute("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await
        .map_err(db_err("source"))?;
    let snapshot: String = coordinator
        .query_one("SELECT pg_export_snapshot()", &[])
        .await
        .map_err(db_err("source snapshot"))?
        .get(0);
    if let Some(t) = plan.truncate_sql() {
        dst.batch_execute(&t)
            .await
            .map_err(db_err("emptying the target tables"))?;
    }
    run.update(|p| p.phase = "data".into());
    let workers = plan.options.workers.clamp(1, plan.batch_count().max(1));
    let mut pairs = Vec::new();
    for _ in 0..workers {
        let s = connect(source).await.map_err(|e| format!("source {e}"))?;
        s.batch_execute(&format!(
            "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY; SET TRANSACTION SNAPSHOT {}",
            quote_string(&snapshot)
        ))
        .await
        .map_err(db_err("source snapshot"))?;
        let d = connect(target).await.map_err(|e| format!("target {e}"))?;
        if plan.options.skip_triggers {
            d.batch_execute("SET session_replication_role = replica")
                .await
                .map_err(db_err("skipping triggers (needs a superuser or SET privilege on session_replication_role)"))?;
        }
        pairs.push((s, d));
    }
    for level in 0..plan.levels() {
        let queue: Mutex<VecDeque<(usize, Batch)>> = Mutex::new(
            plan.tables
                .iter()
                .enumerate()
                .filter(|(_, t)| t.level == level)
                .flat_map(|(i, t)| t.batches.iter().map(move |&b| (i, b)))
                .collect(),
        );
        let queue = &queue;
        futures_util::future::try_join_all(pairs.iter().map(|(s, d)| async move {
            loop {
                if run.stop.load(Ordering::Relaxed) {
                    return Err("Stopped. Batches that finished are in the target.".to_owned());
                }
                let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                let Some((i, b)) = next else { return Ok(()) };
                let rows = copy_batch(s, d, &plan.tables[i], b).await?;
                run.update(|p| {
                    p.tables[i].rows += rows;
                    p.tables[i].done += 1;
                });
            }
        }))
        .await?;
    }
    drop(pairs);
    run.update(|p| p.phase = "post-data".into());
    if !post.is_empty() {
        dst.batch_execute(post).await.map_err(db_err("post-data"))?;
    }
    run.update(|p| p.phase = "finish".into());
    if let Some(q) = plan.sequences_sql() {
        let rows = coordinator
            .query(&q, &[])
            .await
            .map_err(db_err("source sequences"))?;
        let set: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
        dst.batch_execute(&set.join("\n"))
            .await
            .map_err(db_err("sequences"))?;
    }
    let _ = coordinator.batch_execute("COMMIT").await;
    if let Some(a) = plan.analyze_sql() {
        dst.batch_execute(&a).await.map_err(db_err("ANALYZE"))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------- the script

/// A word for a POSIX shell, in single quotes.
fn sh(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn heredoc(out: &mut String, sql: &str) {
    out.push_str("psql_dst <<'TUSKWRIGHT_SQL'\n");
    out.push_str(sql);
    out.push_str("\nTUSKWRIGHT_SQL\n");
}

const SCRIPT_HEAD: &str = r#"#!/usr/bin/env bash
# Tuskwright data migration: the schema, then the rows of {tables} table(s) in {batches} batch(es)
# over {levels} level(s), then indexes, foreign keys and triggers, sequences and statistics.
#
#   SOURCE=postgres://... TARGET=postgres://... WORKERS={workers} bash migrate.sh
#
# Needs psql (`tuskwright pg-tools --install` downloads it). Batches of one level run in
# parallel, WORKERS at a time; each one commits on its own. They run in separate psql sessions
# and do not share one snapshot, so stop writes to SOURCE while this runs (a run from
# Tuskwright reads one consistent snapshot).
set -euo pipefail
: "${SOURCE:?set SOURCE to the source database URL}"
: "${TARGET:?set TARGET to the target database URL}"
WORKERS=${WORKERS:-{workers}}
psql_src() { psql "$SOURCE" -X -q -v ON_ERROR_STOP=1 "$@"; }
psql_dst() { psql "$TARGET" -X -q -v ON_ERROR_STOP=1 "$@"; }

# One batch, spooled to a file first so that a failed read never commits part of a batch.
copy() {
  f=$(mktemp)
  trap 'rm -f "$f"' EXIT
  psql_src -c "$1" >"$f"
  psql_dst{skip} -c "$2" <"$f"
}

if [ "${1:-}" = batch ]; then
  case "$2" in
"#;

/// The plan as a bash script that runs it with `psql`: `SOURCE=... TARGET=... bash migrate.sh`.
pub fn shell_script(plan: &Plan, sql: &str) -> String {
    let (pre, post) = split(sql);
    let levels = plan.levels();
    let workers = plan.options.workers.max(1).to_string();
    let skip = if plan.options.skip_triggers {
        " -c 'SET session_replication_role = replica'"
    } else {
        ""
    };
    let mut s = SCRIPT_HEAD
        .replace("{tables}", &plan.tables.len().to_string())
        .replace("{batches}", &plan.batch_count().to_string())
        .replace("{levels}", &levels.to_string())
        .replace("{workers}", &workers)
        .replace("{skip}", skip);
    let mut per_level: Vec<Vec<usize>> = vec![Vec::new(); levels as usize];
    let mut n = 0;
    for t in &plan.tables {
        for &b in &t.batches {
            n += 1;
            per_level[t.level as usize].push(n);
            s.push_str(&format!(
                "    {n}) copy {} {} ;;\n",
                sh(&t.copy_out(b)),
                sh(&t.copy_in())
            ));
        }
    }
    s.push_str("  esac\n  exit\nfi\n\necho '1/4 schema'\n");
    if !pre.is_empty() {
        heredoc(&mut s, pre);
    }
    if let Some(t) = plan.truncate_sql() {
        s.push_str(&format!("psql_dst -c {}\n", sh(&t)));
    }
    for (l, ids) in per_level.iter().enumerate() {
        let list: Vec<String> = ids.iter().map(usize::to_string).collect();
        s.push_str(&format!(
            "echo '2/4 data: level {} of {levels}'\nprintf '%s\\n' {} | xargs -n 1 -P \"$WORKERS\" bash \"$0\" batch\n",
            l + 1,
            list.join(" ")
        ));
    }
    s.push_str("echo '3/4 indexes, foreign keys and triggers'\n");
    if !post.is_empty() {
        heredoc(&mut s, post);
    }
    s.push_str("echo '4/4 sequences and statistics'\n");
    if let Some(q) = plan.sequences_sql() {
        s.push_str(&format!(
            "psql_src -A -t -c {} | psql_dst >/dev/null\n",
            sh(&q)
        ));
    }
    if let Some(a) = plan.analyze_sql() {
        s.push_str(&format!("psql_dst -c {}\n", sh(&a)));
    }
    s.push_str("echo done\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_batches() {
        // 1000 pages of 100 rows; 5000 rows per batch = 50 pages.
        let b = batches(1000, 100_000, 5000, true);
        assert_eq!(b.len(), 20);
        assert_eq!(
            b[0],
            Batch {
                from: 0,
                to: Some(50)
            }
        );
        assert_eq!(
            b[19],
            Batch {
                from: 950,
                to: None
            }
        );
        assert_eq!(batches(1000, 100_000, 5000, false).len(), 1);
        assert_eq!(
            batches(10, 100, 5000, true),
            vec![Batch { from: 0, to: None }]
        );
        // No statistics: 1024 pages a batch.
        assert_eq!(batches(3000, -1, 5000, true).len(), 3);
    }

    #[test]
    fn foreign_keys_order_levels() {
        // 0 orders → 1 customer; 2 lines → 0 orders and 3 product; 4 a ↔ 5 b; 1 refers to itself.
        let mut refs = vec![HashSet::new(); 6];
        refs[0].insert(1);
        refs[2].extend([0, 3]);
        refs[4].insert(5);
        refs[5].insert(4);
        refs[1].insert(1);
        let (level, cycle) = levels(6, &refs);
        assert_eq!(&level[..4], &[1, 0, 2, 0]);
        assert_eq!(cycle, vec![4, 5]);
        assert_eq!((level[4], level[5]), (3, 3));
    }

    fn sample() -> Plan {
        let t = |name: &str, level, batches: Vec<Batch>| TablePlan {
            schema: "sales".into(),
            name: name.into(),
            columns: vec!["id".into(), "Name".into()],
            rows: 10,
            pages: 2,
            level,
            batches,
            sequences: vec![format!("sales.{name}_id_seq")],
            target_rows: false,
            notes: vec![],
        };
        Plan {
            options: DataOptions {
                truncate: true,
                ..Default::default()
            },
            tables: vec![
                t(
                    "customer",
                    0,
                    vec![
                        Batch {
                            from: 0,
                            to: Some(1),
                        },
                        Batch { from: 1, to: None },
                    ],
                ),
                t("o'rders", 1, vec![Batch { from: 0, to: None }]),
            ],
            skipped: vec![],
            warnings: vec![],
            source_version: 180_000,
        }
    }

    #[test]
    fn statements_and_script() {
        let p = sample();
        let c = &p.tables[0];
        assert_eq!(
            c.copy_out(c.batches[0]),
            "COPY (SELECT id, \"Name\" FROM ONLY sales.customer WHERE ctid >= '(0,0)'::tid AND ctid < '(1,0)'::tid) TO STDOUT"
        );
        assert_eq!(c.copy_in(), "COPY sales.customer (id, \"Name\") FROM STDIN");
        assert_eq!(
            p.truncate_sql().unwrap(),
            "TRUNCATE ONLY sales.customer, ONLY sales.\"o'rders\""
        );
        let sql =
            format!("CREATE TABLE sales.x ();\n\n{DATA_MARKER}\n\nCREATE INDEX i ON sales.x (a);");
        assert_eq!(
            split(&sql),
            ("CREATE TABLE sales.x ();", "CREATE INDEX i ON sales.x (a);")
        );
        assert_eq!(split("SELECT 1;"), ("SELECT 1;", ""));
        let s = shell_script(&p, &sql);
        assert!(
            s.contains(
                "    3) copy 'COPY (SELECT id, \"Name\" FROM ONLY sales.\"o'\\''rders\") TO STDOUT'"
            ),
            "{s}"
        );
        assert!(s.contains("printf '%s\\n' 1 2 | xargs"), "{s}");
        assert!(s.contains("printf '%s\\n' 3 | xargs"), "{s}");
        assert!(s.find("CREATE TABLE sales.x").unwrap() < s.find("TRUNCATE").unwrap());
        assert!(s.find("level 2 of 2").unwrap() < s.find("CREATE INDEX i").unwrap());
        assert!(s.contains("ANALYZE sales.customer"));
    }

    #[test]
    fn bash_runs_the_script() {
        // The script parses (bash -n), when bash is around.
        let Ok(out) = std::process::Command::new("bash")
            .arg("-n")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut c| {
                use std::io::Write;
                c.stdin
                    .take()
                    .unwrap()
                    .write_all(shell_script(&sample(), "SELECT 1;").as_bytes())?;
                c.wait_with_output()
            })
        else {
            return;
        };
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Needs a server: `TUSKWRIGHT_TEST_DB=postgres://.../postgres cargo test -- --ignored data_moves`.
    /// Creates the databases `tw_data_src` and `tw_data_dst` on it.
    #[test]
    #[ignore]
    fn data_moves_between_databases() {
        let admin = std::env::var("TUSKWRIGHT_TEST_DB").expect("TUSKWRIGHT_TEST_DB");
        let base = admin.rsplit_once('/').unwrap().0.to_owned();
        let (src, dst) = (format!("{base}/tw_data_src"), format!("{base}/tw_data_dst"));
        crate::live::run_sql(&admin, "DROP DATABASE IF EXISTS tw_data_src").unwrap();
        crate::live::run_sql(&admin, "DROP DATABASE IF EXISTS tw_data_dst").unwrap();
        crate::live::run_sql(&admin, "CREATE DATABASE tw_data_src").unwrap();
        crate::live::run_sql(&admin, "CREATE DATABASE tw_data_dst").unwrap();
        let schema = "CREATE SCHEMA app;
CREATE TABLE app.customer (id serial PRIMARY KEY, name text NOT NULL, up text GENERATED ALWAYS AS (upper(name)) STORED);
CREATE TABLE app.orders (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, customer_id int NOT NULL REFERENCES app.customer (id), total numeric);
CREATE INDEX orders_customer ON app.orders (customer_id);
CREATE TABLE app.note (id int PRIMARY KEY, customer_id int REFERENCES app.customer (id), body text);";
        crate::live::run_sql(
            &src,
            &format!(
                "{schema}
INSERT INTO app.customer (name) SELECT 'c' || g FROM generate_series(1, 2000) g;
INSERT INTO app.orders (customer_id, total) SELECT 1 + g % 2000, g FROM generate_series(1, 30000) g;
INSERT INTO app.note SELECT g, g, 'n' FROM generate_series(1, 100) g;
ANALYZE;"
            ),
        )
        .unwrap();
        // The target has app.customer already, with its rows to be replaced.
        crate::live::run_sql(
            &dst,
            "CREATE SCHEMA app; CREATE TABLE app.customer (id serial PRIMARY KEY, name text NOT NULL, up text GENERATED ALWAYS AS (upper(name)) STORED);
             CREATE TABLE app.note (id int PRIMARY KEY, customer_id int REFERENCES app.customer (id), body text);
             INSERT INTO app.customer (name) VALUES ('old');",
        )
        .unwrap();
        let s = crate::Settings::default();
        let desired = crate::live::load(&src, &s).unwrap();
        let current = crate::live::load(&dst, &s).unwrap();
        let mut s2 = s.clone();
        s2.defer_post_data = true;
        let sql = crate::diff_dbs(&current, &desired, &s2);
        let (pre, post) = split(&sql);
        assert!(
            pre.contains("CREATE TABLE app.orders") && !pre.contains("CREATE INDEX"),
            "{sql}"
        );
        assert!(
            post.contains("CREATE INDEX orders_customer") && post.contains("FOREIGN KEY"),
            "{sql}"
        );
        let opts = DataOptions {
            workers: 3,
            batch_rows: 2000,
            truncate: true,
            ..Default::default()
        };
        let plan = plan(&src, &dst, &desired, &opts).unwrap();
        let orders = plan.tables.iter().find(|t| t.name == "orders").unwrap();
        assert!(orders.batches.len() > 3, "{plan:?}");
        let customer = plan.tables.iter().find(|t| t.name == "customer").unwrap();
        assert!(
            customer.target_rows && customer.columns == ["id", "name"],
            "{plan:?}"
        );
        let id = start(
            &src,
            &dst,
            plan.clone(),
            &sql,
            serde_json::json!({ "n": 1 }),
        )
        .unwrap();
        // One run at a time, and no deploy while it runs.
        assert!(ensure_idle().unwrap_err().contains("tw_data_dst"));
        assert!(start(&src, &dst, plan, &sql, serde_json::Value::Null).is_err());
        assert_eq!(super::current().unwrap()["meta"]["n"], 1);
        let p = loop {
            let p = progress(&id).unwrap();
            if p.finished {
                break p;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        };
        assert_eq!(p.error, None, "{p:?}");
        assert!(ensure_idle().is_ok() && super::current().unwrap()["progress"]["finished"] == true);
        assert_eq!(p.tables.iter().map(|t| t.rows).sum::<u64>(), 32_100);
        let check = crate::dbtools::query(
            &dst,
            "SELECT (SELECT count(*) FROM app.orders), (SELECT sum(total) FROM app.orders),
                    (SELECT count(*) FROM app.customer WHERE up = upper(name)),
                    (SELECT nextval('app.customer_id_seq')),
                    (SELECT count(*) FROM pg_indexes WHERE indexname = 'orders_customer')",
            "",
        )
        .unwrap();
        assert_eq!(check.error, None);
        let row = &check.sets[0].rows[0];
        let v: Vec<&str> = row.iter().map(|c| c.as_deref().unwrap_or("")).collect();
        assert_eq!(v, ["30000", "450015000", "2000", "2001", "1"]);
    }
}
