//! The encryption of the objects of a repository whose destination encrypts (format §1,
//! §5): plain [`age`](https://age-encryption.org/v1) files (X25519 header, STREAM body)
//! for the **public** keys of the destination, so writing never needs its password.
//!
//! - [`Sealer`]: encrypts files and bytes for the recipients of the destination.
//! - [`Opener`]: the unlocked identities of the destination (every key it ever had, so
//!   objects written before a key rotation stay readable).
//! - **Ranges**: the STREAM body of `age` goes in chunks of 64 KiB of plaintext
//!   ([`PLAIN_CHUNK`]), each sealed on its own ([`SEALED_CHUNK`] bytes with its tag), so
//!   reading a blob of a pack only needs the header and the chunks that hold it:
//!   [`Window::of`] says which ciphertext bytes, [`SparseReader`] serves just those and
//!   [`Opener::read_range`] decrypts them. A blob never needs the whole pack.

use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use sha2::{Digest, Sha256};

use crate::{DedupError, Result};

/// Bytes of plaintext in each chunk of the STREAM body of an `age` file.
pub const PLAIN_CHUNK: u64 = 64 * 1024;
/// Bytes of each sealed chunk (the plaintext and its 16-byte Poly1305 tag).
pub const SEALED_CHUNK: u64 = PLAIN_CHUNK + 16;
/// The nonce between the header and the body.
const NONCE: u64 = 16;
/// The prefix of a file read to find the end of its header (one X25519 stanza is ~200 bytes).
pub const HEADER_PROBE: u64 = 4096;
/// The largest header accepted (many recipients, after rotations).
pub const HEADER_MAX: u64 = 64 * 1024;
/// Buffers of the streaming encryption.
const BUFFER: usize = 256 * 1024;

fn decrypt_error(e: &age::DecryptError) -> DedupError {
    match e {
        age::DecryptError::Io(e) => DedupError::Io(io::Error::new(e.kind(), e.to_string())),
        age::DecryptError::NoMatchingKeys => {
            DedupError::Decrypt("no key of the destination opens it".into())
        }
        other => DedupError::Decrypt(other.to_string()),
    }
}

/// Encrypts for the public keys of a destination.
#[derive(Clone)]
pub struct Sealer {
    recipients: Vec<age::x25519::Recipient>,
}

impl std::fmt::Debug for Sealer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Sealer({} recipients)", self.recipients.len())
    }
}

/// A file just sealed: the SHA-256 and size of the encrypted file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sealed {
    pub sha256: [u8; 32],
    pub size: u64,
}

struct Hashing<W> {
    inner: W,
    hasher: Sha256,
    size: u64,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        let done = buf.get(..n).unwrap_or_default();
        self.hasher.update(done);
        self.size += done.len() as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl Sealer {
    /// The recipients (`age1…`, the current one first).
    pub fn new<'a>(recipients: impl IntoIterator<Item = &'a str>) -> Result<Self> {
        let recipients = recipients
            .into_iter()
            .map(|r| {
                age::x25519::Recipient::from_str(r.trim())
                    .map_err(|e| DedupError::Invalid(format!("not an age recipient: {e}")))
            })
            .collect::<Result<Vec<_>>>()?;
        if recipients.is_empty() {
            return Err(DedupError::Invalid("no recipient".into()));
        }
        Ok(Self { recipients })
    }

    fn seal_into<W: Write>(&self, mut input: impl Read, output: W) -> Result<W> {
        let encryptor = age::Encryptor::with_recipients(
            self.recipients.iter().map(|r| r as &dyn age::Recipient),
        )
        .map_err(|e| DedupError::Invalid(e.to_string()))?;
        let mut writer = encryptor.wrap_output(output)?;
        io::copy(&mut input, &mut writer)?;
        Ok(writer.finish()?)
    }

    /// Encrypts `bytes`.
    pub fn seal_bytes(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        self.seal_into(bytes, Vec::with_capacity(bytes.len() + 512))
    }

    /// Encrypts the file `input` into `output` (created; removed on error).
    pub fn seal_file(&self, input: &Path, output: &Path) -> Result<Sealed> {
        let result = (|| {
            let source = BufReader::with_capacity(BUFFER, std::fs::File::open(input)?);
            let hashing = Hashing {
                inner: BufWriter::with_capacity(BUFFER, std::fs::File::create(output)?),
                hasher: Sha256::new(),
                size: 0,
            };
            let mut hashing = self.seal_into(source, hashing)?;
            hashing.flush()?;
            let file = hashing
                .inner
                .into_inner()
                .map_err(|e| DedupError::Io(e.into_error()))?;
            file.sync_all()?;
            Ok(Sealed {
                sha256: hashing.hasher.finalize().into(),
                size: hashing.size,
            })
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(output);
        }
        result
    }
}

/// The unlocked identities of a destination. It holds secrets: never logged.
#[derive(Clone)]
pub struct Opener {
    identities: Vec<age::x25519::Identity>,
}

impl std::fmt::Debug for Opener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Opener({} keys, <redacted>)", self.identities.len())
    }
}

impl Opener {
    /// From the text of an `age` identity file (`AGE-SECRET-KEY-1…` lines; comments and
    /// blank lines skipped).
    pub fn from_identity_file(text: &str) -> Result<Self> {
        let mut identities = Vec::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            identities.push(
                age::x25519::Identity::from_str(line)
                    .map_err(|_| DedupError::Invalid("not an age identity".into()))?,
            );
        }
        if identities.is_empty() {
            return Err(DedupError::Invalid("the identity has no key".into()));
        }
        Ok(Self { identities })
    }

    fn open<R: Read>(&self, input: R) -> Result<age::stream::StreamReader<R>> {
        age::Decryptor::new(input)
            .map_err(|e| decrypt_error(&e))?
            .decrypt(self.identities.iter().map(|i| i as &dyn age::Identity))
            .map_err(|e| decrypt_error(&e))
    }

    /// Decrypts a whole (small) object.
    pub fn open_bytes(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        let mut reader = self.open(sealed)?;
        let mut out = Vec::with_capacity(sealed.len());
        reader
            .read_to_end(&mut out)
            .map_err(|e| DedupError::Decrypt(e.to_string()))?;
        Ok(out)
    }

    /// Decrypts the file `input` into `output` (created; removed on error).
    pub fn open_file(&self, input: &Path, output: &Path) -> Result<u64> {
        let result = (|| {
            let mut reader = self.open(BufReader::with_capacity(
                BUFFER,
                std::fs::File::open(input)?,
            ))?;
            let mut out = BufWriter::with_capacity(BUFFER, std::fs::File::create(output)?);
            let n = io::copy(&mut reader, &mut out).map_err(|e| {
                if e.kind() == io::ErrorKind::InvalidData {
                    DedupError::Decrypt(e.to_string())
                } else {
                    DedupError::Io(e)
                }
            })?;
            out.into_inner()
                .map_err(|e| DedupError::Io(e.into_error()))?
                .sync_all()?;
            Ok(n)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(output);
        }
        result
    }

    /// Decrypts `len` bytes of plaintext from `offset` of an encrypted file, reading only
    /// its header and the chunks that hold them (`input` may be a [`SparseReader`] with
    /// just those bytes, see [`Window`]).
    pub fn read_range<R: Read + Seek>(&self, input: R, offset: u64, len: u64) -> Result<Vec<u8>> {
        let mut reader = self.open(input)?;
        // `age` checks the length of the whole file when it seeks to a chunk boundary;
        // one byte before it keeps the read within the window.
        let start = Window::seek_start(offset);
        reader
            .seek(SeekFrom::Start(start))
            .map_err(|e| DedupError::Decrypt(e.to_string()))?;
        let total = usize::try_from(offset - start + len)
            .map_err(|_| DedupError::Invalid("range too large".into()))?;
        let mut out = vec![0u8; total];
        reader.read_exact(&mut out).map_err(|e| {
            if e.kind() == io::ErrorKind::UnexpectedEof {
                DedupError::corrupt("encrypted object", "the range is past its end")
            } else {
                DedupError::Decrypt(e.to_string())
            }
        })?;
        out.drain(..usize::try_from(offset - start).unwrap_or(0));
        Ok(out)
    }
}

/// Where the body of an `age` file starts, from a prefix of the file: after the header
/// (its last line is `--- <mac>`) and the 16-byte nonce. `None` if the prefix does not
/// hold the whole header.
pub fn body_start(prefix: &[u8]) -> Option<u64> {
    let mut at = 0;
    while let Some(i) = prefix.get(at..)?.windows(4).position(|w| w == b"--- ") {
        let line = at + i;
        if line == 0 || prefix.get(line - 1) == Some(&b'\n') {
            let end = prefix.get(line..)?.iter().position(|b| *b == b'\n')?;
            return Some((line + end + 1) as u64 + NONCE);
        }
        at = line + 4;
    }
    None
}

/// The bytes of an encrypted file that decrypting a range of its plaintext needs: the
/// header and nonce (`0..body`) and the sealed chunks `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub body: u64,
    pub start: u64,
    pub end: u64,
}

impl Window {
    /// Where [`Opener::read_range`] seeks to read from `offset`.
    const fn seek_start(offset: u64) -> u64 {
        if offset > 0 && offset.is_multiple_of(PLAIN_CHUNK) {
            offset - 1
        } else {
            offset
        }
    }

    /// The window of `len` bytes of plaintext from `offset` in a file of `size` bytes
    /// whose body starts at `body`.
    pub fn of(body: u64, offset: u64, len: u64, size: u64) -> Self {
        let first = Self::seek_start(offset) / PLAIN_CHUNK;
        let last = (offset + len.max(1) - 1) / PLAIN_CHUNK;
        Self {
            body,
            start: (body + first * SEALED_CHUNK).min(size),
            end: (body + (last + 1) * SEALED_CHUNK).min(size),
        }
    }
}

/// A [`Read`] + [`Seek`] over the few parts of an encrypted file that were fetched (its
/// header and the chunks of a range): reading anything else is an error. Its length is the
/// one of the whole file.
#[derive(Debug, Default)]
pub struct SparseReader {
    size: u64,
    parts: Vec<(u64, Vec<u8>)>,
    pos: u64,
}

impl SparseReader {
    /// A file of `size` bytes.
    pub fn new(size: u64) -> Self {
        Self {
            size,
            parts: Vec::new(),
            pos: 0,
        }
    }

    /// The bytes of the file from `offset`.
    pub fn with_part(mut self, offset: u64, bytes: Vec<u8>) -> Self {
        self.parts.push((offset, bytes));
        self
    }
}

impl Read for SparseReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let pos = self.pos;
        let part = self
            .parts
            .iter()
            .find(|(at, bytes)| *at <= pos && pos < at + bytes.len() as u64)
            .ok_or_else(|| {
                io::Error::other(format!(
                    "byte {pos} of the encrypted object was not fetched"
                ))
            })?;
        let from = usize::try_from(pos - part.0).map_err(io::Error::other)?;
        let available = part.1.get(from..).unwrap_or_default();
        let n = available.len().min(buf.len());
        buf[..n].copy_from_slice(&available[..n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SparseReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.size.checked_add_signed(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        self.pos = target;
        Ok(target)
    }
}

/// A sibling path for the sealed copy of `path` (`<path>.age`).
pub fn sealed_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(crate::repo::AGE_SUFFIX);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> (Sealer, Opener, String) {
        let identity = age::x25519::Identity::generate();
        let recipient = identity.to_public().to_string();
        let text = {
            use age::secrecy::ExposeSecret;
            identity.to_string().expose_secret().to_owned()
        };
        (
            Sealer::new([recipient.as_str()]).unwrap(),
            Opener::from_identity_file(&format!("# a comment\n{text}\n")).unwrap(),
            recipient,
        )
    }

    fn noise(len: usize) -> Vec<u8> {
        let mut state = 0x1234_5678_u64;
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 33) as u8
            })
            .collect()
    }

    #[test]
    fn bytes_round_trip_and_other_keys_cannot_open() {
        let (sealer, opener, _) = keys();
        let sealed = sealer.seal_bytes(b"hola").unwrap();
        assert!(sealed.starts_with(b"age-encryption.org/v1\n"));
        assert_eq!(opener.open_bytes(&sealed).unwrap(), b"hola");
        let (_, other, _) = keys();
        assert!(matches!(
            other.open_bytes(&sealed),
            Err(DedupError::Decrypt(_))
        ));
        assert!(format!("{opener:?}").contains("redacted"));
    }

    #[test]
    fn files_round_trip_with_the_hash_of_the_sealed_file() {
        let (sealer, opener, _) = keys();
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("p");
        let data = noise(300_000);
        std::fs::write(&plain, &data).unwrap();
        let out = sealed_path(&plain);
        let sealed = sealer.seal_file(&plain, &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(sealed.size, bytes.len() as u64);
        assert_eq!(sealed.sha256, <[u8; 32]>::from(Sha256::digest(&bytes)));
        let back = dir.path().join("b");
        assert_eq!(opener.open_file(&out, &back).unwrap(), data.len() as u64);
        assert_eq!(std::fs::read(&back).unwrap(), data);
    }

    #[test]
    fn ranges_read_only_their_window() {
        let (sealer, opener, _) = keys();
        // 4 full chunks and a short last one.
        let data = noise(4 * PLAIN_CHUNK as usize + 1234);
        let sealed = sealer.seal_bytes(&data).unwrap();
        let size = sealed.len() as u64;
        let body = body_start(&sealed[..HEADER_PROBE as usize]).unwrap();
        assert_eq!(size, body + 4 * SEALED_CHUNK + 1234 + 16);
        let cases: &[(u64, u64)] = &[
            (0, 1),
            (0, 200),
            (10, PLAIN_CHUNK),
            (PLAIN_CHUNK - 1, 2),
            (PLAIN_CHUNK, 5),
            (2 * PLAIN_CHUNK, PLAIN_CHUNK),
            (3 * PLAIN_CHUNK + 100, PLAIN_CHUNK + 1000),
            (4 * PLAIN_CHUNK, 1234),
            (4 * PLAIN_CHUNK + 1233, 1),
            (0, data.len() as u64),
        ];
        for &(offset, len) in cases {
            let w = Window::of(body, offset, len, size);
            let reader = SparseReader::new(size)
                .with_part(0, sealed[..body as usize].to_vec())
                .with_part(w.start, sealed[w.start as usize..w.end as usize].to_vec());
            let got = opener.read_range(reader, offset, len).unwrap();
            let want = &data[offset as usize..(offset + len) as usize];
            assert_eq!(got, want, "offset {offset} len {len}");
            // The same through the whole file.
            let got = opener
                .read_range(io::Cursor::new(&sealed), offset, len)
                .unwrap();
            assert_eq!(got, want);
        }
        // Past the end, or a byte that was not fetched: errors, never wrong data.
        assert!(
            opener
                .read_range(io::Cursor::new(&sealed), data.len() as u64 - 1, 5)
                .is_err()
        );
        let w = Window::of(body, 0, 10, size);
        let partial = SparseReader::new(size)
            .with_part(0, sealed[..body as usize].to_vec())
            .with_part(w.start, sealed[w.start as usize..w.end as usize].to_vec());
        assert!(opener.read_range(partial, PLAIN_CHUNK * 2, 10).is_err());
    }

    #[test]
    fn a_tampered_chunk_fails() {
        let (sealer, opener, _) = keys();
        let data = noise(3 * PLAIN_CHUNK as usize);
        let mut sealed = sealer.seal_bytes(&data).unwrap();
        let body = body_start(&sealed).unwrap() as usize;
        sealed[body + SEALED_CHUNK as usize + 7] ^= 1;
        assert!(
            opener.read_range(io::Cursor::new(&sealed), 5, 10).is_ok(),
            "the first chunk is untouched"
        );
        assert!(
            opener
                .read_range(io::Cursor::new(&sealed), PLAIN_CHUNK + 5, 10)
                .is_err()
        );
        assert!(opener.open_bytes(&sealed).is_err());
    }

    #[test]
    fn the_body_starts_after_the_header_and_the_nonce() {
        let (sealer, _, _) = keys();
        let sealed = sealer.seal_bytes(b"").unwrap();
        let body = body_start(&sealed).unwrap();
        assert_eq!(sealed.len() as u64, body + 16, "an empty body is one tag");
        assert_eq!(body_start(&sealed[..20]), None);
        assert!(Sealer::new(std::iter::empty::<&str>()).is_err());
        assert!(Sealer::new(["nope"]).is_err());
    }
}
