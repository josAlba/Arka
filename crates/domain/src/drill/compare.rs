//! What a database drill compares: the rows of every restored table with the rows the index
//! of the version says it had (SDD §10.11, §12.3 `db_tables.rows`).

/// A table that does not match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableMismatch {
    pub table: String,
    pub expected: u64,
    /// `None`: the table was not restored at all.
    pub actual: Option<u64>,
}

impl TableMismatch {
    /// One line for the user (Spanish, as every message of the drills).
    #[must_use]
    pub fn describe(&self) -> String {
        match self.actual {
            Some(actual) => format!(
                "La tabla `{}` tiene {actual} filas y la copia tenía {}",
                self.table, self.expected
            ),
            None => format!(
                "La tabla `{}` no se ha podido restaurar (la copia tenía {} filas)",
                self.table, self.expected
            ),
        }
    }
}

/// The result of the comparison.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableComparison {
    /// Tables whose rows were known and compared.
    pub checked: u64,
    pub mismatches: Vec<TableMismatch>,
}

/// Compares `actual` (restored, `(table, rows)`) with `expected` (`(table, rows)` from the
/// index; `None` rows cannot be compared). Tables whose data was excluded from the copy are
/// not compared (they are restored empty on purpose).
#[must_use]
pub fn compare_tables(
    expected: &[(String, Option<u64>)],
    actual: &[(String, u64)],
    excluded_data: &[String],
) -> TableComparison {
    let mut out = TableComparison::default();
    for (table, rows) in expected {
        let Some(rows) = rows else {
            continue;
        };
        if excluded_data.iter().any(|t| t == table) {
            continue;
        }
        out.checked += 1;
        let restored = actual
            .iter()
            .find(|(name, _)| name == table)
            .map(|(_, n)| *n);
        if restored != Some(*rows) {
            out.mismatches.push(TableMismatch {
                table: table.clone(),
                expected: *rows,
                actual: restored,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> String {
        v.to_owned()
    }

    #[test]
    fn equal_counts_pass() {
        let c = compare_tables(
            &[(s("a"), Some(3)), (s("b"), Some(0))],
            &[(s("a"), 3), (s("b"), 0)],
            &[],
        );
        assert_eq!(c.checked, 2);
        assert!(c.mismatches.is_empty());
    }

    #[test]
    fn a_truncated_or_missing_table_is_a_mismatch() {
        let c = compare_tables(
            &[
                (s("orders"), Some(4)),
                (s("users"), Some(2)),
                (s("x"), None),
            ],
            &[(s("orders"), 3)],
            &[],
        );
        assert_eq!(c.checked, 2);
        assert_eq!(c.mismatches.len(), 2);
        assert_eq!(
            c.mismatches[0].describe(),
            "La tabla `orders` tiene 3 filas y la copia tenía 4"
        );
        assert!(
            c.mismatches[1]
                .describe()
                .contains("no se ha podido restaurar")
        );
    }

    #[test]
    fn excluded_data_is_not_compared() {
        let c = compare_tables(&[(s("logs"), Some(1_000))], &[(s("logs"), 0)], &[s("logs")]);
        assert_eq!(c.checked, 0);
        assert!(c.mismatches.is_empty());
    }
}
