//! How numbers and dates are shown (Spanish conventions: decimal comma).

/// `1536` → `1,5 KB` (powers of 1024, like the app).
#[must_use]
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if n < 1024 {
        return format!("{n} B");
    }
    #[allow(clippy::cast_precision_loss)]
    let mut value = n as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let text = if value >= 100.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    };
    format!(
        "{} {}",
        text.replace('.', ","),
        UNITS.get(unit).unwrap_or(&"PB")
    )
}

/// Seconds since the epoch → `2026-11-26 03:15:00` (UTC).
#[must_use]
pub fn date(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_dates() {
        assert_eq!(bytes(12), "12 B");
        assert_eq!(bytes(1536), "1,5 KB");
        assert_eq!(bytes(300 * 1024 * 1024), "300 MB");
        assert_eq!(date(1_764_558_900), "2025-12-01 03:15:00");
    }
}
