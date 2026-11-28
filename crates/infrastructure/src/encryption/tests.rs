#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::process::Command;

use arka_application::storage::crypto::{CryptoError, Encryptor, UnlockedIdentity};
use secrecy::{ExposeSecret, SecretString};

use super::*;

fn fast() -> AgeEncryptor {
    AgeEncryptor::with_work_factor(10)
}

fn sha(path: &std::path::Path) -> String {
    let digest = sha2::Sha256::digest(std::fs::read(path).unwrap());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn pw(s: &str) -> SecretString {
    SecretString::from(s.to_owned())
}

#[tokio::test]
async fn round_trip_of_a_file_with_the_public_key_only() {
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("v.zip");
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&plain, &data).unwrap();
    let e = fast();
    let key = e.new_key().await.unwrap();
    let sealed = dir.path().join("v.zip.age");
    let sealed_sha = e
        .encrypt_file(&key.recipient, &plain, &sealed)
        .await
        .unwrap();
    assert_eq!(sealed_sha.as_str(), sha(&sealed));
    assert_ne!(std::fs::read(&sealed).unwrap(), data);
    let back = dir.path().join("back.zip");
    let clear_sha = e.decrypt_file(&key.identity, &sealed, &back).await.unwrap();
    assert_eq!(clear_sha.as_str(), sha(&plain));
    assert_eq!(std::fs::read(&back).unwrap(), data);
    // No temporary file left.
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
    // Another key does not open it.
    let other = e.new_key().await.unwrap();
    let err = e
        .decrypt_file(&other.identity, &sealed, &dir.path().join("x"))
        .await
        .unwrap_err();
    assert!(matches!(err, CryptoError::Malformed(_)));
    assert!(!dir.path().join("x").exists());
}

#[tokio::test]
async fn sealed_identities_open_with_the_password_or_the_recovery_key() {
    let e = fast();
    let key = e.new_key().await.unwrap();
    assert_eq!(e.keys_of(&key.identity).unwrap()[0].0, key.key);
    let sealed = e
        .seal_identity(&key.identity, &pw("Tr3s-Tigres-Tristes"))
        .await
        .unwrap();
    assert!(sealed.starts_with(b"age-encryption.org/v1"));
    let opened = e
        .open_identity(&sealed, &pw("Tr3s-Tigres-Tristes"))
        .await
        .unwrap();
    assert_eq!(
        e.keys_of(&opened).unwrap(),
        e.keys_of(&key.identity).unwrap()
    );
    assert_eq!(
        e.open_identity(&sealed, &pw("wrong")).await.unwrap_err(),
        CryptoError::WrongPassword
    );
    let words = e.recovery_key();
    let by_words = e.seal_identity(&key.identity, &words).await.unwrap();
    let typed = pw(&words.expose_secret().to_uppercase());
    let normalized = e.normalize_recovery_key(&typed).unwrap();
    assert!(e.open_identity(&by_words, &normalized).await.is_ok());
    assert_eq!(
        e.normalize_recovery_key(&pw("uno dos tres")).unwrap_err(),
        CryptoError::InvalidRecoveryKey
    );
}

#[tokio::test]
async fn a_rotated_identity_still_opens_the_old_copies() {
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("a");
    std::fs::write(&plain, b"old copy").unwrap();
    let e = fast();
    let old = e.new_key().await.unwrap();
    let sealed = dir.path().join("a.age");
    e.encrypt_file(&old.recipient, &plain, &sealed)
        .await
        .unwrap();
    let new = e.new_key().await.unwrap();
    let both = e.combine(&new.identity, &old.identity);
    let keys = e.keys_of(&both).unwrap();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0].0, new.key, "the newest first");
    // Combining again does not repeat keys.
    assert_eq!(
        e.keys_of(&e.combine(&both, &old.identity)).unwrap().len(),
        2
    );
    e.decrypt_file(&both, &sealed, &dir.path().join("b"))
        .await
        .unwrap();
    assert_eq!(std::fs::read(dir.path().join("b")).unwrap(), b"old copy");
    let bytes = e
        .encrypt_bytes(&new.recipient, b"xml".to_vec())
        .await
        .unwrap();
    assert_eq!(e.decrypt_bytes(&both, bytes).await.unwrap(), b"xml");
    assert!(
        e.decrypt_bytes(
            &old.identity,
            e.encrypt_bytes(&new.recipient, b"x".to_vec())
                .await
                .unwrap()
        )
        .await
        .is_err()
    );
    assert_eq!(e.random_secret().expose_secret().len(), 64);
    let _ = UnlockedIdentity::new(pw("debug never shows it"));
    assert_eq!(
        format!("{:?}", UnlockedIdentity::new(pw("AGE-SECRET-KEY-1XYZ"))),
        "UnlockedIdentity(…)"
    );
}

/// Recovery without Arka (SDD §16.1.5): the `age` CLI opens the identity with the password
/// and the copy with the identity. Skipped when the CLI is not installed.
#[tokio::test]
async fn the_age_cli_opens_what_arka_wrote() {
    let Ok(out) = Command::new("age").arg("--version").output() else {
        eprintln!("age CLI not installed: skipped");
        return;
    };
    if !out.status.success() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("v.zip");
    std::fs::write(&plain, b"PK clear zip bytes").unwrap();
    let e = fast();
    let key = e.new_key().await.unwrap();
    let sealed = dir.path().join("v.zip.age");
    e.encrypt_file(&key.recipient, &plain, &sealed)
        .await
        .unwrap();
    // The identity file, as the user gets it after `age -d identity.age > id.txt`.
    let id = dir.path().join("id.txt");
    std::fs::write(&id, key.identity.secret().expose_secret()).unwrap();
    let back = dir.path().join("back.zip");
    let status = Command::new("age")
        .args(["-d", "-i"])
        .arg(&id)
        .arg("-o")
        .arg(&back)
        .arg(&sealed)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(sha(&back), sha(&plain));
}
