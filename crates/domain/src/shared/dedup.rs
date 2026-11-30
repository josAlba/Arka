//! Value objects of the deduplicated versions (ADR-013, SDD §6.3.3, §12.4).

use std::fmt;
use std::str::FromStr;

use super::DomainError;

/// How a version is stored (SDD §6.3.3). Shared by Tasks (the mode of a plan) and Catalog
/// (the format of a version).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum VersionFormat {
    /// A self-contained `.zip` per version (SDD §12.2). The default.
    #[default]
    Zip,
    /// A tree of the version naming chunks kept once in shared packs (SDD §12.4).
    Dedup,
}

impl VersionFormat {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Dedup => "dedup",
        }
    }

    #[must_use]
    pub const fn is_dedup(self) -> bool {
        matches!(self, Self::Dedup)
    }
}

impl fmt::Display for VersionFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for VersionFormat {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "zip" => Ok(Self::Zip),
            "dedup" => Ok(Self::Dedup),
            other => Err(DomainError::invalid(
                "version_format",
                format!("unknown format '{other}'"),
            )),
        }
    }
}

/// Decodes `2 × N` hexadecimal characters into `N` bytes (any case).
fn decode_hex<const N: usize>(field: &'static str, hex: &str) -> Result<[u8; N], DomainError> {
    let hex = hex.trim();
    if hex.len() != N * 2 {
        return Err(DomainError::invalid(
            field,
            format!("expected {} hex characters, got {}", N * 2, hex.len()),
        ));
    }
    let mut out = [0u8; N];
    for (i, pair) in hex.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let digit = |b: u8| -> Result<u8, DomainError> {
            char::from(b)
                .to_digit(16)
                .and_then(|d| u8::try_from(d).ok())
                .ok_or_else(|| DomainError::invalid(field, "only hexadecimal characters"))
        };
        out[i] = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Ok(out)
}

fn write_hex(f: &mut fmt::Formatter<'_>, bytes: &[u8]) -> fmt::Result {
    for b in bytes {
        write!(f, "{b:02x}")?;
    }
    Ok(())
}

macro_rules! byte_id {
    ($(#[$meta:meta])* $name:ident, $len:literal, $field:literal) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name([u8; $len]);

        impl $name {
            /// Length in bytes.
            pub const LEN: usize = $len;

            #[must_use]
            pub const fn from_bytes(bytes: [u8; $len]) -> Self {
                Self(bytes)
            }

            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }

            /// From its lowercase or uppercase hexadecimal form.
            pub fn from_hex(hex: &str) -> Result<Self, DomainError> {
                decode_hex::<$len>($field, hex).map(Self)
            }

            /// Lowercase hexadecimal.
            #[must_use]
            pub fn to_hex(&self) -> String {
                self.to_string()
            }
        }

        impl TryFrom<&[u8]> for $name {
            type Error = DomainError;

            fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
                <[u8; $len]>::try_from(bytes).map(Self).map_err(|_| {
                    DomainError::invalid(
                        $field,
                        format!("expected {} bytes, got {}", $len, bytes.len()),
                    )
                })
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write_hex(f, &self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}(", stringify!($name))?;
                write_hex(f, &self.0)?;
                f.write_str(")")
            }
        }

        impl FromStr for $name {
            type Err = DomainError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::from_hex(s)
            }
        }
    };
}

byte_id!(
    /// Id of a chunk: `HMAC-SHA256(id_key, chunk)` (32 bytes, ADR-013 §2). Not the SHA-256 of
    /// its content: it says nothing without the deduplication key.
    ChunkId,
    32,
    "chunk_id"
);
byte_id!(
    /// Id of a pack: the SHA-256 of the file as it is stored (after encrypting it), so anyone
    /// can check it without a key (ADR-013 §2).
    PackId,
    32,
    "pack_id"
);
byte_id!(
    /// Id of a deduplication key, its **epoch** (8 bytes, `arka-dedup-1` §3). Chunks of two
    /// epochs never deduplicate with each other.
    DedupKeyId,
    8,
    "dedup_key_id"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_roundtrips_and_defaults_to_zip() {
        assert_eq!(VersionFormat::default(), VersionFormat::Zip);
        for f in [VersionFormat::Zip, VersionFormat::Dedup] {
            assert_eq!(f.as_str().parse::<VersionFormat>().unwrap(), f);
        }
        assert!("tar".parse::<VersionFormat>().is_err());
    }

    #[test]
    fn ids_roundtrip_through_hex() {
        let key = DedupKeyId::from_hex("32536346461B1E24").unwrap();
        assert_eq!(key.to_string(), "32536346461b1e24");
        assert_eq!(key.as_bytes()[0], 0x32);
        let chunk = ChunkId::from_bytes([0xab; 32]);
        assert_eq!(chunk.to_hex().parse::<ChunkId>().unwrap(), chunk);
        assert_eq!(format!("{key:?}"), "DedupKeyId(32536346461b1e24)");
    }

    #[test]
    fn ids_reject_bad_input() {
        assert!(DedupKeyId::from_hex("123").is_err());
        assert!(DedupKeyId::from_hex("zz536346461b1e24").is_err());
        assert!(PackId::try_from(&[0u8; 31][..]).is_err());
        assert!(PackId::try_from(&[0u8; 32][..]).is_ok());
    }
}
