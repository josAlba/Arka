//! The breakdown of a version (treemap of the side panel): tables of a dump by size, or file
//! types of a tree. Only the biggest slices are kept; the rest is folded into one `N más`.

use std::collections::HashMap;

use arka_domain::catalog::ContentsItem;
use arka_domain::shared::ByteSize;

use crate::format::integer;
use crate::ports::TableDumpStats;

/// Slices kept by name; the remainder becomes one more slice.
pub const BREAKDOWN_SLICES: usize = 7;

/// Label of the files without an extension.
pub const NO_EXTENSION: &str = "Sin extensión";

/// Sorts by size (then label), keeps the biggest [`BREAKDOWN_SLICES`] and folds the rest.
fn top(mut items: Vec<ContentsItem>) -> Vec<ContentsItem> {
    items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.label.cmp(&b.label)));
    if items.len() <= BREAKDOWN_SLICES + 1 {
        return items;
    }
    let rest = items.split_off(BREAKDOWN_SLICES);
    let bytes = rest.iter().map(|i| i.bytes.bytes()).sum::<u64>();
    let counted = rest.iter().all(|i| i.items.is_some());
    let count = rest.iter().filter_map(|i| i.items).sum::<u64>();
    let n = u64::try_from(rest.len()).unwrap_or(u64::MAX);
    items.push(ContentsItem::new(
        format!("{} más", integer(n)),
        ByteSize::new(bytes),
        counted.then_some(count),
    ));
    items
}

/// Tables of a dump: SQL bytes and rows of each.
#[must_use]
pub fn table_breakdown(tables: &[TableDumpStats]) -> Vec<ContentsItem> {
    top(tables
        .iter()
        .map(|t| ContentsItem::new(t.name.clone(), ByteSize::new(t.bytes), Some(t.rows)))
        .collect())
}

/// File type of a relative path: its extension in upper case (`PHP`), or [`NO_EXTENSION`].
fn file_type(relative: &str) -> String {
    let name = relative.rsplit('/').next().unwrap_or(relative);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => ext.to_uppercase(),
        _ => NO_EXTENSION.to_owned(),
    }
}

/// Files of a tree grouped by type: `(relative path, bytes)` of every copied file.
#[must_use]
pub fn file_type_breakdown<'a>(
    files: impl IntoIterator<Item = (&'a str, u64)>,
) -> Vec<ContentsItem> {
    let mut accumulator = BreakdownAccumulator::default();
    for (path, bytes) in files {
        accumulator.add(path, bytes);
    }
    accumulator.finish()
}

/// Accumulates the file-type breakdown while the copy runs. It keeps one counter per
/// extension (not one entry per file), so a source of millions of files does not grow
/// linearly with the tree (issue #57).
#[derive(Debug, Default)]
pub struct BreakdownAccumulator {
    groups: HashMap<String, (u64, u64)>,
}

impl BreakdownAccumulator {
    pub fn add(&mut self, path: &str, bytes: u64) {
        let entry = self.groups.entry(file_type(path)).or_default();
        entry.0 = entry.0.saturating_add(bytes);
        entry.1 += 1;
    }

    #[must_use]
    pub fn finish(self) -> Vec<ContentsItem> {
        top(self
            .groups
            .into_iter()
            .map(|(label, (bytes, count))| {
                ContentsItem::new(label, ByteSize::new(bytes), Some(count))
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str, bytes: u64, rows: u64) -> TableDumpStats {
        TableDumpStats {
            name: name.into(),
            rows,
            bytes,
            detail: crate::ports::TableDumpDetail::default(),
        }
    }

    #[test]
    fn tables_are_sorted_and_the_tail_is_folded() {
        let few = table_breakdown(&[table("a", 10, 1), table("b", 30, 3)]);
        assert_eq!(
            few.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
            ["b", "a"]
        );
        let many: Vec<_> = (0..12u64)
            .map(|i| table(&format!("t{i:02}"), 100 + i, i))
            .collect();
        let items = table_breakdown(&many);
        assert_eq!(items.len(), BREAKDOWN_SLICES + 1);
        assert_eq!(items[0].label, "t11");
        let rest = items.last().unwrap();
        assert_eq!(rest.label, "5 más");
        assert_eq!(rest.bytes, ByteSize::new(100 + 101 + 102 + 103 + 104));
        assert_eq!(rest.items, Some(1 + 2 + 3 + 4));
        // Exactly one slice more than the limit is shown as is.
        let eight: Vec<_> = (0..8u64).map(|i| table(&format!("t{i}"), i, i)).collect();
        assert!(
            table_breakdown(&eight)
                .iter()
                .all(|i| !i.label.ends_with("más"))
        );
    }

    #[test]
    fn files_are_grouped_by_extension() {
        let items = file_type_breakdown([
            ("index.php", 10),
            ("src/app/a.PHP", 5),
            ("img/logo.png", 100),
            ("README", 1),
            (".htaccess", 2),
            ("dir.d/Makefile", 3),
        ]);
        let summary: Vec<_> = items
            .iter()
            .map(|i| (i.label.as_str(), i.bytes.bytes(), i.items))
            .collect();
        assert_eq!(
            summary,
            [
                ("PNG", 100, Some(1)),
                ("PHP", 15, Some(2)),
                (NO_EXTENSION, 6, Some(3)),
            ]
        );
        assert!(file_type_breakdown([]).is_empty());
    }
}
