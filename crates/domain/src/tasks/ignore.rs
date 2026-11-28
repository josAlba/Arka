//! `.arkaignore` files in a file source (SDD §6.3.2): rules with the syntax of `.gitignore`
//! next to the files, parsed and evaluated here (pure: the connectors read the files and ask).
//!
//! Semantics (those of Git):
//! - one rule per line; blank lines and `#` comments match nothing; `\#` and `\!` are literal;
//! - trailing spaces are dropped unless escaped (`foo\ `); a trailing `\r` is dropped;
//! - `!` negates (re-includes); a later rule of the same file overrides an earlier one, and a
//!   file deeper in the tree overrides the files above it;
//! - a trailing `/` matches directories only;
//! - a `/` at the start or in the middle anchors the rule to the directory of the file;
//!   otherwise it matches at any level below it;
//! - `*` and `?` never cross `/`; `[…]` is a class; `**/x`, `x/**` and `a/**/b` cross levels
//!   (`x/**` matches what is inside `x`, not `x` itself); other runs of `*` are a single `*`;
//! - an excluded directory is not descended (the walker prunes it), so a `!` cannot re-include
//!   anything inside it.

use std::collections::BTreeMap;
use std::fmt;

/// Name of the ignore files of Arka.
pub const ARKAIGNORE_FILE: &str = ".arkaignore";
/// Name of the ignore files of Git (read when [`FileSelectionOptions::respect_gitignore`]).
pub const GITIGNORE_FILE: &str = ".gitignore";

/// Which ignore files of the source a plan respects (`Source::Files`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileSelectionOptions {
    respect_arkaignore: bool,
    respect_gitignore: bool,
}

impl Default for FileSelectionOptions {
    /// `.arkaignore` on, `.gitignore` off.
    fn default() -> Self {
        Self::new(true, false)
    }
}

impl FileSelectionOptions {
    #[must_use]
    pub const fn new(respect_arkaignore: bool, respect_gitignore: bool) -> Self {
        Self {
            respect_arkaignore,
            respect_gitignore,
        }
    }

    /// No ignore file at all (listings that are not a backup: a restore target, a mirror).
    #[must_use]
    pub const fn none() -> Self {
        Self::new(false, false)
    }

    #[must_use]
    pub const fn respect_arkaignore(self) -> bool {
        self.respect_arkaignore
    }

    #[must_use]
    pub const fn respect_gitignore(self) -> bool {
        self.respect_gitignore
    }

    /// The ignore files read in each directory, in order of precedence (the later wins in
    /// the same directory): `.gitignore` first, then `.arkaignore`.
    #[must_use]
    pub fn file_names(self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if self.respect_gitignore {
            names.push(GITIGNORE_FILE);
        }
        if self.respect_arkaignore {
            names.push(ARKAIGNORE_FILE);
        }
        names
    }

    /// Some ignore file is read.
    #[must_use]
    pub const fn any(self) -> bool {
        self.respect_arkaignore || self.respect_gitignore
    }
}

/// One rule of an ignore file.
#[derive(Debug, Clone)]
pub struct IgnoreRule {
    line: u32,
    pattern: String,
    negated: bool,
    dir_only: bool,
    matcher: globset::GlobMatcher,
}

impl IgnoreRule {
    /// Line of the file (from 1).
    #[must_use]
    pub const fn line(&self) -> u32 {
        self.line
    }

    /// The rule as written (without the trailing spaces), `!` included.
    #[must_use]
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// `!rule`: re-includes.
    #[must_use]
    pub const fn is_negated(&self) -> bool {
        self.negated
    }

    /// `rule/`: only directories.
    #[must_use]
    pub const fn is_dir_only(&self) -> bool {
        self.dir_only
    }

    /// `rel` is relative to the directory of the ignore file.
    fn matches(&self, rel: &str, is_dir: bool) -> bool {
        (is_dir || !self.dir_only) && self.matcher.is_match(rel)
    }
}

impl PartialEq for IgnoreRule {
    fn eq(&self, other: &Self) -> bool {
        self.line == other.line && self.pattern == other.pattern
    }
}

impl Eq for IgnoreRule {}

/// What is wrong with an ignore file or one of its lines. Never fatal: the rule (or the
/// whole file) is skipped and the listing goes on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoreIssueKind {
    /// The file is larger than [`IgnoreRules::MAX_BYTES`]: none of its rules applies.
    TooLarge { bytes: u64 },
    /// More than [`IgnoreRules::MAX_RULES`] rules: the rest are skipped.
    TooManyRules,
    /// The file is not UTF-8: the invalid bytes are replaced and the rules read anyway.
    NotUtf8,
    /// A rule that cannot be understood (an unterminated `[`, a trailing `\`, an empty
    /// rule such as `/` or `!`). It is skipped.
    InvalidRule { reason: String },
}

/// An issue of an ignore file, at a line when it is about one rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoreIssue {
    pub line: Option<u32>,
    pub kind: IgnoreIssueKind,
}

impl fmt::Display for IgnoreIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(line) = self.line {
            write!(f, "line {line}: ")?;
        }
        match &self.kind {
            IgnoreIssueKind::TooLarge { bytes } => write!(
                f,
                "{bytes} bytes, more than {} (the file is skipped)",
                IgnoreRules::MAX_BYTES
            ),
            IgnoreIssueKind::TooManyRules => write!(
                f,
                "more than {} rules (the rest are skipped)",
                IgnoreRules::MAX_RULES
            ),
            IgnoreIssueKind::NotUtf8 => f.write_str("not UTF-8"),
            IgnoreIssueKind::InvalidRule { reason } => write!(f, "invalid rule: {reason}"),
        }
    }
}

/// The rules of one ignore file, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IgnoreRules {
    rules: Vec<IgnoreRule>,
}

/// A token of a pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// A character to match literally (already escaped for `globset` if needed).
    Lit(String),
    Star,
    Slash,
    /// `?`
    Any,
    /// `[…]`, as written.
    Class(String),
}

/// Characters `globset` treats specially (and `.gitignore` does not): always escaped.
const GLOBSET_SPECIAL: &[char] = &['{', '}', '*', '?', '[', ']', '\\', '!', ','];

fn literal(c: char) -> Token {
    if GLOBSET_SPECIAL.contains(&c) {
        Token::Lit(format!("\\{c}"))
    } else {
        Token::Lit(c.to_string())
    }
}

/// Drops the trailing spaces that are not escaped (and a trailing `\r`).
fn trim_trailing_spaces(line: &str) -> &str {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let bytes = line.as_bytes();
    let mut end = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                i += 2;
                end = i;
            }
            b' ' => i += 1,
            _ => {
                i += 1;
                end = i;
            }
        }
    }
    // `end` is a byte index after an ASCII byte or after a whole escape: a char boundary.
    line.get(..end).unwrap_or(line)
}

fn tokenize(pattern: &str) -> Result<Vec<Token>, String> {
    let mut out = Vec::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(next) => out.push(literal(next)),
                None => return Err("termina en una barra invertida".into()),
            },
            '*' => out.push(Token::Star),
            '?' => out.push(Token::Any),
            '/' => out.push(Token::Slash),
            '[' => {
                // globset has no escapes inside a class: an escaped `]` goes first, where it
                // is a member, and any other escaped character is taken as is.
                let mut negation = String::new();
                let mut members = String::new();
                let mut bracket = false;
                let mut closed = false;
                // `]` right after `[`, `[!` or `[^` is a member of the class.
                let mut first = true;
                while let Some(c) = chars.next() {
                    if c == ']' && !first {
                        closed = true;
                        break;
                    }
                    if c == '/' {
                        break;
                    }
                    if first && members.is_empty() && negation.is_empty() && (c == '!' || c == '^')
                    {
                        negation.push('!');
                        continue;
                    }
                    first = false;
                    if c == '\\' {
                        match chars.next() {
                            Some(']') => bracket = true,
                            Some(next) => members.push(next),
                            None => return Err("termina en una barra invertida".into()),
                        }
                    } else if c == ']' {
                        bracket = true;
                    } else {
                        members.push(c);
                    }
                }
                if !closed {
                    return Err("falta el «]» que cierra el «[»".into());
                }
                let bracket = if bracket { "]" } else { "" };
                out.push(Token::Class(format!("[{negation}{bracket}{members}]")));
            }
            c => out.push(literal(c)),
        }
    }
    Ok(out)
}

/// A parsed pattern, before compiling: the glob for `globset` and its flags.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Compiled {
    glob: String,
    negated: bool,
    dir_only: bool,
}

fn compile(pattern: &str) -> Result<Compiled, String> {
    let (negated, body) = match pattern.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, pattern),
    };
    let mut tokens = tokenize(body)?;
    let mut anchored = false;
    if tokens.first() == Some(&Token::Slash) {
        anchored = true;
        tokens.remove(0);
    }
    let mut dir_only = false;
    if tokens.last() == Some(&Token::Slash) {
        dir_only = true;
        tokens.pop();
    }
    if tokens.is_empty() {
        return Err("la regla está vacía".into());
    }
    if tokens.contains(&Token::Slash) {
        anchored = true;
    }
    let segments: Vec<&[Token]> = tokens.split(|t| *t == Token::Slash).collect();
    if segments.iter().any(|s| s.is_empty()) {
        return Err("tiene dos «/» seguidas".into());
    }
    let mut parts: Vec<String> = Vec::with_capacity(segments.len());
    for segment in &segments {
        if segment.len() >= 2 && segment.iter().all(|t| *t == Token::Star) {
            parts.push("**".into());
            continue;
        }
        let mut part = String::new();
        let mut previous_star = false;
        for token in *segment {
            match token {
                Token::Star => {
                    if !previous_star {
                        part.push('*');
                    }
                    previous_star = true;
                    continue;
                }
                Token::Lit(s) | Token::Class(s) => part.push_str(s),
                Token::Any => part.push('?'),
                Token::Slash => {}
            }
            previous_star = false;
        }
        parts.push(part);
    }
    // `x/**` is what is inside `x`, not `x` itself (globset would match `x` too).
    if parts.len() > 1 && parts.last().is_some_and(|p| p == "**") {
        parts.push("*".into());
    }
    let mut glob = parts.join("/");
    if !anchored && glob != "**" && !glob.starts_with("**/") {
        glob = format!("**/{glob}");
    }
    Ok(Compiled {
        glob,
        negated,
        dir_only,
    })
}

impl IgnoreRules {
    /// Largest ignore file read (bytes).
    pub const MAX_BYTES: usize = 256 * 1024;
    /// Most rules of one file.
    pub const MAX_RULES: usize = 10_000;

    /// Parses the text of an ignore file: the valid rules and the issues of the rest.
    #[must_use]
    pub fn parse(text: &str) -> (Self, Vec<IgnoreIssue>) {
        let mut rules = Vec::new();
        let mut issues = Vec::new();
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        for (index, raw) in text.split('\n').enumerate() {
            let line = u32::try_from(index + 1).unwrap_or(u32::MAX);
            let trimmed = trim_trailing_spaces(raw);
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if rules.len() >= Self::MAX_RULES {
                issues.push(IgnoreIssue {
                    line: Some(line),
                    kind: IgnoreIssueKind::TooManyRules,
                });
                break;
            }
            match Self::rule(line, trimmed) {
                Ok(rule) => rules.push(rule),
                Err(reason) => issues.push(IgnoreIssue {
                    line: Some(line),
                    kind: IgnoreIssueKind::InvalidRule { reason },
                }),
            }
        }
        (Self { rules }, issues)
    }

    /// Parses the bytes of an ignore file: one larger than [`Self::MAX_BYTES`] gives no rules;
    /// invalid UTF-8 is replaced (with an issue).
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> (Self, Vec<IgnoreIssue>) {
        if bytes.len() > Self::MAX_BYTES {
            return (
                Self::default(),
                vec![IgnoreIssue {
                    line: None,
                    kind: IgnoreIssueKind::TooLarge {
                        bytes: bytes.len() as u64,
                    },
                }],
            );
        }
        match std::str::from_utf8(bytes) {
            Ok(text) => Self::parse(text),
            Err(_) => {
                let text = String::from_utf8_lossy(bytes);
                let (rules, mut issues) = Self::parse(&text);
                issues.insert(
                    0,
                    IgnoreIssue {
                        line: None,
                        kind: IgnoreIssueKind::NotUtf8,
                    },
                );
                (rules, issues)
            }
        }
    }

    /// One rule (a line that is not blank nor a comment, trailing spaces already dropped).
    fn rule(line: u32, pattern: &str) -> Result<IgnoreRule, String> {
        let compiled = compile(pattern)?;
        let glob = globset::GlobBuilder::new(&compiled.glob)
            .literal_separator(true)
            .backslash_escape(true)
            .build()
            .map_err(|e| e.kind().to_string())?;
        Ok(IgnoreRule {
            line,
            pattern: pattern.to_owned(),
            negated: compiled.negated,
            dir_only: compiled.dir_only,
            matcher: glob.compile_matcher(),
        })
    }

    #[must_use]
    pub fn rules(&self) -> &[IgnoreRule] {
        &self.rules
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// The last rule that matches `rel` (relative to the directory of the file, `/`-separated,
    /// no leading `/`): it decides (a negated one re-includes).
    #[must_use]
    pub fn last_match(&self, rel: &str, is_dir: bool) -> Option<&IgnoreRule> {
        self.rules.iter().rev().find(|r| r.matches(rel, is_dir))
    }
}

/// The rule that decided a path, and the ignore file it comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IgnoreMatch<'a> {
    /// Path of the ignore file relative to the root (`.arkaignore`, `web/.arkaignore`).
    pub file: &'a str,
    pub rule: &'a IgnoreRule,
}

impl IgnoreMatch<'_> {
    /// The path is excluded (the deciding rule is not a `!`).
    #[must_use]
    pub const fn excludes(&self) -> bool {
        !self.rule.is_negated()
    }
}

/// The ignore files found in a tree, by directory (`""` = the root).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IgnoreTree {
    /// directory → `(path of the file, rules)` in load order (the later wins).
    dirs: BTreeMap<String, Vec<(String, IgnoreRules)>>,
}

fn parent(rel: &str) -> Option<&str> {
    if rel.is_empty() {
        None
    } else {
        Some(rel.rfind('/').map_or("", |i| &rel[..i]))
    }
}

impl IgnoreTree {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the rules of the ignore file `name` of `dir` (relative to the root, `""` = root).
    pub fn add(&mut self, dir: &str, name: &str, rules: IgnoreRules) {
        let dir = dir.trim_matches('/');
        let file = if dir.is_empty() {
            name.to_owned()
        } else {
            format!("{dir}/{name}")
        };
        self.dirs
            .entry(dir.to_owned())
            .or_default()
            .push((file, rules));
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty()
    }

    /// Every ignore file: `(path relative to the root, rules)`, by path.
    pub fn files(&self) -> impl Iterator<Item = (&str, &IgnoreRules)> {
        self.dirs
            .values()
            .flatten()
            .map(|(file, rules)| (file.as_str(), rules))
    }

    /// The rule that decides `rel` (relative to the root), looking only at the ignore files
    /// of the directories above it (the deepest first). It does not look at whether an
    /// ancestor directory is excluded: the walker never descends into one.
    #[must_use]
    pub fn decide(&self, rel: &str, is_dir: bool) -> Option<IgnoreMatch<'_>> {
        let rel = rel.trim_matches('/');
        let mut dir = parent(rel);
        while let Some(d) = dir {
            if let Some(files) = self.dirs.get(d) {
                let inner = if d.is_empty() {
                    rel
                } else {
                    &rel[d.len() + 1..]
                };
                for (file, rules) in files.iter().rev() {
                    if let Some(rule) = rules.last_match(inner, is_dir) {
                        return Some(IgnoreMatch { file, rule });
                    }
                }
            }
            dir = parent(d);
        }
        None
    }

    /// `rel` is excluded by its own deciding rule.
    #[must_use]
    pub fn is_ignored(&self, rel: &str, is_dir: bool) -> bool {
        self.decide(rel, is_dir).is_some_and(|m| m.excludes())
    }

    /// Like `git check-ignore`: `rel` is excluded, or so is one of its directories (a path
    /// inside an excluded directory is never listed).
    #[must_use]
    pub fn is_path_ignored(&self, rel: &str, is_dir: bool) -> bool {
        let rel = rel.trim_matches('/');
        let mut prefix = 0;
        while let Some(i) = rel[prefix..].find('/') {
            if self.is_ignored(&rel[..prefix + i], true) {
                return true;
            }
            prefix += i + 1;
        }
        self.is_ignored(rel, is_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(text: &str) -> IgnoreRules {
        let (rules, issues) = IgnoreRules::parse(text);
        assert!(issues.is_empty(), "{issues:?}");
        rules
    }

    fn tree(files: &[(&str, &str)]) -> IgnoreTree {
        let mut tree = IgnoreTree::new();
        for (dir, text) in files {
            tree.add(dir, ARKAIGNORE_FILE, rules(text));
        }
        tree
    }

    /// `(path, is_dir, ignored)` against a single root file.
    fn check(text: &str, cases: &[(&str, bool, bool)]) {
        let t = tree(&[("", text)]);
        for (path, is_dir, ignored) in cases {
            assert_eq!(
                t.is_path_ignored(path, *is_dir),
                *ignored,
                "{text:?} on {path} (dir: {is_dir})"
            );
        }
    }

    #[test]
    fn options_default_to_arkaignore_only() {
        let options = FileSelectionOptions::default();
        assert!(options.respect_arkaignore() && !options.respect_gitignore());
        assert_eq!(options.file_names(), vec![ARKAIGNORE_FILE]);
        assert_eq!(
            FileSelectionOptions::new(true, true).file_names(),
            vec![GITIGNORE_FILE, ARKAIGNORE_FILE]
        );
        assert!(!FileSelectionOptions::none().any());
    }

    #[test]
    fn blank_lines_comments_and_escapes() {
        let (r, issues) =
            IgnoreRules::parse("\n# comment\n   \n\\#hash\n\\!bang\nfoo\\ \nbar   \n");
        assert!(issues.is_empty());
        assert_eq!(r.len(), 4);
        check(
            "# comment\n\\#hash\n\\!bang\nfoo\\ \nbar   \n",
            &[
                ("#hash", false, true),
                ("!bang", false, true),
                ("foo ", false, true),
                ("foo", false, false),
                ("bar", false, true),
                ("bar ", false, false),
                ("# comment", false, false),
            ],
        );
    }

    #[test]
    fn names_match_at_any_level() {
        check(
            "*.log\nnode_modules\n",
            &[
                ("a.log", false, true),
                ("x/y/a.log", false, true),
                ("a.log.txt", false, false),
                ("node_modules", true, true),
                ("web/node_modules", true, true),
                ("web/node_modules/a.js", false, true),
                (".log", false, true),
            ],
        );
    }

    #[test]
    fn slashes_anchor_to_the_file() {
        check(
            "/top.txt\ndoc/frotz\n",
            &[
                ("top.txt", false, true),
                ("sub/top.txt", false, false),
                ("doc/frotz", false, true),
                ("a/doc/frotz", false, false),
            ],
        );
    }

    #[test]
    fn trailing_slash_is_for_directories() {
        check(
            "cache/\n",
            &[
                ("cache", true, true),
                ("cache", false, false),
                ("x/cache", true, true),
                ("x/cache/a", false, true),
            ],
        );
    }

    #[test]
    fn stars_question_marks_and_classes() {
        check(
            "a*c\nf?o\n[ab]x\n[!q]z\nlit[\\]]\n",
            &[
                ("abbbc", false, true),
                ("ac", false, true),
                ("a/c", false, false),
                ("foo", false, true),
                ("fo", false, false),
                ("ax", false, true),
                ("cx", false, false),
                ("rz", false, true),
                ("qz", false, false),
                ("lit]", false, true),
            ],
        );
    }

    #[test]
    fn double_stars() {
        check(
            "**/foo\nabc/**\na/**/b\nx**y\n",
            &[
                ("foo", false, true),
                ("p/q/foo", false, true),
                ("abc", true, false),
                ("abc/d", false, true),
                ("abc/d/e", false, true),
                ("a/b", false, true),
                ("a/x/b", false, true),
                ("a/x/y/b", false, true),
                ("xzzy", false, true),
                ("x/y", false, false),
            ],
        );
    }

    #[test]
    fn negation_and_order() {
        check(
            "*.log\n!keep.log\n",
            &[("a.log", false, true), ("keep.log", false, false)],
        );
        // The later rule wins.
        check("!keep.log\n*.log\n", &[("keep.log", false, true)]);
        // An excluded directory cannot be rescued from inside.
        check(
            "build/\n!build/keep.txt\n",
            &[("build/keep.txt", false, true)],
        );
        // But `x/**` leaves `x` itself, so a `!` works.
        check(
            "build/**\n!build/keep.txt\n",
            &[("build/keep.txt", false, false), ("build/a", false, true)],
        );
    }

    #[test]
    fn deeper_files_override_the_ones_above() {
        let t = tree(&[("", "*.log\n"), ("web", "!debug.log\n")]);
        assert!(t.is_ignored("a.log", false));
        assert!(t.is_ignored("web/a.log", false));
        assert!(!t.is_ignored("web/debug.log", false));
        assert!(t.is_ignored("debug.log", false));
        let m = t.decide("web/debug.log", false).unwrap();
        assert_eq!(
            (m.file, m.rule.line(), m.rule.pattern()),
            ("web/.arkaignore", 1, "!debug.log")
        );
        // A rule of a deeper file is relative to its directory.
        let t = tree(&[("web", "/cache\n")]);
        assert!(t.is_ignored("web/cache", true));
        assert!(!t.is_ignored("cache", true));
        assert!(!t.is_ignored("web/x/cache", true));
    }

    #[test]
    fn gitignore_and_arkaignore_in_the_same_directory() {
        let mut t = IgnoreTree::new();
        t.add("", GITIGNORE_FILE, rules("*.log\n"));
        t.add("", ARKAIGNORE_FILE, rules("!keep.log\n"));
        assert!(t.is_ignored("a.log", false));
        assert!(!t.is_ignored("keep.log", false));
        let files: Vec<_> = t.files().map(|(f, r)| (f, r.len())).collect();
        assert_eq!(files, vec![(".gitignore", 1), (".arkaignore", 1)]);
    }

    #[test]
    fn braces_and_commas_are_literal() {
        check(
            "{a,b}.txt\n",
            &[("{a,b}.txt", false, true), ("a.txt", false, false)],
        );
    }

    #[test]
    fn invalid_rules_are_reported_and_skipped() {
        let (r, issues) = IgnoreRules::parse("ok\nbad[\n/\n!\ntrail\\\na//b\n");
        assert_eq!(r.len(), 1);
        let lines: Vec<_> = issues.iter().map(|i| i.line).collect();
        assert_eq!(lines, vec![Some(2), Some(3), Some(4), Some(5), Some(6)]);
        assert!(matches!(
            issues[0].kind,
            IgnoreIssueKind::InvalidRule { .. }
        ));
        assert!(issues[0].to_string().starts_with("line 2: invalid rule"));
    }

    #[test]
    fn limits() {
        let big = vec![b'a'; IgnoreRules::MAX_BYTES + 1];
        let (r, issues) = IgnoreRules::from_bytes(&big);
        assert!(r.is_empty());
        assert!(matches!(issues[0].kind, IgnoreIssueKind::TooLarge { .. }));
        let many: String = (0..IgnoreRules::MAX_RULES + 5)
            .map(|i| format!("f{i}\n"))
            .collect();
        let (r, issues) = IgnoreRules::parse(&many);
        assert_eq!(r.len(), IgnoreRules::MAX_RULES);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].kind, IgnoreIssueKind::TooManyRules);
        let (r, issues) = IgnoreRules::from_bytes(b"ok\n\xff\xfe\n");
        assert_eq!(r.len(), 2);
        assert_eq!(issues[0].kind, IgnoreIssueKind::NotUtf8);
    }

    #[test]
    fn crlf_and_bom() {
        check(
            "\u{feff}*.tmp\r\nlogs/\r\n",
            &[("a.tmp", false, true), ("logs", true, true)],
        );
    }
}
