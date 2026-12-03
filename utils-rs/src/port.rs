//! The Rust port of `src/main/java/org/pgcodekeeper/core/database/pg/utils/`.
//!
//! Java strings are indexed in UTF-16 code units, so every offset-based function works on
//! `encode_utf16()` and maps index errors to `StringIndexOutOfBoundsException`, as Java does.

#![forbid(unsafe_code)]

const OOB: &str = "StringIndexOutOfBoundsException";
const MAX_IDENTIFIER_LEN: i64 = 64;

/// Keywords that are not `UNRESERVED_KEYWORD`: `SQLLexer.g4` tokens `BETWEEN`..`WITH`
/// (col name, type/func name and reserved categories), lowercased as `PgKeyword` stores them.
const NON_UNRESERVED_KEYWORDS: &[&str] = &[
    "all",
    "analyse",
    "analyze",
    "and",
    "any",
    "array",
    "as",
    "asc",
    "asymmetric",
    "authorization",
    "between",
    "bigint",
    "binary",
    "bit",
    "boolean",
    "both",
    "case",
    "cast",
    "char",
    "character",
    "check",
    "coalesce",
    "collate",
    "collation",
    "column",
    "concurrently",
    "constraint",
    "create",
    "cross",
    "current_catalog",
    "current_date",
    "current_role",
    "current_schema",
    "current_time",
    "current_timestamp",
    "current_user",
    "dec",
    "decimal",
    "default",
    "deferrable",
    "desc",
    "distinct",
    "do",
    "else",
    "end",
    "except",
    "exists",
    "extract",
    "false",
    "fetch",
    "float",
    "for",
    "foreign",
    "freeze",
    "from",
    "full",
    "grant",
    "greatest",
    "group",
    "grouping",
    "having",
    "ilike",
    "in",
    "initially",
    "inner",
    "inout",
    "int",
    "integer",
    "intersect",
    "interval",
    "into",
    "is",
    "isnull",
    "join",
    "json_array",
    "json_arrayagg",
    "json_exists",
    "json_object",
    "json_objectagg",
    "json_query",
    "json_scalar",
    "json_serialize",
    "json_table",
    "json_value",
    "lateral",
    "leading",
    "least",
    "left",
    "like",
    "limit",
    "localtime",
    "localtimestamp",
    "merge_action",
    "national",
    "natural",
    "nchar",
    "none",
    "normalize",
    "not",
    "notnull",
    "null",
    "nullif",
    "numeric",
    "offset",
    "on",
    "only",
    "or",
    "order",
    "out",
    "outer",
    "overlaps",
    "overlay",
    "placing",
    "position",
    "precision",
    "primary",
    "real",
    "references",
    "returning",
    "right",
    "row",
    "select",
    "session_user",
    "setof",
    "similar",
    "smallint",
    "some",
    "substring",
    "symmetric",
    "system_user",
    "table",
    "tablesample",
    "then",
    "time",
    "timestamp",
    "to",
    "trailing",
    "treat",
    "trim",
    "true",
    "union",
    "unique",
    "user",
    "using",
    "values",
    "varchar",
    "variadic",
    "verbose",
    "when",
    "where",
    "window",
    "with",
    "xmlattributes",
    "xmlconcat",
    "xmlelement",
    "xmlexists",
    "xmlforest",
    "xmlnamespaces",
    "xmlparse",
    "xmlpi",
    "xmlroot",
    "xmlserialize",
    "xmltable",
];

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `String.substring(begin, end)` on UTF-16 units.
fn substring(units: &[u16], begin: i64, end: i64) -> Result<String, String> {
    let len = units.len() as i64;
    if begin < 0 || end > len || begin > end {
        return Err(format!("{OOB}: begin {begin}, end {end}, length {len}"));
    }
    // Lone surrogates cannot live in a Rust String; they become U+FFFD.
    Ok(String::from_utf16_lossy(
        &units[begin as usize..end as usize],
    ))
}

/// `String.charAt(index)` on UTF-16 units.
fn char_at(units: &[u16], index: i32) -> Result<u16, String> {
    usize::try_from(index)
        .ok()
        .and_then(|i| units.get(i).copied())
        .ok_or_else(|| {
            format!(
                "{OOB}: Index {index} out of bounds for length {}",
                units.len()
            )
        })
}

/// `Character.isLetter`-free ASCII test from `isValidIdChar(char, boolean, boolean)`.
fn is_valid_id_char(c: u16, allow_caps: bool, allow_digits: bool) -> bool {
    matches!(c, 0x61..=0x7A) // a-z
        || (allow_caps && matches!(c, 0x41..=0x5A)) // A-Z
        || (allow_digits && matches!(c, 0x30..=0x39)) // 0-9
        || c == u16::from(b'_')
}

/// `Character.toUpperCase(char)` / `toLowerCase(char)`: simple (single-char) case mapping.
fn simple_case(c: u16, upper: bool) -> u16 {
    let Some(ch) = char::from_u32(u32::from(c)) else {
        return c; // a surrogate half maps to itself
    };
    let mut mapped: Vec<char> = if upper {
        ch.to_uppercase().collect()
    } else {
        ch.to_lowercase().collect()
    };
    match (mapped.len(), mapped.pop()) {
        (1, Some(m)) if (m as u32) <= 0xFFFF => m as u32 as u16,
        _ => c,
    }
}

/// `String.equalsIgnoreCase`, compared per UTF-16 unit the way Java does.
fn equals_ignore_case(a: &str, b: &str) -> bool {
    let (a, b) = (utf16(a), utf16(b));
    a.len() == b.len()
        && a.iter().zip(&b).all(|(&c1, &c2)| {
            if c1 == c2 {
                return true;
            }
            let (u1, u2) = (simple_case(c1, true), simple_case(c2, true));
            u1 == u2 || simple_case(u1, false) == simple_case(u2, false)
        })
}

/// Port of `isValidId` (`src/main/java/org/pgcodekeeper/core/database/pg/utils/PgDiffUtils.java:48`).
pub fn is_valid_id(id: String, allow_keywords: bool, allow_caps: bool) -> Result<bool, String> {
    if id.is_empty() || id.starts_with("u&\"") || id.starts_with("U&\"") {
        return Ok(true);
    }
    let valid_chars = utf16(&id)
        .iter()
        .enumerate()
        .all(|(i, &c)| is_valid_id_char(c, allow_caps, i != 0));
    if !valid_chars {
        return Ok(false);
    }
    Ok(allow_keywords || !is_keyword(id)?)
}

/// Port of `getQuotedName` (`src/main/java/org/pgcodekeeper/core/database/pg/utils/PgDiffUtils.java:109`).
pub fn get_quoted_name(name: String) -> Result<String, String> {
    if is_valid_id(name.clone(), false, false)? {
        Ok(name)
    } else {
        quote_name(name)
    }
}

/// Port of `quoteName` (`src/main/java/org/pgcodekeeper/core/database/pg/utils/PgDiffUtils.java:119`).
pub fn quote_name(name: String) -> Result<String, String> {
    Ok(format!("\"{}\"", name.replace('"', "\"\"")))
}

/// Port of `quoteStringDollar` (`src/main/java/org/pgcodekeeper/core/database/pg/utils/PgDiffUtils.java:131`).
pub fn quote_string_dollar(contents: String) -> Result<String, String> {
    const SUFFIXES: &[u8] = b"_XXXXXXX";
    let mut quote = String::from("$");
    let mut counter = 0;
    while contents.contains(&quote) {
        quote.push(char::from(SUFFIXES[counter]));
        counter = (counter + 1) % SUFFIXES.len();
    }
    quote.push('$');
    Ok(format!("{quote}{contents}{quote}"))
}

/// Port of `unquoteQuotedName` (`src/main/java/org/pgcodekeeper/core/database/pg/utils/PgDiffUtils.java:151`).
pub fn unquote_quoted_name(name: String) -> Result<String, String> {
    let units = utf16(&name);
    Ok(substring(&units, 1, units.len() as i64 - 1)?.replace("\"\"", "\""))
}

/// Port of `unquoteQuotedString` (`src/main/java/org/pgcodekeeper/core/database/pg/utils/PgDiffUtils.java:162`).
pub fn unquote_quoted_string(s: String, start: i64) -> Result<String, String> {
    let units = utf16(&s);
    Ok(substring(&units, start, units.len() as i64 - 1)?.replace("''", "'"))
}

/// Port of `startsWithId` (`src/main/java/org/pgcodekeeper/core/database/pg/utils/PgDiffUtils.java:174`).
pub fn starts_with_id(text: String, id: String, offset: i64) -> Result<bool, String> {
    let offset = i32::try_from(offset)
        .map_err(|_| format!("IllegalArgumentException: offset {offset} is not an int"))?;
    let (text, id) = (utf16(&text), utf16(&id));
    if offset != 0 && is_valid_id_char(char_at(&text, offset.wrapping_sub(1))?, true, true) {
        return Ok(false);
    }
    // Java int arithmetic: the sum can wrap negative and then fails in charAt.
    let right_char = offset.wrapping_add(id.len() as i32);
    if (right_char as i64) < text.len() as i64
        && is_valid_id_char(char_at(&text, right_char)?, true, true)
    {
        return Ok(false);
    }
    // `String.startsWith(prefix, offset)` returns false for an offset out of range.
    let Ok(start) = usize::try_from(offset) else {
        return Ok(false);
    };
    Ok(text.get(start..).is_some_and(|rest| rest.starts_with(&id)))
}

/// Port of `isValidLanguage` (`src/main/java/org/pgcodekeeper/core/database/pg/utils/PgDiffUtils.java:192`).
pub fn is_valid_language(language: String) -> Result<bool, String> {
    Ok(equals_ignore_case("PLPGSQL", &language) || equals_ignore_case("SQL", &language))
}

/// Port of `getDefaultObjectName` (`src/main/java/org/pgcodekeeper/core/database/pg/utils/PgDiffUtils.java:217`).
/// The bridge passes non-null strings only (a null argument throws in the wrapper).
pub fn get_default_object_name(
    table_name: String,
    column_name: String,
    suffix: String,
) -> Result<String, String> {
    let (table, column, suffix) = (
        table_name.as_bytes(),
        column_name.as_bytes(),
        suffix.as_bytes(),
    );
    let (mut table_len, mut column_len) = (table.len() as i64, column.len() as i64);
    let remaining = MAX_IDENTIFIER_LEN - 1 - (1 + suffix.len() as i64 + 1);
    while table_len + column_len > remaining {
        if table_len > column_len {
            table_len -= 1;
        } else {
            column_len -= 1;
        }
    }
    let table_len = clip_to_valid_utf8(table, table_len);
    let column_len = clip_to_valid_utf8(column, column_len);

    let mut out = Vec::with_capacity(MAX_IDENTIFIER_LEN as usize);
    out.extend_from_slice(&table[..table_len]);
    out.push(b'_');
    out.extend_from_slice(&column[..column_len]);
    out.push(b'_');
    out.extend_from_slice(suffix);
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Port of `clipToValidUtf8`: never cut a multibyte UTF-8 character in half.
fn clip_to_valid_utf8(bytes: &[u8], length: i64) -> usize {
    if length <= 0 {
        return 0;
    }
    if length >= bytes.len() as i64 {
        return bytes.len();
    }
    let length = length as usize;
    let Some(start) = (0..length).rev().find(|&i| bytes[i] & 0xC0 != 0x80) else {
        return 0;
    };
    let char_len = match bytes[start] {
        b if b & 0xE0 == 0xC0 => 2,
        b if b & 0xF0 == 0xE0 => 3,
        b if b & 0xF8 == 0xF0 => 4,
        _ => 1,
    };
    if start + char_len > length {
        start
    } else {
        length
    }
}

/// Port of `isSystemSchema` (`src/main/java/org/pgcodekeeper/core/database/pg/utils/PgDiffUtils.java:322`).
pub fn is_system_schema(schema: String) -> Result<bool, String> {
    Ok(equals_ignore_case("pg_catalog", &schema)
        || equals_ignore_case("information_schema", &schema))
}

/// Port of `isKeyword` (`src/main/java/org/pgcodekeeper/core/database/pg/utils/PgKeyword.java:57`).
pub fn is_keyword(id: String) -> Result<bool, String> {
    Ok(NON_UNRESERVED_KEYWORDS.contains(&id.to_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(get_quoted_name("users".into()).unwrap(), "users");
        assert_eq!(get_quoted_name("Users".into()).unwrap(), "\"Users\"");
        assert_eq!(get_quoted_name("select".into()).unwrap(), "\"select\"");
        assert_eq!(get_quoted_name("abort".into()).unwrap(), "abort"); // unreserved keyword
        assert_eq!(quote_name("a\"b".into()).unwrap(), "\"a\"\"b\"");
        assert_eq!(quote_string_dollar("x$$y".into()).unwrap(), "$_$x$$y$_$");
        assert_eq!(unquote_quoted_name("\"a\"\"b\"".into()).unwrap(), "a\"b");
        assert!(
            unquote_quoted_name(String::new())
                .unwrap_err()
                .starts_with(OOB)
        );
    }

    #[test]
    fn java_case_rules() {
        assert!(is_valid_language("plpgsql".into()).unwrap());
        assert!(is_valid_language("\u{17F}ql".into()).unwrap()); // long s uppercases to S in Java
        assert!(!is_valid_language("sq".into()).unwrap());
        assert!(is_system_schema("PG_Catalog".into()).unwrap());
    }

    #[test]
    fn starts_with_id_bounds() {
        assert!(starts_with_id("a select b".into(), "select".into(), 2).unwrap());
        assert!(!starts_with_id("aselect b".into(), "select".into(), 1).unwrap());
        assert!(
            starts_with_id("abc".into(), "x".into(), -1)
                .unwrap_err()
                .starts_with(OOB)
        );
    }

    #[test]
    fn default_object_name_truncates_longer_part_first() {
        let long = "t".repeat(80);
        let name = get_default_object_name(long, "id".into(), "pkey".into()).unwrap();
        assert_eq!(name.len(), 63);
        assert!(name.ends_with("_id_pkey"));
    }
}
