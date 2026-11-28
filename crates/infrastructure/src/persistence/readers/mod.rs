//! Read side: the reader ports over the read models.

mod activity;
mod catalog;
mod restores;
mod schematic;

use arka_application::dto::Page;
use arka_application::ports::PageRequest;

pub use activity::SqliteActivityReader;
pub use catalog::SqliteCatalogReader;
pub use restores::SqliteRestoreReader;
pub use schematic::SqliteSchematicReader;

/// `%text%` for `LIKE … ESCAPE '\'` (the user's `%`, `_` and `\` are literal).
fn like_pattern(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('%');
    for ch in text.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

fn page_of<T>(items: Vec<T>, total: i64, page: PageRequest) -> Page<T> {
    Page {
        items,
        total: u64::try_from(total).unwrap_or(0),
        page: page.page,
        page_size: page.page_size,
    }
}
