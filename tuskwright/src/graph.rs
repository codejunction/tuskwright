//! `DepcyGraph` and `GraphUtils`: the dependency graph of one database, with JGraphT's
//! insertion-ordered adjacency and `DepthFirstIterator` order.

use crate::kinds::{self, Body, ConKind};
use crate::model::{Db, Id, Kind, ObjRef, St};

pub struct Graph {
    present: Vec<bool>,
    out: Vec<Vec<Id>>,
    inc: Vec<Vec<Id>>,
}

impl Graph {
    fn add_vertex(&mut self, v: Id) {
        self.present[v] = true;
    }

    fn add_edge(&mut self, s: Id, t: Id) {
        if !self.present[s] || !self.present[t] || s == t || self.out[s].contains(&t) {
            return;
        }
        self.out[s].push(t);
        self.inc[t].push(s);
    }

    fn remove_edge(&mut self, s: Id, t: Id) {
        self.out[s].retain(|&x| x != t);
        self.inc[t].retain(|&x| x != s);
    }

    pub fn contains(&self, v: Id) -> bool {
        self.present.get(v).copied().unwrap_or(false)
    }

    pub fn out_edges(&self, v: Id) -> &[Id] {
        &self.out[v]
    }

    /// `new DepcyGraph(db, false, null)`.
    pub fn new(db: &Db) -> Self {
        let n = db.objs.len();
        let mut g = Graph {
            present: vec![false; n],
            out: vec![Vec::new(); n],
            inc: vec![Vec::new(); n],
        };
        g.add_vertex(0);
        let all: Vec<St> = db
            .st(0)
            .descendants()
            .into_iter()
            .flat_map(|st| {
                let cols: Vec<St> = if st.kind() == Kind::Table {
                    st.columns().collect()
                } else {
                    Vec::new()
                };
                std::iter::once(st).chain(cols)
            })
            .collect();
        for st in &all {
            g.add_vertex(st.id);
            if let Some(p) = st.parent() {
                g.add_edge(st.id, p.id);
            }
        }
        for st in &all {
            for dep in &st.obj().deps {
                if let Some(d) = db.statement(dep)
                    && d != st.id
                {
                    g.add_edge(st.id, d);
                }
            }
            match st.body() {
                Body::Constraint(c) => {
                    if let ConKind::Fk(fk) = &c.kind {
                        g.fkey_to_unique(*st, fk);
                    }
                }
                Body::Column(_) => {
                    let tbl = st.up();
                    if let Body::Table(t) = tbl.body() {
                        if t.is_partition() {
                            g.child_col_to_part_tbl_col(tbl, *st);
                        } else if let Some(pc) = kinds::column::parent_col(*st, tbl) {
                            g.add_edge(st.id, pc.id);
                        }
                    }
                }
                _ => {}
            }
        }
        g.remove_cycles(db);
        g
    }

    fn fkey_to_unique(&mut self, con: St, fk: &kinds::constraint::Fk) {
        if fk.refs.is_empty() {
            return;
        }
        let r = ObjRef::new(
            fk.foreign_schema.as_deref(),
            Some(&fk.foreign_table),
            None,
            Kind::Table,
        );
        let Some(cont) = con.db.statement(&r).map(|i| con.at(i)) else {
            return;
        };
        if !matches!(cont.kind(), Kind::Table | Kind::View) {
            return;
        }
        for rc in cont.children_of_kind(Kind::Constraint) {
            if let Body::Constraint(c) = rc.body()
                && let ConKind::Pk(pk) = &c.kind
                && pk.columns == fk.refs
            {
                self.add_edge(con.id, rc.id);
            }
        }
        for ri in cont.children_of_kind(Kind::Index) {
            if let Body::Index(i) = ri.body()
                && i.unique
                && kinds::index::compare_columns(i, &fk.refs)
            {
                self.add_edge(con.id, ri.id);
            }
        }
    }

    fn child_col_to_part_tbl_col(&mut self, tbl: St, col: St) {
        let Body::Table(t) = tbl.body() else { return };
        for inh in &t.inherits {
            let r = ObjRef::new(inh.schema.as_deref(), Some(&inh.table), None, Kind::Table);
            let Some(p) = tbl.db.statement(&r).map(|i| tbl.at(i)) else {
                continue;
            };
            match p.body() {
                Body::Table(pt) if pt.is_partition() => self.child_col_to_part_tbl_col(p, col),
                _ => {
                    if let Some(pc) = p.column(col.name()) {
                        self.add_edge(col.id, pc.id);
                    }
                }
            }
        }
    }

    /// `removeCycles`: drop function → column edges that close a cycle.
    fn remove_cycles(&mut self, db: &Db) {
        let comps = self.scc();
        let mut to_remove = Vec::new();
        for comp in comps.iter().filter(|c| c.len() > 1) {
            for &st in comp {
                if !matches!(db.objs[st].body, Body::Function(_)) {
                    continue;
                }
                for &v in &self.out[st] {
                    if db.objs[v].kind == Kind::Column
                        && comp.contains(&v)
                        && self.has_path(v, st, comp)
                    {
                        to_remove.push((st, v));
                        if let Some(table) = db.objs[v].parent
                            && self.out[st].contains(&table)
                        {
                            to_remove.push((st, table));
                        }
                    }
                }
            }
        }
        for (s, t) in to_remove {
            self.remove_edge(s, t);
        }
    }

    fn has_path(&self, start: Id, target: Id, comp: &[Id]) -> bool {
        let mut visited = vec![start];
        let mut queue = std::collections::VecDeque::from([start]);
        while let Some(cur) = queue.pop_front() {
            for &next in &self.out[cur] {
                if next == target {
                    return true;
                }
                if comp.contains(&next) && !visited.contains(&next) {
                    visited.push(next);
                    queue.push_back(next);
                }
            }
        }
        false
    }

    /// Strongly connected components (Tarjan, iterative); order is irrelevant to callers.
    fn scc(&self) -> Vec<Vec<Id>> {
        let n = self.present.len();
        let mut index = vec![usize::MAX; n];
        let mut low = vec![0; n];
        let mut on_stack = vec![false; n];
        let mut stack = Vec::new();
        let mut out = Vec::new();
        let mut counter = 0;
        for root in 0..n {
            if !self.present[root] || index[root] != usize::MAX {
                continue;
            }
            let mut work = vec![(root, 0usize)];
            while let Some(&mut (v, ref mut i)) = work.last_mut() {
                if *i == 0 && index[v] == usize::MAX {
                    index[v] = counter;
                    low[v] = counter;
                    counter += 1;
                    stack.push(v);
                    on_stack[v] = true;
                }
                if *i < self.out[v].len() {
                    let w = self.out[v][*i];
                    *i += 1;
                    if index[w] == usize::MAX {
                        work.push((w, 0));
                    } else if on_stack[w] {
                        low[v] = low[v].min(index[w]);
                    }
                } else {
                    work.pop();
                    if let Some(&(p, _)) = work.last() {
                        low[p] = low[p].min(low[v]);
                    }
                    if low[v] == index[v] {
                        let mut comp = Vec::new();
                        while let Some(w) = stack.pop() {
                            on_stack[w] = false;
                            comp.push(w);
                            if w == v {
                                break;
                            }
                        }
                        out.push(comp);
                    }
                }
            }
        }
        out
    }

    /// `GraphUtils.forward` / `reverse`: vertices finished by JGraphT's `DepthFirstIterator`
    /// from `start`, without the database and the start vertex.
    pub fn traverse(&self, db: &Db, start: Id, reverse: bool) -> Vec<Id> {
        if !self.contains(start) {
            return Vec::new();
        }
        let adj = if reverse { &self.inc } else { &self.out };
        // seen: 0 unseen, 1 white (on stack), 2 gray, 3 black
        let mut seen = vec![0u8; self.present.len()];
        // stack entries: Some(v) vertex, None sentinel
        let mut stack: Vec<Option<Id>> = Vec::new();
        let mut result = Vec::new();
        let finish = |v: Id, seen: &mut Vec<u8>, result: &mut Vec<Id>| {
            seen[v] = 3;
            if db.objs[v].kind != Kind::Database && v != start {
                result.push(v);
            }
        };
        seen[start] = 1;
        stack.push(Some(start));
        loop {
            // isConnectedComponentExhausted: pop sentinels, finishing vertices
            loop {
                match stack.last() {
                    None => return result,
                    Some(Some(_)) => break,
                    Some(None) => {
                        stack.pop();
                        if let Some(Some(v)) = stack.pop() {
                            finish(v, &mut seen, &mut result);
                        }
                    }
                }
            }
            // provideNextVertex
            let v = loop {
                match stack.pop() {
                    Some(None) => {
                        if let Some(Some(f)) = stack.pop() {
                            finish(f, &mut seen, &mut result);
                        }
                    }
                    Some(Some(v)) => break v,
                    None => return result,
                }
            };
            stack.push(Some(v));
            stack.push(None);
            seen[v] = 2;
            // addUnseenChildrenOf
            for &w in &adj[v] {
                if seen[w] != 0 {
                    if seen[w] == 1 {
                        // encounterVertexAgain: move the still-white vertex to the top
                        if let Some(pos) = stack.iter().rposition(|e| *e == Some(w)) {
                            stack.remove(pos);
                        }
                        stack.push(Some(w));
                    }
                } else {
                    seen[w] = 1;
                    stack.push(Some(w));
                }
            }
        }
    }
}
