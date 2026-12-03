//! `PgSequence`.

use super::{Body, State, object_state};
use crate::model::{ObjRef, St, quote};
use crate::script::{Phase, Script};

#[derive(Debug, Clone, PartialEq)]
pub struct Sequence {
    pub owned_by: Option<ObjRef>,
    pub logged: bool,
    pub cache: Option<String>,
    pub data_type: String,
    pub start_with: Option<String>,
    pub increment: Option<String>,
    pub max_value: Option<String>,
    pub min_value: Option<String>,
    pub cycle: bool,
}

impl Default for Sequence {
    fn default() -> Self {
        Self {
            owned_by: None,
            logged: true,
            cache: Some("1".to_owned()),
            data_type: "bigint".to_owned(),
            start_with: None,
            increment: None,
            max_value: None,
            min_value: None,
            cycle: false,
        }
    }
}

impl Sequence {
    pub fn set_data_type(&mut self, t: &str) {
        self.data_type = t.to_lowercase();
    }

    /// `setMinMaxInc`: drops bounds that equal the type's defaults.
    pub fn set_min_max_inc(
        &mut self,
        inc: i64,
        max: Option<i64>,
        min: Option<i64>,
        precision: u32,
    ) {
        let t = self.data_type.clone();
        self.increment = Some(inc.to_string());
        self.max_value = match max {
            Some(m)
                if !((inc > 0 && m == boundary(&t, true, precision)) || (inc < 0 && m == -1)) =>
            {
                Some(m.to_string())
            }
            _ => None,
        };
        self.min_value = match min {
            Some(m)
                if !((inc > 0 && m == 1) || (inc < 0 && m == boundary(&t, false, precision))) =>
            {
                Some(m.to_string())
            }
            _ => None,
        };
        if self.start_with.is_none() {
            self.start_with = Some(self.min_value.clone().unwrap_or_else(|| {
                if inc < 0 {
                    "-1".to_owned()
                } else {
                    "1".to_owned()
                }
            }));
        }
    }
}

fn boundary(t: &str, max: bool, precision: u32) -> i64 {
    match t {
        "tinyint" => {
            if max {
                255
            } else {
                0
            }
        }
        "smallint" => {
            if max {
                i64::from(i16::MAX)
            } else {
                i64::from(i16::MIN)
            }
        }
        "int" | "integer" => {
            if max {
                i64::from(i32::MAX)
            } else {
                i64::from(i32::MIN)
            }
        }
        "numeric" | "decimal" => {
            let v = 10f64.powi(precision as i32) as i64 - 1;
            if max { v } else { -v }
        }
        _ => {
            if max {
                i64::MAX
            } else {
                i64::MIN
            }
        }
    }
}

pub fn seq(st: St<'_>) -> &Sequence {
    match st.body() {
        Body::Sequence(s) => s,
        _ => panic!("not a sequence: {st:?}"),
    }
}

/// `fillSequenceBody`.
pub fn fill_body(s: &Sequence, sb: &mut String) {
    if let Some(v) = &s.start_with {
        sb.push_str("\n\tSTART WITH ");
        sb.push_str(v);
    }
    if let Some(v) = &s.increment {
        sb.push_str("\n\tINCREMENT BY ");
        sb.push_str(v);
    }
    sb.push_str("\n\t");
    match &s.max_value {
        None => sb.push_str("NO MAXVALUE"),
        Some(v) => {
            sb.push_str("MAXVALUE ");
            sb.push_str(v);
        }
    }
    sb.push_str("\n\t");
    match &s.min_value {
        None => sb.push_str("NO MINVALUE"),
        Some(v) => {
            sb.push_str("MINVALUE ");
            sb.push_str(v);
        }
    }
    if let Some(v) = &s.cache {
        sb.push_str("\n\tCACHE ");
        sb.push_str(v);
    }
    if s.cycle {
        sb.push_str("\n\tCYCLE");
    }
}

pub fn creation_sql(st: St, script: &mut Script) {
    let s = seq(st);
    let mut sb = String::from("CREATE ");
    if !s.logged {
        sb.push_str("UNLOGGED ");
    }
    sb.push_str("SEQUENCE ");
    sb.push_str(super::if_not_exists(script));
    sb.push_str(&st.qualified_name());
    if s.data_type != "bigint" {
        sb.push_str("\n\tAS ");
        sb.push_str(&s.data_type);
    }
    fill_body(s, &mut sb);
    script.add_statement(sb);
    owned_by_sql(st, script, Phase::End);
    super::owner_sql(st, script);
    super::append_privileges(st, script);
    super::append_comments(st, script);
}

pub fn owned_by_sql(st: St, script: &mut Script, phase: Phase) {
    let Some(o) = &seq(st).owned_by else { return };
    let q = |s: &Option<String>| quote(s.as_deref().unwrap_or("null"));
    script.add_statement_in(
        format!(
            "ALTER SEQUENCE {}\n\tOWNED BY {}.{}.{}",
            st.qualified_name(),
            q(&o.schema),
            q(&o.table),
            q(&o.column)
        ),
        phase,
    );
}

pub fn append_alter_owner(old: St, new: St, script: &mut Script) {
    if let Some(no) = new.owner()
        && old.owner() != Some(no)
    {
        script.add_statement_in(
            format!(
                "ALTER SEQUENCE {} OWNER TO {}",
                super::full_name(old),
                quote(no)
            ),
            Phase::End,
        );
    }
}

pub fn alter_sql(old: St, new: St, script: &mut Script) -> State {
    let start = script.size();
    let (o, n) = (seq(old), seq(new));
    let mut sb = String::new();
    if o.data_type != n.data_type {
        sb.push_str("\n\tAS ");
        sb.push_str(&n.data_type);
    }
    if let Some(v) = n
        .increment
        .as_ref()
        .filter(|v| Some(*v) != o.increment.as_ref())
    {
        sb.push_str("\n\tINCREMENT BY ");
        sb.push_str(v);
    }
    match (&o.min_value, &n.min_value) {
        (Some(_), None) => sb.push_str("\n\tNO MINVALUE"),
        (ov, Some(v)) if Some(v) != ov.as_ref() => {
            sb.push_str("\n\tMINVALUE ");
            sb.push_str(v);
        }
        _ => {}
    }
    match (&o.max_value, &n.max_value) {
        (Some(_), None) => sb.push_str("\n\tNO MAXVALUE"),
        (ov, Some(v)) if Some(v) != ov.as_ref() => {
            sb.push_str("\n\tMAXVALUE ");
            sb.push_str(v);
        }
        _ => {}
    }
    if let Some(v) = n
        .start_with
        .as_ref()
        .filter(|v| Some(*v) != o.start_with.as_ref())
    {
        sb.push_str("\n\tSTART WITH ");
        sb.push_str(v);
    }
    if let Some(v) = n.cache.as_ref().filter(|v| Some(*v) != o.cache.as_ref()) {
        sb.push_str("\n\tCACHE ");
        sb.push_str(v);
    }
    if o.cycle && !n.cycle {
        sb.push_str("\n\tNO CYCLE");
    } else if !o.cycle && n.cycle {
        sb.push_str("\n\tCYCLE");
    }
    if n.owned_by.is_none() && o.owned_by.is_some() {
        sb.push_str("\n\tOWNED BY NONE");
    }
    if !sb.is_empty() {
        script.add_statement(format!("ALTER SEQUENCE {}{sb}", new.qualified_name()));
    }
    append_alter_owner(old, new, script);
    if o.logged != n.logged {
        script.add_statement(format!(
            "ALTER SEQUENCE {} SET{}",
            new.qualified_name(),
            if n.logged { " LOGGED" } else { " UNLOGGED" }
        ));
    }
    super::alter_privileges(old, new, script);
    super::append_alter_comments(old, new, script);
    if o.owned_by != n.owned_by {
        owned_by_sql(new, script, Phase::End);
    }
    object_state(false, script, start)
}
