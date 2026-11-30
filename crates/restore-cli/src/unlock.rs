//! Opening an encrypted destination (SDD §16.1, §16.4): the password or the recovery key
//! opens the identity of `.arka/keys/`; the identity opens every object and `key.age`
//! (the deduplication keys, for the HMAC of each chunk).

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;

use arka_dedup::crypto::Opener;
use arka_dedup::repo::{KEY_FILE, KeyFile};
use arka_dedup::{KeyId, Keys};

use crate::args::SecretSources;
use crate::error::{CliError, Result, io};
use crate::repo::{IDENTITY_FILE, RECOVERY_IDENTITY_FILE, Repository};
use crate::words;

/// Environment variable with the password (for scripts).
pub const PASSWORD_ENV: &str = "ARKA_RESTORE_PASSWORD";
/// Environment variable with the recovery key (for scripts).
pub const RECOVERY_KEY_ENV: &str = "ARKA_RESTORE_RECOVERY_KEY";

/// Highest scrypt work factor accepted (`log2(N)`). Arka calibrates ~1 s on the computer
/// that encrypted; a slower one must still open it.
const MAX_WORK_FACTOR: u8 = 30;

/// How many times the terminal asks before giving up.
const ATTEMPTS: usize = 3;

/// The keys of an unlocked destination. It holds secrets: never printed.
pub struct Unlocked {
    pub opener: Opener,
    /// The deduplication keys of `key.age`, by epoch (empty: none could be read).
    pub keys: HashMap<KeyId, Keys>,
}

impl std::fmt::Debug for Unlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Unlocked({} keys, <redacted>)", self.keys.len())
    }
}

/// A secret the user gave.
enum Secret {
    Password(String),
    RecoveryKey(String),
}

impl Secret {
    /// What the user typed: the recovery key if it has many words.
    fn typed(text: String) -> Self {
        if words::looks_like_recovery_key(&text) {
            Self::RecoveryKey(text)
        } else {
            Self::Password(text)
        }
    }
}

fn first_line(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path).map_err(|e| io(path.display(), &e))?;
    Ok(text.lines().next().unwrap_or_default().to_owned())
}

/// Opens the identity of the destination with a secret.
fn open_identity(repo: &Repository, secret: &Secret) -> Result<Opener> {
    let (file, passphrase) = match secret {
        Secret::Password(p) => (IDENTITY_FILE, p.clone()),
        Secret::RecoveryKey(k) => (
            RECOVERY_IDENTITY_FILE,
            words::normalize(k).ok_or_else(|| {
                CliError::Password(
                    "la clave de recuperación no es válida: tienen que ser las 24 palabras de \
                     la hoja de recuperación, en orden"
                        .into(),
                )
            })?,
        ),
    };
    let path = repo.path(file);
    let sealed = fs::read(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CliError::other(format!(
                "falta {} (sin ella no se pueden descifrar las copias)",
                path.display()
            ))
        } else {
            io(path.display(), &e)
        }
    })?;
    let mut identity = age::scrypt::Identity::new(age::secrecy::SecretString::from(passphrase));
    identity.set_max_work_factor(MAX_WORK_FACTOR);
    let plain = age::decrypt(&identity, &sealed).map_err(|e| match e {
        age::DecryptError::DecryptionFailed
        | age::DecryptError::KeyDecryptionFailed
        | age::DecryptError::NoMatchingKeys => CliError::Password(match secret {
            Secret::Password(_) => "contraseña incorrecta".into(),
            Secret::RecoveryKey(_) => "la clave de recuperación no abre este destino".into(),
        }),
        age::DecryptError::ExcessiveWork { .. } => CliError::other(format!(
            "{} pide demasiado trabajo de scrypt para este equipo",
            path.display()
        )),
        other => CliError::damaged(format!("{} está dañado: {other}", path.display())),
    })?;
    let text = String::from_utf8(plain)
        .map_err(|_| CliError::damaged(format!("{} no es una identidad", path.display())))?;
    Opener::from_identity_file(&text)
        .map_err(|_| CliError::damaged(format!("{} no es una identidad", path.display())))
}

/// Asks the terminal for the password (without echo).
fn prompt() -> Result<Secret> {
    let mut stderr = std::io::stderr();
    let _ = writeln!(
        stderr,
        "Este destino está cifrado. Escribe su contraseña (o las 24 palabras de la clave de \
         recuperación)."
    );
    let typed = rpassword::prompt_password("Contraseña: ").map_err(|e| {
        CliError::Password(format!(
            "no se puede pedir la contraseña ({e}): usa --password-file, \
             --recovery-key-file o la variable {PASSWORD_ENV}"
        ))
    })?;
    Ok(Secret::typed(
        typed.trim_end_matches(['\r', '\n']).to_owned(),
    ))
}

/// The identity of the destination, from the first source given (or the terminal).
fn opener(repo: &Repository, sources: &SecretSources) -> Result<Opener> {
    if let Some(path) = &sources.identity {
        let text = fs::read_to_string(path).map_err(|e| io(path.display(), &e))?;
        return Opener::from_identity_file(&text).map_err(|_| {
            CliError::Password(format!(
                "{} no es una identidad de age (AGE-SECRET-KEY-1…)",
                path.display()
            ))
        });
    }
    let given = if let Some(path) = &sources.recovery_key_file {
        let text = fs::read_to_string(path).map_err(|e| io(path.display(), &e))?;
        Some(Secret::RecoveryKey(text))
    } else if let Some(path) = &sources.password_file {
        Some(Secret::typed(first_line(path)?))
    } else if let Ok(key) = std::env::var(RECOVERY_KEY_ENV) {
        Some(Secret::RecoveryKey(key))
    } else if let Ok(password) = std::env::var(PASSWORD_ENV) {
        Some(Secret::typed(password))
    } else {
        None
    };
    if let Some(secret) = given {
        return open_identity(repo, &secret);
    }
    let mut last = None;
    for _ in 0..ATTEMPTS {
        let secret = prompt()?;
        match open_identity(repo, &secret) {
            Ok(opener) => return Ok(opener),
            Err(e @ CliError::Password(_)) => {
                eprintln!("{e}");
                last = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| CliError::Password("contraseña incorrecta".into())))
}

/// Whether the user gave a secret on the command line or in the environment (the terminal
/// is not asked).
#[must_use]
pub fn secret_given(sources: &SecretSources) -> bool {
    sources.identity.is_some()
        || sources.recovery_key_file.is_some()
        || sources.password_file.is_some()
        || std::env::var_os(PASSWORD_ENV).is_some()
        || std::env::var_os(RECOVERY_KEY_ENV).is_some()
}

/// Unlocks the destination: its identity and the deduplication keys of `key.age`.
pub fn unlock(repo: &Repository, sources: &SecretSources) -> Result<Unlocked> {
    let opener = opener(repo, sources)?;
    let mut keys = HashMap::new();
    let key_file = repo.path(KEY_FILE);
    if key_file.is_file() {
        let read = fs::read(&key_file)
            .map_err(|e| io(key_file.display(), &e))
            .and_then(|sealed| {
                opener.open_bytes(&sealed).map_err(|e| {
                    CliError::damaged(format!("{} no se descifra: {e}", key_file.display()))
                })
            })
            .and_then(|plain| {
                KeyFile::from_json(&plain)
                    .and_then(|f| f.keys())
                    .map_err(|e| CliError::damaged(format!("{}: {e}", key_file.display())))
            });
        match read {
            Ok(list) => {
                for key in list {
                    let derived = key.derive();
                    keys.insert(derived.key_id(), derived);
                }
            }
            // The data can still be restored: zstd checks each chunk and SHA-256 each file.
            Err(e) => eprintln!("Aviso: {e}; no se comprobará el HMAC de cada fragmento."),
        }
    }
    Ok(Unlocked { opener, keys })
}
