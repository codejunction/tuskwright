//! `DepcyResolver`: turns the selected differences into an ordered set of actions,
//! dropping and re-creating dependents as the dependency graphs require.

use crate::graph::Graph;
use crate::kinds::{self, Body, State};
use crate::model::{Db, Id, Kind, St};
use crate::script::Script;
use crate::settings::Settings;
use std::collections::{HashMap, HashSet};

/// A statement in the old (`new == false`) or new database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct R {
    pub new: bool,
    pub id: Id,
}

/// `ActionContainer`: equality ignores the starter.
#[derive(Debug, Clone, Copy)]
pub struct Action {
    pub old: R,
    pub new: R,
    pub state: State,
    pub starter: Option<R>,
}

pub struct Resolver<'a> {
    pub old_db: &'a Db,
    pub new_db: &'a Db,
    old_graph: Graph,
    new_graph: Graph,
    settings: &'a Settings,
    pub actions: Vec<Action>,
    action_keys: HashSet<(State, R, R)>,
    dropped: HashSet<R>,
    tried_to_drop: HashSet<R>,
    created: HashSet<R>,
    states: HashMap<R, State>,
}

impl<'a> Resolver<'a> {
    pub fn st(&self, r: R) -> St<'a> {
        if r.new {
            self.new_db.st(r.id)
        } else {
            self.old_db.st(r.id)
        }
    }

    fn twin(&self, r: R, to_new: bool) -> Option<R> {
        let db = if to_new { self.new_db } else { self.old_db };
        self.st(r).twin(db).map(|s| R {
            new: to_new,
            id: s.id,
        })
    }

    fn graph(&self, new: bool) -> &Graph {
        if new {
            &self.new_graph
        } else {
            &self.old_graph
        }
    }

    fn forward(&self, r: R) -> Vec<R> {
        let db = if r.new { self.new_db } else { self.old_db };
        self.graph(r.new)
            .traverse(db, r.id, false)
            .into_iter()
            .map(|id| R { new: r.new, id })
            .collect()
    }

    fn reverse(&self, r: R) -> Vec<R> {
        let db = if r.new { self.new_db } else { self.old_db };
        self.graph(r.new)
            .traverse(db, r.id, true)
            .into_iter()
            .map(|id| R { new: r.new, id })
            .collect()
    }

    fn has_action(&self, state: State, old: R, new: R) -> bool {
        self.action_keys.contains(&(state, old, new))
    }

    fn push_action(&mut self, a: Action) {
        if self.action_keys.insert((a.state, a.old, a.new)) {
            self.actions.push(a);
        }
    }

    /// `DepcyResolver.resolve`.
    pub fn resolve(
        old_db: &'a Db,
        new_db: &'a Db,
        objects: &[(Option<Id>, Option<Id>)],
        settings: &'a Settings,
    ) -> Vec<Action> {
        let mut r = Resolver {
            old_db,
            new_db,
            old_graph: Graph::new(old_db),
            new_graph: Graph::new(new_db),
            settings,
            actions: Vec::new(),
            action_keys: HashSet::new(),
            dropped: HashSet::new(),
            tried_to_drop: HashSet::new(),
            created: HashSet::new(),
            states: HashMap::new(),
        };
        for &(o, n) in objects {
            match (o, n) {
                (Some(o), None) => r.add_drop(R { new: false, id: o }, None),
                (None, Some(n)) => r.add_create(R { new: true, id: n }, None),
                (Some(o), Some(n)) => r.add_alter(R { new: false, id: o }, R { new: true, id: n }),
                (None, None) => {}
            }
        }
        r.recreate_drops();
        r.remove_extra_actions();
        r.actions
    }

    fn add_create(&mut self, n: R, starter: Option<R>) {
        if !self.created.insert(n) {
            return;
        }
        for dep in self.forward(n) {
            self.try_to_create(dep, Some(n));
        }
        self.try_to_create(n, starter);
    }

    fn add_drop(&mut self, o: R, starter: Option<R>) {
        if !self.dropped.insert(o) {
            return;
        }
        for dep in self.reverse(o) {
            self.try_to_drop(dep, Some(o));
        }
        self.try_to_drop(o, starter);
        self.resolve_cannot_drop(o);
    }

    fn resolve_cannot_drop(&mut self, o: R) {
        let st = self.st(o);
        if kinds::can_drop(st) || st.up().twin(self.new_db).is_none() {
            return;
        }
        for dep in self.forward(o) {
            if self.st(dep).kind() == Kind::Index {
                self.add_without_depcies(State::Drop, dep, Some(o));
                self.add_drop(dep, Some(o));
            }
        }
    }

    fn add_alter(&mut self, o: R, n: R) {
        let state = self.object_state(o, n);
        if matches!(state, State::Recreate | State::AlterWithDep) {
            self.add_drop(o, None);
            return;
        }
        if state == State::Alter
            && !self.in_drops_list(o)
            && (self.st(o).kind() != Kind::Column
                || !self.in_drops_list(R {
                    new: false,
                    id: self.st(o).up().id,
                }))
        {
            self.add_without_depcies(State::Alter, o, None);
        }
    }

    fn recreate_drops(&mut self) {
        let mut old_size: i64 = -1;
        while self.actions.len() as i64 > old_size {
            old_size = self.actions.len() as i64;
            let to_recreate: Vec<R> = self
                .actions
                .iter()
                .filter(|a| a.state == State::Drop)
                .map(|a| a.old)
                .collect();
            for drop in to_recreate {
                if let Some(n) = self.twin(drop, true) {
                    self.add_create(n, None);
                }
            }
        }
    }

    fn try_to_drop(&mut self, o: R, starter: Option<R>) {
        if !self.tried_to_drop.insert(o) {
            return;
        }
        let mut action = State::Drop;
        let st = self.st(o);
        if !kinds::can_drop(st) {
            self.add_without_depcies(action, o, starter);
            return;
        }
        if let Some(n) = self.twin(o, true)
            && !self.has_dropped_dependency(o)
        {
            action = self.object_state(o, n);
            if action == State::Nothing {
                return;
            }
            if action == State::AlterWithDep {
                if !self.created.contains(&n) {
                    self.add_create(n, None);
                    self.add_without_depcies(action, o, starter);
                }
                return;
            }
            if action == State::Recreate {
                action = State::Drop;
            }
        }
        if st.kind() == Kind::Column {
            let old_table = R {
                new: false,
                id: st.up().id,
            };
            match self.twin(old_table, true) {
                None => {
                    self.add_drop(old_table, Some(o));
                    return;
                }
                Some(nt) => {
                    if self.object_state(old_table, nt) == State::Recreate {
                        self.add_drop(old_table, Some(o));
                        return;
                    }
                    if self.is_column_change_overlap(old_table, nt) {
                        return;
                    }
                }
            }
        }
        if let Body::Sequence(s) = st.body()
            && let Some(ob) = &s.owned_by
            && self.new_db.statement(ob).is_none()
        {
            return;
        }
        self.add_without_depcies(action, o, starter);
    }

    fn has_dropped_dependency(&mut self, o: R) -> bool {
        for dep in self.forward(o) {
            let ds = self.st(dep);
            let Some(n) = self.twin(dep, true) else {
                if ds.kind() == Kind::Function && self.is_defaults_only_change(ds) {
                    return true;
                }
                continue;
            };
            if matches!(ds.kind(), Kind::Function | Kind::Procedure)
                && !kinds::function::need_drop(ds, self.st(n))
            {
                continue;
            }
            if matches!(
                self.object_state(dep, n),
                State::Recreate | State::AlterWithDep
            ) {
                return true;
            }
        }
        false
    }

    fn is_defaults_only_change(&self, old_func: St) -> bool {
        let Some(ns) = self.new_db.schema(Some(old_func.schema_name())) else {
            return false;
        };
        let before_defaults = |st: St| -> Vec<kinds::Arg> {
            let Body::Function(f) = st.body() else {
                return Vec::new();
            };
            let first = f
                .args
                .iter()
                .position(|a| a.default.is_some())
                .unwrap_or(f.args.len());
            f.args[..first].to_vec()
        };
        let old_args = before_defaults(old_func);
        let bare = old_func.bare_name();
        self.new_db
            .st(ns)
            .children_of_kind(Kind::Function)
            .chain(self.new_db.st(ns).children_of_kind(Kind::Procedure))
            .chain(self.new_db.st(ns).children_of_kind(Kind::Aggregate))
            .filter(|f| f.bare_name() == bare)
            .any(|f| before_defaults(f) == old_args)
    }

    fn is_column_change_overlap(&self, o: R, n: R) -> bool {
        let (Body::Table(x), Body::Table(y)) = (self.st(o).body(), self.st(n).body()) else {
            return true;
        };
        if std::mem::discriminant(&x.tkind) != std::mem::discriminant(&y.tkind) {
            return true;
        }
        if let (
            kinds::table::TableKind::Typed { of_type: a },
            kinds::table::TableKind::Typed { of_type: b },
        ) = (&x.tkind, &y.tkind)
        {
            return a != b;
        }
        false
    }

    fn remove_extra_actions(&mut self) {
        let to_remove: Vec<(State, R, R)> = self
            .actions
            .iter()
            .filter(|a| a.state == State::Alter && self.has_action(State::Create, a.new, a.new))
            .map(|a| (a.state, a.old, a.new))
            .collect();
        for k in &to_remove {
            self.action_keys.remove(k);
        }
        self.actions
            .retain(|a| !to_remove.contains(&(a.state, a.old, a.new)));
    }

    fn in_drops_list(&self, r: R) -> bool {
        let st = self.st(r);
        if let Body::Sequence(s) = st.body()
            && let Some(ob) = &s.owned_by
        {
            return match self.old_db.statement(ob) {
                Some(col) => {
                    let c = R {
                        new: false,
                        id: col,
                    };
                    self.in_drops_list(c)
                        || self.in_drops_list(R {
                            new: false,
                            id: self.old_db.st(col).up().id,
                        })
                }
                None => false,
            };
        }
        match self.twin(r, false) {
            Some(o) => self.has_action(State::Drop, o, o),
            None => false,
        }
    }

    fn add_without_depcies(&mut self, state: State, o: R, starter: Option<R>) {
        match state {
            State::Create | State::Drop => self.push_action(Action {
                old: o,
                new: o,
                state,
                starter,
            }),
            State::Alter | State::AlterWithDep => {
                if let Some(n) = self.twin(o, true) {
                    self.push_action(Action {
                        old: o,
                        new: n,
                        state: State::Alter,
                        starter,
                    });
                }
            }
            _ => {}
        }
    }

    fn try_to_create(&mut self, n: R, starter: Option<R>) {
        let mut action = State::Create;
        if self.in_drops_list(n) {
            self.create_column_dependencies(n);
            self.add_without_depcies(action, n, None);
            return;
        }
        let st = self.st(n);
        if st.kind() == Kind::Column {
            let new_table = R {
                new: true,
                id: st.up().id,
            };
            match self.twin(new_table, false) {
                None => return,
                Some(ot) => {
                    if self.object_state(ot, new_table) == State::Recreate {
                        return;
                    }
                    if self.is_column_change_overlap(ot, new_table) {
                        return;
                    }
                }
            }
        }
        if let Some(o) = self.twin(n, false) {
            action = self.object_state(o, n);
            if action == State::Nothing {
                return;
            }
            if matches!(action, State::Recreate | State::AlterWithDep) {
                self.add_drop(o, starter);
                if action == State::AlterWithDep {
                    self.add_without_depcies(action, o, starter);
                    return;
                }
                action = State::Create;
            }
        }
        if action == State::Create {
            self.create_column_dependencies(n);
        }
        if let Body::Sequence(s) = st.body()
            && let Some(ob) = &s.owned_by
            && self.old_db.statement(ob).is_none()
            && let Some(col) = self.new_db.statement(ob)
        {
            self.add_create(R { new: true, id: col }, Some(n));
        }
        self.add_without_depcies(action, n, starter);
    }

    fn create_column_dependencies(&mut self, n: R) {
        let st = self.st(n);
        if st.kind() == Kind::Table {
            let cols: Vec<Id> = st.obj().columns.clone();
            for c in cols {
                self.add_create(R { new: n.new, id: c }, None);
            }
        }
    }

    /// `getObjectState`: the cached result of `appendAlterSQL` into a scratch script.
    fn object_state(&mut self, o: R, n: R) -> State {
        if let Some(s) = self.states.get(&o) {
            return *s;
        }
        let mut script = Script::new(self.settings, ";");
        let s = kinds::alter_sql(self.st(o), self.st(n), &mut script);
        self.states.insert(o, s);
        s
    }
}
