//! Streaming splitter of a `.sql` script into statements, like the `mysql` client does.
//!
//! - Quotes (`'…'`, `"…"`, `` `…` ``) with backslash escapes and doubled quotes: a delimiter
//!   inside them does not end the statement.
//! - Comments: `-- ` (dash dash + whitespace) and `#` to the end of the line, and `/* … */`.
//!   Executable comments (`/*! … */`, `/*!40101 … */`, MariaDB's `/*M! … */`) are SQL: they
//!   are kept and make the statement non-empty, but a delimiter inside them does not split.
//! - `DELIMITER <token>` at the start of a statement is a client command: it changes the
//!   delimiter (`;;` around routines and triggers) and is not sent to the server.
//! - A line comment between statements is reported as [`Chunk::Comment`]: the restorer uses
//!   the section markers of the dump (`-- Table structure for table …`) to filter tables.
//!
//! The result does not depend on how the input is cut into chunks (checked by a property
//! test): the splitter keeps two bytes of look-ahead between calls to [`SqlSplitter::push`].

/// A piece of the script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chunk {
    /// A statement without its delimiter, trimmed. Never empty.
    Statement(Vec<u8>),
    /// A line comment between statements, without `--`/`#` and trimmed.
    Comment(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Normal,
    Single {
        escaped: bool,
    },
    Double {
        escaped: bool,
    },
    Backtick,
    /// `-- …` or `# …` inside a statement (kept) or between statements (reported).
    LineComment,
    /// `/* … */` (not executable).
    BlockComment,
    /// Consuming the rest of a `DELIMITER` line.
    DelimiterCommand,
}

/// Splits a script fed in chunks. See the module docs.
#[derive(Debug)]
pub struct SqlSplitter {
    delimiter: Vec<u8>,
    state: State,
    /// Bytes not processed yet (look-ahead).
    pending: Vec<u8>,
    /// The statement being built.
    current: Vec<u8>,
    /// Index in `current` of the first significant byte.
    content_start: Option<usize>,
    /// Consecutive bytes pushed in `Normal` state at the end of `current`.
    normal_run: usize,
    /// Depth of executable comments (`/*! … */`).
    exec_depth: u32,
    /// A line comment between statements (reported when it ends).
    comment: Option<Vec<u8>>,
    /// Rest of a `DELIMITER` line.
    command: Vec<u8>,
    out: Vec<Chunk>,
}

impl Default for SqlSplitter {
    fn default() -> Self {
        Self::new()
    }
}

impl SqlSplitter {
    #[must_use]
    pub fn new() -> Self {
        Self {
            delimiter: b";".to_vec(),
            state: State::Normal,
            pending: Vec::new(),
            current: Vec::new(),
            content_start: None,
            normal_run: 0,
            exec_depth: 0,
            comment: None,
            command: Vec::new(),
            out: Vec::new(),
        }
    }

    /// The current delimiter (`;` or whatever the last `DELIMITER` set).
    #[must_use]
    pub fn delimiter(&self) -> &[u8] {
        &self.delimiter
    }

    /// Feeds more of the script; returns the pieces completed so far.
    pub fn push(&mut self, data: &[u8]) -> Vec<Chunk> {
        self.pending.extend_from_slice(data);
        self.process(false);
        std::mem::take(&mut self.out)
    }

    /// End of the script: the last statement (without a trailing delimiter) and a final line
    /// comment.
    pub fn finish(&mut self) -> Vec<Chunk> {
        self.process(true);
        match self.state {
            State::LineComment if self.comment.is_some() => self.end_comment(),
            State::DelimiterCommand => self.end_command(),
            _ => {}
        }
        self.emit_statement(self.current.len());
        std::mem::take(&mut self.out)
    }

    fn process(&mut self, last: bool) {
        let data = std::mem::take(&mut self.pending);
        let mut i = 0;
        // Two bytes of look-ahead (`--␠`, `/*!`) unless this is the end of the input.
        let limit = if last {
            data.len()
        } else {
            data.len().saturating_sub(2)
        };
        while i < limit {
            let b = data[i];
            let next = data.get(i + 1).copied();
            let after = data.get(i + 2).copied();
            i += self.step(b, next, after);
        }
        self.pending = data[i.min(data.len())..].to_vec();
    }

    /// Processes the byte `b`; returns how many bytes were consumed.
    fn step(&mut self, b: u8, next: Option<u8>, after: Option<u8>) -> usize {
        match self.state {
            State::Normal => self.normal(b, next, after),
            State::Single { escaped } => {
                self.keep(b);
                self.state = match (escaped, b) {
                    (true, _) => State::Single { escaped: false },
                    (false, b'\\') => State::Single { escaped: true },
                    (false, b'\'') => State::Normal,
                    _ => State::Single { escaped: false },
                };
                1
            }
            State::Double { escaped } => {
                self.keep(b);
                self.state = match (escaped, b) {
                    (true, _) => State::Double { escaped: false },
                    (false, b'\\') => State::Double { escaped: true },
                    (false, b'"') => State::Normal,
                    _ => State::Double { escaped: false },
                };
                1
            }
            State::Backtick => {
                self.keep(b);
                if b == b'`' {
                    self.state = State::Normal;
                }
                1
            }
            State::LineComment => {
                if b == b'\n' {
                    if self.comment.is_some() {
                        self.end_comment();
                    } else {
                        self.keep(b);
                    }
                    self.state = State::Normal;
                } else if let Some(comment) = &mut self.comment {
                    comment.push(b);
                } else {
                    self.keep(b);
                }
                1
            }
            State::BlockComment => {
                if b == b'*' && next == Some(b'/') {
                    self.keep(b'*');
                    self.keep(b'/');
                    self.state = State::Normal;
                    2
                } else {
                    self.keep(b);
                    1
                }
            }
            State::DelimiterCommand => {
                if b == b'\n' {
                    self.end_command();
                    self.state = State::Normal;
                } else {
                    self.command.push(b);
                }
                1
            }
        }
    }

    fn normal(&mut self, b: u8, next: Option<u8>, after: Option<u8>) -> usize {
        let empty = self.content_start.is_none();
        match b {
            b'\'' => {
                self.mark_content();
                self.keep(b);
                self.state = State::Single { escaped: false };
                1
            }
            b'"' => {
                self.mark_content();
                self.keep(b);
                self.state = State::Double { escaped: false };
                1
            }
            b'`' => {
                self.mark_content();
                self.keep(b);
                self.state = State::Backtick;
                1
            }
            b'#' => self.start_line_comment(empty, b"#"),
            b'-' if next == Some(b'-')
                && after.is_none_or(|c| c.is_ascii_whitespace() || c.is_ascii_control()) =>
            {
                self.start_line_comment(empty, b"--")
            }
            b'/' if next == Some(b'*') => {
                if matches!(after, Some(b'!' | b'M')) {
                    // Executable comment: SQL for the server.
                    self.mark_content();
                    self.keep(b'/');
                    self.keep(b'*');
                    self.normal_run = 0;
                    self.exec_depth += 1;
                } else {
                    self.keep(b'/');
                    self.keep(b'*');
                    self.state = State::BlockComment;
                }
                2
            }
            b'*' if next == Some(b'/') && self.exec_depth > 0 => {
                self.keep(b'*');
                self.keep(b'/');
                self.normal_run = 0;
                self.exec_depth -= 1;
                2
            }
            _ => {
                if empty && b.is_ascii_whitespace() {
                    // Leading whitespace is not part of the statement.
                    return 1;
                }
                if !b.is_ascii_whitespace() {
                    self.mark_content();
                }
                self.current.push(b);
                self.normal_run += 1;
                if self.is_delimiter_command() {
                    self.state = State::DelimiterCommand;
                    self.command.clear();
                } else if self.exec_depth == 0
                    && self.normal_run >= self.delimiter.len()
                    && self.current.ends_with(&self.delimiter)
                {
                    let end = self.current.len() - self.delimiter.len();
                    self.emit_statement(end);
                }
                1
            }
        }
    }

    fn start_line_comment(&mut self, empty: bool, marker: &[u8]) -> usize {
        if empty {
            self.comment = Some(Vec::new());
        } else {
            for b in marker {
                self.keep(*b);
            }
        }
        self.state = State::LineComment;
        marker.len()
    }

    /// `DELIMITER` followed by whitespace as the first word of a statement.
    fn is_delimiter_command(&self) -> bool {
        let Some(start) = self.content_start else {
            return false;
        };
        let word = &self.current[start..];
        word.len() == 10
            && word[..9].eq_ignore_ascii_case(b"DELIMITER")
            && word[9].is_ascii_whitespace()
    }

    fn end_command(&mut self) {
        let token = String::from_utf8_lossy(&self.command).trim().to_owned();
        if !token.is_empty() {
            self.delimiter = token.into_bytes();
        }
        self.command.clear();
        self.reset();
    }

    fn end_comment(&mut self) {
        if let Some(raw) = self.comment.take() {
            let text = String::from_utf8_lossy(&raw).trim().to_owned();
            self.out.push(Chunk::Comment(text));
        }
    }

    fn mark_content(&mut self) {
        if self.content_start.is_none() {
            self.content_start = Some(self.current.len());
        }
    }

    fn keep(&mut self, b: u8) {
        self.current.push(b);
        self.normal_run = 0;
    }

    /// Emits `current[..end]` (if it has content) and starts a new statement.
    fn emit_statement(&mut self, end: usize) {
        if self.content_start.is_some_and(|start| start < end) {
            let text = trim(&self.current[..end]);
            if !text.is_empty() {
                self.out.push(Chunk::Statement(text.to_vec()));
            }
        }
        self.reset();
    }

    fn reset(&mut self) {
        self.current.clear();
        self.content_start = None;
        self.normal_run = 0;
        self.exec_depth = 0;
    }
}

fn trim(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(start, |p| p + 1);
    &bytes[start..end.max(start)]
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn split(sql: &str) -> Vec<Chunk> {
        let mut s = SqlSplitter::new();
        let mut out = s.push(sql.as_bytes());
        out.extend(s.finish());
        out
    }

    fn statements(sql: &str) -> Vec<String> {
        split(sql)
            .into_iter()
            .filter_map(|c| match c {
                Chunk::Statement(s) => Some(String::from_utf8(s).unwrap()),
                Chunk::Comment(_) => None,
            })
            .collect()
    }

    #[test]
    fn splits_simple_statements() {
        assert_eq!(
            statements("SELECT 1;\nSELECT 2 ;  \n\n  SELECT 3"),
            vec!["SELECT 1", "SELECT 2", "SELECT 3"]
        );
        assert!(
            statements("  ;;  ; \n").is_empty(),
            "empty statements are skipped"
        );
    }

    #[test]
    fn delimiters_inside_quotes_do_not_split() {
        let sql = r#"INSERT INTO t VALUES ('a;b','it''s;',"x;\"y",'back\';'),(`c;d`);SELECT 2;"#;
        assert_eq!(
            statements(sql),
            vec![
                r#"INSERT INTO t VALUES ('a;b','it''s;',"x;\"y",'back\';'),(`c;d`)"#,
                "SELECT 2"
            ]
        );
        // An escaped quote does not close the string.
        assert_eq!(
            statements(r"INSERT INTO t VALUES ('\';--#/*');SELECT 1;"),
            vec![r"INSERT INTO t VALUES ('\';--#/*')", "SELECT 1"]
        );
        // Doubled backticks in identifiers.
        assert_eq!(
            statements("CREATE TABLE `we``ird;name` (a INT);"),
            vec!["CREATE TABLE `we``ird;name` (a INT)"]
        );
    }

    #[test]
    fn comments_hide_delimiters_and_markers_are_reported() {
        let sql = "--\n-- Table structure for table `orders`\n--\n\nDROP TABLE IF EXISTS `orders`;\n# note; here\nSELECT 1 /* inline; comment */ + 1;\nSELECT 2 -- tail; comment\n;\nSELECT 3--4;\n";
        let chunks = split(sql);
        assert_eq!(
            chunks,
            vec![
                Chunk::Comment(String::new()),
                Chunk::Comment("Table structure for table `orders`".into()),
                Chunk::Comment(String::new()),
                Chunk::Statement(b"DROP TABLE IF EXISTS `orders`".to_vec()),
                Chunk::Comment("note; here".into()),
                Chunk::Statement(b"SELECT 1 /* inline; comment */ + 1".to_vec()),
                Chunk::Statement(b"SELECT 2 -- tail; comment\n".trim_ascii_end().to_vec()),
                // `--4` is not a comment (no whitespace after the dashes).
                Chunk::Statement(b"SELECT 3--4".to_vec()),
            ]
        );
    }

    #[test]
    fn delimiter_command_changes_the_delimiter() {
        let sql = "DROP TRIGGER IF EXISTS `t`;\nDELIMITER ;;\nSET @saved = @@sql_mode ;;\nCREATE TRIGGER `t` BEFORE INSERT ON `x` FOR EACH ROW BEGIN SET NEW.a = 1; SET NEW.b = ';;'; END ;;\nDELIMITER ;\nSELECT 1;\ndelimiter $$\nSELECT 2$$\n";
        assert_eq!(
            statements(sql),
            vec![
                "DROP TRIGGER IF EXISTS `t`",
                "SET @saved = @@sql_mode",
                "CREATE TRIGGER `t` BEFORE INSERT ON `x` FOR EACH ROW BEGIN SET NEW.a = 1; SET NEW.b = ';;'; END",
                "SELECT 1",
                "SELECT 2",
            ]
        );
        // `DELIMITER` only counts as the first word.
        assert_eq!(
            statements("SELECT 'DELIMITER ;;';SELECT delimiter_col FROM t;"),
            vec!["SELECT 'DELIMITER ;;'", "SELECT delimiter_col FROM t"]
        );
    }

    #[test]
    fn executable_comments_are_sql() {
        let sql = "/*!40101 SET @OLD_CHARACTER_SET_CLIENT=@@CHARACTER_SET_CLIENT */;\n/*!40103 SET TIME_ZONE='+00:00;' */;\n/*M!100616 SET NOTE_VERBOSITY=0 */;\n/* only a comment; */;\nCREATE TABLE a (x INT) /*!50100 PARTITION BY HASH (x) PARTITIONS 2; */;";
        assert_eq!(
            statements(sql),
            vec![
                "/*!40101 SET @OLD_CHARACTER_SET_CLIENT=@@CHARACTER_SET_CLIENT */",
                "/*!40103 SET TIME_ZONE='+00:00;' */",
                "/*M!100616 SET NOTE_VERBOSITY=0 */",
                "CREATE TABLE a (x INT) /*!50100 PARTITION BY HASH (x) PARTITIONS 2; */",
            ]
        );
    }

    #[test]
    fn binary_and_utf8_survive() {
        let mut sql = b"INSERT INTO t VALUES ('\xF0\x9F\x8E\x89', 0x00FF);".to_vec();
        sql.extend_from_slice(b"SELECT '\xC3\xB1';");
        let mut s = SqlSplitter::new();
        let mut out = s.push(&sql);
        out.extend(s.finish());
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[0],
            Chunk::Statement(b"INSERT INTO t VALUES ('\xF0\x9F\x8E\x89', 0x00FF)".to_vec())
        );
    }

    #[test]
    fn last_statement_without_delimiter_and_trailing_comment() {
        assert_eq!(
            split("SELECT 1\n-- end"),
            vec![Chunk::Statement(b"SELECT 1\n-- end".to_vec())]
        );
        assert_eq!(
            split("SELECT 1;\n-- Dump completed"),
            vec![
                Chunk::Statement(b"SELECT 1".to_vec()),
                Chunk::Comment("Dump completed".into())
            ]
        );
    }

    const SCRIPT: &str = "-- header\nSET NAMES utf8mb4;\n/*!40101 SET X=1 */;\n--\n-- Table structure for table `a`\n--\n\nDROP TABLE IF EXISTS `a`;\nCREATE TABLE `a` (`id` int, `t` text);\nINSERT INTO `a` (`id`,`t`) VALUES (1,'x;y'),(2,'it\\'s'),(3,\"q\"\"q\"),(4,'--no'),(5,'#no');\n# hash; comment\nDROP TRIGGER IF EXISTS `tr`;\nDELIMITER ;;\nCREATE TRIGGER `tr` BEFORE INSERT ON `a` FOR EACH ROW BEGIN SET NEW.id = 1; END ;;\nDELIMITER ;\nSELECT 1 /* c; */;\n";

    proptest! {
        /// The pieces do not depend on how the script is cut into chunks.
        #[test]
        fn chunking_does_not_change_the_result(cuts in proptest::collection::vec(1usize..17, 1..80)) {
            let whole = split(SCRIPT);
            let bytes = SCRIPT.as_bytes();
            let mut s = SqlSplitter::new();
            let mut out = Vec::new();
            let mut pos = 0;
            for cut in cuts.iter().cycle() {
                if pos >= bytes.len() {
                    break;
                }
                let end = (pos + cut).min(bytes.len());
                out.extend(s.push(&bytes[pos..end]));
                pos = end;
            }
            out.extend(s.finish());
            prop_assert_eq!(out, whole);
        }

        /// Any string literal, whatever it contains, stays inside one statement.
        #[test]
        fn literals_never_split(body in "[a-z;'\"#*/\\-\\\\ \n]{0,40}") {
            let escaped = body.replace('\\', "\\\\").replace('\'', "\\'");
            let sql = format!("INSERT INTO t VALUES ('{escaped}');SELECT 2;");
            let stmts = statements(&sql);
            prop_assert_eq!(stmts.len(), 2);
            prop_assert_eq!(&stmts[1], "SELECT 2");
        }
    }
}
