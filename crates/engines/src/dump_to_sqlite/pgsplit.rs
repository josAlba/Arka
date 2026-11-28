//! Streaming splitter of a plain `pg_dump`: statements (quotes, `E'…'`, dollar quoting,
//! nested comments), psql meta-commands (`\restrict`, `\connect`: skipped) and the data lines
//! of `COPY … FROM stdin` up to `\.`.

/// A piece of the dump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PgChunk {
    /// A statement without its `;`, trimmed.
    Statement(String),
    /// A data line of the current `COPY` (without its newline).
    CopyLine(Vec<u8>),
    /// `\.`: the end of the current `COPY`.
    CopyEnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Normal,
    Single {
        backslash: bool,
    },
    Double,
    Dollar(Vec<u8>),
    LineComment,
    Block(u32),
    Meta,
    /// After the `;` of a `COPY … FROM stdin`: the rest of that line.
    CopyHead,
    Copy,
}

/// See the module docs. The result does not depend on how the input is cut.
#[derive(Debug)]
pub struct PgSplitter {
    state: State,
    pending: Vec<u8>,
    current: Vec<u8>,
    out: Vec<PgChunk>,
}

impl Default for PgSplitter {
    fn default() -> Self {
        Self::new()
    }
}

/// Bytes of look-ahead kept between pushes (`$tag$` openers, `E'`, `--`).
const LOOKAHEAD: usize = 64;

fn is_copy_from_stdin(statement: &str) -> bool {
    let upper = statement.trim_start().to_ascii_uppercase();
    upper.starts_with("COPY ") && upper.trim_end().ends_with("FROM STDIN")
}

impl PgSplitter {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: State::Normal,
            pending: Vec::new(),
            current: Vec::new(),
            out: Vec::new(),
        }
    }

    pub fn push(&mut self, data: &[u8]) -> Vec<PgChunk> {
        self.pending.extend_from_slice(data);
        self.process(false);
        std::mem::take(&mut self.out)
    }

    pub fn finish(&mut self) -> Vec<PgChunk> {
        self.process(true);
        if self.state == State::Copy && !self.pending.is_empty() {
            let line = std::mem::take(&mut self.pending);
            if line != b"\\." {
                self.out.push(PgChunk::CopyLine(line));
            }
        }
        self.emit();
        std::mem::take(&mut self.out)
    }

    fn at_start(&self) -> bool {
        self.current.iter().all(u8::is_ascii_whitespace)
    }

    fn emit(&mut self) {
        let text = String::from_utf8_lossy(&self.current).trim().to_owned();
        self.current.clear();
        if !text.is_empty() {
            let copy = is_copy_from_stdin(&text);
            self.out.push(PgChunk::Statement(text));
            if copy {
                self.state = State::CopyHead;
            }
        }
    }

    /// A `$tag$` opener at `i`: its length.
    fn dollar_tag(data: &[u8], i: usize) -> Option<usize> {
        let mut j = i + 1;
        while j < data.len() && (data[j].is_ascii_alphanumeric() || data[j] == b'_') {
            j += 1;
        }
        // `$1` is a parameter, not a tag.
        if data.get(j) == Some(&b'$') && !data.get(i + 1).is_some_and(u8::is_ascii_digit) {
            Some(j + 1 - i)
        } else {
            None
        }
    }

    #[allow(clippy::too_many_lines)]
    fn process(&mut self, last: bool) {
        let data = std::mem::take(&mut self.pending);
        let mut i = 0;
        let limit = |i: usize| last || i + LOOKAHEAD <= data.len();
        while i < data.len() {
            match &self.state {
                State::Copy | State::CopyHead => {
                    let Some(nl) = data[i..].iter().position(|b| *b == b'\n') else {
                        break;
                    };
                    let line = &data[i..i + nl];
                    let line = line.strip_suffix(b"\r").unwrap_or(line);
                    if self.state == State::CopyHead {
                        self.state = State::Copy;
                    } else if line == b"\\." {
                        self.out.push(PgChunk::CopyEnd);
                        self.state = State::Normal;
                    } else {
                        self.out.push(PgChunk::CopyLine(line.to_vec()));
                    }
                    i += nl + 1;
                    continue;
                }
                _ if !limit(i) => break,
                State::Normal => {
                    let b = data[i];
                    match b {
                        b';' => {
                            self.emit();
                            i += 1;
                            continue;
                        }
                        b'\\' if self.at_start() => {
                            self.state = State::Meta;
                            i += 1;
                            continue;
                        }
                        b'\'' => {
                            let backslash = self
                                .current
                                .last()
                                .is_some_and(|p| matches!(p, b'E' | b'e'))
                                && self
                                    .current
                                    .get(self.current.len().wrapping_sub(2))
                                    .is_none_or(|p| !p.is_ascii_alphanumeric() && *p != b'_');
                            self.state = State::Single { backslash };
                        }
                        b'"' => self.state = State::Double,
                        b'-' if data.get(i + 1) == Some(&b'-') => {
                            self.state = State::LineComment;
                            i += 2;
                            continue;
                        }
                        b'/' if data.get(i + 1) == Some(&b'*') => {
                            self.state = State::Block(1);
                            i += 2;
                            continue;
                        }
                        b'$' => {
                            if let Some(len) = Self::dollar_tag(&data, i) {
                                let tag = data[i..i + len].to_vec();
                                self.current.extend_from_slice(&tag);
                                self.state = State::Dollar(tag);
                                i += len;
                                continue;
                            }
                        }
                        _ => {}
                    }
                    self.current.push(b);
                    i += 1;
                }
                State::Single { backslash } => {
                    let b = data[i];
                    self.current.push(b);
                    i += 1;
                    if *backslash && b == b'\\' {
                        if let Some(&n) = data.get(i) {
                            self.current.push(n);
                            i += 1;
                        }
                    } else if b == b'\'' {
                        if data.get(i) == Some(&b'\'') {
                            self.current.push(b'\'');
                            i += 1;
                        } else {
                            self.state = State::Normal;
                        }
                    }
                }
                State::Double => {
                    let b = data[i];
                    self.current.push(b);
                    i += 1;
                    if b == b'"' {
                        self.state = State::Normal;
                    }
                }
                State::Dollar(tag) => {
                    if data[i..].starts_with(tag) {
                        let len = tag.len();
                        self.current.extend_from_slice(&data[i..i + len]);
                        i += len;
                        self.state = State::Normal;
                    } else {
                        self.current.push(data[i]);
                        i += 1;
                    }
                }
                State::LineComment | State::Meta => {
                    if data[i] == b'\n' {
                        if !self.at_start() {
                            self.current.push(b'\n');
                        }
                        self.state = State::Normal;
                    }
                    i += 1;
                }
                State::Block(depth) => {
                    let depth = *depth;
                    if data[i..].starts_with(b"*/") {
                        self.state = if depth <= 1 {
                            State::Normal
                        } else {
                            State::Block(depth - 1)
                        };
                        if self.state == State::Normal {
                            self.current.push(b' ');
                        }
                        i += 2;
                    } else if data[i..].starts_with(b"/*") {
                        self.state = State::Block(depth + 1);
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
        }
        self.pending = data[i..].to_vec();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = "--\n-- PostgreSQL database dump\n--\n\\restrict abc123\n\nSET statement_timeout = 0;\nSELECT pg_catalog.set_config('search_path', '', false);\n\nCREATE FUNCTION public.f() RETURNS trigger\n    LANGUAGE plpgsql\n    AS $_$ BEGIN RAISE NOTICE 'a;b'; RETURN NEW; END $_$;\n\nCREATE TABLE public.t (\n    id integer, -- comment ; inside\n    \"we;ird\" text DEFAULT 'x;''y' /* block ; /* nested */ */\n);\n\nCOPY public.t (id, \"we;ird\") FROM stdin;\n1\ta;b\n2\t\\N\n\\.\n\nINSERT INTO public.t VALUES (3, E'it\\'s;');\n\\unrestrict abc123\n";

    fn split(chunks: &[&[u8]]) -> Vec<PgChunk> {
        let mut s = PgSplitter::new();
        let mut out = Vec::new();
        for c in chunks {
            out.extend(s.push(c));
        }
        out.extend(s.finish());
        out
    }

    #[test]
    fn statements_copy_and_meta_commands() {
        let out = split(&[DUMP.as_bytes()]);
        let statements: Vec<_> = out
            .iter()
            .filter_map(|c| match c {
                PgChunk::Statement(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(statements.len(), 6, "{statements:#?}");
        assert!(statements[2].contains("RAISE NOTICE 'a;b'"));
        assert!(statements[3].starts_with("CREATE TABLE public.t"));
        assert!(statements[3].contains("'x;''y'"));
        assert_eq!(statements[4], "COPY public.t (id, \"we;ird\") FROM stdin");
        assert_eq!(statements[5], "INSERT INTO public.t VALUES (3, E'it\\'s;')");
        let lines: Vec<_> = out
            .iter()
            .filter_map(|c| match c {
                PgChunk::CopyLine(l) => Some(l.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(lines, vec![b"1\ta;b".to_vec(), b"2\t\\N".to_vec()]);
        assert_eq!(out.iter().filter(|c| **c == PgChunk::CopyEnd).count(), 1);
    }

    #[test]
    fn the_cut_of_the_input_does_not_matter() {
        let whole = split(&[DUMP.as_bytes()]);
        for size in [1, 2, 3, 7, 13, 64, 100] {
            let chunks: Vec<&[u8]> = DUMP.as_bytes().chunks(size).collect();
            assert_eq!(split(&chunks), whole, "chunks of {size}");
        }
    }
}
