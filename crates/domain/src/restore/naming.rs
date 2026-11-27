//! Name of the restored copy kept next to an existing file (`ConflictPolicy::KeepBoth`).

use chrono::NaiveDate;

/// `informe.pdf` → `informe (restaurado 2026-11-26).pdf`. `attempt` > 1 adds a counter for
/// when that name is taken too (`informe (restaurado 2026-11-26 2).pdf`). The extension is
/// the part after the last dot (a leading dot, as in `.env`, is part of the name).
#[must_use]
pub fn keep_both_name(file_name: &str, date: NaiveDate, attempt: u32) -> String {
    let suffix = if attempt > 1 {
        format!(" (restaurado {} {attempt})", date.format("%Y-%m-%d"))
    } else {
        format!(" (restaurado {})", date.format("%Y-%m-%d"))
    };
    match file_name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < file_name.len() => {
            let (stem, ext) = file_name.split_at(dot);
            format!("{stem}{suffix}{ext}")
        }
        _ => format!("{file_name}{suffix}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 26).unwrap()
    }

    #[test]
    fn inserts_the_date_before_the_extension() {
        assert_eq!(
            keep_both_name("informe.pdf", day(), 1),
            "informe (restaurado 2026-11-26).pdf"
        );
        assert_eq!(
            keep_both_name("informe.pdf", day(), 3),
            "informe (restaurado 2026-11-26 3).pdf"
        );
        assert_eq!(
            keep_both_name("a.tar.gz", day(), 1),
            "a.tar (restaurado 2026-11-26).gz"
        );
        assert_eq!(
            keep_both_name("Makefile", day(), 1),
            "Makefile (restaurado 2026-11-26)"
        );
        assert_eq!(
            keep_both_name(".env", day(), 1),
            ".env (restaurado 2026-11-26)"
        );
        assert_eq!(
            keep_both_name("trailing.", day(), 1),
            "trailing. (restaurado 2026-11-26)"
        );
    }
}
