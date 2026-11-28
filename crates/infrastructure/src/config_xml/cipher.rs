//! Sealing of the secrets of a configuration file with [`age`](https://age-encryption.org)
//! (SDD §9.5): a random X25519 identity is encrypted **once** with the password (scrypt, the
//! slow part) and kept in `<encryption key="…">`; every secret is encrypted to that
//! identity (fast). A wrong password fails when the identity is opened. Everything travels
//! in base64. Anyone with the password and the `age` CLI can open them too.

use std::str::FromStr;

use arka_application::ops::ports::{CipherError, ConfigCipher, SecretSeal};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use secrecy::{ExposeSecret, SecretString};

/// Seals the secrets of one file.
struct AgeSeal {
    identity: age::x25519::Identity,
}

impl SecretSeal for AgeSeal {
    fn seal(&self, secret: &SecretString) -> Result<String, CipherError> {
        let sealed = age::encrypt(
            &self.identity.to_public(),
            secret.expose_secret().as_bytes(),
        )
        .map_err(|e| CipherError::Internal(e.to_string()))?;
        Ok(STANDARD.encode(sealed))
    }

    fn open(&self, sealed: &str) -> Result<SecretString, CipherError> {
        let bytes = STANDARD
            .decode(sealed.trim())
            .map_err(|e| CipherError::Malformed(e.to_string()))?;
        let plain = age::decrypt(&self.identity, &bytes).map_err(|e| match e {
            age::DecryptError::NoMatchingKeys
            | age::DecryptError::DecryptionFailed
            | age::DecryptError::KeyDecryptionFailed => CipherError::WrongPassword,
            other => CipherError::Malformed(other.to_string()),
        })?;
        String::from_utf8(plain)
            .map(SecretString::from)
            .map_err(|_| CipherError::Malformed("a secret is not UTF-8".into()))
    }
}

/// [`ConfigCipher`] over `age` (scrypt for the password, X25519 for the secrets). The scrypt
/// work runs off the async runtime.
#[derive(Debug, Clone, Copy, Default)]
pub struct AgeConfigCipher {
    /// `log2(N)` of scrypt for new files (`None`: age's calibrated ~1 s). Tests lower it.
    work_factor: Option<u8>,
}

impl AgeConfigCipher {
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

fn age_secret(password: &SecretString) -> age::secrecy::SecretString {
    age::secrecy::SecretString::from(password.expose_secret().to_owned())
}

#[async_trait]
impl ConfigCipher for AgeConfigCipher {
    async fn create(
        &self,
        password: &SecretString,
    ) -> Result<(Box<dyn SecretSeal>, String), CipherError> {
        let password = age_secret(password);
        let work = self.work_factor;
        tokio::task::spawn_blocking(move || {
            let identity = age::x25519::Identity::generate();
            let mut recipient = age::scrypt::Recipient::new(password);
            if let Some(log_n) = work {
                recipient.set_work_factor(log_n);
            }
            let sealed_key =
                age::encrypt(&recipient, identity.to_string().expose_secret().as_bytes())
                    .map_err(|e| CipherError::Internal(e.to_string()))?;
            Ok((
                Box::new(AgeSeal { identity }) as Box<dyn SecretSeal>,
                STANDARD.encode(sealed_key),
            ))
        })
        .await
        .map_err(|e| CipherError::Internal(e.to_string()))?
    }

    async fn open(
        &self,
        sealed_key: &str,
        password: &SecretString,
    ) -> Result<Box<dyn SecretSeal>, CipherError> {
        let password = age_secret(password);
        let bytes = STANDARD
            .decode(sealed_key.trim())
            .map_err(|e| CipherError::Malformed(e.to_string()))?;
        tokio::task::spawn_blocking(move || {
            let identity = age::scrypt::Identity::new(password);
            let plain = age::decrypt(&identity, &bytes).map_err(|e| match e {
                age::DecryptError::NoMatchingKeys
                | age::DecryptError::DecryptionFailed
                | age::DecryptError::KeyDecryptionFailed => CipherError::WrongPassword,
                other => CipherError::Malformed(other.to_string()),
            })?;
            let text = String::from_utf8(plain)
                .map_err(|_| CipherError::Malformed("the key is not UTF-8".into()))?;
            let identity = age::x25519::Identity::from_str(text.trim())
                .map_err(|e| CipherError::Malformed(e.to_string()))?;
            Ok(Box::new(AgeSeal { identity }) as Box<dyn SecretSeal>)
        })
        .await
        .map_err(|e| CipherError::Internal(e.to_string()))?
    }
}
