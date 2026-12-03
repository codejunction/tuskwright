//! `PgAbstractView`, `PgView`, `PgMaterializedView`.

use super::{Body, State, map_eq, map_get, object_state};
use crate::model::{St, quote};
use crate::script::Script;
use crate::settings::PgVersion;

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub materialized: bool,
    pub options: Vec<(String, String)>,
    pub query: String,
    pub normalized_query: String,
    pub column_comments: Vec<(String, String)>,
    pub column_names: Vec<String>,
    pub default_values: Vec<(String, String)>,
    pub distribution: Option<String>,
    pub method: String,
    pub tablespace: Option<String>,
    pub with_data: bool,
    /// Output columns found by analyzing the query (`MetaUtils.initializeView`); not state.
    pub analyzed_columns: Vec<String>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            materialized: false,
            options: Vec::new(),
            query: String::new(),
            normalized_query: String::new(),
            column_comments: Vec::new(),
            column_names: Vec::new(),
            default_values: Vec::new(),
            distribution: None,
            method: "heap".to_owned(),
            tablespace: None,
            with_data: false,
            analyzed_columns: Vec::new(),
        }
    }
}

pub fn view(st: St<'_>) -> &View {
    match st.body() {
        Body::View(v) => v,
        _ => panic!("not a view: {st:?}"),
    }
}

const CHECK_OPTION: &str = "check_option";

pub fn creation_sql(st: St, script: &mut Script) {
    let v = view(st);
    let mut sb = format!("CREATE {} ", super::type_name(st));
    if v.materialized {
        sb.push_str(super::if_not_exists(script));
    }
    sb.push_str(&st.qualified_name());
    if !v.column_names.is_empty() {
        sb.push_str(" (");
        sb.push_str(
            &v.column_names
                .iter()
                .map(|c| quote(c))
                .collect::<Vec<_>>()
                .join(", "),
        );
        sb.push(')');
    }
    if v.materialized && v.method != "heap" {
        sb.push_str("\nUSING ");
        sb.push_str(&quote(&v.method));
    }
    let opts: Vec<String> = v
        .options
        .iter()
        .filter(|(k, _)| k != CHECK_OPTION)
        .map(|(k, val)| {
            if val.is_empty() {
                k.clone()
            } else {
                format!("{k}={val}")
            }
        })
        .collect();
    if !opts.is_empty() {
        sb.push_str("\nWITH (");
        sb.push_str(&opts.join(", "));
        sb.push(')');
    }
    if v.materialized {
        if let Some(t) = &v.tablespace {
            sb.push_str("\nTABLESPACE ");
            sb.push_str(t);
        }
        sb.push_str(" AS\n\t");
        sb.push_str(&v.query);
        sb.push_str("\nWITH ");
        if !v.with_data {
            sb.push_str("NO ");
        }
        sb.push_str("DATA");
        if let Some(d) = &v.distribution {
            sb.push('\n');
            sb.push_str(d);
        }
    } else {
        sb.push_str(" AS\n\t");
        sb.push_str(&v.query);
        if let Some(c) = map_get(&v.options, CHECK_OPTION) {
            sb.push_str("\nWITH ");
            sb.push_str(&c.to_uppercase());
            sb.push_str(" CHECK OPTION");
        }
    }
    script.add_statement(sb);
    super::owner_sql(st, script);
    super::append_privileges(st, script);
    if !v.materialized {
        for (col, val) in &v.default_values {
            script.add_statement(format!(
                "ALTER VIEW {} ALTER COLUMN {} SET DEFAULT {val}",
                st.qualified_name(),
                quote(col)
            ));
        }
    }
    super::append_comments(st, script);
    for (col, c) in &v.column_comments {
        script.add_comment_statement(format!(
            "COMMENT ON COLUMN {}.{} IS {c}",
            st.qualified_name(),
            quote(col)
        ));
    }
}

fn need_drop(o: &View, n: &View, script: &Script) -> bool {
    if o.materialized != n.materialized {
        return true;
    }
    let base = if o.column_names.is_empty() && n.column_names.is_empty() {
        o.normalized_query != n.normalized_query
    } else {
        o.column_names != n.column_names
    };
    if base {
        return true;
    }
    if o.materialized {
        return (!script.settings.syntax_at_least(PgVersion::V15) && o.method != n.method)
            || o.distribution != n.distribution;
    }
    false
}

pub fn alter_sql(old: St, new: St, script: &mut Script) -> State {
    let (o, n) = (view(old), view(new));
    if need_drop(o, n, script) {
        return State::Recreate;
    }
    let start = script.size();
    if o.materialized {
        if o.tablespace != n.tablespace {
            script.add_statement(format!(
                "ALTER TABLE {}\n\tSET TABLESPACE {}",
                new.qualified_name(),
                n.tablespace.as_deref().unwrap_or("pg_default")
            ));
        }
        if o.with_data != n.with_data {
            let mut sql = format!("REFRESH MATERIALIZED VIEW {}", new.qualified_name());
            if !n.with_data {
                sql.push_str(" WITH NO DATA");
            }
            script.add_statement(sql);
        }
        if script.settings.syntax_at_least(PgVersion::V15) && o.method != n.method {
            let ie = if script.settings.generate_exists {
                "IF EXISTS "
            } else {
                ""
            };
            script.add_statement(format!(
                "ALTER MATERIALIZED VIEW {ie}{} SET ACCESS METHOD {}",
                new.qualified_name(),
                n.method
            ));
        }
    } else {
        for (col, val) in &n.default_values {
            if map_get(&o.default_values, col) != Some(val) {
                script.add_statement(format!(
                    "ALTER TABLE {} ALTER COLUMN {} SET DEFAULT {val}",
                    old.qualified_name(),
                    quote(col)
                ));
            }
        }
        for (col, _) in &o.default_values {
            if map_get(&n.default_values, col).is_none() {
                script.add_statement(format!(
                    "ALTER TABLE {} ALTER COLUMN {} DROP DEFAULT",
                    old.qualified_name(),
                    quote(col)
                ));
            }
        }
    }
    super::append_alter_owner(old, new, script);
    super::alter_privileges(old, new, script);
    super::compare_options(old, new, &o.options, &n.options, script);
    super::append_alter_comments(old, new, script);
    for (col, val) in &n.column_comments {
        if map_get(&o.column_comments, col) != Some(val) {
            script.add_comment_statement(format!(
                "COMMENT ON COLUMN {}.{} IS {val}",
                old.qualified_name(),
                quote(col)
            ));
        }
    }
    for (col, _) in &o.column_comments {
        if map_get(&n.column_comments, col).is_none() {
            script.add_comment_statement(format!(
                "COMMENT ON COLUMN {}.{} IS NULL",
                old.qualified_name(),
                quote(col)
            ));
        }
    }
    object_state(false, script, start)
}

pub fn compare(a: &View, b: &View) -> bool {
    a.materialized == b.materialized
        && a.normalized_query == b.normalized_query
        && a.column_names == b.column_names
        && map_eq(&a.column_comments, &b.column_comments)
        && map_eq(&a.options, &b.options)
        && map_eq(&a.default_values, &b.default_values)
        && a.with_data == b.with_data
        && a.tablespace == b.tablespace
        && a.method == b.method
        && a.distribution == b.distribution
}
