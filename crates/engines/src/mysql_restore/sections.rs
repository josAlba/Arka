//! Sections of an Arka dump (`mysql_dump`), from its markers, to restore only some tables.
//!
//! ```text
//! -- Table structure for table `t`   → table t (DROP + CREATE)
//! -- Dumping data for table `t`      → table t (INSERTs)
//! -- View structure for view `v`     → view v
//! -- Trigger `tr`                    → trigger: its table comes from `CREATE TRIGGER … ON `t``
//! -- PROCEDURE `p` / -- FUNCTION `f` → routine
//! -- Event `e`                       → event
//! ```
//!
//! With a table filter, `SET …` statements always run (session state: the header, the footer
//! and the `sql_mode` around compound objects), the sections of the chosen tables and views
//! run, triggers run if their table is chosen, and routines and events are left out (they
//! are not tables). Without a filter everything runs.

use super::split::Chunk;

/// What the current part of the dump belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Section {
    /// Before the first marker (session settings).
    Header,
    Table(String),
    View(String),
    Trigger(String),
    Routine(String),
    Event(String),
}

impl Section {
    /// Parses a marker comment (`Table structure for table `x``). `None` for other comments.
    #[must_use]
    pub fn from_marker(comment: &str) -> Option<Self> {
        let marker = |prefix: &str| comment.strip_prefix(prefix).and_then(parse_ident);
        if let Some(t) = marker("Table structure for table ") {
            return Some(Self::Table(t));
        }
        if let Some(t) = marker("Dumping data for table ") {
            return Some(Self::Table(t));
        }
        if let Some(v) = marker("View structure for view ") {
            return Some(Self::View(v));
        }
        if let Some(t) = marker("Trigger ") {
            return Some(Self::Trigger(t));
        }
        for kind in ["PROCEDURE ", "FUNCTION "] {
            if let Some(r) = marker(kind) {
                return Some(Self::Routine(r));
            }
        }
        marker("Event ").map(Self::Event)
    }

    /// The table or view the section belongs to (`None`: header, routines, events, and
    /// triggers until their table is known).
    #[must_use]
    pub fn table(&self) -> Option<&str> {
        match self {
            Self::Table(t) | Self::View(t) => Some(t),
            _ => None,
        }
    }
}

/// A backquoted identifier at the start of `s` (`` `we``ird` `` → `` we`ird ``), or a bare
/// word.
fn parse_ident(s: &str) -> Option<String> {
    let s = s.trim_start();
    if let Some(rest) = s.strip_prefix('`') {
        let mut out = String::new();
        let mut chars = rest.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '`' {
                if chars.peek() == Some(&'`') {
                    chars.next();
                    out.push('`');
                } else {
                    return Some(out);
                }
            } else {
                out.push(c);
            }
        }
        None
    } else {
        let word: String = s
            .chars()
            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
            .collect();
        (!word.is_empty()).then_some(word)
    }
}

/// The table of a `CREATE … TRIGGER name {BEFORE|AFTER} {INSERT|UPDATE|DELETE} ON tbl …`.
#[must_use]
pub fn trigger_table(statement: &str) -> Option<String> {
    // Tokens outside backquotes, to find ` ON ` after `TRIGGER`.
    let upper = statement.to_ascii_uppercase();
    let trigger = upper.find("TRIGGER")?;
    let mut i = trigger;
    let bytes = statement.as_bytes();
    let mut in_quote = false;
    while i + 3 < bytes.len() {
        let b = bytes[i];
        if b == b'`' {
            in_quote = !in_quote;
        } else if !in_quote
            && b.is_ascii_whitespace()
            && upper[i + 1..].starts_with("ON")
            && bytes
                .get(i + 3)
                .is_some_and(|c| c.is_ascii_whitespace() || *c == b'`')
        {
            let rest = &statement[i + 3..];
            // `ON db.tbl` or `ON tbl`.
            let first = parse_ident(rest)?;
            let consumed = rest.trim_start();
            let after = if consumed.starts_with('`') {
                // Skip the quoted identifier.
                let mut n = 1;
                let b = consumed.as_bytes();
                while n < b.len() {
                    if b[n] == b'`' {
                        if b.get(n + 1) == Some(&b'`') {
                            n += 2;
                            continue;
                        }
                        n += 1;
                        break;
                    }
                    n += 1;
                }
                &consumed[n..]
            } else {
                &consumed[first.len()..]
            };
            return Some(
                after
                    .strip_prefix('.')
                    .and_then(parse_ident)
                    .unwrap_or(first),
            );
        }
        i += 1;
    }
    None
}

/// The first word of a statement, upper-cased (`SET`, `INSERT`…).
fn first_word(statement: &[u8]) -> String {
    statement
        .iter()
        .take_while(|b| b.is_ascii_alphabetic())
        .take(16)
        .map(|b| b.to_ascii_uppercase() as char)
        .collect()
}

/// Decides which statements of a dump run (see the module docs).
#[derive(Debug)]
pub struct SectionFilter {
    /// `None`: every statement runs.
    tables: Option<Vec<String>>,
    section: Section,
    /// Statements of a trigger section held until its table is known.
    held: Vec<Vec<u8>>,
}

impl SectionFilter {
    #[must_use]
    pub const fn new(tables: Option<Vec<String>>) -> Self {
        Self {
            tables,
            section: Section::Header,
            held: Vec::new(),
        }
    }

    #[must_use]
    pub const fn section(&self) -> &Section {
        &self.section
    }

    fn chosen(&self, table: &str) -> bool {
        self.tables
            .as_ref()
            .is_none_or(|list| list.iter().any(|t| t == table))
    }

    /// Feeds one piece of the script; returns the statements to run now, in order.
    pub fn accept(&mut self, chunk: Chunk) -> Vec<Vec<u8>> {
        match chunk {
            Chunk::Comment(text) => {
                if let Some(section) = Section::from_marker(&text) {
                    // A trigger whose CREATE never came: its held statements are dropped.
                    self.held.clear();
                    self.section = section;
                }
                Vec::new()
            }
            Chunk::Statement(statement) => self.statement(statement),
        }
    }

    fn statement(&mut self, statement: Vec<u8>) -> Vec<Vec<u8>> {
        if self.tables.is_none() {
            return vec![statement];
        }
        let word = first_word(&statement);
        match self.section.clone() {
            Section::Header => vec![statement],
            Section::Table(t) | Section::View(t) => {
                if word == "SET" || self.chosen(&t) {
                    vec![statement]
                } else {
                    Vec::new()
                }
            }
            Section::Trigger(_) => {
                if word == "CREATE" {
                    let text = String::from_utf8_lossy(&statement);
                    let keep = trigger_table(&text).is_some_and(|t| self.chosen(&t));
                    let mut out = std::mem::take(&mut self.held);
                    if keep {
                        out.push(statement);
                    } else {
                        out.retain(|s| first_word(s) == "SET");
                    }
                    out
                } else if word == "SET" && self.held.is_empty() {
                    // `SET sql_mode = @saved_sql_mode` after the CREATE.
                    vec![statement]
                } else {
                    self.held.push(statement);
                    Vec::new()
                }
            }
            Section::Routine(_) | Section::Event(_) => {
                if word == "SET" {
                    vec![statement]
                } else {
                    Vec::new()
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::split::SqlSplitter;
    use super::*;

    #[test]
    fn markers_and_identifiers() {
        assert_eq!(
            Section::from_marker("Table structure for table `we``ird name`"),
            Some(Section::Table("we`ird name".into()))
        );
        assert_eq!(
            Section::from_marker("Dumping data for table `orders`"),
            Some(Section::Table("orders".into()))
        );
        assert_eq!(
            Section::from_marker("View structure for view `v`"),
            Some(Section::View("v".into()))
        );
        assert_eq!(
            Section::from_marker("Trigger `trg`"),
            Some(Section::Trigger("trg".into()))
        );
        assert_eq!(
            Section::from_marker("FUNCTION `f`"),
            Some(Section::Routine("f".into()))
        );
        assert_eq!(
            Section::from_marker("Event `e`"),
            Some(Section::Event("e".into()))
        );
        assert_eq!(Section::from_marker("Arka native MySQL dump"), None);
        assert_eq!(Section::from_marker(""), None);
    }

    #[test]
    fn trigger_tables() {
        assert_eq!(
            trigger_table(
                "CREATE TRIGGER `trg_hard_bi` BEFORE INSERT ON `hard` FOR EACH ROW SET NEW.n = 1"
            )
            .as_deref(),
            Some("hard")
        );
        assert_eq!(
            trigger_table("CREATE DEFINER=`a`@`%` TRIGGER t AFTER UPDATE ON shop.orders FOR EACH ROW BEGIN END").as_deref(),
            Some("orders")
        );
        assert_eq!(
            trigger_table("CREATE TRIGGER `on on` BEFORE DELETE ON `x``y` FOR EACH ROW SET @a=1")
                .as_deref(),
            Some("x`y")
        );
        assert_eq!(trigger_table("CREATE TABLE t (a INT)"), None);
    }

    const DUMP: &str = "-- Arka native MySQL dump\nSET NAMES utf8mb4;\nSET @OLD_FOREIGN_KEY_CHECKS=@@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS=0;\n\n\
--\n-- Table structure for table `a`\n--\n\nDROP TABLE IF EXISTS `a`;\nCREATE TABLE `a` (`id` int);\n\n\
--\n-- Dumping data for table `a`\n--\n\nINSERT INTO `a` (`id`) VALUES (1);\n\n\
--\n-- Table structure for table `b`\n--\n\nDROP TABLE IF EXISTS `b`;\nCREATE TABLE `b` (`id` int);\n\n\
--\n-- Dumping data for table `b`\n--\n\nINSERT INTO `b` (`id`) VALUES (2);\n\n\
--\n-- PROCEDURE `p`\n--\n\nDROP PROCEDURE IF EXISTS `p`;\nDELIMITER ;;\nSET @saved_sql_mode = @@sql_mode ;;\nSET sql_mode = '' ;;\nCREATE PROCEDURE `p`() BEGIN SELECT 1; END ;;\nSET sql_mode = @saved_sql_mode ;;\nDELIMITER ;\n\n\
--\n-- View structure for view `v`\n--\n\nDROP VIEW IF EXISTS `v`;\nCREATE VIEW `v` AS select 1;\n\n\
--\n-- Trigger `ta`\n--\n\nDROP TRIGGER IF EXISTS `ta`;\nDELIMITER ;;\nSET @saved_sql_mode = @@sql_mode ;;\nSET sql_mode = '' ;;\nCREATE TRIGGER `ta` BEFORE INSERT ON `a` FOR EACH ROW SET NEW.id = 1 ;;\nSET sql_mode = @saved_sql_mode ;;\nDELIMITER ;\n\n\
--\n-- Trigger `tb`\n--\n\nDROP TRIGGER IF EXISTS `tb`;\nDELIMITER ;;\nSET @saved_sql_mode = @@sql_mode ;;\nSET sql_mode = '' ;;\nCREATE TRIGGER `tb` BEFORE INSERT ON `b` FOR EACH ROW SET NEW.id = 2 ;;\nSET sql_mode = @saved_sql_mode ;;\nDELIMITER ;\n\n\
SET SQL_MODE=@OLD_SQL_MODE;\n\n-- Dump completed\n";

    fn run(tables: Option<Vec<String>>) -> Vec<String> {
        let mut splitter = SqlSplitter::new();
        let mut filter = SectionFilter::new(tables);
        let mut chunks = splitter.push(DUMP.as_bytes());
        chunks.extend(splitter.finish());
        chunks
            .into_iter()
            .flat_map(|c| filter.accept(c))
            .map(|s| String::from_utf8(s).unwrap())
            .collect()
    }

    #[test]
    fn without_a_filter_everything_runs() {
        let all = run(None);
        assert!(all.iter().any(|s| s.starts_with("CREATE PROCEDURE")));
        assert!(all.iter().any(|s| s.contains("TRIGGER `tb` BEFORE")));
        assert_eq!(all.len(), 26);
    }

    #[test]
    fn only_tables_keeps_their_sections_and_triggers() {
        let only_a = run(Some(vec!["a".into()]));
        let has = |needle: &str| only_a.iter().any(|s| s.contains(needle));
        assert!(has("CREATE TABLE `a`"));
        assert!(has("INSERT INTO `a`"));
        assert!(has("TRIGGER `ta` BEFORE"));
        assert!(has("DROP TRIGGER IF EXISTS `ta`"));
        assert!(!has("`b`"), "{only_a:#?}");
        assert!(!has("TRIGGER `tb`"));
        assert!(!has("PROCEDURE"), "routines are not tables");
        assert!(!has("VIEW"));
        // Session statements always run (and stay balanced).
        assert!(has("SET NAMES utf8mb4"));
        assert!(has("SET SQL_MODE=@OLD_SQL_MODE"));
        let views = run(Some(vec!["v".into()]));
        assert!(views.iter().any(|s| s.starts_with("CREATE VIEW `v`")));
        assert!(!views.iter().any(|s| s.contains("TABLE `a`")));
    }
}
