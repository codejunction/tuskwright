//! `DiffTree`, `TreeElement`, `TreeFlattener` and `CompareTree`.

use crate::kinds;
use crate::model::{Db, Kind, St};
use crate::settings::Settings;
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
    Both,
}

#[derive(Debug, Clone)]
pub struct El {
    pub name: String,
    pub kind: Kind,
    pub side: Side,
    pub selected: bool,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

/// The diff tree; element 0 is the database.
#[derive(Debug, Clone)]
pub struct Tree {
    pub els: Vec<El>,
}

impl Tree {
    fn push(
        &mut self,
        name: &str,
        kind: Kind,
        side: Side,
        parent: Option<usize>,
        attach: bool,
    ) -> usize {
        self.els.push(El {
            name: name.to_owned(),
            kind,
            side,
            selected: false,
            parent,
            children: Vec::new(),
        });
        let id = self.els.len() - 1;
        if let (Some(p), true) = (parent, attach) {
            self.els[p].children.push(id);
        }
        id
    }

    /// `DiffTree.create`.
    pub fn create(settings: &Settings, left: &Db, right: &Db) -> Self {
        let mut t = Tree { els: Vec::new() };
        let root = t.push("Database", Kind::Database, Side::Both, None, false);
        t.add_children(settings, Some(left.st(0)), Some(right.st(0)), root);
        t
    }

    fn add_children(
        &mut self,
        settings: &Settings,
        left: Option<St>,
        right: Option<St>,
        parent: usize,
    ) {
        let mut res: Vec<(Option<St>, Option<St>)> = Vec::new();
        if let Some(l) = left {
            for sl in l.children() {
                let found = right.and_then(|r| r.child(sl.name(), sl.kind()));
                match found {
                    None => res.push((Some(sl), None)),
                    Some(fr) if !kinds::same(settings, sl, fr) => res.push((Some(sl), Some(fr))),
                    _ => {}
                }
            }
        }
        if let Some(r) = right {
            for sr in r.children() {
                if left.is_none_or(|l| l.child(sr.name(), sr.kind()).is_none()) {
                    res.push((None, Some(sr)));
                }
            }
        }
        for (l, r) in res {
            let side = match (l, r) {
                (Some(_), Some(_)) => Side::Both,
                (Some(_), None) => Side::Left,
                _ => Side::Right,
            };
            let st = l.or(r).expect("one side");
            let child = self.push(st.name(), st.kind(), side, Some(parent), true);
            let has_children =
                l.is_some_and(|x| x.has_children()) || r.is_some_and(|x| x.has_children());
            if has_children {
                self.add_children(settings, l, r, child);
            }
        }
    }

    pub fn set_all_checked(&mut self) {
        for e in &mut self.els {
            e.selected = true;
        }
    }

    /// `TreeElement.getStatement(db)`.
    pub fn statement<'a>(&self, el: usize, db: &'a Db) -> Option<St<'a>> {
        let e = &self.els[el];
        if e.kind == Kind::Database {
            return Some(db.st(0));
        }
        let p = self.statement(e.parent?, db)?;
        p.child(&e.name, e.kind)
    }

    /// `TreeFlattener.onlySelected().flatten(root)` without an ignore list.
    pub fn flatten(&self, allowed: &[Kind]) -> Vec<usize> {
        let mut out = Vec::new();
        self.recurse(0, allowed, &mut out);
        out
    }

    fn recurse(&self, el: usize, allowed: &[Kind], out: &mut Vec<usize>) {
        for &c in &self.els[el].children {
            self.recurse(c, allowed, out);
        }
        let e = &self.els[el];
        if e.kind == Kind::Database {
            return;
        }
        if e.selected && (allowed.is_empty() || allowed.contains(&e.kind)) {
            out.push(el);
        }
    }

    /// `DiffTree.addColumns`: column elements for a changed table (parent set, not attached).
    pub fn add_columns(
        &mut self,
        left: Option<St>,
        right: Option<St>,
        parent: usize,
        list: &mut Vec<usize>,
    ) {
        let lcols: Vec<St> = left.map(|t| t.columns().collect()).unwrap_or_default();
        let rcols: Vec<St> = right.map(|t| t.columns().collect()).unwrap_or_default();
        for sl in &lcols {
            let found = rcols.iter().find(|r| r.name() == sl.name());
            let equal = found.is_some_and(|r| kinds::equals(*sl, *r));
            if !equal {
                let side = if found.is_some() {
                    Side::Both
                } else {
                    Side::Left
                };
                list.push(self.push(sl.name(), Kind::Column, side, Some(parent), false));
            }
        }
        for sr in &rcols {
            if !lcols.iter().any(|l| l.name() == sr.name()) {
                list.push(self.push(sr.name(), Kind::Column, Side::Right, Some(parent), false));
            }
        }
    }

    /// `CompareTree.compare`.
    pub fn compare(&self, a: usize, b: usize) -> Ordering {
        let (x, y) = (&self.els[a], &self.els[b]);
        let res = (x.kind as i32 - y.kind as i32).cmp(&0);
        if x.side == y.side {
            return if x.side == Side::Left {
                res.reverse()
            } else {
                res
            };
        }
        if x.side == Side::Left {
            return Ordering::Less;
        }
        if y.side == Side::Left {
            return Ordering::Greater;
        }
        if res == Ordering::Equal {
            if x.side == Side::Right {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        } else {
            res
        }
    }

    /// `TreeElement.findElement(statement)`.
    pub fn find_element(&self, st: St) -> Option<usize> {
        if st.is_db() {
            return Some(0);
        }
        let parent = self.find_element(st.parent()?)?;
        self.els[parent]
            .children
            .iter()
            .copied()
            .find(|&c| self.els[c].kind == st.kind() && self.els[c].name == st.name())
    }
}
