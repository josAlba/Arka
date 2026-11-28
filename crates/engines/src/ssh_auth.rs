//! SSH user authentication shared by SFTP, exec, terminals and tunnels: password, private key
//! and the **SSH agent** (SDD §14.4, §16, RF-55).
//!
//! A private key without a stored passphrase is tried first from its file; when the file is
//! encrypted (it needs the passphrase) or missing, the identities of the agent are tried
//! instead (`SSH_AUTH_SOCK` on macOS and Linux; the OpenSSH agent pipe and then Pageant on
//! Windows), the one that matches `<key>.pub` first. With the agent the passphrase is never
//! asked for nor stored.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use russh::client::{self, Handle};
use russh::keys::agent::AgentIdentity;
use russh::keys::{PrivateKeyWithHashAlg, PublicKey};
use secrecy::{ExposeSecret, SecretString};

use crate::common::{EngineError, Result};
use crate::sftp::SftpAuth;

/// At most this many agent identities are offered (servers usually allow 6 attempts).
const MAX_AGENT_KEYS: usize = 5;

/// The pipe of the OpenSSH agent of Windows.
#[cfg(windows)]
pub const OPENSSH_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

/// Whether an SSH agent seems reachable (to say so in the import preview). It does not
/// connect: on Unix the socket of `SSH_AUTH_SOCK` must exist; on Windows the OpenSSH agent
/// pipe, or Pageant (assumed when the pipe is missing: it is only known by connecting).
#[must_use]
pub fn agent_available() -> bool {
    #[cfg(unix)]
    {
        std::env::var_os("SSH_AUTH_SOCK")
            .filter(|s| !s.is_empty())
            .is_some_and(|s| Path::new(&s).exists())
    }
    #[cfg(windows)]
    {
        Path::new(OPENSSH_AGENT_PIPE).exists()
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

/// Authenticates `user` on `handle`. `Ok(false)`: the server refused every method tried.
pub async fn authenticate<H>(handle: &mut Handle<H>, user: &str, auth: &SftpAuth) -> Result<bool>
where
    H: client::Handler,
{
    match auth {
        SftpAuth::Password(pw) => Ok(handle
            .authenticate_password(user.to_owned(), pw.expose_secret())
            .await
            .map_err(map_auth_err)?
            .success()),
        SftpAuth::PrivateKey { path, passphrase } => {
            match load_key(path.clone(), passphrase.clone()).await {
                Ok(key) => {
                    let hash = handle
                        .best_supported_rsa_hash()
                        .await
                        .map_err(map_auth_err)?
                        .flatten();
                    let ok = handle
                        .authenticate_publickey(
                            user.to_owned(),
                            PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                        )
                        .await
                        .map_err(map_auth_err)?
                        .success();
                    if ok || passphrase.is_some() {
                        return Ok(ok);
                    }
                    // The key file was refused: the agent may hold another key.
                    with_agent(handle, user, path, None).await
                }
                Err(e) if passphrase.is_none() && agent_can_help(&e) => {
                    with_agent(handle, user, path, Some(e)).await
                }
                Err(e) => Err(e),
            }
        }
    }
}

/// An encrypted key without its passphrase, or a key file that is not on this computer.
fn agent_can_help(error: &EngineError) -> bool {
    match error {
        EngineError::NotFound(_) => true,
        EngineError::Auth(message) => message.contains(KEY_ENCRYPTED),
        _ => false,
    }
}

const KEY_ENCRYPTED: &str = "the private key is encrypted";

async fn load_key(
    path: PathBuf,
    passphrase: Option<SecretString>,
) -> Result<russh::keys::PrivateKey> {
    tokio::task::spawn_blocking(move || {
        russh::keys::load_secret_key(&path, passphrase.as_ref().map(|p| p.expose_secret())).map_err(
            |e| match e {
                russh::keys::Error::IO(io) => {
                    EngineError::from_io(&io, &path.display().to_string())
                }
                russh::keys::Error::KeyIsEncrypted => EngineError::Auth(format!(
                    "{KEY_ENCRYPTED} and no passphrase is stored; add it to the SSH agent \
                     (ssh-add) or save the passphrase"
                )),
                other => EngineError::Auth(format!("cannot load private key: {other}")),
            },
        )
    })
    .await?
}

/// The public key next to a private key file (`<key>.pub`), if readable.
fn sibling_public_key(path: &Path) -> Option<PublicKey> {
    let mut name = path.as_os_str().to_owned();
    name.push(".pub");
    russh::keys::load_public_key(PathBuf::from(name)).ok()
}

/// The identities to offer: the one of `preferred` first, at most [`MAX_AGENT_KEYS`].
#[must_use]
pub fn order_identities(
    identities: Vec<AgentIdentity>,
    preferred: Option<&PublicKey>,
) -> Vec<AgentIdentity> {
    let mut ordered = identities;
    if let Some(preferred) = preferred {
        ordered.sort_by_key(|id| u8::from(id.public_key().key_data() != preferred.key_data()));
    }
    ordered.truncate(MAX_AGENT_KEYS);
    ordered
}

/// Tries the identities of the agent. `original` is the error of the key file, returned
/// when no agent is reachable (the clearer message).
async fn with_agent<H>(
    handle: &mut Handle<H>,
    user: &str,
    key_path: &Path,
    original: Option<EngineError>,
) -> Result<bool>
where
    H: client::Handler,
{
    let preferred = {
        let path = key_path.to_path_buf();
        tokio::task::spawn_blocking(move || sibling_public_key(&path))
            .await
            .ok()
            .flatten()
    };
    let outcome = agent_attempt(handle, user, preferred.as_ref()).await;
    match (outcome, original) {
        (Ok(ok), _) => Ok(ok),
        (Err(agent), Some(original)) => {
            tracing::debug!(error = %agent, "ssh agent not usable");
            Err(original)
        }
        (Err(agent), None) => {
            tracing::debug!(error = %agent, "ssh agent not usable");
            Ok(false)
        }
    }
}

#[cfg(unix)]
async fn agent_attempt<H>(
    handle: &mut Handle<H>,
    user: &str,
    preferred: Option<&PublicKey>,
) -> Result<bool>
where
    H: client::Handler,
{
    let agent = russh::keys::agent::client::AgentClient::connect_env()
        .await
        .map_err(|e| EngineError::Auth(format!("ssh agent: {e}")))?;
    sign_with(handle, user, agent, preferred).await
}

#[cfg(windows)]
async fn agent_attempt<H>(
    handle: &mut Handle<H>,
    user: &str,
    preferred: Option<&PublicKey>,
) -> Result<bool>
where
    H: client::Handler,
{
    use russh::keys::agent::client::AgentClient;
    match AgentClient::connect_named_pipe(OPENSSH_AGENT_PIPE).await {
        Ok(agent) => sign_with(handle, user, agent, preferred).await,
        Err(_) => {
            let agent = AgentClient::connect_pageant()
                .await
                .map_err(|e| EngineError::Auth(format!("ssh agent (Pageant): {e}")))?;
            sign_with(handle, user, agent, preferred).await
        }
    }
}

#[cfg(not(any(unix, windows)))]
async fn agent_attempt<H>(
    _handle: &mut Handle<H>,
    _user: &str,
    _preferred: Option<&PublicKey>,
) -> Result<bool>
where
    H: client::Handler,
{
    Err(EngineError::Auth(
        "no ssh agent on this platform".to_owned(),
    ))
}

async fn sign_with<H, S>(
    handle: &mut Handle<H>,
    user: &str,
    mut agent: russh::keys::agent::client::AgentClient<S>,
    preferred: Option<&PublicKey>,
) -> Result<bool>
where
    H: client::Handler,
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let identities = agent
        .request_identities()
        .await
        .map_err(|e| EngineError::Auth(format!("ssh agent: {e}")))?;
    if identities.is_empty() {
        return Err(EngineError::Auth("the ssh agent holds no key".to_owned()));
    }
    let hash = handle
        .best_supported_rsa_hash()
        .await
        .map_err(map_auth_err)?
        .flatten();
    for identity in order_identities(identities, preferred) {
        let key = identity.public_key().into_owned();
        match handle
            .authenticate_publickey_with(user.to_owned(), key, hash, &mut agent)
            .await
        {
            Ok(result) if result.success() => return Ok(true),
            Ok(_) => {}
            Err(e) => tracing::debug!(error = %e, "ssh agent did not sign"),
        }
    }
    Ok(false)
}

fn map_auth_err(err: russh::Error) -> EngineError {
    use russh::Error as E;
    match err {
        E::IO(e) => EngineError::from_io(&e, "ssh"),
        E::ConnectionTimeout | E::KeepaliveTimeout | E::InactivityTimeout | E::Elapsed(_) => {
            EngineError::Timeout(err.to_string())
        }
        E::Disconnect | E::HUP | E::SendError | E::RecvError => {
            EngineError::Network(err.to_string())
        }
        E::NotAuthenticated | E::NoAuthMethod | E::UnsupportedAuthMethod => {
            EngineError::Auth(err.to_string())
        }
        other => EngineError::Auth(format!("ssh authentication: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_helps_with_encrypted_or_missing_keys_only() {
        assert!(agent_can_help(&EngineError::NotFound("~/.ssh/id".into())));
        assert!(agent_can_help(&EngineError::Auth(format!(
            "{KEY_ENCRYPTED} and no passphrase is stored"
        ))));
        assert!(!agent_can_help(&EngineError::Auth("bad key".into())));
        assert!(!agent_can_help(&EngineError::Network("x".into())));
    }

    /// A throwaway ed25519 key encrypted with the passphrase `secreto` (tests only).
    const ENCRYPTED: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAACmFlczI1Ni1jdHIAAAAGYmNyeXB0AAAAGAAAABC4wEjYEi
IA4pG4EzjOTth7AAAAGAAAAAEAAAAzAAAAC3NzaC1lZDI1NTE5AAAAIFaz+krIeSOBGxL4
bIUGeC5qu5vAW/WirjPMJ896rCJMAAAAkAlV4BDvSDwJGTf4PXOAgt886l6P5M01s2nNXx
QtXykOE+CfE/G4K8G6aheKjutYsc+W2o0YgnGgH+niOUf41HSGA4kvQhaIznoYexag0+8+
y3Y4zx+HSKHnLyy0ec7WvCwGS8cDt4KD+lbokVi22bg69ZxgQocpMrcqU81OAS38cQF/kO
8keUgUKc2boEzggA==
-----END OPENSSH PRIVATE KEY-----
";
    const PUB_A: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIFaz+krIeSOBGxL4bIUGeC5qu5vAW/WirjPMJ896rCJM";
    const PUB_B: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIN1qs+/p663q9dUzbkyPKvY89h+J2Sr0wphdxHQrsyh0";

    #[tokio::test]
    async fn an_encrypted_key_without_passphrase_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("id_ed25519");
        std::fs::write(&path, ENCRYPTED).unwrap();
        let err = load_key(path.clone(), None).await.unwrap_err();
        assert!(agent_can_help(&err), "{err}");
        assert!(
            load_key(path, Some(SecretString::from("secreto")))
                .await
                .is_ok()
        );
        let missing = load_key(dir.path().join("nope"), None).await.unwrap_err();
        assert!(agent_can_help(&missing), "{missing}");
    }

    #[test]
    fn identities_matching_the_key_go_first() {
        let a = russh::keys::parse_public_key_base64(PUB_A).unwrap();
        let b = russh::keys::parse_public_key_base64(PUB_B).unwrap();
        let id = |k: &PublicKey, c: &str| AgentIdentity::PublicKey {
            key: k.clone(),
            comment: c.to_owned(),
        };
        let ordered = order_identities(vec![id(&a, "a"), id(&b, "b")], Some(&b));
        assert_eq!(ordered[0].public_key().key_data(), b.key_data());
        let many: Vec<_> = (0..8).map(|i| id(&a, &i.to_string())).collect();
        assert_eq!(order_identities(many, None).len(), MAX_AGENT_KEYS);
    }
}
