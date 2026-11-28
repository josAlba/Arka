//! What a version contains.

use crate::shared::ByteSize;

/// One slice of the contents of a version: a table of a dump, or a file type of a tree.
/// It feeds the treemap of the side panel ("¿qué ocupa más?").
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentsItem {
    /// Table name, file type (`PHP`) or a remainder (`35 más`).
    pub label: String,
    /// SQL bytes of the table, or bytes of the files of the type.
    pub bytes: ByteSize,
    /// Rows of the table, or files of the type (`None`: not counted).
    pub items: Option<u64>,
}

impl ContentsItem {
    #[must_use]
    pub fn new(label: impl Into<String>, bytes: ByteSize, items: Option<u64>) -> Self {
        Self {
            label: label.into(),
            bytes,
            items,
        }
    }
}

/// Summary of the contents of a version, shown in the registry
/// (`42 tablas · 1,8 M filas` / `18.240 ficheros`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ContentsSummary {
    Database {
        tables: u32,
        rows: u64,
        /// Tables dumped without data.
        excluded_data: Vec<String>,
        /// Version reported by the database server that produced the dump (`8.4.3`).
        server_version: Option<String>,
        /// Biggest tables first (empty when unknown).
        breakdown: Vec<ContentsItem>,
    },
    Files {
        files: u64,
        directories: u64,
        /// Biggest file types first (empty when unknown).
        breakdown: Vec<ContentsItem>,
    },
}

impl ContentsSummary {
    /// Nothing known about the contents (a version rebuilt from the catalog of an encrypted
    /// destination: its manifest is inside the encryption).
    #[must_use]
    pub const fn empty(kind: crate::tasks::SourceKind) -> Self {
        match kind {
            crate::tasks::SourceKind::Database => Self::Database {
                tables: 0,
                rows: 0,
                excluded_data: Vec::new(),
                server_version: None,
                breakdown: Vec::new(),
            },
            crate::tasks::SourceKind::Files => Self::Files {
                files: 0,
                directories: 0,
                breakdown: Vec::new(),
            },
        }
    }

    /// The slices of the contents, biggest first.
    #[must_use]
    pub fn breakdown(&self) -> &[ContentsItem] {
        match self {
            Self::Database { breakdown, .. } | Self::Files { breakdown, .. } => breakdown,
        }
    }

    /// Version of the database server (only for dumps).
    #[must_use]
    pub fn server_version(&self) -> Option<&str> {
        match self {
            Self::Database { server_version, .. } => server_version.as_deref(),
            Self::Files { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_breakdown_and_server_version() {
        let db = ContentsSummary::Database {
            tables: 2,
            rows: 10,
            excluded_data: vec![],
            server_version: Some("8.4.3".into()),
            breakdown: vec![ContentsItem::new("orders", ByteSize::new(10), Some(7))],
        };
        assert_eq!(db.server_version(), Some("8.4.3"));
        assert_eq!(db.breakdown()[0].label, "orders");
        let files = ContentsSummary::Files {
            files: 1,
            directories: 0,
            breakdown: vec![],
        };
        assert_eq!(files.server_version(), None);
        assert!(files.breakdown().is_empty());
    }
}
