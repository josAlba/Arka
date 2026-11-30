//! [`Encryptor`] over [`age`](https://age-encryption.org) (SDD §16.1, ADR-011 §7).
//!
//! - Keys: X25519 identities. A destination's identity file holds one `AGE-SECRET-KEY-1…`
//!   line per key (the newest first), so `age -d -i identity.txt` opens every copy it ever
//!   made.
//! - Sealed identities: `age` with a passphrase (scrypt), the same as `age -p`: the CLI opens
//!   them with the password or the 24 words of the recovery key.
//! - Copies: encrypted in streaming to the **public** key; no password involved.
//! - All the CPU work runs in `spawn_blocking`.

mod recovery;

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use arka_application::storage::crypto::{
    CryptoError, Encryptor, MetaMacKey, NewKey, UnlockedIdentity,
};
use arka_domain::shared::Sha256;
use arka_domain::storage::{AgeRecipient, KeyId};
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use sha2::Digest as _;

pub use recovery::{generate as generate_recovery_key, normalize as normalize_recovery_key};

const BUFFER: usize = 256 * 1024;

/// The id of a key: the first 16 hex characters of the SHA-256 of its public key.
#[must_use]
pub fn key_id_of(recipient: &str) -> String {
    let digest = sha2::Sha256::digest(recipient.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

fn to_age(secret: &SecretString) -> age::secrecy::SecretString {
    age::secrecy::SecretString::from(secret.expose_secret().to_owned())
}

/// The X25519 identities of an identity file (comments and blank lines skipped).
fn identities(identity: &UnlockedIdentity) -> Result<Vec<age::x25519::Identity>, CryptoError> {
    let mut out = Vec::new();
    for line in identity.secret().expose_secret().lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        out.push(
            age::x25519::Identity::from_str(line)
                .map_err(|_| CryptoError::Malformed("not an age identity".into()))?,
        );
    }
    if out.is_empty() {
        return Err(CryptoError::Malformed("the identity has no key".into()));
    }
    Ok(out)
}

fn decrypt_error(e: &age::DecryptError) -> CryptoError {
    match e {
        age::DecryptError::NoMatchingKeys
        | age::DecryptError::DecryptionFailed
        | age::DecryptError::KeyDecryptionFailed => CryptoError::WrongPassword,
        age::DecryptError::Io(e) => CryptoError::Io(e.to_string()),
        other => CryptoError::Malformed(other.to_string()),
    }
}

fn io_error(e: &io::Error, path: &Path) -> CryptoError {
    CryptoError::Io(format!("{}: {e}", path.display()))
}

fn hex(digest: &[u8]) -> Result<Sha256, CryptoError> {
    let text: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    Sha256::new(text).map_err(|e| CryptoError::Internal(e.to_string()))
}

/// A writer that hashes what goes through it.
struct Hashing<W> {
    inner: W,
    hasher: sha2::Sha256,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(buf.get(..n).unwrap_or_default());
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Writes to a temporary name next to `output` and renames it when complete (nothing
/// half-written with the final name); removed on error.
fn atomically<T>(
    output: &Path,
    write: impl FnOnce(File) -> Result<(T, File), CryptoError>,
) -> Result<T, CryptoError> {
    let mut tmp = output.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let result = (|| {
        let file = File::create(&tmp).map_err(|e| io_error(&e, &tmp))?;
        let (value, file) = write(file)?;
        file.sync_all().map_err(|e| io_error(&e, &tmp))?;
        std::fs::rename(&tmp, output).map_err(|e| io_error(&e, output))?;
        Ok(value)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn encrypt_blocking(to: &str, input: &Path, output: &Path) -> Result<Sha256, CryptoError> {
    let recipient =
        age::x25519::Recipient::from_str(to).map_err(|e| CryptoError::Malformed(e.to_string()))?;
    let source = File::open(input).map_err(|e| io_error(&e, input))?;
    atomically(output, |file| {
        let hashing = Hashing {
            inner: BufWriter::with_capacity(BUFFER, file),
            hasher: sha2::Sha256::new(),
        };
        let encryptor =
            age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))
                .map_err(|e| CryptoError::Internal(e.to_string()))?;
        let mut writer = encryptor
            .wrap_output(hashing)
            .map_err(|e| io_error(&e, output))?;
        io::copy(&mut BufReader::with_capacity(BUFFER, source), &mut writer)
            .map_err(|e| io_error(&e, input))?;
        let mut hashing = writer.finish().map_err(|e| io_error(&e, output))?;
        hashing.flush().map_err(|e| io_error(&e, output))?;
        let digest = hex(&hashing.hasher.finalize())?;
        let file = hashing
            .inner
            .into_inner()
            .map_err(|e| io_error(e.error(), output))?;
        Ok((digest, file))
    })
}

fn decrypt_blocking(
    with: &[age::x25519::Identity],
    input: &Path,
    output: &Path,
) -> Result<Sha256, CryptoError> {
    let source = File::open(input).map_err(|e| io_error(&e, input))?;
    let decryptor = age::Decryptor::new_buffered(BufReader::with_capacity(BUFFER, source))
        .map_err(|e| decrypt_error(&e))?;
    let mut reader = decryptor
        .decrypt(with.iter().map(|i| i as &dyn age::Identity))
        .map_err(|e| match e {
            age::DecryptError::NoMatchingKeys => {
                CryptoError::Malformed("no key of this destination opens the copy".into())
            }
            other => decrypt_error(&other),
        })?;
    atomically(output, |file| {
        let mut hashing = Hashing {
            inner: BufWriter::with_capacity(BUFFER, file),
            hasher: sha2::Sha256::new(),
        };
        // A damaged chunk fails here (each chunk is authenticated).
        io::copy(&mut reader, &mut hashing)
            .map_err(|e| CryptoError::Malformed(format!("{}: {e}", input.display())))?;
        hashing.flush().map_err(|e| io_error(&e, output))?;
        let digest = hex(&hashing.hasher.finalize())?;
        let file = hashing
            .inner
            .into_inner()
            .map_err(|e| io_error(e.error(), output))?;
        Ok((digest, file))
    })
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, CryptoError> + Send + 'static,
) -> Result<T, CryptoError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CryptoError::Internal(format!("encryption task failed: {e}")))?
}

/// See the module docs.
#[derive(Debug, Clone, Copy, Default)]
pub struct AgeEncryptor {
    /// `log2(N)` of scrypt when sealing (`None`: age's calibrated ~1 s). Tests lower it.
    work_factor: Option<u8>,
}

impl AgeEncryptor {
    #[must_use]
    pub const fn new() -> Self {
        Self { work_factor: None }
    }

    /// A faster (weaker) scrypt, for tests.
    #[must_use]
    pub const fn with_work_factor(log_n: u8) -> Self {
        Self {
            work_factor: Some(log_n),
        }
    }
}

#[async_trait]
impl Encryptor for AgeEncryptor {
    fn recovery_key(&self) -> SecretString {
        recovery::generate()
    }

    fn normalize_recovery_key(&self, raw: &SecretString) -> Result<SecretString, CryptoError> {
        recovery::normalize(raw)
    }

    fn random_secret(&self) -> SecretString {
        let mut bytes = [0u8; 32];
        if getrandom::getrandom(&mut bytes).is_err() {
            // Never happens on the supported systems; a new X25519 key is random too.
            let key = age::x25519::Identity::generate();
            let digest = sha2::Sha256::digest(key.to_string().expose_secret().as_bytes());
            bytes.copy_from_slice(&digest);
        }
        SecretString::from(bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
    }

    async fn new_key(&self) -> Result<NewKey, CryptoError> {
        blocking(|| {
            let identity = age::x25519::Identity::generate();
            let recipient = identity.to_public().to_string();
            Ok(NewKey {
                key: KeyId::new(key_id_of(&recipient))
                    .map_err(|e| CryptoError::Internal(e.to_string()))?,
                recipient: AgeRecipient::new(&recipient)
                    .map_err(|e| CryptoError::Internal(e.to_string()))?,
                identity: UnlockedIdentity::new(SecretString::from(
                    identity.to_string().expose_secret().to_owned(),
                )),
            })
        })
        .await
    }

    fn keys_of(
        &self,
        identity: &UnlockedIdentity,
    ) -> Result<Vec<(KeyId, AgeRecipient)>, CryptoError> {
        identities(identity)?
            .iter()
            .map(|i| {
                let recipient = i.to_public().to_string();
                Ok((
                    KeyId::new(key_id_of(&recipient))
                        .map_err(|e| CryptoError::Internal(e.to_string()))?,
                    AgeRecipient::new(&recipient)
                        .map_err(|e| CryptoError::Internal(e.to_string()))?,
                ))
            })
            .collect()
    }

    fn combine(&self, newest: &UnlockedIdentity, older: &UnlockedIdentity) -> UnlockedIdentity {
        let mut lines: Vec<&str> = Vec::new();
        for line in newest
            .secret()
            .expose_secret()
            .lines()
            .chain(older.secret().expose_secret().lines())
        {
            let line = line.trim();
            if line.starts_with("AGE-SECRET-KEY-") && !lines.contains(&line) {
                lines.push(line);
            }
        }
        let mut text =
            String::from("# Arka · identidad del destino (la clave más nueva primero)\n");
        for line in lines {
            text.push_str(line);
            text.push('\n');
        }
        UnlockedIdentity::new(SecretString::from(text))
    }

    async fn seal_identity(
        &self,
        identity: &UnlockedIdentity,
        passphrase: &SecretString,
    ) -> Result<Vec<u8>, CryptoError> {
        let (text, passphrase, work) = (
            to_age(identity.secret()),
            to_age(passphrase),
            self.work_factor,
        );
        blocking(move || {
            let mut recipient = age::scrypt::Recipient::new(passphrase);
            if let Some(log_n) = work {
                recipient.set_work_factor(log_n);
            }
            age::encrypt(&recipient, text.expose_secret().as_bytes())
                .map_err(|e| CryptoError::Internal(e.to_string()))
        })
        .await
    }

    async fn open_identity(
        &self,
        sealed: &[u8],
        passphrase: &SecretString,
    ) -> Result<UnlockedIdentity, CryptoError> {
        let (sealed, passphrase) = (sealed.to_vec(), to_age(passphrase));
        blocking(move || {
            let identity = age::scrypt::Identity::new(passphrase);
            let plain = age::decrypt(&identity, &sealed).map_err(|e| decrypt_error(&e))?;
            let text = String::from_utf8(plain)
                .map_err(|_| CryptoError::Malformed("the identity is not UTF-8".into()))?;
            let unlocked = UnlockedIdentity::new(SecretString::from(text));
            identities(&unlocked)?;
            Ok(unlocked)
        })
        .await
    }

    async fn encrypt_file(
        &self,
        to: &AgeRecipient,
        input: &Path,
        output: &Path,
    ) -> Result<Sha256, CryptoError> {
        let (to, input, output) = (
            to.as_str().to_owned(),
            input.to_path_buf(),
            output.to_path_buf(),
        );
        blocking(move || encrypt_blocking(&to, &input, &output)).await
    }

    async fn decrypt_file(
        &self,
        with: &UnlockedIdentity,
        input: &Path,
        output: &Path,
    ) -> Result<Sha256, CryptoError> {
        let keys = identities(with)?;
        let (input, output) = (input.to_path_buf(), output.to_path_buf());
        blocking(move || decrypt_blocking(&keys, &input, &output)).await
    }

    async fn encrypt_bytes(
        &self,
        to: &AgeRecipient,
        bytes: Vec<u8>,
    ) -> Result<Vec<u8>, CryptoError> {
        let to = to.as_str().to_owned();
        blocking(move || {
            let recipient = age::x25519::Recipient::from_str(&to)
                .map_err(|e| CryptoError::Malformed(e.to_string()))?;
            age::encrypt(&recipient, &bytes).map_err(|e| CryptoError::Internal(e.to_string()))
        })
        .await
    }

    async fn decrypt_bytes(
        &self,
        with: &UnlockedIdentity,
        bytes: Vec<u8>,
    ) -> Result<Vec<u8>, CryptoError> {
        let keys = identities(with)?;
        blocking(move || {
            let decryptor =
                age::Decryptor::new_buffered(&bytes[..]).map_err(|e| decrypt_error(&e))?;
            let mut reader = decryptor
                .decrypt(keys.iter().map(|i| i as &dyn age::Identity))
                .map_err(|e| decrypt_error(&e))?;
            let mut out = Vec::new();
            reader
                .read_to_end(&mut out)
                .map_err(|e| CryptoError::Malformed(e.to_string()))?;
            Ok(out)
        })
        .await
    }

    fn meta_mac_keys(&self, identity: &UnlockedIdentity) -> Vec<MetaMacKey> {
        arka_dedup::meta_mac::mac_keys(identity.secret().expose_secret())
            .iter()
            .map(|k| MetaMacKey::new(SecretString::from(k.to_hex())))
            .collect()
    }

    fn meta_mac(&self, key: &MetaMacKey, name: &str, bytes: &[u8]) -> String {
        arka_dedup::meta_mac::MetaMacKey::from_hex(key.secret().expose_secret())
            .map(|k| arka_dedup::meta_mac::mac(&k, name, bytes))
            // A key that is not hex (a damaged keychain entry) authenticates nothing: the
            // MAC will not check and the recovery says so.
            .unwrap_or_default()
    }

    fn verify_meta_mac(
        &self,
        identity: &UnlockedIdentity,
        name: &str,
        bytes: &[u8],
        mac: &[u8],
    ) -> bool {
        let keys = arka_dedup::meta_mac::mac_keys(identity.secret().expose_secret());
        arka_dedup::meta_mac::verify(&keys, name, bytes, mac)
    }
}

#[cfg(test)]
mod tests;
