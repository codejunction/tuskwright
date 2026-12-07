//! Port of the subset of `settings/ISettings` / `CoreSettings` the PG engine reads.

use crate::model::Kind;

/// PostgreSQL versions the version-specific syntax is generated for (`PgSupportedVersion`).
/// Greenplum versions are left out (ADR-010).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PgVersion {
    V15,
    V16,
    V17,
    V18,
    V19,
}

impl PgVersion {
    /// Parses the `PgSupportedVersion` constant name used by the original's tests (`VERSION_16`).
    pub fn from_constant(name: &str) -> Option<Self> {
        Some(match name {
            "VERSION_15" => Self::V15,
            "VERSION_16" => Self::V16,
            "VERSION_17" => Self::V17,
            "VERSION_18" => Self::V18,
            "VERSION_19" => Self::V19,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub comments_to_end: bool,
    pub generate_exist_do_block: bool,
    pub generate_exists: bool,
    pub drop_before_create: bool,
    pub add_transaction: bool,
    pub generate_constraint_not_valid: bool,
    pub actual_version_syntax: bool,
    pub disable_check_function_bodies: bool,
    pub concurrently_mode: bool,
    pub ignore_column_order: bool,
    pub print_using: bool,
    pub data_movement_mode: bool,
    /// Tuskwright: hold back the creation of new indexes, triggers and foreign keys until
    /// after a data copy (ADR-020); they follow `convert::DATA_MARKER` in the script.
    pub defer_post_data: bool,
    pub selected_only: bool,
    pub stop_not_allowed: bool,
    pub ignore_privileges: bool,
    pub keep_newlines: bool,
    pub simplify_view: bool,
    pub enable_function_bodies_dependencies: bool,
    pub time_zone: Option<String>,
    pub allowed_types: Vec<Kind>,
    pub pre_files: Vec<String>,
    pub post_files: Vec<String>,
    /// `None` until a version is known, as in `AbstractSettings`.
    version: Option<PgVersion>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            comments_to_end: false,
            generate_exist_do_block: false,
            generate_exists: false,
            drop_before_create: false,
            add_transaction: false,
            generate_constraint_not_valid: false,
            actual_version_syntax: false,
            disable_check_function_bodies: false,
            concurrently_mode: false,
            ignore_column_order: false,
            print_using: true,
            data_movement_mode: false,
            defer_post_data: false,
            selected_only: false,
            stop_not_allowed: false,
            ignore_privileges: false,
            keep_newlines: false,
            simplify_view: false,
            enable_function_bodies_dependencies: false,
            time_zone: None,
            allowed_types: Vec::new(),
            pre_files: Vec::new(),
            post_files: Vec::new(),
            version: None,
        }
    }
}

impl Settings {
    pub fn version(&self) -> Option<PgVersion> {
        self.version
    }

    /// `AbstractSettings.setVersion`: keeps the lowest version seen.
    pub fn set_version(&mut self, version: PgVersion) {
        if self.version.is_none_or(|current| current > version) {
            self.version = Some(version);
        }
    }

    /// `AbstractStatement.checkSyntaxVersion`: actual-version syntax on and `version <= set`.
    pub fn syntax_at_least(&self, version: PgVersion) -> bool {
        self.actual_version_syntax && self.version.is_some_and(|v| version <= v)
    }
}
