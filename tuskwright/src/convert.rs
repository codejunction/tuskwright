//! `ActionsToScriptConverter` and `PgScriptBuilder`: actions → the migration script.

use crate::diff::{Side, Tree};
use crate::kinds::{self, Body, State};
use crate::model::{Db, Kind, quote_string};
use crate::resolver::{Action, R, Resolver};
use crate::script::{Phase, Script};
use crate::settings::Settings;
use std::collections::HashSet;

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
    let new_script = || {
        let mut script = Script::new(settings, ";");
        if let Some(tz) = &settings.time_zone {
            script.add_statement_in(
                format!("SET TIMEZONE TO {}", quote_string(tz)),
                Phase::Begin,
            );
        }
        if settings.disable_check_function_bodies {
            script.add_statement_in("SET check_function_bodies = false", Phase::Begin);
        }
        if settings.add_transaction {
            script.add_statement_in("START TRANSACTION", Phase::Begin);
        }
        script.add_statement_in("SET search_path = pg_catalog", Phase::Begin);
        script
    };
    let mut script = new_script();
    let mut post = settings.defer_post_data.then(new_script);
    let deferred = fill_script(
        &mut script,
        post.as_mut(),
        &resolver_actions,
        old_db,
        new_db,
    );
    let mut out = Vec::new();
    for s in std::iter::once(&mut script).chain(post.as_mut().filter(|_| deferred)) {
        if settings.add_transaction {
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
) -> bool {
    let mut deferred = false;
    let cx = Ctx { old_db, new_db };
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
