//! `ActionsToScriptConverter` and `PgScriptBuilder`: actions → the migration script.

use crate::diff::{Side, Tree};
use crate::graph::Graph;
use crate::kinds::{self, Body, State};
use crate::model::{Db, Kind, St, quote_string};
use crate::resolver::{Action, R, Resolver};
use crate::script::{Phase, Script};
use crate::settings::Settings;
use std::collections::{HashMap, HashSet};

/// `AbstractScriptBuilder.createScript` + `PgScriptBuilder.getScript`.
pub fn create_script(tree: &mut Tree, old_db: &Db, new_db: &Db, settings: &Settings) -> String {
    let mut selected = tree.flatten(&settings.allowed_types);
    if selected.is_empty() {
        return String::new();
    }
    // addColumnsAsElements
    let mut temp = Vec::new();
    for &el in &selected {
        if tree.els[el].kind == Kind::Table && tree.els[el].side == Side::Both {
            let o = tree.statement(el, old_db);
            let n = tree.statement(el, new_db);
            tree.add_columns(o, n, el, &mut temp);
        }
    }
    selected.extend(temp);
    selected.sort_by(|&a, &b| tree.compare(a, b));
    let objects: Vec<(Option<usize>, Option<usize>)> = selected
        .iter()
        .map(|&el| {
            let o = || tree.statement(el, old_db).map(|s| s.id);
            let n = || tree.statement(el, new_db).map(|s| s.id);
            match tree.els[el].side {
                Side::Left => (o(), None),
                Side::Both => (o(), n()),
                Side::Right => (None, n()),
            }
        })
        .collect();
    let resolver_actions = Resolver::resolve(old_db, new_db, &objects, settings);
    if resolver_actions.is_empty() {
        return String::new();
    }
    // Only the scripts `fill_script` adds after these build indexes concurrently.
    let mut plain = settings.clone();
    plain.concurrently_mode = false;
    let new_script = || Script::new(&plain, ";");
    let mut script = new_script();
    let mut post = settings.defer_post_data.then(new_script);
    let deferred = fill_script(
        &mut script,
        post.as_mut(),
        &resolver_actions,
        old_db,
        new_db,
        settings,
    );
    let mut out = Vec::new();
    for s in std::iter::once(&mut script).chain(post.as_mut().filter(|_| deferred)) {
        // Concurrent builds alone leave nothing to put in a transaction.
        let transaction =
            settings.add_transaction && (!settings.concurrently_mode || s.has(Phase::Mid));
        if let Some(tz) = &settings.time_zone {
            s.add_statement_in(
                format!("SET TIMEZONE TO {}", quote_string(tz)),
                Phase::Begin,
            );
        }
        if settings.disable_check_function_bodies {
            s.add_statement_in("SET check_function_bodies = false", Phase::Begin);
        }
        if transaction {
            s.add_statement_in("START TRANSACTION", Phase::Begin);
        }
        s.add_statement_in("SET search_path = pg_catalog", Phase::Begin);
        if transaction {
            s.add_statement_in("COMMIT TRANSACTION", Phase::End);
        }
        out.push(s.full_script());
    }
    out.join(&format!(
        "

{DATA_MARKER}

"
    ))
}

/// Separates the schema script from the statements held back until after a data copy
/// (`Settings::defer_post_data`, ADR-020).
pub const DATA_MARKER: &str = "-- Tuskwright: the data copy runs here; what follows runs after it";

/// Created after the data: new indexes, triggers and foreign keys.
fn is_post_data(st: crate::model::St) -> bool {
    match st.kind() {
        Kind::Index | Kind::Trigger => true,
        Kind::Constraint => matches!(
            kinds::constraint::con(st).kind,
            kinds::constraint::ConKind::Fk(_)
        ),
        _ => false,
    }
}

/// The indexes a script builds concurrently (ADR-029): on their own after the rest of it, because
/// PostgreSQL does not build one that way in a transaction.
#[derive(Default)]
struct Concurrent {
    /// In the new database.
    built: HashSet<R>,
    /// Old indexes that stay until the new one can take their place, by that one.
    replaced: HashMap<R, R>,
}

impl Concurrent {
    fn new(actions: &[Action], old_db: &Db, new_db: &Db, settings: &Settings) -> Self {
        let mut c = Self::default();
        if !settings.concurrently_mode {
            return c;
        }
        let with = |state| actions.iter().filter(move |a| a.state == state);
        let of = |state| with(state).map(|a| a.old).collect::<HashSet<R>>();
        let (created, dropped, altered) = (of(State::Create), of(State::Drop), of(State::Alter));
        let (old_graph, new_graph) = (Graph::new(old_db), Graph::new(new_db));
        let (old, new) = (|id| R { new: false, id }, |id| R { new: true, id });
        for &r in created.iter().filter(|r| r.new) {
            let st = new_db.st(r.id);
            if st.kind() != Kind::Index {
                continue;
            }
            // In the script as ever: on a table that is new, which nobody uses yet; on a
            // partitioned one, where PostgreSQL has no concurrent build; and when something else in
            // the script needs the index, as a foreign key does.
            let table = st.up();
            let partitioned = matches!(table.body(), Body::Table(t) if t.partition_by.is_some());
            let mut users = new_graph.traverse(new_db, r.id, true).into_iter();
            if created.contains(&new(table.id))
                || partitioned
                || users.any(|id| id != r.id && created.contains(&new(id)))
            {
                continue;
            }
            // The old index of a changed one stays until then, or, if the script changes something
            // it is built on, both go the usual way. A data copy runs without either.
            if let Some(o) = st.twin(old_db).filter(|_| !settings.defer_post_data) {
                let movable = |st: St| {
                    let i = kinds::index::idx(st);
                    !i.clustered && i.inherit.is_none()
                };
                let mut under = old_graph.traverse(old_db, o.id, false).into_iter();
                if !movable(o)
                    || !movable(st)
                    || under.any(|id| {
                        let column = old_db.st(id).kind() == Kind::Column;
                        id != o.id
                            && (dropped.contains(&old(id)) || column && altered.contains(&old(id)))
                    })
                {
                    continue;
                }
                c.replaced.insert(old(o.id), r);
            }
            c.built.insert(r);
        }
        c
    }
}

struct Ctx<'a> {
    old_db: &'a Db,
    new_db: &'a Db,
}

impl<'a> Ctx<'a> {
    fn st(&self, r: R) -> crate::model::St<'a> {
        if r.new {
            self.new_db.st(r.id)
        } else {
            self.old_db.st(r.id)
        }
    }
}

/// Returns whether anything went into `post`.
fn fill_script(
    main: &mut Script,
    mut post: Option<&mut Script>,
    actions: &[Action],
    old_db: &Db,
    new_db: &Db,
    settings: &Settings,
) -> bool {
    let mut deferred = false;
    let cx = Ctx { old_db, new_db };
    let concurrent = Concurrent::new(actions, old_db, new_db, settings);
    // fillJoinableTableActions
    let mut joinable: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut to_skip: HashSet<usize> = HashSet::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut previous: Option<String> = None;
    for (i, a) in actions.iter().enumerate() {
        let o = cx.st(a.old);
        let is_joinable = a.state == State::Alter
            && matches!(o.body(), Body::Column(_))
            && kinds::column::is_joinable(o, cx.st(a.new));
        if is_joinable {
            let parent = o.up().qualified_name();
            if previous.as_deref() != Some(parent.as_str()) {
                groups.push(Vec::new());
                previous = Some(parent);
            }
            groups.last_mut().expect("group").push(i);
        } else {
            previous = None;
        }
    }
    for g in groups {
        if g.len() == 1 {
            continue;
        }
        joinable.push((g[0], g.clone()));
        to_skip.extend(g[1..].iter().copied());
    }
    let mut dropped: HashSet<usize> = HashSet::new();
    for (i, a) in actions.iter().enumerate() {
        if to_skip.contains(&i) {
            continue;
        }
        let obj = cx.st(a.old);
        if a.state == State::Drop && !kinds::can_drop(obj) {
            main.add_statement(format!(
                "-- HIDDEN: Object {} of type {} (action: {}, reason: object cannot be dropped)",
                obj.qualified_name(),
                obj.kind().name(),
                a.state.name()
            ));
            continue;
        }
        let depcy = comment(&cx, a);
        let script: &mut Script = match post.as_deref_mut() {
            Some(p) if a.state == State::Create && is_post_data(obj) => {
                deferred = true;
                p
            }
            _ => &mut *main,
        };
        match a.state {
            State::Create if concurrent.built.contains(&a.old) => {
                let mut build = Script::new(settings, ";");
                if let Some(d) = &depcy {
                    build.add_without_separator(d.clone());
                }
                match concurrent.replaced.iter().find(|(_, new)| **new == a.old) {
                    Some((&old, _)) => kinds::index::replace_sql(cx.st(old), obj, &mut build),
                    None => kinds::creation_sql(obj, &mut build),
                }
                script.add_after(&build);
            }
            State::Drop if concurrent.replaced.contains_key(&a.old) => {}
            State::Create => {
                if let Some(d) = &depcy {
                    script.add_without_separator(d.clone());
                }
                if script.settings.drop_before_create && kinds::can_drop_before_create(obj) {
                    add_to_drop_script(&cx, script, a.old, true, &mut dropped);
                }
                kinds::creation_sql(obj, script);
            }
            State::Drop => {
                if let Some(d) = &depcy {
                    script.add_without_separator(d.clone());
                }
                let exists = script.settings.generate_exists;
                add_to_drop_script(&cx, script, a.old, exists, &mut dropped);
            }
            State::Alter => {
                if let Some((_, group)) = joinable.iter().find(|(first, _)| *first == i) {
                    let mut sb = String::new();
                    let n = group.len();
                    for (k, &ai) in group.iter().enumerate() {
                        let ga = &actions[ai];
                        kinds::column::join_action(
                            cx.st(ga.old),
                            cx.st(ga.new),
                            &mut sb,
                            k == 0,
                            k + 1 == n,
                            script,
                        );
                    }
                    script.add_statement(sb);
                    continue;
                }
                let mut temp = script.sibling();
                let state = kinds::alter_sql(obj, cx.st(a.new), &mut temp);
                if matches!(state, State::Alter | State::AlterWithDep) {
                    if let Some(d) = &depcy {
                        script.add_without_separator(d.clone());
                    }
                    script.add_all(&temp);
                }
            }
            _ => {}
        }
    }
    deferred
}

fn add_to_drop_script(
    cx: &Ctx,
    script: &mut Script,
    r: R,
    exists: bool,
    dropped: &mut HashSet<usize>,
) {
    let st = cx.st(r);
    if let Some(o) = st.twin(cx.old_db)
        && !dropped.insert(o.id)
    {
        return;
    }
    kinds::drop_sql(st, script, exists);
}

fn comment(cx: &Ctx, a: &Action) -> Option<String> {
    let starter = a.starter?;
    if starter == a.old || starter == a.new {
        return None;
    }
    let s = cx.st(starter);
    let o = cx.st(a.old);
    if s.kind() == Kind::Column && kinds::equals(s.up(), o) {
        return None;
    }
    let fmt = if a.state == State::Create {
        "-- DEPCY: This {0} {1} is a dependency of {2}: {3}"
    } else {
        "-- DEPCY: This {0} {1} depends on the {2}: {3}"
    };
    Some(
        fmt.replace("{0}", o.kind().name())
            .replace("{1}", o.bare_name())
            .replace("{2}", s.kind().name())
            .replace("{3}", &s.qualified_name()),
    )
}

#[cfg(test)]
mod tests {
    use super::DATA_MARKER;
    use crate::{Settings, diff_sql};

    /// The script from `old` to `new` with both options on, as in the app.
    fn script(old: &str, new: &str) -> String {
        let mut s = Settings::default();
        s.add_transaction = true;
        s.concurrently_mode = true;
        diff_sql(old, new, &s).unwrap()
    }

    #[test]
    fn concurrent_builds_follow_the_transaction() {
        let sql = script(
            "CREATE TABLE public.t (a integer);",
            "CREATE TABLE public.t (a integer, b integer);
             CREATE INDEX t_b ON public.t USING btree (b);
             COMMENT ON INDEX public.t_b IS 'by b';",
        );
        assert_eq!(
            sql,
            "START TRANSACTION;\n\n\
             SET search_path = pg_catalog;\n\n\
             ALTER TABLE public.t\n\tADD COLUMN b integer;\n\n\
             COMMIT TRANSACTION;\n\n\
             CREATE INDEX CONCURRENTLY t_b ON public.t USING btree (b);\n\n\
             COMMENT ON INDEX public.t_b IS 'by b';"
        );
    }

    #[test]
    fn a_script_of_concurrent_builds_alone_has_no_transaction() {
        let sql = script(
            "CREATE TABLE public.t (a integer);",
            "CREATE TABLE public.t (a integer);
             CREATE UNIQUE INDEX t_a ON public.t USING btree (a);",
        );
        assert_eq!(
            sql,
            "SET search_path = pg_catalog;\n\n\
             CREATE UNIQUE INDEX CONCURRENTLY t_a ON public.t USING btree (a);"
        );
    }

    /// An index in its usual place, inside the transaction.
    fn assert_plain(sql: &str, index: &str) {
        let at = |s: &str| sql.find(s).unwrap_or_else(|| panic!("no {s} in\n{sql}"));
        assert!(
            at(&format!("INDEX {index}")) < at("COMMIT TRANSACTION"),
            "{sql}"
        );
    }

    #[test]
    fn an_index_the_transaction_needs_is_built_in_it() {
        // Nobody uses a table that is new.
        let sql = script(
            "",
            "CREATE TABLE public.t (a integer); CREATE INDEX t_a ON public.t USING btree (a);",
        );
        assert_plain(&sql, "t_a");
        // A foreign key needs the unique index it refers to.
        let tables = "CREATE TABLE public.p (a integer); CREATE TABLE public.c (a integer);";
        let sql = script(
            tables,
            &format!(
                "{tables} CREATE UNIQUE INDEX p_a ON public.p USING btree (a);
                 ALTER TABLE public.c ADD CONSTRAINT c_a FOREIGN KEY (a) REFERENCES public.p (a);"
            ),
        );
        assert_plain(&sql, "p_a");
    }

    #[test]
    fn a_partitioned_table_has_its_index_plain_and_its_partitions_concurrently() {
        let tables = "CREATE TABLE public.p (a integer) PARTITION BY RANGE (a);
             CREATE TABLE public.p1 PARTITION OF public.p FOR VALUES FROM (0) TO (9);";
        let sql = script(
            tables,
            &format!("{tables} CREATE INDEX p_a ON ONLY public.p USING btree (a);"),
        );
        assert_plain(&sql, "p_a");
        let sql = script(
            tables,
            &format!(
                "{tables} CREATE INDEX p_a ON ONLY public.p USING btree (a);
                 CREATE INDEX p1_a ON public.p1 USING btree (a);
                 ALTER INDEX public.p_a ATTACH PARTITION public.p1_a;"
            ),
        );
        assert_plain(&sql, "p_a");
        let (_, after) = sql.split_once("COMMIT TRANSACTION;").unwrap();
        let build = after
            .find("INDEX CONCURRENTLY IF NOT EXISTS p1_a")
            .expect(after);
        assert!(
            build < after.find("ATTACH PARTITION public.p1_a").expect(after),
            "{sql}"
        );
    }

    #[test]
    fn a_changed_index_stays_until_the_new_one_is_built() {
        let sql = script(
            "CREATE TABLE public.t (a integer, b integer);
             CREATE UNIQUE INDEX t_a ON public.t USING btree (a);",
            "CREATE TABLE public.t (a integer, b integer);
             CREATE UNIQUE INDEX t_a ON public.t USING btree (a, b);
             COMMENT ON INDEX public.t_a IS 'both';",
        );
        assert_eq!(
            sql,
            "SET search_path = pg_catalog;\n\n\
             CREATE UNIQUE INDEX CONCURRENTLY tw_new_t_a ON public.t USING btree (a, b);\n\n\
             START TRANSACTION;\n\n\
             DROP INDEX public.t_a;\n\n\
             ALTER INDEX public.tw_new_t_a RENAME TO t_a;\n\n\
             COMMENT ON INDEX public.t_a IS 'both';\n\n\
             COMMIT TRANSACTION;"
        );
    }

    #[test]
    fn a_changed_index_is_rebuilt_in_the_transaction_when_its_columns_change_too() {
        for (column, index) in [("bigint", "(a DESC)"), ("integer", "(b)")] {
            let sql = script(
                "CREATE TABLE public.t (a integer, b integer);
                 CREATE INDEX t_a ON public.t USING btree (a);",
                &match index {
                    "(b)" => "CREATE TABLE public.t (b integer);
                              CREATE INDEX t_a ON public.t USING btree (b);"
                        .to_owned(),
                    _ => format!(
                        "CREATE TABLE public.t (a {column}, b integer);
                         CREATE INDEX t_a ON public.t USING btree {index};"
                    ),
                },
            );
            assert!(
                !sql.contains("CONCURRENTLY") && !sql.contains("tw_new_"),
                "{sql}"
            );
            assert_plain(&sql, "t_a ON");
        }
    }

    #[test]
    fn with_a_data_copy_concurrent_builds_come_last() {
        let mut s = Settings::default();
        s.add_transaction = true;
        s.concurrently_mode = true;
        s.defer_post_data = true;
        let sql = diff_sql(
            "CREATE TABLE public.t (a integer, b integer);
             CREATE INDEX t_a ON public.t USING btree (a);",
            "CREATE TABLE public.t (a integer, b integer);
             CREATE INDEX t_a ON public.t USING btree (a, b);
             CREATE INDEX t_b ON public.t USING btree (b);",
            &s,
        )
        .unwrap();
        let (before, after) = sql.split_once(DATA_MARKER).unwrap();
        // The copy runs without the index that changes.
        assert!(before.contains("DROP INDEX public.t_a;"), "{sql}");
        for i in ["t_a", "t_b"] {
            assert!(
                after.contains(&format!("CREATE INDEX CONCURRENTLY {i} ")),
                "{sql}"
            );
        }
        assert!(!after.contains("TRANSACTION"), "{sql}");
    }

    #[test]
    fn a_left_out_using_is_btree() {
        let s = Settings::default();
        let t = "CREATE TABLE public.t (a integer, r int4range);";
        let written = format!(
            "{t} CREATE INDEX t_a ON public.t (a);
             ALTER TABLE public.t ADD CONSTRAINT t_x EXCLUDE (a WITH =);"
        );
        let from_server = format!(
            "{t} CREATE INDEX t_a ON public.t USING btree (a);
             ALTER TABLE public.t ADD CONSTRAINT t_x EXCLUDE USING btree (a WITH =);"
        );
        for (a, b) in [(&written, &from_server), (&from_server, &written)] {
            let sql = diff_sql(a, b, &s).unwrap();
            assert!(!sql.contains("t_a") && !sql.contains("t_x"), "{sql}");
        }
        // Another method is still a change.
        let sql = diff_sql(
            &written,
            &format!("{t} CREATE INDEX t_a ON public.t USING hash (a);"),
            &s,
        )
        .unwrap();
        assert!(sql.contains("USING hash"), "{sql}");
    }
}
