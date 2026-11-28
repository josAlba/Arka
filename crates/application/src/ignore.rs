//! What the ignore files of a source do while it is listed (SDD §6.3.2): the connectors read
//! the files and ask; [`IgnoreTracker`] keeps the rules ([`IgnoreTree`]), decides, counts what
//! is excluded, explains the first levels and turns the problems into warnings of the version.
//! Pure: no I/O.

use arka_domain::tasks::{
    FileSelectionOptions, IgnoreIssue, IgnoreIssueKind, IgnoreRules, IgnoreTree,
};

use crate::ports::{IgnoreFileReport, IgnoreReport, IgnoreWarning, IgnoredEntry};

/// What a connector read of an ignore file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoreFileLoad {
    /// Its bytes and their SHA-256 (hex), when the adapter computed it.
    Read {
        bytes: Vec<u8>,
        sha256: Option<String>,
    },
    /// Larger than [`IgnoreRules::MAX_BYTES`]: not read (its size).
    TooLarge(u64),
    /// It could not be read (why).
    Unreadable(String),
}

/// Warning code of an ignore file that is skipped as a whole.
pub const IGNORE_FILE_SKIPPED: &str = "IgnoreFileSkipped";
/// Warning code of a rule (or some rules) of an ignore file that is skipped.
pub const IGNORE_RULE_INVALID: &str = "IgnoreRuleInvalid";

/// The rules found so far and what they did.
#[derive(Debug, Clone)]
pub struct IgnoreTracker {
    names: Vec<String>,
    tree: IgnoreTree,
    report: IgnoreReport,
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn kb(bytes: u64) -> String {
    crate::format::bytes(arka_domain::shared::ByteSize::new(bytes))
}

fn issue_warning(file: &str, issue: &IgnoreIssue) -> IgnoreWarning {
    let (code, message) = match &issue.kind {
        IgnoreIssueKind::TooLarge { bytes } => (
            IGNORE_FILE_SKIPPED,
            format!(
                "«{file}» ocupa {}, más de {}: no se aplica",
                kb(*bytes),
                kb(IgnoreRules::MAX_BYTES as u64)
            ),
        ),
        IgnoreIssueKind::TooManyRules => (
            IGNORE_RULE_INVALID,
            format!(
                "«{file}» tiene más de {} reglas: desde la línea {} no se aplican",
                IgnoreRules::MAX_RULES,
                issue.line.unwrap_or(0)
            ),
        ),
        IgnoreIssueKind::NotUtf8 => (
            IGNORE_RULE_INVALID,
            format!("«{file}» no está en UTF-8: los caracteres inválidos no coinciden con nada"),
        ),
        IgnoreIssueKind::InvalidRule { reason } => (
            IGNORE_RULE_INVALID,
            format!(
                "«{file}», línea {}: regla inválida ({reason}); se ignora",
                issue.line.unwrap_or(0)
            ),
        ),
    };
    IgnoreWarning {
        code,
        file: file.to_owned(),
        line: issue.line,
        message,
    }
}

impl IgnoreTracker {
    #[must_use]
    pub fn new(options: FileSelectionOptions) -> Self {
        Self {
            names: options
                .file_names()
                .into_iter()
                .map(str::to_owned)
                .collect(),
            tree: IgnoreTree::new(),
            report: IgnoreReport::default(),
        }
    }

    /// Names of the ignore files to read in each folder, in load order.
    #[must_use]
    pub fn file_names(&self) -> &[String] {
        &self.names
    }

    /// The ignore file `name` of `dir` (relative to the root, `""` = the root).
    pub fn load(&mut self, dir: &str, name: &str, content: IgnoreFileLoad) {
        let file = join(dir.trim_matches('/'), name);
        match content {
            IgnoreFileLoad::Read { bytes, sha256 } => {
                let (rules, issues) = IgnoreRules::from_bytes(&bytes);
                self.report
                    .warnings
                    .extend(issues.iter().map(|i| issue_warning(&file, i)));
                self.report.files.push(IgnoreFileReport {
                    path: file,
                    sha256,
                    bytes: bytes.len() as u64,
                    rules: rules
                        .rules()
                        .iter()
                        .map(|r| r.pattern().to_owned())
                        .collect(),
                });
                self.tree.add(dir, name, rules);
            }
            IgnoreFileLoad::TooLarge(bytes) => {
                let issue = IgnoreIssue {
                    line: None,
                    kind: IgnoreIssueKind::TooLarge { bytes },
                };
                self.report.warnings.push(issue_warning(&file, &issue));
            }
            IgnoreFileLoad::Unreadable(why) => self.report.warnings.push(IgnoreWarning {
                code: IGNORE_FILE_SKIPPED,
                message: format!("No se pudo leer «{file}»: {why}; no se aplica"),
                file,
                line: None,
            }),
        }
    }

    /// `rel` (relative to the root) is excluded by an ignore file. Ask once per entry: the
    /// excluded ones are counted. The walker never asks about what is inside an excluded
    /// folder.
    pub fn check(&mut self, rel: &str, is_dir: bool, size: u64) -> bool {
        let Some(decision) = self.tree.decide(rel, is_dir) else {
            return false;
        };
        if !decision.excludes() {
            return false;
        }
        if is_dir {
            self.report.ignored_dirs += 1;
        } else {
            self.report.ignored_files += 1;
            self.report.ignored_bytes = self.report.ignored_bytes.saturating_add(size);
        }
        let depth = rel.trim_matches('/').split('/').count();
        if depth <= IgnoreReport::EXPLAINED_DEPTH
            && self.report.excluded.len() < IgnoreReport::EXPLAINED_MAX
        {
            self.report.excluded.push(IgnoredEntry {
                path: rel.to_owned(),
                is_dir,
                size,
                file: decision.file.to_owned(),
                line: decision.rule.line(),
                pattern: decision.rule.pattern().to_owned(),
            });
        }
        true
    }

    /// What the ignore files did (the files found by path).
    #[must_use]
    pub fn into_report(mut self) -> IgnoreReport {
        self.report.files.sort_by(|a, b| a.path.cmp(&b.path));
        self.report.excluded.sort_by(|a, b| a.path.cmp(&b.path));
        self.report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> IgnoreFileLoad {
        IgnoreFileLoad::Read {
            bytes: text.as_bytes().to_vec(),
            sha256: Some("ab".into()),
        }
    }

    #[test]
    fn counts_explains_and_warns() {
        let mut t = IgnoreTracker::new(FileSelectionOptions::new(true, true));
        assert_eq!(t.file_names(), [".gitignore", ".arkaignore"]);
        t.load("", ".arkaignore", read("# web\ncache/\n*.log\nbad[\n"));
        t.load("web", ".arkaignore", read("!debug.log\n"));
        t.load("big", ".arkaignore", IgnoreFileLoad::TooLarge(300_000));
        t.load(
            "locked",
            ".gitignore",
            IgnoreFileLoad::Unreadable("permiso denegado".into()),
        );
        assert!(t.check("cache", true, 0));
        assert!(t.check("a.log", false, 10));
        assert!(!t.check("web/debug.log", false, 5));
        assert!(t.check("web/x/y/z.log", false, 7));
        assert!(!t.check("index.php", false, 3));
        let report = t.into_report();
        assert_eq!(
            (
                report.ignored_dirs,
                report.ignored_files,
                report.ignored_bytes
            ),
            (1, 2, 17)
        );
        // `web/x/y/z.log` is four levels deep: counted, not explained.
        let explained: Vec<_> = report
            .excluded
            .iter()
            .map(|e| (e.path.as_str(), e.file.as_str(), e.line, e.pattern.as_str()))
            .collect();
        assert_eq!(
            explained,
            vec![
                ("a.log", ".arkaignore", 3, "*.log"),
                ("cache", ".arkaignore", 2, "cache/"),
            ]
        );
        let files: Vec<_> = report
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.rules.len()))
            .collect();
        assert_eq!(files, vec![(".arkaignore", 2), ("web/.arkaignore", 1)]);
        let warnings: Vec<_> = report
            .warnings
            .iter()
            .map(|w| (w.code, w.file.as_str(), w.line))
            .collect();
        assert_eq!(
            warnings,
            vec![
                (IGNORE_RULE_INVALID, ".arkaignore", Some(4)),
                (IGNORE_FILE_SKIPPED, "big/.arkaignore", None),
                (IGNORE_FILE_SKIPPED, "locked/.gitignore", None),
            ]
        );
        assert!(report.warnings[0].message.contains("línea 4"));
    }
}
