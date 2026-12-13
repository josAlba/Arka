//! `DEFINER=user@host` of a `CREATE` (views, triggers, routines and events).

/// Where the `DEFINER=` clause of a `CREATE`/`ALTER` statement is, outside quotes and within
/// its head (before the body).
pub(crate) fn clause_start(statement: &str) -> Option<usize> {
    let head = statement.trim_start();
    let upper_head: String = head
        .chars()
        .take(8)
        .collect::<String>()
        .to_ascii_uppercase();
    if !(upper_head.starts_with("CREATE") || upper_head.starts_with("ALTER")) {
        return None;
    }
    let offset = statement.len() - head.len();
    let bytes = head.as_bytes();
    let mut quote: Option<u8> = None;
    let limit = bytes.len().min(1024);
    let mut i = 0;
    while i < limit {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if matches!(b, b'`' | b'\'' | b'"') => quote = Some(b),
            // The body starts: a definer can only come before it.
            None if b == b'(' => return None,
            None if bytes[i..].len() >= 8 && bytes[i..i + 8].eq_ignore_ascii_case(b"DEFINER=") => {
                let before_ok = i == 0 || bytes[i - 1].is_ascii_whitespace();
                if before_ok {
                    return Some(offset + i);
                }
            }
            None => {}
        }
        i += 1;
    }
    None
}

/// One part of `user@host`: quoted (`` `a` ``, `'a'`, `"a"`, doubled quotes escape) or bare.
fn part(bytes: &[u8], mut i: usize) -> (String, usize) {
    match bytes.get(i) {
        Some(&q @ (b'`' | b'\'' | b'"')) => {
            i += 1;
            let mut out = Vec::new();
            while let Some(&b) = bytes.get(i) {
                i += 1;
                if b == q {
                    if bytes.get(i) == Some(&q) {
                        out.push(q);
                        i += 1;
                        continue;
                    }
                    break;
                }
                out.push(b);
            }
            (String::from_utf8_lossy(&out).into_owned(), i)
        }
        _ => {
            let start = i;
            while bytes
                .get(i)
                .is_some_and(|b| !matches!(b, b' ' | b'@' | b'\n' | b'\t' | b'\r'))
            {
                i += 1;
            }
            (String::from_utf8_lossy(&bytes[start..i]).into_owned(), i)
        }
    }
}

/// `(user, host)` of the `DEFINER=` clause, if any. `CURRENT_USER` is not an account.
#[must_use]
pub fn definer_of(statement: &str) -> Option<(String, String)> {
    let start = clause_start(statement)? + "DEFINER=".len();
    let bytes = statement.as_bytes();
    let (user, i) = part(bytes, start);
    if user.eq_ignore_ascii_case("CURRENT_USER") || user.eq_ignore_ascii_case("CURRENT_USER()") {
        return None;
    }
    let host = if bytes.get(i) == Some(&b'@') {
        part(bytes, i + 1).0
    } else {
        "%".to_owned()
    };
    Some((user, host))
}

/// The statement without its `DEFINER=…` clause (and the spaces after it).
#[must_use]
pub fn strip(statement: &str) -> String {
    let Some(start) = clause_start(statement) else {
        return statement.to_owned();
    };
    let bytes = statement.as_bytes();
    let (_, mut i) = part(bytes, start + "DEFINER=".len());
    if bytes.get(i) == Some(&b'@') {
        i = part(bytes, i + 1).1;
    }
    while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    format!(
        "{}{}",
        &statement[..start],
        statement.get(i..).unwrap_or("")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_strips_definers() {
        let v = "CREATE ALGORITHM=UNDEFINED DEFINER=`ghost`@`%` SQL SECURITY DEFINER VIEW `v` AS select 'DEFINER=x'";
        assert_eq!(definer_of(v), Some(("ghost".into(), "%".into())));
        assert_eq!(
            strip(v),
            "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `v` AS select 'DEFINER=x'"
        );
        let t =
            "CREATE DEFINER='a''b'@localhost TRIGGER t BEFORE INSERT ON x FOR EACH ROW SET @a=1";
        assert_eq!(definer_of(t), Some(("a'b".into(), "localhost".into())));
        assert_eq!(
            strip(t),
            "CREATE TRIGGER t BEFORE INSERT ON x FOR EACH ROW SET @a=1"
        );
        assert_eq!(
            definer_of("CREATE DEFINER=CURRENT_USER PROCEDURE p() SELECT 1"),
            None
        );
        // Only in the head of a CREATE / ALTER.
        assert_eq!(definer_of("INSERT INTO t VALUES ('DEFINER=`x`@`y`')"), None);
        assert_eq!(
            definer_of("CREATE TABLE t (c VARCHAR(9) DEFAULT 'DEFINER=x')"),
            None
        );
        assert_eq!(strip("CREATE TABLE t (a INT)"), "CREATE TABLE t (a INT)");
    }
}
