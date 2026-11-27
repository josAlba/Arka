//! Translation of the column types of MySQL/MariaDB and PostgreSQL to SQLite (SDD §14.13).
//!
//! | Origin | SQLite | Kind |
//! |---|---|---|
//! | `TINYINT`…`BIGINT`, `YEAR`, `smallint`/`integer`/`bigint`/`serial` | `INTEGER` | integer |
//! | `BIGINT UNSIGNED`, `SERIAL` (MySQL) | `""` (no affinity: values above 2^63 − 1 stay exact as text) | integer |
//! | `TINYINT(1)`, `BOOL`, `boolean` | `INTEGER` (0/1) | boolean |
//! | `BIT(n ≤ 63)` / `BIT(64)` | `INTEGER` / `""` | bit |
//! | `DECIMAL`, `NUMERIC`, `money` | `TEXT` (every digit) | decimal |
//! | `FLOAT`, `DOUBLE`, `real`, `double precision` | `REAL` | real |
//! | `DATE` / `DATETIME`, `TIMESTAMP`, `timestamptz` / `TIME`, `timetz` | `TEXT` (as dumped, ISO; zero dates kept) | date / dateTime / time |
//! | `CHAR`, `VARCHAR`, `TEXT`…, `inet`, `interval`, `xml`… | `TEXT` | text |
//! | `ENUM`, `SET`, PostgreSQL enums | `TEXT` | enum |
//! | `JSON`, `json`, `jsonb` | `TEXT` | json |
//! | `uuid` (and MariaDB `UUID`) | `TEXT` | uuid |
//! | `BINARY`, `VARBINARY`, `BLOB`…, spatial types, `bytea` | `BLOB` | binary |
//! | PostgreSQL arrays (`integer[]`) | `TEXT` (their literal, `{1,2,3}`) | array |
//! | anything else | `""` (no affinity: the value as it comes) | other |

/// What a column holds, independent of the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColumnKind {
    Integer,
    Real,
    Decimal,
    Boolean,
    Text,
    Date,
    DateTime,
    Time,
    Json,
    Enum,
    Binary,
    Bit,
    Uuid,
    Array,
    Other,
}

/// A translated type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Translated {
    /// Declared type in SQLite (`""`: no affinity).
    pub sqlite: &'static str,
    pub kind: ColumnKind,
}

const fn t(sqlite: &'static str, kind: ColumnKind) -> Translated {
    Translated { sqlite, kind }
}

/// The base name and the first argument of a type: `decimal(30,10) unsigned` → (`DECIMAL`,
/// `Some("30,10")`).
fn split(raw: &str) -> (String, Option<String>) {
    let upper = raw.trim().to_ascii_uppercase();
    let base_end = upper
        .find(|c: char| c == '(' || c.is_whitespace())
        .unwrap_or(upper.len());
    let base = upper[..base_end].to_owned();
    let args = upper.find('(').and_then(|open| {
        upper[open + 1..]
            .find(')')
            .map(|close| upper[open + 1..open + 1 + close].trim().to_owned())
    });
    (base, args)
}

/// MySQL / MariaDB.
#[must_use]
pub fn mysql(raw: &str) -> Translated {
    use ColumnKind as K;
    let (base, args) = split(raw);
    let upper = raw.to_ascii_uppercase();
    let unsigned = upper.contains("UNSIGNED");
    match base.as_str() {
        "TINYINT" if args.as_deref() == Some("1") && !unsigned => t("INTEGER", K::Boolean),
        "BOOL" | "BOOLEAN" => t("INTEGER", K::Boolean),
        "TINYINT" | "SMALLINT" | "MEDIUMINT" | "INT" | "INTEGER" | "INT1" | "INT2" | "INT3"
        | "INT4" | "MIDDLEINT" | "YEAR" => t("INTEGER", K::Integer),
        "BIGINT" | "INT8" if unsigned => t("", K::Integer),
        "BIGINT" | "INT8" => t("INTEGER", K::Integer),
        "SERIAL" => t("", K::Integer),
        "BIT" => {
            let bits: u32 = args.and_then(|a| a.parse().ok()).unwrap_or(1);
            if bits >= 64 {
                t("", K::Bit)
            } else {
                t("INTEGER", K::Bit)
            }
        }
        "DECIMAL" | "DEC" | "NUMERIC" | "FIXED" => t("TEXT", K::Decimal),
        "FLOAT" | "DOUBLE" | "REAL" | "FLOAT4" | "FLOAT8" => t("REAL", K::Real),
        "DATE" => t("TEXT", K::Date),
        "DATETIME" | "TIMESTAMP" => t("TEXT", K::DateTime),
        "TIME" => t("TEXT", K::Time),
        "ENUM" | "SET" => t("TEXT", K::Enum),
        "JSON" => t("TEXT", K::Json),
        "UUID" => t("TEXT", K::Uuid),
        "CHAR" | "VARCHAR" | "NCHAR" | "NVARCHAR" | "CHARACTER" | "NATIONAL" | "TINYTEXT"
        | "TEXT" | "MEDIUMTEXT" | "LONGTEXT" | "LONG" | "INET4" | "INET6" => {
            if upper.contains("CHARACTER SET BINARY") || upper.contains("CHARSET BINARY") {
                t("BLOB", K::Binary)
            } else {
                t("TEXT", K::Text)
            }
        }
        "BINARY" | "VARBINARY" | "TINYBLOB" | "BLOB" | "MEDIUMBLOB" | "LONGBLOB" | "GEOMETRY"
        | "POINT" | "LINESTRING" | "POLYGON" | "MULTIPOINT" | "MULTILINESTRING"
        | "MULTIPOLYGON" | "GEOMETRYCOLLECTION" | "GEOMCOLLECTION" | "VECTOR" => {
            t("BLOB", K::Binary)
        }
        _ => t("", K::Other),
    }
}

/// PostgreSQL. `enums`: the names of the enum types the dump creates.
#[must_use]
pub fn postgres(raw: &str, enums: &[String]) -> Translated {
    use ColumnKind as K;
    let trimmed = raw.trim();
    if trimmed.ends_with(']') || trimmed.to_ascii_uppercase().contains(" ARRAY") {
        return t("TEXT", K::Array);
    }
    let lower = trimmed.to_ascii_lowercase();
    let unqualified = lower
        .rsplit_once('.')
        .map_or(lower.as_str(), |(_, n)| n)
        .trim_matches('"');
    if enums
        .iter()
        .any(|e| e.eq_ignore_ascii_case(&lower) || e.eq_ignore_ascii_case(unqualified))
    {
        return t("TEXT", K::Enum);
    }
    let (base, _) = split(unqualified);
    match base.as_str() {
        "SMALLINT" | "INTEGER" | "INT" | "INT2" | "INT4" | "INT8" | "BIGINT" | "SMALLSERIAL"
        | "SERIAL" | "BIGSERIAL" | "SERIAL2" | "SERIAL4" | "SERIAL8" | "OID" => {
            t("INTEGER", K::Integer)
        }
        "NUMERIC" | "DECIMAL" | "MONEY" => t("TEXT", K::Decimal),
        "REAL" | "FLOAT4" | "FLOAT8" | "FLOAT" | "DOUBLE" => t("REAL", K::Real),
        "BOOLEAN" | "BOOL" => t("INTEGER", K::Boolean),
        "DATE" => t("TEXT", K::Date),
        "TIMESTAMP" | "TIMESTAMPTZ" => t("TEXT", K::DateTime),
        "TIME" | "TIMETZ" => t("TEXT", K::Time),
        "JSON" | "JSONB" => t("TEXT", K::Json),
        "UUID" => t("TEXT", K::Uuid),
        "BYTEA" => t("BLOB", K::Binary),
        "BIT" | "VARBIT" => t("TEXT", K::Bit),
        "CHARACTER" | "CHAR" | "VARCHAR" | "BPCHAR" | "TEXT" | "CITEXT" | "NAME" | "INET"
        | "CIDR" | "MACADDR" | "MACADDR8" | "INTERVAL" | "XML" | "TSVECTOR" | "TSQUERY"
        | "POINT" | "LINE" | "LSEG" | "BOX" | "PATH" | "POLYGON" | "CIRCLE" | "INT4RANGE"
        | "INT8RANGE" | "NUMRANGE" | "TSRANGE" | "TSTZRANGE" | "DATERANGE" | "HSTORE" => {
            t("TEXT", K::Text)
        }
        _ => t("TEXT", K::Other),
    }
}

#[cfg(test)]
mod tests {
    use super::ColumnKind as K;
    use super::*;

    #[test]
    fn mysql_types() {
        for (raw, sqlite, kind) in [
            ("int", "INTEGER", K::Integer),
            ("int unsigned", "INTEGER", K::Integer),
            ("bigint", "INTEGER", K::Integer),
            ("bigint unsigned", "", K::Integer),
            ("BIGINT(20) UNSIGNED", "", K::Integer),
            ("tinyint(1)", "INTEGER", K::Boolean),
            ("tinyint(3) unsigned", "INTEGER", K::Integer),
            ("bit(1)", "INTEGER", K::Bit),
            ("bit(64)", "", K::Bit),
            ("decimal(30,10)", "TEXT", K::Decimal),
            ("double", "REAL", K::Real),
            ("float", "REAL", K::Real),
            ("date", "TEXT", K::Date),
            ("datetime(6)", "TEXT", K::DateTime),
            ("timestamp", "TEXT", K::DateTime),
            ("time", "TEXT", K::Time),
            ("year", "INTEGER", K::Integer),
            ("varchar(255)", "TEXT", K::Text),
            ("longtext", "TEXT", K::Text),
            ("enum('a','b')", "TEXT", K::Enum),
            ("set('x','y')", "TEXT", K::Enum),
            ("json", "TEXT", K::Json),
            ("varbinary(16)", "BLOB", K::Binary),
            ("longblob", "BLOB", K::Binary),
            ("point", "BLOB", K::Binary),
            ("varchar(10) CHARACTER SET binary", "BLOB", K::Binary),
            ("uuid", "TEXT", K::Uuid),
            ("weird", "", K::Other),
        ] {
            assert_eq!(mysql(raw), t(sqlite, kind), "{raw}");
        }
    }

    #[test]
    fn postgres_types() {
        let enums = vec!["mood".to_owned()];
        for (raw, sqlite, kind) in [
            ("integer", "INTEGER", K::Integer),
            ("bigint", "INTEGER", K::Integer),
            ("numeric(12,2)", "TEXT", K::Decimal),
            ("double precision", "REAL", K::Real),
            ("boolean", "INTEGER", K::Boolean),
            ("timestamp with time zone", "TEXT", K::DateTime),
            ("timestamp(3) without time zone", "TEXT", K::DateTime),
            ("time without time zone", "TEXT", K::Time),
            ("character varying(80)", "TEXT", K::Text),
            ("jsonb", "TEXT", K::Json),
            ("bytea", "BLOB", K::Binary),
            ("uuid", "TEXT", K::Uuid),
            ("integer[]", "TEXT", K::Array),
            ("text[]", "TEXT", K::Array),
            ("public.mood", "TEXT", K::Enum),
            ("mood", "TEXT", K::Enum),
            ("public.geometry", "TEXT", K::Other),
        ] {
            assert_eq!(postgres(raw, &enums), t(sqlite, kind), "{raw}");
        }
    }
}
