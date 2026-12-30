//! Serialización de valores MySQL (protocolo de texto) a literales SQL.
//!
//! El volcado lee las filas con el protocolo de **texto**, así que cada valor
//! llega como los bytes exactos que el servidor imprimiría (igual que
//! `mysqldump`). Este módulo decide, por columna, cómo convertir esos bytes en
//! un literal que se pueda volver a insertar sin pérdida.

use mysql_async::consts::{ColumnFlags, ColumnType};

/// Juego de caracteres `binary` (63): columnas BINARY/VARBINARY/BLOB.
pub(crate) const BINARY_CHARSET: u16 = 63;

/// Forma de escribir los valores de una columna.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ValueEncoding {
    /// Enteros, decimales y coma flotante: el texto del servidor tal cual.
    Numeric,
    /// BIT: bytes crudos → `0x…`.
    Bit,
    /// Binarios (BLOB, VARBINARY, GEOMETRY, VECTOR…): `0x…` (o `''` si vacío).
    Hex,
    /// JSON: cadena entrecomillada (nunca `0x…`, MySQL no acepta JSON binario).
    Json,
    /// Texto, fechas (incluidas las fechas cero), ENUM y SET: cadena escapada.
    Quoted,
}

/// Clasifica una columna a partir de sus metadatos del protocolo.
pub(crate) fn classify(column_type: ColumnType, flags: ColumnFlags, charset: u16) -> ValueEncoding {
    use ColumnType::*;
    match column_type {
        MYSQL_TYPE_TINY
        | MYSQL_TYPE_SHORT
        | MYSQL_TYPE_LONG
        | MYSQL_TYPE_LONGLONG
        | MYSQL_TYPE_INT24
        | MYSQL_TYPE_YEAR
        | MYSQL_TYPE_FLOAT
        | MYSQL_TYPE_DOUBLE
        | MYSQL_TYPE_DECIMAL
        | MYSQL_TYPE_NEWDECIMAL => ValueEncoding::Numeric,
        MYSQL_TYPE_BIT => ValueEncoding::Bit,
        MYSQL_TYPE_JSON => ValueEncoding::Json,
        MYSQL_TYPE_GEOMETRY | MYSQL_TYPE_VECTOR => ValueEncoding::Hex,
        MYSQL_TYPE_TIMESTAMP
        | MYSQL_TYPE_TIMESTAMP2
        | MYSQL_TYPE_DATE
        | MYSQL_TYPE_NEWDATE
        | MYSQL_TYPE_TIME
        | MYSQL_TYPE_TIME2
        | MYSQL_TYPE_DATETIME
        | MYSQL_TYPE_DATETIME2
        | MYSQL_TYPE_ENUM
        | MYSQL_TYPE_SET
        | MYSQL_TYPE_NULL => ValueEncoding::Quoted,
        MYSQL_TYPE_STRING
        | MYSQL_TYPE_VAR_STRING
        | MYSQL_TYPE_VARCHAR
        | MYSQL_TYPE_TINY_BLOB
        | MYSQL_TYPE_MEDIUM_BLOB
        | MYSQL_TYPE_LONG_BLOB
        | MYSQL_TYPE_BLOB => {
            let enum_or_set = flags.intersects(ColumnFlags::ENUM_FLAG | ColumnFlags::SET_FLAG);
            if charset == BINARY_CHARSET && !enum_or_set {
                ValueEncoding::Hex
            } else {
                ValueEncoding::Quoted
            }
        }
        // Tipos desconocidos o internos: si son binarios, hexadecimal; si no, texto.
        _ => {
            if charset == BINARY_CHARSET {
                ValueEncoding::Hex
            } else {
                ValueEncoding::Quoted
            }
        }
    }
}

/// Añade a `out` el literal SQL del valor (`None` = NULL).
pub(crate) fn write_value(out: &mut Vec<u8>, encoding: ValueEncoding, value: Option<&[u8]>) {
    let Some(bytes) = value else {
        out.extend_from_slice(b"NULL");
        return;
    };
    match encoding {
        ValueEncoding::Numeric => {
            if is_number(bytes) {
                out.extend_from_slice(bytes);
            } else {
                // Defensa: si el servidor devuelve algo no numérico, se entrecomilla.
                write_quoted(out, bytes);
            }
        }
        ValueEncoding::Bit | ValueEncoding::Hex => write_hex(out, bytes),
        ValueEncoding::Json | ValueEncoding::Quoted => write_quoted(out, bytes),
    }
}

/// `[+-]?digits(.digits)?([eE][+-]?digits)?` — anything else is quoted (a server can serve
/// `1-`, `1.2.3` or `e` and an unquoted literal would not restore).
fn is_number(bytes: &[u8]) -> bool {
    let mut i = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        i += 1;
    }
    let integer = i;
    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    if i == integer {
        return false;
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        let fraction = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == fraction {
            return false;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exponent = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == exponent {
            return false;
        }
    }
    i == bytes.len()
}

/// `0x…` en hexadecimal; la cadena vacía se escribe como `''` (MySQL no acepta `0x`).
pub(crate) fn write_hex(out: &mut Vec<u8>, bytes: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    if bytes.is_empty() {
        out.extend_from_slice(b"''");
        return;
    }
    out.reserve(2 + bytes.len() * 2);
    out.extend_from_slice(b"0x");
    for b in bytes {
        out.push(HEX[usize::from(b >> 4)]);
        out.push(HEX[usize::from(b & 0x0f)]);
    }
}

/// Cadena entre comillas simples con el mismo escapado que
/// `mysql_real_escape_string` (válido mientras `NO_BACKSLASH_ESCAPES` esté
/// desactivado, que es lo que fija la cabecera del volcado). Trabaja sobre
/// bytes, así que respeta UTF-8 de 4 bytes (emojis) sin tocarlo.
pub(crate) fn write_quoted(out: &mut Vec<u8>, bytes: &[u8]) {
    out.reserve(bytes.len() + 2);
    out.push(b'\'');
    for &b in bytes {
        match b {
            0 => out.extend_from_slice(b"\\0"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\'' => out.extend_from_slice(b"\\'"),
            b'"' => out.extend_from_slice(b"\\\""),
            0x1a => out.extend_from_slice(b"\\Z"),
            _ => out.push(b),
        }
    }
    out.push(b'\'');
}

/// Identificador entre comillas invertidas (`` ` `` se duplica).
pub(crate) fn quote_ident(name: &str) -> String {
    let mut s = String::with_capacity(name.len() + 2);
    s.push('`');
    for c in name.chars() {
        if c == '`' {
            s.push('`');
        }
        s.push(c);
    }
    s.push('`');
    s
}

/// Literal de cadena para usar en consultas propias (nombres de BD/tabla en
/// `information_schema`).
pub(crate) fn quote_str(value: &str) -> String {
    let mut out = Vec::with_capacity(value.len() + 2);
    write_quoted(&mut out, value.as_bytes());
    String::from_utf8_lossy(&out).into_owned()
}

/// Elimina la cláusula `DEFINER=…` de un DDL (vistas, triggers, rutinas y
/// eventos) para que el volcado se pueda restaurar con otro usuario.
pub(crate) fn strip_definer(ddl: &str) -> String {
    let Some(start) = crate::mysql_restore::definer::clause_start(ddl) else {
        return ddl.to_owned();
    };
    let bytes = ddl.as_bytes();
    let mut i = start + "DEFINER=".len();
    // user@host, cada parte entre `…`, '…' o sin comillas.
    for part in 0..2 {
        i = skip_definer_part(bytes, i);
        if part == 0 {
            if bytes.get(i) == Some(&b'@') {
                i += 1;
            } else {
                break;
            }
        }
    }
    // Consumir los espacios que siguen.
    while bytes.get(i).is_some_and(|b| *b == b' ') {
        i += 1;
    }
    let mut out = String::with_capacity(ddl.len());
    out.push_str(&ddl[..start]);
    out.push_str(ddl.get(i..).unwrap_or(""));
    out
}

fn skip_definer_part(bytes: &[u8], mut i: usize) -> usize {
    match bytes.get(i) {
        Some(&q @ (b'`' | b'\'' | b'"')) => {
            i += 1;
            while let Some(&b) = bytes.get(i) {
                i += 1;
                if b == q {
                    // Comilla duplicada = comilla escapada.
                    if bytes.get(i) == Some(&q) {
                        i += 1;
                        continue;
                    }
                    break;
                }
            }
            i
        }
        _ => {
            while bytes
                .get(i)
                .is_some_and(|b| !matches!(b, b' ' | b'@' | b'\n' | b'\t'))
            {
                i += 1;
            }
            i
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(encoding: ValueEncoding, v: Option<&[u8]>) -> String {
        let mut out = Vec::new();
        write_value(&mut out, encoding, v);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn null_is_unquoted_null() {
        for enc in [
            ValueEncoding::Numeric,
            ValueEncoding::Bit,
            ValueEncoding::Hex,
            ValueEncoding::Json,
            ValueEncoding::Quoted,
        ] {
            assert_eq!(lit(enc, None), "NULL");
        }
        // La cadena "NULL" no es NULL.
        assert_eq!(lit(ValueEncoding::Quoted, Some(b"NULL")), "'NULL'");
    }

    #[test]
    fn binary_blob_with_zero_and_ff() {
        assert_eq!(
            lit(ValueEncoding::Hex, Some(&[0x00, 0xff, 0x27, 0x5c, 0x0a])),
            "0x00FF275C0A"
        );
        assert_eq!(lit(ValueEncoding::Hex, Some(&[])), "''");
    }

    #[test]
    fn bit_values_are_hex() {
        assert_eq!(lit(ValueEncoding::Bit, Some(&[0x05])), "0x05");
        assert_eq!(lit(ValueEncoding::Bit, Some(&[0x00, 0x00])), "0x0000");
    }

    #[test]
    fn decimals_and_numbers_are_verbatim() {
        assert_eq!(
            lit(
                ValueEncoding::Numeric,
                Some(b"-12345678901234567890.0123456789")
            ),
            "-12345678901234567890.0123456789"
        );
        assert_eq!(lit(ValueEncoding::Numeric, Some(b"1.5e-10")), "1.5e-10");
        assert_eq!(lit(ValueEncoding::Numeric, Some(b"0007")), "0007");
        // Algo no numérico se entrecomilla por seguridad.
        assert_eq!(lit(ValueEncoding::Numeric, Some(b"1;DROP")), "'1;DROP'");
        assert_eq!(lit(ValueEncoding::Numeric, Some(b"")), "''");
    }

    #[test]
    fn zero_dates_and_datetimes_are_quoted() {
        assert_eq!(
            lit(ValueEncoding::Quoted, Some(b"0000-00-00 00:00:00")),
            "'0000-00-00 00:00:00'"
        );
        assert_eq!(
            lit(ValueEncoding::Quoted, Some(b"0000-00-00")),
            "'0000-00-00'"
        );
        assert_eq!(
            lit(ValueEncoding::Quoted, Some(b"2026-11-26 03:15:00.123456")),
            "'2026-11-26 03:15:00.123456'"
        );
        assert_eq!(
            lit(ValueEncoding::Quoted, Some(b"-838:59:59")),
            "'-838:59:59'"
        );
    }

    #[test]
    fn special_characters_are_escaped() {
        let raw = b"a'b\"c\\d\ne\rf\0g\x1ah";
        assert_eq!(
            lit(ValueEncoding::Quoted, Some(raw)),
            "'a\\'b\\\"c\\\\d\\ne\\rf\\0g\\Zh'"
        );
    }

    #[test]
    fn emojis_pass_through_untouched() {
        let s = "café 🎉👩‍💻 ñ";
        assert_eq!(
            lit(ValueEncoding::Quoted, Some(s.as_bytes())),
            format!("'{s}'")
        );
    }

    #[test]
    fn json_is_quoted_text() {
        let j = br#"{"a": "it's", "b": [1, 2.5, null], "c": "\u00e9"}"#;
        assert_eq!(
            lit(ValueEncoding::Json, Some(j)),
            r#"'{\"a\": \"it\'s\", \"b\": [1, 2.5, null], \"c\": \"\\u00e9\"}'"#
        );
    }

    #[test]
    fn classification() {
        use ColumnType::*;
        let none = ColumnFlags::empty();
        assert_eq!(classify(MYSQL_TYPE_LONG, none, 63), ValueEncoding::Numeric);
        assert_eq!(
            classify(MYSQL_TYPE_NEWDECIMAL, none, 63),
            ValueEncoding::Numeric
        );
        assert_eq!(classify(MYSQL_TYPE_BIT, none, 63), ValueEncoding::Bit);
        assert_eq!(classify(MYSQL_TYPE_JSON, none, 63), ValueEncoding::Json);
        assert_eq!(
            classify(MYSQL_TYPE_DATETIME, none, 63),
            ValueEncoding::Quoted
        );
        assert_eq!(classify(MYSQL_TYPE_DATE, none, 63), ValueEncoding::Quoted);
        assert_eq!(classify(MYSQL_TYPE_BLOB, none, 63), ValueEncoding::Hex);
        assert_eq!(classify(MYSQL_TYPE_BLOB, none, 255), ValueEncoding::Quoted);
        assert_eq!(
            classify(MYSQL_TYPE_VAR_STRING, none, 45),
            ValueEncoding::Quoted
        );
        assert_eq!(classify(MYSQL_TYPE_STRING, none, 63), ValueEncoding::Hex);
        assert_eq!(
            classify(MYSQL_TYPE_STRING, ColumnFlags::ENUM_FLAG, 63),
            ValueEncoding::Quoted
        );
        assert_eq!(classify(MYSQL_TYPE_GEOMETRY, none, 63), ValueEncoding::Hex);
    }

    #[test]
    fn identifiers_are_backquoted() {
        assert_eq!(quote_ident("orders"), "`orders`");
        assert_eq!(quote_ident("we`ird"), "`we``ird`");
        assert_eq!(quote_str("it's"), "'it\\'s'");
    }

    #[test]
    fn numeric_values_follow_a_real_grammar() {
        for ok in ["0", "-1", "+1.5", "1.5", "1e10", "-2.5E-3", "12"] {
            assert_eq!(
                lit(ValueEncoding::Numeric, Some(ok.as_bytes())),
                ok,
                "{ok} must stay unquoted"
            );
        }
        // A server can serve these; unquoted they would not restore (quote them).
        for bad in ["1-", "1.2.3", "e", "-", "", "1e", "1.", "+-1"] {
            let quoted = lit(ValueEncoding::Numeric, Some(bad.as_bytes()));
            assert!(quoted.starts_with('\''), "{bad} -> {quoted}");
        }
    }

    #[test]
    fn a_definer_inside_a_literal_is_not_touched() {
        let v = "CREATE VIEW `v` AS SELECT 'DEFINER=x' AS c";
        assert_eq!(strip_definer(v), v);
    }

    #[test]
    fn strips_definer_clause() {
        let v = "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v` AS select 1";
        assert_eq!(
            strip_definer(v),
            "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `v` AS select 1"
        );
        let t = "CREATE DEFINER=`app`@`10.0.%` TRIGGER `t` BEFORE INSERT";
        assert_eq!(strip_definer(t), "CREATE TRIGGER `t` BEFORE INSERT");
        let m = "CREATE DEFINER='a''b'@localhost PROCEDURE p()";
        assert_eq!(strip_definer(m), "CREATE PROCEDURE p()");
        assert_eq!(
            strip_definer("CREATE TABLE t (a int)"),
            "CREATE TABLE t (a int)"
        );
    }
}
