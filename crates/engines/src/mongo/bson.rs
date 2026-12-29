//! The small part of BSON the wire client needs (bsonspec.org): commands are built with
//! strings, numbers, booleans, binaries and nested documents, and replies are parsed into
//! [`Value`]s (every type is skipped safely; the ones Arka does not read become `Other`).

use crate::common::{EngineError, Result};

/// A BSON value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Double(f64),
    String(String),
    Document(Doc),
    Array(Vec<Value>),
    Binary(u8, Vec<u8>),
    Bool(bool),
    Null,
    Int32(i32),
    Int64(i64),
    /// Any other type (ObjectId, dates, timestamps, decimals…), kept as its type byte.
    Other(u8),
}

impl Value {
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    /// Any numeric type as an `i64` (doubles are truncated).
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int32(n) => Some(i64::from(*n)),
            Self::Int64(n) => Some(*n),
            Self::Double(f) if f.is_finite() => Some(*f as i64),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_doc(&self) -> Option<&Doc> {
        match self {
            Self::Document(d) => Some(d),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_binary(&self) -> Option<&[u8]> {
        match self {
            Self::Binary(_, b) => Some(b),
            _ => None,
        }
    }
}

/// An ordered document (the first key of a command is its name).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Doc(pub Vec<(String, Value)>);

impl Doc {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with(mut self, key: &str, value: Value) -> Self {
        self.0.push((key.to_owned(), value));
        self
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    #[must_use]
    pub fn str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Value::as_str)
    }

    #[must_use]
    pub fn i64(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(Value::as_i64)
    }

    #[must_use]
    pub fn bool(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(Value::as_bool)
    }

    #[must_use]
    pub fn doc(&self, key: &str) -> Option<&Doc> {
        self.get(key).and_then(Value::as_doc)
    }

    /// Encodes the document.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64);
        encode_doc(&self.0, &mut out);
        out
    }

    /// Decodes one document that fills `bytes`.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut pos = 0;
        let doc = decode_doc(bytes, &mut pos, 0)?;
        if pos != bytes.len() {
            return Err(protocol("trailing bytes after a BSON document"));
        }
        Ok(doc)
    }
}

fn protocol(msg: &str) -> EngineError {
    EngineError::Protocol(format!("mongodb: {msg}"))
}

fn cstring(s: &str, out: &mut Vec<u8>) {
    // Keys never contain NUL (they are Arka's own); strip it defensively.
    out.extend(s.bytes().filter(|b| *b != 0));
    out.push(0);
}

fn len_i32(n: usize) -> [u8; 4] {
    i32::try_from(n).unwrap_or(i32::MAX).to_le_bytes()
}

fn encode_doc(fields: &[(String, Value)], out: &mut Vec<u8>) {
    let start = out.len();
    out.extend([0u8; 4]);
    for (key, value) in fields {
        encode_value(key, value, out);
    }
    out.push(0);
    let len = out.len() - start;
    out[start..start + 4].copy_from_slice(&len_i32(len));
}

fn encode_value(key: &str, value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Double(f) => {
            out.push(0x01);
            cstring(key, out);
            out.extend(f.to_le_bytes());
        }
        Value::String(s) => {
            out.push(0x02);
            cstring(key, out);
            out.extend(len_i32(s.len() + 1));
            out.extend(s.as_bytes());
            out.push(0);
        }
        Value::Document(d) => {
            out.push(0x03);
            cstring(key, out);
            encode_doc(&d.0, out);
        }
        Value::Array(items) => {
            out.push(0x04);
            cstring(key, out);
            let fields: Vec<(String, Value)> = items
                .iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v.clone()))
                .collect();
            encode_doc(&fields, out);
        }
        Value::Binary(subtype, bytes) => {
            out.push(0x05);
            cstring(key, out);
            out.extend(len_i32(bytes.len()));
            out.push(*subtype);
            out.extend(bytes);
        }
        Value::Bool(b) => {
            out.push(0x08);
            cstring(key, out);
            out.push(u8::from(*b));
        }
        Value::Null | Value::Other(_) => {
            out.push(0x0A);
            cstring(key, out);
        }
        Value::Int32(n) => {
            out.push(0x10);
            cstring(key, out);
            out.extend(n.to_le_bytes());
        }
        Value::Int64(n) => {
            out.push(0x12);
            cstring(key, out);
            out.extend(n.to_le_bytes());
        }
    }
}

fn take<'a>(bytes: &'a [u8], pos: &mut usize, n: usize) -> Result<&'a [u8]> {
    let end = pos
        .checked_add(n)
        .filter(|e| *e <= bytes.len())
        .ok_or_else(|| protocol("truncated BSON"))?;
    let slice = &bytes[*pos..end];
    *pos = end;
    Ok(slice)
}

fn read_i32(bytes: &[u8], pos: &mut usize) -> Result<i32> {
    let b = take(bytes, pos, 4)?;
    Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_len(bytes: &[u8], pos: &mut usize) -> Result<usize> {
    usize::try_from(read_i32(bytes, pos)?).map_err(|_| protocol("negative BSON length"))
}

fn read_cstring(bytes: &[u8], pos: &mut usize) -> Result<String> {
    let rest = &bytes[*pos..];
    let end = rest
        .iter()
        .position(|b| *b == 0)
        .ok_or_else(|| protocol("unterminated BSON key"))?;
    let s = String::from_utf8_lossy(&rest[..end]).into_owned();
    *pos += end + 1;
    Ok(s)
}

fn read_string(bytes: &[u8], pos: &mut usize) -> Result<String> {
    let len = read_len(bytes, pos)?;
    if len == 0 {
        return Err(protocol("BSON string without terminator"));
    }
    let raw = take(bytes, pos, len)?;
    Ok(String::from_utf8_lossy(&raw[..len - 1]).into_owned())
}

/// Deepest document/array nesting decoded (a hostile server cannot overflow the stack).
/// MongoDB itself allows 100 levels.
const MAX_DEPTH: usize = 110;

fn decode_doc(bytes: &[u8], pos: &mut usize, depth: usize) -> Result<Doc> {
    if depth > MAX_DEPTH {
        return Err(protocol("BSON document nested too deeply"));
    }
    let start = *pos;
    let len = read_len(bytes, pos)?;
    if len < 5 || start + len > bytes.len() {
        return Err(protocol("invalid BSON document length"));
    }
    let end = start + len;
    let mut fields = Vec::new();
    loop {
        let kind = *bytes.get(*pos).ok_or_else(|| protocol("truncated BSON"))?;
        *pos += 1;
        if kind == 0 {
            break;
        }
        let key = read_cstring(bytes, pos)?;
        let value = decode_value(kind, bytes, pos, depth + 1)?;
        fields.push((key, value));
        if *pos > end {
            return Err(protocol("BSON field past the end of its document"));
        }
    }
    if *pos != end {
        return Err(protocol("BSON document length mismatch"));
    }
    Ok(Doc(fields))
}

fn decode_value(kind: u8, bytes: &[u8], pos: &mut usize, depth: usize) -> Result<Value> {
    Ok(match kind {
        0x01 => {
            let b = take(bytes, pos, 8)?;
            let mut a = [0u8; 8];
            a.copy_from_slice(b);
            Value::Double(f64::from_le_bytes(a))
        }
        0x02 => Value::String(read_string(bytes, pos)?),
        0x03 => Value::Document(decode_doc(bytes, pos, depth)?),
        0x04 => Value::Array(
            decode_doc(bytes, pos, depth)?
                .0
                .into_iter()
                .map(|(_, v)| v)
                .collect(),
        ),
        0x05 => {
            let len = read_len(bytes, pos)?;
            let subtype = take(bytes, pos, 1)?[0];
            Value::Binary(subtype, take(bytes, pos, len)?.to_vec())
        }
        0x08 => Value::Bool(take(bytes, pos, 1)?[0] != 0),
        0x0A => Value::Null,
        0x10 => Value::Int32(read_i32(bytes, pos)?),
        0x12 => {
            let b = take(bytes, pos, 8)?;
            let mut a = [0u8; 8];
            a.copy_from_slice(b);
            Value::Int64(i64::from_le_bytes(a))
        }
        // undefined, minKey, maxKey
        0x06 | 0xFF | 0x7F => Value::Other(kind),
        // ObjectId
        0x07 => {
            take(bytes, pos, 12)?;
            Value::Other(kind)
        }
        // datetime, timestamp
        0x09 | 0x11 => {
            take(bytes, pos, 8)?;
            Value::Other(kind)
        }
        // regex: two cstrings
        0x0B => {
            read_cstring(bytes, pos)?;
            read_cstring(bytes, pos)?;
            Value::Other(kind)
        }
        // DBPointer: string + 12
        0x0C => {
            read_string(bytes, pos)?;
            take(bytes, pos, 12)?;
            Value::Other(kind)
        }
        // JavaScript code, symbol
        0x0D | 0x0E => {
            read_string(bytes, pos)?;
            Value::Other(kind)
        }
        // code with scope: total length includes itself
        0x0F => {
            let len = read_len(bytes, pos)?;
            take(bytes, pos, len.saturating_sub(4))?;
            Value::Other(kind)
        }
        // decimal128
        0x13 => {
            take(bytes, pos, 16)?;
            Value::Other(kind)
        }
        other => return Err(protocol(&format!("unknown BSON type 0x{other:02x}"))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let doc = Doc::new()
            .with("listDatabases", Value::Int32(1))
            .with("nameOnly", Value::Bool(false))
            .with("$db", Value::String("admin".into()))
            .with("payload", Value::Binary(0, b"n,,n=u,r=x".to_vec()))
            .with(
                "nested",
                Value::Document(Doc::new().with("n", Value::Int64(1 << 40))),
            )
            .with("list", Value::Array(vec![Value::Double(1.5), Value::Null]));
        let bytes = doc.encode();
        assert_eq!(Doc::decode(&bytes).unwrap(), doc);
        assert_eq!(doc.doc("nested").unwrap().i64("n"), Some(1 << 40));
    }

    #[test]
    fn nesting_is_bounded_and_does_not_overflow_the_stack() {
        let mut doc = Doc::new().with("x", Value::Int32(1));
        for _ in 0..MAX_DEPTH + 2 {
            doc = Doc::new().with("nested", Value::Document(doc));
        }
        let bytes = doc.encode();
        assert!(Doc::decode(&bytes).is_err(), "too deep is a protocol error");
    }

    #[test]
    fn other_types_are_skipped() {
        // { _id: ObjectId(..), at: Date, ok: 1.0 }
        let mut bytes = vec![0u8; 4];
        bytes.push(0x07);
        bytes.extend(b"_id\0");
        bytes.extend([7u8; 12]);
        bytes.push(0x09);
        bytes.extend(b"at\0");
        bytes.extend([1u8; 8]);
        bytes.push(0x01);
        bytes.extend(b"ok\0");
        bytes.extend(1.0f64.to_le_bytes());
        bytes.push(0);
        let len = i32::try_from(bytes.len()).unwrap().to_le_bytes();
        bytes[..4].copy_from_slice(&len);
        let doc = Doc::decode(&bytes).unwrap();
        assert_eq!(doc.i64("ok"), Some(1));
        assert_eq!(doc.get("_id"), Some(&Value::Other(0x07)));
    }

    #[test]
    fn broken_documents_are_errors() {
        assert!(Doc::decode(&[5, 0, 0, 0]).is_err());
        assert!(Doc::decode(&[200, 0, 0, 0, 0]).is_err());
        let mut bytes = Doc::new().with("a", Value::Int32(1)).encode();
        bytes.pop();
        assert!(Doc::decode(&bytes).is_err());
    }
}
