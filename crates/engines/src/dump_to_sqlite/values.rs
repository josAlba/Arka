//! The values of a dump: multi-row `INSERT`s (MySQL escapes, `0x…`, `X'…'`, `b'…'`, charset
//! introducers; PostgreSQL standard strings and `E'…'`) and the fields of a PostgreSQL
//! `COPY … FROM stdin` in text format.

use std::borrow::Cow;

/// A literal of an `INSERT`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Literal<'a> {
    Null,
    /// A number as written (`-12.5e3`).
    Number(&'a str),
    /// A quoted string, unescaped (raw bytes: UTF-8 or binary).
    Str(Cow<'a, [u8]>),
    /// `0x…` / `X'…'`.
    Hex(Vec<u8>),
    /// `b'0101'` / `0b0101`: the bits, big-endian.
    Bits(Vec<u8>),
    Bool(bool),
}

/// How strings are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quoting {
    /// MySQL without `NO_BACKSLASH_ESCAPES`: `\'`, `\n`… and `"…"` strings.
    MySql,
    /// SQL standard (PostgreSQL): `''` doubles a quote; `E'…'` has backslash escapes.
    Standard,
}

/// The head of an `INSERT`: the table (`schema`, name) and its column list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertHead {
    pub schema: Option<String>,
    pub table: String,
    pub columns: Option<Vec<String>>,
    /// Offset of the first `(` of the values.
    pub values_at: usize,
}

struct Cursor<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Cursor<'a> {
    fn skip_ws(&mut self) {
        loop {
            while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
            // Comments inside a statement (`/* … */`, also executable ones: their content is
            // only an option such as `IGNORE`).
            if self.s[self.i..].starts_with(b"/*") {
                match find(&self.s[self.i + 2..], b"*/") {
                    Some(end) => self.i += 2 + end + 2,
                    None => self.i = self.s.len(),
                }
                continue;
            }
            break;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn word(&mut self) -> &'a [u8] {
        self.skip_ws();
        let start = self.i;
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_alphanumeric() || matches!(self.s[self.i], b'_' | b'$'))
        {
            self.i += 1;
        }
        &self.s[start..self.i]
    }

    /// An identifier, quoted (`` ` ``, `"`) or bare.
    fn ident(&mut self) -> Option<String> {
        self.skip_ws();
        let q = self.peek()?;
        if q == b'`' || q == b'"' {
            self.i += 1;
            let mut out = Vec::new();
            while self.i < self.s.len() {
                let b = self.s[self.i];
                self.i += 1;
                if b == q {
                    if self.peek() == Some(q) {
                        out.push(q);
                        self.i += 1;
                        continue;
                    }
                    return Some(String::from_utf8_lossy(&out).into_owned());
                }
                out.push(b);
            }
            None
        } else {
            let w = self.word();
            (!w.is_empty()).then(|| String::from_utf8_lossy(w).into_owned())
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Parses `INSERT [IGNORE] INTO name [(cols)] VALUES` (and `REPLACE INTO`). `None` if the
/// statement is not an insert of values.
#[must_use]
pub fn insert_head(stmt: &[u8]) -> Option<InsertHead> {
    let mut c = Cursor { s: stmt, i: 0 };
    let first = c.word().to_ascii_uppercase();
    if first != b"INSERT" && first != b"REPLACE" {
        return None;
    }
    loop {
        let w = c.word().to_ascii_uppercase();
        match w.as_slice() {
            b"INTO" => break,
            b"IGNORE" | b"LOW_PRIORITY" | b"DELAYED" | b"HIGH_PRIORITY" => {}
            _ => return None,
        }
    }
    let mut parts = vec![c.ident()?];
    loop {
        c.skip_ws();
        if c.peek() == Some(b'.') {
            c.i += 1;
            parts.push(c.ident()?);
        } else {
            break;
        }
    }
    c.skip_ws();
    let mut columns = None;
    if c.peek() == Some(b'(') {
        c.i += 1;
        let mut cols = Vec::new();
        loop {
            cols.push(c.ident()?);
            c.skip_ws();
            match c.peek()? {
                b',' => c.i += 1,
                b')' => {
                    c.i += 1;
                    break;
                }
                _ => return None,
            }
        }
        columns = Some(cols);
    }
    // `VALUES`, possibly after `OVERRIDING SYSTEM VALUE` (PostgreSQL).
    loop {
        let w = c.word().to_ascii_uppercase();
        match w.as_slice() {
            b"VALUES" | b"VALUE" => break,
            b"OVERRIDING" => {
                // OVERRIDING { SYSTEM | USER } VALUE
                c.word();
                c.word();
            }
            _ => return None,
        }
    }
    c.skip_ws();
    let table = parts.pop()?;
    Some(InsertHead {
        schema: parts.pop(),
        table,
        columns,
        values_at: c.i,
    })
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// `0123ab` → bytes (an odd count gets a leading 0).
#[must_use]
pub fn decode_hex(digits: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(digits.len().div_ceil(2));
    let mut iter = digits.iter();
    if digits.len() % 2 == 1 {
        out.push(hex_digit(*iter.next()?)?);
    }
    while let (Some(a), Some(b)) = (iter.next(), iter.next()) {
        out.push((hex_digit(*a)? << 4) | hex_digit(*b)?);
    }
    Some(out)
}

/// `0101…` → big-endian bytes.
fn decode_bits(bits: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![0u8; bits.len().div_ceil(8)];
    let pad = out.len() * 8 - bits.len();
    for (i, b) in bits.iter().enumerate() {
        let bit = match b {
            b'0' => 0,
            b'1' => 1,
            _ => return None,
        };
        let pos = pad + i;
        out[pos / 8] |= bit << (7 - pos % 8);
    }
    Some(out)
}

/// Reads a quoted string starting at the quote `q`. MySQL escapes when `backslash`.
fn quoted<'a>(
    s: &'a [u8],
    start: usize,
    q: u8,
    backslash: bool,
) -> Result<(Cow<'a, [u8]>, usize), String> {
    let mut i = start + 1;
    let begin = i;
    // Fast path: no escapes.
    while i < s.len() {
        let b = s[i];
        if b == q {
            if s.get(i + 1) == Some(&q) {
                break;
            }
            return Ok((Cow::Borrowed(&s[begin..i]), i + 1));
        }
        if backslash && b == b'\\' {
            break;
        }
        i += 1;
    }
    let mut out = s[begin..i].to_vec();
    while i < s.len() {
        let b = s[i];
        if b == q {
            if s.get(i + 1) == Some(&q) {
                out.push(q);
                i += 2;
                continue;
            }
            return Ok((Cow::Owned(out), i + 1));
        }
        if backslash && b == b'\\' {
            let Some(&e) = s.get(i + 1) else { break };
            match e {
                b'0' => out.push(0),
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'b' => out.push(0x08),
                b'Z' => out.push(0x1a),
                // `\%` and `\_` keep their backslash (LIKE escapes).
                b'%' | b'_' => {
                    out.push(b'\\');
                    out.push(e);
                }
                other => out.push(other),
            }
            i += 2;
            continue;
        }
        out.push(b);
        i += 1;
    }
    Err("unterminated string".into())
}

/// PostgreSQL `E'…'` escapes: `\n`, `\t`, `\\`, octal `\NNN`, `\xHH`, `\uXXXX`.
fn pg_escape_string(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let b = raw[i];
        if b != b'\\' || i + 1 >= raw.len() {
            out.push(b);
            i += 1;
            continue;
        }
        let e = raw[i + 1];
        i += 2;
        match e {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(0x08),
            b'f' => out.push(0x0c),
            b'0'..=b'7' => {
                let mut v = u32::from(e - b'0');
                let mut n = 1;
                while n < 3 && i < raw.len() && (b'0'..=b'7').contains(&raw[i]) {
                    v = v * 8 + u32::from(raw[i] - b'0');
                    i += 1;
                    n += 1;
                }
                out.push((v & 0xff) as u8);
            }
            b'x' => {
                let mut v = 0u8;
                let mut n = 0;
                while n < 2 && i < raw.len() {
                    let Some(d) = hex_digit(raw[i]) else { break };
                    v = (v << 4) | d;
                    i += 1;
                    n += 1;
                }
                out.push(v);
            }
            b'u' | b'U' => {
                let len = if e == b'u' { 4 } else { 8 };
                let digits = raw.get(i..i + len).unwrap_or(&[]);
                let code = std::str::from_utf8(digits)
                    .ok()
                    .and_then(|d| u32::from_str_radix(d, 16).ok())
                    .and_then(char::from_u32);
                if let Some(c) = code {
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                    i += len;
                } else {
                    out.push(e);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Parses the rows of an `INSERT` (`(…),(…)`), calling `row` with each one. `row` returns
/// `false` to stop (a sample is full).
pub fn rows<'a, F>(stmt: &'a [u8], at: usize, quoting: Quoting, mut row: F) -> Result<u64, String>
where
    F: FnMut(&[Literal<'a>]) -> Result<bool, String>,
{
    let s = stmt;
    let mut i = at;
    let mut count = 0u64;
    let mut values: Vec<Literal<'a>> = Vec::new();
    let ws = |i: &mut usize| {
        while *i < s.len() && s[*i].is_ascii_whitespace() {
            *i += 1;
        }
    };
    loop {
        ws(&mut i);
        match s.get(i) {
            None => return Ok(count),
            Some(b'(') => i += 1,
            Some(b';') => return Ok(count),
            Some(b) if quoting == Quoting::Standard && b.is_ascii_alphabetic() => {
                // `ON CONFLICT …` and friends end the rows.
                return Ok(count);
            }
            Some(&b) => return Err(format!("unexpected `{}` between rows", char::from(b))),
        }
        values.clear();
        loop {
            ws(&mut i);
            let (lit, next) = literal(s, i, quoting)?;
            values.push(lit);
            i = next;
            ws(&mut i);
            match s.get(i) {
                Some(b',') => i += 1,
                Some(b')') => {
                    i += 1;
                    break;
                }
                _ => return Err("unterminated row".into()),
            }
        }
        count += 1;
        if !row(&values)? {
            return Ok(count);
        }
        ws(&mut i);
        match s.get(i) {
            Some(b',') => i += 1,
            _ => return Ok(count),
        }
    }
}

fn literal(s: &[u8], i: usize, quoting: Quoting) -> Result<(Literal<'_>, usize), String> {
    let Some(&b) = s.get(i) else {
        return Err("missing value".into());
    };
    let mysql = quoting == Quoting::MySql;
    match b {
        b'\'' => {
            let (v, next) = quoted(s, i, b'\'', mysql)?;
            Ok((Literal::Str(v), next))
        }
        b'"' if mysql => {
            let (v, next) = quoted(s, i, b'"', true)?;
            Ok((Literal::Str(v), next))
        }
        b'0' if matches!(s.get(i + 1), Some(b'x' | b'X')) => {
            let start = i + 2;
            let mut end = start;
            while end < s.len() && s[end].is_ascii_hexdigit() {
                end += 1;
            }
            let bytes = decode_hex(&s[start..end]).ok_or("bad hex literal")?;
            Ok((Literal::Hex(bytes), end))
        }
        b'0' if matches!(s.get(i + 1), Some(b'b')) && matches!(s.get(i + 2), Some(b'0' | b'1')) => {
            let start = i + 2;
            let mut end = start;
            while end < s.len() && matches!(s[end], b'0' | b'1') {
                end += 1;
            }
            Ok((
                Literal::Bits(decode_bits(&s[start..end]).ok_or("bad bits")?),
                end,
            ))
        }
        b'-' | b'+' | b'.' | b'0'..=b'9' => {
            let mut end = i + 1;
            while end < s.len()
                && (s[end].is_ascii_digit()
                    || matches!(s[end], b'.' | b'e' | b'E')
                    || (matches!(s[end], b'-' | b'+') && matches!(s[end - 1], b'e' | b'E')))
            {
                end += 1;
            }
            let text = std::str::from_utf8(&s[i..end]).map_err(|e| e.to_string())?;
            Ok((Literal::Number(text), end))
        }
        _ => {
            // A word: NULL, TRUE/FALSE, X'…', B'…', E'…', `_charset'…'`.
            let mut end = i;
            while end < s.len() && (s[end].is_ascii_alphanumeric() || s[end] == b'_') {
                end += 1;
            }
            let word = &s[i..end];
            let upper = word.to_ascii_uppercase();
            if s.get(end) == Some(&b'\'') {
                match upper.as_slice() {
                    b"X" => {
                        let (v, next) = quoted(s, end, b'\'', false)?;
                        let bytes = decode_hex(&v).ok_or("bad hex literal")?;
                        return Ok((Literal::Hex(bytes), next));
                    }
                    b"B" => {
                        let (v, next) = quoted(s, end, b'\'', false)?;
                        return Ok((Literal::Bits(decode_bits(&v).ok_or("bad bits")?), next));
                    }
                    b"E" if !mysql => {
                        let (v, next) = quoted_e(s, end)?;
                        return Ok((Literal::Str(Cow::Owned(pg_escape_string(&v))), next));
                    }
                    _ if word.starts_with(b"_") => {
                        let (v, next) = quoted(s, end, b'\'', mysql)?;
                        return Ok((Literal::Str(v), next));
                    }
                    _ => {}
                }
            }
            // `_binary 'x'` (with a space) and `_binary 0x…`.
            if word.starts_with(b"_") && word.len() > 1 {
                let mut j = end;
                while j < s.len() && s[j].is_ascii_whitespace() {
                    j += 1;
                }
                return literal(s, j, quoting);
            }
            match upper.as_slice() {
                b"NULL" => Ok((Literal::Null, end)),
                b"TRUE" => Ok((Literal::Bool(true), end)),
                b"FALSE" => Ok((Literal::Bool(false), end)),
                _ => Err(format!(
                    "unsupported value `{}`",
                    String::from_utf8_lossy(&s[i..end.min(i + 40).max(i + 1).min(s.len())])
                )),
            }
        }
    }
}

/// `E'…'`: the raw body with its backslashes (escapes are resolved afterwards) and `''`.
fn quoted_e(s: &[u8], start: usize) -> Result<(Vec<u8>, usize), String> {
    let mut i = start + 1;
    let mut out = Vec::new();
    while i < s.len() {
        let b = s[i];
        if b == b'\\' && i + 1 < s.len() {
            out.push(b);
            out.push(s[i + 1]);
            i += 2;
            continue;
        }
        if b == b'\'' {
            if s.get(i + 1) == Some(&b'\'') {
                out.push(b'\'');
                i += 2;
                continue;
            }
            return Ok((out, i + 1));
        }
        out.push(b);
        i += 1;
    }
    Err("unterminated string".into())
}

// --- COPY ------------------------------------------------------------------------------------

/// The fields of a line of `COPY … FROM stdin` (text format): tab-separated, `\N` = NULL,
/// backslash escapes (`\\`, `\t`, `\n`, `\r`, `\b`, `\f`, `\v`, octal and `\xHH`).
pub fn copy_fields(line: &[u8], out: &mut Vec<Option<Vec<u8>>>) {
    out.clear();
    for raw in line.split(|b| *b == b'\t') {
        if raw == b"\\N" {
            out.push(None);
            continue;
        }
        if !raw.contains(&b'\\') {
            out.push(Some(raw.to_vec()));
            continue;
        }
        let mut v = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            let b = raw[i];
            if b != b'\\' || i + 1 >= raw.len() {
                v.push(b);
                i += 1;
                continue;
            }
            let e = raw[i + 1];
            i += 2;
            match e {
                b'b' => v.push(0x08),
                b'f' => v.push(0x0c),
                b'n' => v.push(b'\n'),
                b'r' => v.push(b'\r'),
                b't' => v.push(b'\t'),
                b'v' => v.push(0x0b),
                b'0'..=b'7' => {
                    let mut n = u32::from(e - b'0');
                    let mut k = 1;
                    while k < 3 && i < raw.len() && (b'0'..=b'7').contains(&raw[i]) {
                        n = n * 8 + u32::from(raw[i] - b'0');
                        i += 1;
                        k += 1;
                    }
                    v.push((n & 0xff) as u8);
                }
                b'x' if i < raw.len() && hex_digit(raw[i]).is_some() => {
                    let mut n = 0u8;
                    let mut k = 0;
                    while k < 2 && i < raw.len() {
                        let Some(d) = hex_digit(raw[i]) else { break };
                        n = (n << 4) | d;
                        i += 1;
                        k += 1;
                    }
                    v.push(n);
                }
                other => v.push(other),
            }
        }
        out.push(Some(v));
    }
}

/// A `bytea` value as text: `\x0a0b…` (hex format) or the escape format (`\000`, `\\`).
#[must_use]
pub fn decode_bytea(text: &[u8]) -> Vec<u8> {
    if let Some(hex) = text.strip_prefix(b"\\x")
        && let Some(bytes) = decode_hex(hex)
    {
        return bytes;
    }
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'\\' {
            if text.get(i + 1) == Some(&b'\\') {
                out.push(b'\\');
                i += 2;
                continue;
            }
            if let Some(oct) = text.get(i + 1..i + 4)
                && oct.iter().all(|d| (b'0'..=b'7').contains(d))
            {
                let n = oct
                    .iter()
                    .fold(0u32, |acc, d| acc * 8 + u32::from(d - b'0'));
                out.push((n & 0xff) as u8);
                i += 4;
                continue;
            }
        }
        out.push(text[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_rows(sql: &str, quoting: Quoting) -> (InsertHead, Vec<Vec<Literal<'static>>>) {
        let leaked: &'static [u8] = Box::leak(sql.as_bytes().to_vec().into_boxed_slice());
        let head = insert_head(leaked).unwrap();
        let mut out = Vec::new();
        rows(leaked, head.values_at, quoting, |r| {
            out.push(r.to_vec());
            Ok(true)
        })
        .unwrap();
        (head, out)
    }

    #[test]
    fn mysql_multi_row_inserts() {
        let (head, rows) = all_rows(
            r#"INSERT INTO `odd``name` (`id`,`b`,`c`,`d`) VALUES (1,'a\'b\\c\0\n\Z\%',0x00FF,NULL),(-2.5e3,'',b'101',_binary 'x'),(18446744073709551615,'🚀 \"q\"',X'0a',TRUE)"#,
            Quoting::MySql,
        );
        assert_eq!(head.table, "odd`name");
        assert_eq!(head.columns.as_deref().unwrap().len(), 4);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0][0], Literal::Number("1"));
        assert_eq!(
            rows[0][1],
            Literal::Str(Cow::Owned(b"a'b\\c\0\n\x1a\\%".to_vec()))
        );
        assert_eq!(rows[0][2], Literal::Hex(vec![0, 255]));
        assert_eq!(rows[0][3], Literal::Null);
        assert_eq!(rows[1][0], Literal::Number("-2.5e3"));
        assert_eq!(rows[1][1], Literal::Str(Cow::Borrowed(b"")));
        assert_eq!(rows[1][2], Literal::Bits(vec![5]));
        assert_eq!(rows[1][3], Literal::Str(Cow::Borrowed(b"x")));
        assert_eq!(rows[2][0], Literal::Number("18446744073709551615"));
        assert_eq!(
            rows[2][1],
            Literal::Str(Cow::Owned("🚀 \"q\"".as_bytes().to_vec()))
        );
        assert_eq!(rows[2][2], Literal::Hex(vec![10]));
        assert_eq!(rows[2][3], Literal::Bool(true));
    }

    #[test]
    fn inserts_without_columns_and_qualified() {
        let (head, rows) = all_rows("INSERT IGNORE INTO db.t VALUES (1),(2);", Quoting::MySql);
        assert_eq!(head.schema.as_deref(), Some("db"));
        assert_eq!(head.table, "t");
        assert!(head.columns.is_none());
        assert_eq!(rows.len(), 2);
        assert!(insert_head(b"SELECT 1").is_none());
        assert!(insert_head(b"INSERT INTO t SELECT * FROM u").is_none());
    }

    #[test]
    fn standard_strings() {
        let (head, rows) = all_rows(
            r"INSERT INTO public.t (a, b) OVERRIDING SYSTEM VALUE VALUES ('it''s \n', E'tab\there\\ \x41\101é') ON CONFLICT DO NOTHING;",
            Quoting::Standard,
        );
        assert_eq!(head.schema.as_deref(), Some("public"));
        assert_eq!(rows[0][0], Literal::Str(Cow::Owned(b"it's \\n".to_vec())));
        assert_eq!(
            rows[0][1],
            Literal::Str(Cow::Owned("tab\there\\ AAé".as_bytes().to_vec()))
        );
    }

    #[test]
    fn a_sample_stops_early() {
        let sql = b"INSERT INTO t VALUES (1),(2),(3)";
        let head = insert_head(sql).unwrap();
        let mut seen = 0;
        let n = rows(sql, head.values_at, Quoting::MySql, |_| {
            seen += 1;
            Ok(seen < 2)
        })
        .unwrap();
        assert_eq!((n, seen), (2, 2));
    }

    #[test]
    fn copy_lines() {
        let mut out = Vec::new();
        copy_fields(
            b"1\t\\N\ta\\tb\\nc\\\\d\t{1,2,\"x y\"}\t\\\\x00ff\t\\101\\x42",
            &mut out,
        );
        assert_eq!(out[0].as_deref(), Some(&b"1"[..]));
        assert_eq!(out[1], None);
        assert_eq!(out[2].as_deref(), Some(&b"a\tb\nc\\d"[..]));
        assert_eq!(out[3].as_deref(), Some(&b"{1,2,\"x y\"}"[..]));
        assert_eq!(out[4].as_deref(), Some(&b"\\x00ff"[..]));
        assert_eq!(out[5].as_deref(), Some(&b"AB"[..]));
        assert_eq!(decode_bytea(b"\\x00ff10"), vec![0, 255, 16]);
        assert_eq!(decode_bytea(b"a\\000\\\\b"), b"a\0\\b".to_vec());
        // An empty field is an empty string, not NULL.
        copy_fields(b"\t", &mut out);
        assert_eq!(out, vec![Some(vec![]), Some(vec![])]);
    }
}
