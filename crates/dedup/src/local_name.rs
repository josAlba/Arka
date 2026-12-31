//! Names that Windows cannot write, for whoever restores files on this computer.
//!
//! A version keeps the real name of every file, and on Linux and macOS almost any character
//! is an ordinary one (Maildir names have a `:`). Windows reads some of them as something
//! else — `a:b` is a stream of `a`, `\` separates folders, `a.` is written over `a`, `NUL` is
//! a device — or refuses them (`?`, `*`, `|`…). [`windows_path`] gives such a name another
//! one, reversible by percent-decoding it: `a:b` → `a%3Ab`, `CON` → `%43ON`.
//!
//! Two different names never get the same one: a name that already looks like the result
//! (`a%3Ab`) is encoded too (`a%253Ab`).

use std::borrow::Cow;

/// The characters Windows does not take in a name, besides the control ones.
const FORBIDDEN: [char; 8] = ['<', '>', ':', '"', '|', '?', '*', '\\'];

/// Whether Windows can write this path segment as it is.
#[must_use]
pub fn windows_can_write(segment: &str) -> bool {
    !(segment.is_empty()
        || segment.chars().any(|c| c < ' ' || FORBIDDEN.contains(&c))
        || segment.ends_with(['.', ' '])
        || is_device(segment))
}

/// A reserved device name, with or without an extension (`CON`, `PRN`, `AUX`, `NUL`,
/// `COM1`–`COM9`, `LPT1`–`LPT9`, `CONIN$`, `CONOUT$`; also with the digits `¹²³`).
fn is_device(segment: &str) -> bool {
    let stem = segment
        .split('.')
        .next()
        .unwrap_or(segment)
        .trim_end_matches(' ')
        .to_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|rest| {
            let mut chars = rest.chars();
            matches!(
                (chars.next(), chars.next()),
                (Some('1'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
            )
        })
    })
}

/// The name of `segment` on Windows (the same one when it can be written). `.` and `..` are
/// not names: they are kept, for the caller to refuse them.
fn windows_segment(segment: &str) -> Cow<'_, str> {
    if matches!(segment, "" | "." | "..") || !is_or_was_unwritable(segment) {
        return Cow::Borrowed(segment);
    }
    let last = segment.chars().count() - 1;
    let device = is_device(segment);
    let mut out = String::with_capacity(segment.len() + 8);
    for (i, c) in segment.chars().enumerate() {
        let encode = c < ' '
            || c == '%'
            || FORBIDDEN.contains(&c)
            || (i == last && matches!(c, '.' | ' '))
            || (i == 0 && device);
        if encode {
            // Only ASCII gets here.
            out.push_str(&format!("%{:02X}", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// Whether the name, or what is left after decoding it any number of times, cannot be
/// written: that keeps [`windows_segment`] from giving two names the same one.
fn is_or_was_unwritable(segment: &str) -> bool {
    let mut name = Cow::Borrowed(segment);
    loop {
        if !windows_can_write(&name) {
            return true;
        }
        match decode(&name) {
            Some(decoded) => name = Cow::Owned(decoded),
            None => return false,
        }
    }
}

/// Percent-decodes the ASCII escapes of a name. `None`: it has none.
fn decode(name: &str) -> Option<String> {
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    let mut any = false;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let code = rest
            .get(at + 1..at + 3)
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            .filter(u8::is_ascii);
        if let Some(code) = code {
            out.push(char::from(code));
            rest = &rest[at + 3..];
            any = true;
        } else {
            out.push('%');
            rest = &rest[at + 1..];
        }
    }
    out.push_str(rest);
    any.then_some(out)
}

/// The relative path (`/` between folders) to write on Windows instead of `relative`.
/// `None`: Windows takes it as it is.
#[must_use]
pub fn windows_path(relative: &str) -> Option<String> {
    let parts: Vec<_> = relative.split('/').map(windows_segment).collect();
    parts
        .iter()
        .any(|p| matches!(p, Cow::Owned(_)))
        .then(|| parts.join("/"))
}

/// The relative path to write on this computer instead of `relative`: [`windows_path`] on
/// Windows, always `None` elsewhere.
#[must_use]
pub fn local_path(relative: &str) -> Option<String> {
    if cfg!(windows) {
        windows_path(relative)
    } else {
        None
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn names_windows_cannot_write_get_another_one() {
        for (name, expected) in [
            ("cur/1700.M1:2,S", "cur/1700.M1%3A2,S"),
            (r"a\b.txt", "a%5Cb.txt"),
            (r"..\..\evil", "..%5C..%5Cevil"),
            ("C:/x", "C%3A/x"),
            ("dir./a", "dir%2E/a"),
            ("name ", "name%20"),
            ("page?id=1*", "page%3Fid=1%2A"),
            ("a\nb", "a%0Ab"),
            ("CON", "%43ON"),
            ("nul.tar.gz", "%6Eul.tar.gz"),
            ("aux .txt", "%61ux .txt"),
            ("COM\u{b9}", "%43OM\u{b9}"),
            ("50%:x", "50%25%3Ax"),
            // They look like an encoded name: encoded again.
            ("a%3Ab", "a%253Ab"),
            ("a%253Ab", "a%25253Ab"),
        ] {
            assert_eq!(windows_path(name).as_deref(), Some(expected), "{name:?}");
        }
    }

    #[test]
    fn ordinary_names_are_kept() {
        for name in [
            "a.txt",
            ".env",
            "console.log",
            "COM10",
            "LPT",
            "CONFIG",
            "a b",
            "x.y.z",
            "100%",
            "50%25.txt",
            "a%20b",
            "caf\u{e9}%C3%A9/ñ",
            "a/b/c",
        ] {
            assert_eq!(windows_path(name), None, "{name:?}");
        }
        // Never disguised as a name: whoever joins the path refuses them.
        assert_eq!(windows_path("../x"), None);
        assert_eq!(windows_path("a:/../b").unwrap(), "a%3A/../b");
        if !cfg!(windows) {
            assert_eq!(local_path("a:b"), None);
        }
    }

    fn name() -> impl Strategy<Value = String> {
        prop_oneof![
            r#"[a:%35ACcon. \\]{1,8}"#,
            r"(CON|nul|com1)(%2E|%3A|\.|:|%25)?[a%]{0,2}",
        ]
        .prop_filter("a segment", |s| s != "." && s != "..")
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4000))]

        #[test]
        fn the_name_can_be_written_and_decodes_to_the_original(s in name()) {
            let out = windows_segment(&s);
            prop_assert!(windows_can_write(&out), "{s:?} -> {out:?}");
            if let Cow::Owned(out) = &out {
                prop_assert_eq!(decode(out).unwrap(), s);
            }
        }

        #[test]
        fn two_names_never_share_one(a in name(), b in name()) {
            // Against the other name and against its own encoding.
            let encoded = windows_segment(&a).into_owned();
            if a != encoded {
                prop_assert_ne!(windows_segment(&encoded), windows_segment(&a));
            }
            if a != b {
                prop_assert_ne!(windows_segment(&a), windows_segment(&b));
            }
        }
    }
}
