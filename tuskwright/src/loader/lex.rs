//! Tokens from PostgreSQL's own scanner (`pg_query::scan`) and a cursor with the text
//! helpers pgCodeKeeper's parsers use: `getText` (token texts joined, identifiers folded)
//! and `getFullCtxText` (the source between two tokens).

use pg_query::protobuf::{KeywordKind, Token};

#[derive(Debug, Clone, Copy)]
pub struct Tok {
    pub start: usize,
    pub end: usize,
    pub kind: i32,
    pub kw: i32,
}

pub struct Lex<'a> {
    pub sql: &'a str,
    /// Tokens on the default channel (no comments).
    pub toks: Vec<Tok>,
}

pub type Res<T> = Result<T, String>;

impl<'a> Lex<'a> {
    pub fn new(sql: &'a str) -> Res<Self> {
        let scan = pg_query::scan(sql).map_err(|e| e.to_string())?;
        let comment = [Token::SqlComment as i32, Token::CComment as i32];
        let toks = scan
            .tokens
            .iter()
            .filter(|t| !comment.contains(&t.token))
            .map(|t| Tok {
                start: t.start as usize,
                end: t.end as usize,
                kind: t.token,
                kw: t.keyword_kind,
            })
            .collect();
        Ok(Self { sql, toks })
    }

    pub fn raw(&self, i: usize) -> &'a str {
        let t = &self.toks[i];
        &self.sql[t.start..t.end]
    }

    pub fn is_ident_tok(&self, i: usize) -> bool {
        let t = &self.toks[i];
        t.kind == Token::Ident as i32
            || t.kind == Token::Uident as i32
            || t.kw != KeywordKind::NoKeyword as i32
    }

    pub fn is_reserved(&self, i: usize) -> bool {
        self.toks[i].kw == KeywordKind::ReservedKeyword as i32
    }

    /// ANTLR `getText()` of one token: identifiers unquoted or lowercased, the rest as written.
    pub fn text_of(&self, i: usize) -> String {
        let raw = self.raw(i);
        let t = &self.toks[i];
        if raw.starts_with('"') && raw.len() >= 2 {
            return raw[1..raw.len() - 1].replace("\"\"", "\"");
        }
        if t.kind == Token::Ident as i32 && !raw.starts_with("U&") && !raw.starts_with("u&") {
            return raw.to_lowercase();
        }
        raw.to_owned()
    }

    /// `getFullCtxText` of tokens `[a, b)`.
    pub fn full(&self, a: usize, b: usize) -> &'a str {
        if a >= b {
            return "";
        }
        &self.sql[self.toks[a].start..self.toks[b - 1].end]
    }

    /// `getText()` of tokens `[a, b)`.
    pub fn get_text(&self, a: usize, b: usize) -> String {
        (a..b).map(|i| self.text_of(i)).collect()
    }

    /// Whitespace and comments before token `i`, from its first newline (`getExpressionText`).
    pub fn expression_text(&self, a: usize, b: usize) -> String {
        let expr = self.full(a, b).replace('\r', "");
        let prev_end = if a == 0 { 0 } else { self.toks[a - 1].end };
        let ws = &self.sql[prev_end..self.toks[a].start];
        match ws.find('\n') {
            Some(n) => format!("{}{expr}", ws[n..].replace('\r', "")),
            None => expr,
        }
    }

    /// `PgParserUtils.normalizeWhitespaceUnquoted` over tokens `[a, b)`.
    pub fn normalized(&self, a: usize, b: usize) -> String {
        let mut sb = String::new();
        let mut prev_special = true;
        for i in a..b {
            let raw = self.raw(i);
            let special_now = matches!(raw, "." | ")" | ",");
            if !(prev_special || special_now) {
                sb.push(' ');
            }
            let t = &self.toks[i];
            let text = if raw.starts_with('"') || raw.starts_with('\'') {
                raw.to_owned()
            } else if self.is_reserved(i) {
                raw.to_uppercase()
            } else if t.kind == Token::Ident as i32 {
                raw.to_lowercase()
            } else {
                raw.to_owned()
            };
            sb.push_str(&text);
            prev_special = matches!(raw, "." | "(");
        }
        sb
    }
}

/// A cursor over the tokens of one statement.
pub struct Cur<'l, 'a> {
    pub lx: &'l Lex<'a>,
    pub pos: usize,
    pub end: usize,
}

impl<'l, 'a> Cur<'l, 'a> {
    pub fn at_end(&self) -> bool {
        self.pos >= self.end
    }

    pub fn raw(&self) -> &'a str {
        if self.at_end() {
            ""
        } else {
            self.lx.raw(self.pos)
        }
    }

    pub fn raw_at(&self, n: usize) -> &'a str {
        if self.pos + n >= self.end {
            ""
        } else {
            self.lx.raw(self.pos + n)
        }
    }

    /// The current token is the keyword or punctuation `w` (case-insensitive, unquoted).
    pub fn is(&self, w: &str) -> bool {
        self.is_at(0, w)
    }

    pub fn is_at(&self, n: usize, w: &str) -> bool {
        let r = self.raw_at(n);
        !r.starts_with('"') && r.eq_ignore_ascii_case(w)
    }

    pub fn is_seq(&self, ws: &[&str]) -> bool {
        ws.iter().enumerate().all(|(i, w)| self.is_at(i, w))
    }

    pub fn eat(&mut self, w: &str) -> bool {
        if self.is(w) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    pub fn eat_seq(&mut self, ws: &[&str]) -> bool {
        if self.is_seq(ws) {
            self.pos += ws.len();
            true
        } else {
            false
        }
    }

    pub fn expect(&mut self, w: &str) -> Res<()> {
        if self.eat(w) {
            Ok(())
        } else {
            Err(format!("expected {w} at '{}'", self.context()))
        }
    }

    pub fn context(&self) -> String {
        let e = (self.pos + 6).min(self.end);
        self.lx.full(self.pos.min(e), e).to_owned()
    }

    pub fn bump(&mut self) -> usize {
        self.pos += 1;
        self.pos - 1
    }

    /// An identifier's `getText()`.
    pub fn ident(&mut self) -> Res<String> {
        if self.at_end() || !self.lx.is_ident_tok(self.pos) {
            return Err(format!("expected identifier at '{}'", self.context()));
        }
        let t = self.lx.text_of(self.pos);
        self.pos += 1;
        Ok(t)
    }

    /// A dotted name: its parts' `getText()`.
    pub fn qname(&mut self) -> Res<Vec<String>> {
        let mut parts = vec![self.ident()?];
        while self.is(".") {
            self.pos += 1;
            parts.push(self.ident()?);
        }
        Ok(parts)
    }

    /// Skips a balanced `( ... )` starting at the current `(`; returns the inner token range.
    pub fn parens(&mut self) -> Res<(usize, usize)> {
        self.expect("(")?;
        let start = self.pos;
        let mut depth = 1;
        while !self.at_end() {
            match self.raw() {
                "(" | "[" => depth += 1,
                ")" | "]" => {
                    depth -= 1;
                    if depth == 0 {
                        let end = self.pos;
                        self.pos += 1;
                        return Ok((start, end));
                    }
                }
                _ => {}
            }
            self.pos += 1;
        }
        Err("unbalanced parentheses".into())
    }

    /// Splits a parenthesized list into items at depth-0 commas; returns ranges.
    pub fn split_commas(&self, a: usize, b: usize) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut depth = 0;
        let mut s = a;
        for i in a..b {
            match self.lx.raw(i) {
                "(" | "[" => depth += 1,
                ")" | "]" => depth -= 1,
                "," if depth == 0 => {
                    out.push((s, i));
                    s = i + 1;
                }
                _ => {}
            }
        }
        if s < b {
            out.push((s, b));
        }
        out
    }

    /// Consumes tokens until a depth-0 stop: one of `stops` (keywords or punctuation),
    /// or `,` / `)` closing the enclosing list. Takes at least one token.
    pub fn until(&mut self, stops: &[&str]) -> (usize, usize) {
        let start = self.pos;
        let mut depth = 0i32;
        while !self.at_end() {
            let r = self.raw();
            if depth == 0 && self.pos > start {
                if r == "," || r == ")" {
                    break;
                }
                if stops.iter().any(|s| self.is(s)) && !self.prev_blocks_stop() {
                    break;
                }
            }
            match r {
                "(" | "[" => depth += 1,
                ")" | "]" => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                _ => {}
            }
            self.pos += 1;
        }
        (start, self.pos)
    }

    /// `NOT NULL` after `IS` belongs to the expression (`x IS NOT NULL`).
    fn prev_blocks_stop(&self) -> bool {
        let prev = self.lx.raw(self.pos - 1);
        (self.is("NOT") || self.is("NULL"))
            && (prev.eq_ignore_ascii_case("IS") || prev.eq_ignore_ascii_case("NOT"))
    }
}
