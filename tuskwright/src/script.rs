//! Port of `script/SQLScript` and `SQLActionType`.

use crate::settings::Settings;

/// Script phases, in output order (`SQLActionType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    Pre,
    Begin,
    Mid,
    End,
    Post,
}

const DELIMITER: &str = "\n\n";

/// Collects statements per phase; a repeated statement within a phase is kept once
/// (the original's `LinkedHashSet`), in first-insertion order.
#[derive(Debug, Clone)]
pub struct Script {
    pub settings: Settings,
    separator: String,
    statements: [Vec<String>; 5],
    count: usize,
}

impl Script {
    pub fn new(settings: &Settings, separator: &str) -> Self {
        Self {
            settings: settings.clone(),
            separator: separator.to_owned(),
            statements: Default::default(),
            count: 0,
        }
    }

    /// A scratch script with the same settings (`new SQLScript(settings, sep)`).
    pub fn sibling(&self) -> Self {
        Self::new(&self.settings, ";")
    }

    pub fn add_comment_statement(&mut self, comment: impl Into<String>) {
        let phase = if self.settings.comments_to_end {
            Phase::Post
        } else {
            Phase::Mid
        };
        self.add(comment, phase, true);
    }

    pub fn add_statement(&mut self, sql: impl Into<String>) {
        self.add(sql, Phase::Mid, true);
    }

    pub fn add_statement_in(&mut self, sql: impl Into<String>, phase: Phase) {
        self.add(sql, phase, true);
    }

    pub fn add_without_separator(&mut self, sql: impl Into<String>) {
        self.add(sql, Phase::Mid, false);
    }

    pub fn add(&mut self, sql: impl Into<String>, phase: Phase, need_separator: bool) {
        let sql = self.with_separator(sql.into(), need_separator);
        let bucket = &mut self.statements[phase as usize];
        if !bucket.contains(&sql) {
            bucket.push(sql);
        }
        self.count += 1; // the original counts duplicates too
    }

    /// `addAllStatements`: copies the other script's statements as they are.
    pub fn add_all(&mut self, other: &Script) {
        for (phase, list) in [
            Phase::Pre,
            Phase::Begin,
            Phase::Mid,
            Phase::End,
            Phase::Post,
        ]
        .into_iter()
        .zip(other.statements.iter())
        {
            for s in list {
                self.add(s.clone(), phase, false);
            }
        }
    }

    /// Adds the other script's statements after everything else, the transaction included.
    pub fn add_after(&mut self, other: &Script) {
        for s in other.statements.iter().flatten() {
            self.add(s.clone(), Phase::Post, false);
        }
    }

    pub fn has(&self, phase: Phase) -> bool {
        !self.statements[phase as usize].is_empty()
    }

    /// `getSQLWithSeparator`: no separator after a block comment or on a line comment.
    fn with_separator(&self, sql: String, need_separator: bool) -> String {
        if !need_separator || sql.ends_with("*/") || sql.starts_with("--") {
            sql
        } else {
            sql + &self.separator
        }
    }

    pub fn full_script(&self) -> String {
        self.statements
            .iter()
            .flatten()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(DELIMITER)
    }

    pub fn size(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_order_dedup_and_separators() {
        let mut s = Script::new(&Settings::default(), ";");
        s.add_statement("DROP VIEW v");
        s.add_statement_in("SET search_path = pg_catalog", Phase::Begin);
        s.add_statement("DROP VIEW v");
        s.add_statement("-- note");
        assert_eq!(
            s.full_script(),
            "SET search_path = pg_catalog;\n\nDROP VIEW v;\n\n-- note"
        );
        assert_eq!(s.size(), 4);
    }
}
