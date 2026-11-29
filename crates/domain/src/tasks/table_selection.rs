//! Which tables of a database are backed up.

use super::TableName;
use crate::shared::DomainError;

/// Tables whose schema (and data) are dumped.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TableFilter {
    All,
    /// Only these tables (non-empty, no duplicates).
    Only(Vec<TableName>),
}

/// Selected tables plus tables whose **data** is excluded (only their schema is dumped).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TableSelection {
    tables: TableFilter,
    exclude_data: Vec<TableName>,
}

impl TableSelection {
    /// Every table, with data.
    #[must_use]
    pub const fn all() -> Self {
        Self {
            tables: TableFilter::All,
            exclude_data: Vec::new(),
        }
    }

    /// Builds a selection. With `Only`, the list must not be empty and every
    /// `exclude_data` table must be part of it. Duplicates are removed.
    pub fn new(tables: TableFilter, exclude_data: Vec<TableName>) -> Result<Self, DomainError> {
        let tables = match tables {
            TableFilter::All => TableFilter::All,
            TableFilter::Only(list) => {
                let list = dedup(list);
                if list.is_empty() {
                    return Err(DomainError::invalid(
                        "table_selection",
                        "select at least one table",
                    ));
                }
                TableFilter::Only(list)
            }
        };
        let exclude_data = dedup(exclude_data);
        if let TableFilter::Only(list) = &tables
            && let Some(missing) = exclude_data.iter().find(|t| !list.contains(t))
        {
            return Err(DomainError::invalid(
                "table_selection",
                format!("'{missing}' excludes data but is not selected"),
            ));
        }
        Ok(Self {
            tables,
            exclude_data,
        })
    }

    #[must_use]
    pub const fn tables(&self) -> &TableFilter {
        &self.tables
    }

    #[must_use]
    pub fn exclude_data(&self) -> &[TableName] {
        &self.exclude_data
    }

    /// Every table with its data (what a Redis RDB always is).
    #[must_use]
    pub fn is_everything(&self) -> bool {
        matches!(self.tables, TableFilter::All) && self.exclude_data.is_empty()
    }

    /// Whether a table (or collection) named `name` is dumped.
    #[must_use]
    pub fn includes_name(&self, name: &str) -> bool {
        match &self.tables {
            TableFilter::All => true,
            TableFilter::Only(list) => list.iter().any(|t| t.as_str() == name),
        }
    }

    /// Whether the table is dumped at all.
    #[must_use]
    pub fn includes(&self, table: &TableName) -> bool {
        match &self.tables {
            TableFilter::All => true,
            TableFilter::Only(list) => list.contains(table),
        }
    }

    /// Whether the rows of the table are dumped.
    #[must_use]
    pub fn includes_data(&self, table: &TableName) -> bool {
        self.includes(table) && !self.exclude_data.contains(table)
    }
}

impl Default for TableSelection {
    fn default() -> Self {
        Self::all()
    }
}

fn dedup(list: Vec<TableName>) -> Vec<TableName> {
    let mut out: Vec<TableName> = Vec::with_capacity(list.len());
    for item in list {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(name: &str) -> TableName {
        TableName::new(name).unwrap()
    }

    #[test]
    fn all_with_excluded_data() {
        let sel = TableSelection::new(TableFilter::All, vec![t("logs")]).unwrap();
        assert!(sel.includes(&t("orders")));
        assert!(sel.includes(&t("logs")));
        assert!(!sel.includes_data(&t("logs")));
    }

    #[test]
    fn only_requires_tables_and_consistent_exclusions() {
        assert!(TableSelection::new(TableFilter::Only(vec![]), vec![]).is_err());
        assert!(TableSelection::new(TableFilter::Only(vec![t("a")]), vec![t("b")]).is_err());
        let sel = TableSelection::new(
            TableFilter::Only(vec![t("a"), t("b"), t("a")]),
            vec![t("b")],
        )
        .unwrap();
        assert_eq!(sel.tables(), &TableFilter::Only(vec![t("a"), t("b")]));
        assert!(!sel.includes(&t("c")));
        assert!(sel.includes_data(&t("a")));
        assert!(!sel.includes_data(&t("b")));
    }
}
