//! FTP and FTPS (explicit and implicit) against vsftpd (`delfer/alpine-ftp-server`) in Docker:
//! listing with filters (`LIST`), streaming to the zip with a file that vanishes (warning),
//! certificate pinning (TOFU), atomic writes and their cleanup on cancellation.
//!
//! Requires Docker and `openssl`: `cargo test -p arka-engines --test ftp -- --include-ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Read;
use std::time::Duration;

use arka_engines::archive::{ArchiveOptions, spawn_streaming_zip};
use arka_engines::ftp::{self, FtpConnInfo, FtpFileReader, FtpTls};
use arka_engines::local_write::{WriteMeta, is_temp_name};
use arka_engines::{
    CancellationToken, EngineError, EntryKind, ListOptions, NoProgress, copy_files_to_zip,
};
use secrecy::SecretString;
use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

const USER: &str = "arka";
const PASSWORD: &str = "ftp-Arka1";
const HOME: &str = "/home/arka";

async fn exec_ok(container: &ContainerAsync<GenericImage>, script: &str) -> String {
    let mut res = container
        .exec(ExecCommand::new(["sh", "-c", script]).with_cmd_ready_condition(CmdWaitFor::exit()))
        .await
        .unwrap();
    let stdout = String::from_utf8_lossy(&res.stdout_to_vec().await.unwrap()).into_owned();
    let stderr = String::from_utf8_lossy(&res.stderr_to_vec().await.unwrap()).into_owned();
    assert_eq!(
        res.exit_code().await.unwrap(),
        Some(0),
        "{script}\n{stdout}\n{stderr}"
    );
    stdout
}

struct Ftp {
    container: ContainerAsync<GenericImage>,
    port: u16,
    tls: FtpTls,
}

/// A self-signed certificate for `localhost`/`127.0.0.1` (PEM key and certificate).
fn self_signed() -> (Vec<u8>, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("key.pem");
    let cert = dir.path().join("cert.pem");
    let status = std::process::Command::new("openssl")
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "2",
            "-subj",
            "/CN=localhost",
            "-keyout",
        ])
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .stderr(std::process::Stdio::null())
        .status()
        .expect("openssl must be installed");
    assert!(status.success());
    (std::fs::read(key).unwrap(), std::fs::read(cert).unwrap())
}

/// vsftpd with its passive ports `pasv..pasv+9` published on the same host ports and its
/// control port on `pasv+10`.
async fn start(tls: FtpTls, pasv: u16) -> Ftp {
    let mut image = GenericImage::new("delfer/alpine-ftp-server", "latest")
        .with_mapped_port(pasv + 10, 21.tcp())
        .with_env_var("USERS", format!("{USER}|{PASSWORD}|{HOME}|1000"))
        .with_env_var("MIN_PORT", pasv.to_string())
        .with_env_var("MAX_PORT", (pasv + 9).to_string())
        .with_env_var("CONF_force_dot_files", "YES")
        .with_startup_timeout(Duration::from_secs(120));
    for p in pasv..pasv + 10 {
        image = image.with_mapped_port(p, p.tcp());
    }
    if tls != FtpTls::None {
        let (key, cert) = self_signed();
        image = image
            .with_copy_to("/etc/ssl/arka/key.pem", key)
            .with_copy_to("/etc/ssl/arka/cert.pem", cert)
            .with_env_var("TLS_KEY", "/etc/ssl/arka/key.pem")
            .with_env_var("TLS_CERT", "/etc/ssl/arka/cert.pem");
        if tls == FtpTls::Implicit {
            image = image.with_env_var("CONF_implicit_ssl", "YES");
        }
    }
    let container = image.start().await.expect("start vsftpd");
    let port = pasv + 10;
    let ftp = Ftp {
        container,
        port,
        tls,
    };
    // vsftpd answers once it listens.
    for _ in 0..100 {
        // An unknown certificate also means it listens (the TLS handshake happened).
        if matches!(
            ftp::probe(&ftp.info(None)).await,
            Ok(_) | Err(EngineError::UntrustedCertificate { .. })
        ) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    exec_ok(
        &ftp.container,
        &format!(
            "set -e; R={HOME}/site; mkdir -p $R/src/app $R/cache/tmp $R/empty; \
             mkdir -p \"$R/con espacio\"; \
             printf '<?php echo 1;' > $R/index.php; printf 'a' > $R/src/app/a.php; \
             printf 'x' > $R/cache/tmp/c.bin; printf 'h\\303\\251llo' > \"$R/üñí.txt\"; \
             printf 'e' > \"$R/con espacio/f g.txt\"; printf 's' > $R/.env; \
             dd if=/dev/urandom of=$R/big.bin bs=1024 count=1024 2>/dev/null; \
             printf 'gone' > $R/vanish.txt; ln -s index.php $R/link.php; \
             chmod 640 $R/src/app/a.php; touch -d '2024-02-29 12:00:00' $R/index.php; \
             chown -R 1000:1000 {HOME}"
        ),
    )
    .await;
    ftp
}

impl Ftp {
    fn info(&self, pin: Option<String>) -> FtpConnInfo {
        FtpConnInfo {
            host: "127.0.0.1".into(),
            port: self.port,
            user: USER.into(),
            password: SecretString::from(PASSWORD),
            tls: self.tls,
            expected_cert: pin,
        }
    }

    /// TOFU: the certificate the server presents (refused before `USER`/`PASS`), to pin it.
    async fn pinned(&self) -> FtpConnInfo {
        match ftp::probe(&self.info(None)).await {
            Ok(_) => self.info(None),
            Err(EngineError::UntrustedCertificate { fingerprint }) => self.info(Some(fingerprint)),
            Err(e) => panic!("{e:?}"),
        }
    }
}

async fn exercise(ftp: &Ftp) {
    let info = ftp.pinned().await;
    let probe = ftp::probe(&info).await.unwrap();
    assert!(probe.banner.contains("Welcome"), "{probe:?}");
    assert_eq!(probe.cert.is_some(), ftp.tls != FtpTls::None);

    // Listing with filters.
    let root = format!("{HOME}/site");
    let mut client = ftp::connect(&info).await.unwrap();
    let listing = client
        .list_detailed(
            &root,
            &[],
            &["cache/**".to_owned(), "*.bin".to_owned()],
            ListOptions::default(),
        )
        .await
        .unwrap();
    let rels: Vec<_> = listing
        .entries
        .iter()
        .map(|e| e.rel_path.as_str())
        .collect();
    for expected in [
        "index.php",
        "src/app/a.php",
        "üñí.txt",
        "con espacio/f g.txt",
        ".env",
        "link.php",
        "empty",
    ] {
        assert!(rels.contains(&expected), "{expected} missing in {rels:?}");
    }
    assert!(
        !rels
            .iter()
            .any(|r| r.ends_with(".bin") || r.starts_with("cache/")),
        "{rels:?}"
    );
    let a = listing
        .entries
        .iter()
        .find(|e| e.rel_path == "src/app/a.php")
        .unwrap();
    assert_eq!((a.kind, a.size, a.mode), (EntryKind::File, 1, Some(0o640)));
    let link = listing
        .entries
        .iter()
        .find(|e| e.rel_path == "link.php")
        .unwrap();
    assert_eq!(link.kind, EntryKind::Symlink);
    assert_eq!(link.link_target.as_deref(), Some("index.php"));
    let index = listing
        .entries
        .iter()
        .find(|e| e.rel_path == "index.php")
        .unwrap();
    // `LIST` gives the day of an old file (no time): 2024-02-29.
    let mtime = index.mtime.unwrap();
    assert!((1_709_164_800..1_709_251_200).contains(&mtime), "{mtime}");

    // Everything, to the zip, while a file vanishes.
    let all = client
        .list_detailed(&root, &[], &[], ListOptions::default())
        .await
        .unwrap();
    exec_ok(&ftp.container, &format!("rm {root}/vanish.txt")).await;
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("v.zip");
    let (mut tx, handle) = spawn_streaming_zip(&zip_path, ArchiveOptions::default());
    let reader = FtpFileReader::new(client, info.clone());
    let stats = copy_files_to_zip(
        &reader,
        &all.entries,
        &mut tx,
        "files/",
        &NoProgress,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    tx.finish().await.unwrap();
    handle.await.unwrap().unwrap();
    assert_eq!(stats.warnings.len(), 1, "{:?}", stats.warnings);
    assert!(
        stats.warnings[0].rel_path == "vanish.txt"
            && stats.warnings[0].message.contains("disappeared")
    );
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
    let mut big = Vec::new();
    zip.by_name("files/big.bin")
        .unwrap()
        .read_to_end(&mut big)
        .unwrap();
    assert_eq!(big.len(), 1024 * 1024);
    let mut text = String::new();
    zip.by_name("files/üñí.txt")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert_eq!(text, "héllo");
    let mut client = reader.into_client().expect("the connection is handed back");
    assert!(client.is_alive().await);

    // Writes: atomic, with date and permissions; a cancelled one leaves nothing.
    let out = format!("{HOME}/restored/a/b");
    client.check_writable(&out).await.unwrap();
    let target = format!("{out}/r é.txt");
    assert_eq!(client.stat(&target).await.unwrap(), None);
    let n = client
        .write_atomic(
            &target,
            WriteMeta {
                mtime: Some(1_700_000_000),
                mode: Some(0o600),
            },
            &b"hello"[..],
            &|_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(n, 5);
    let st = client.stat(&target).await.unwrap().unwrap();
    assert_eq!(
        (st.is_dir, st.size, st.mtime),
        (false, 5, Some(1_700_000_000))
    );
    assert!(client.stat(&out).await.unwrap().unwrap().is_dir);
    assert_eq!(
        exec_ok(&ftp.container, &format!("stat -c %a \"{target}\""))
            .await
            .trim(),
        "600"
    );
    // Over an existing file.
    client
        .write_atomic(
            &target,
            WriteMeta::default(),
            &b"replaced!"[..],
            &|_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        exec_ok(&ftp.container, &format!("cat \"{target}\"")).await,
        "replaced!"
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = client
        .write_atomic(
            &format!("{out}/never.txt"),
            WriteMeta::default(),
            &[0u8; 100_000][..],
            &|_| {},
            &cancel,
        )
        .await
        .unwrap_err();
    assert!(err.is_cancelled());
    let left = exec_ok(&ftp.container, &format!("ls -A {out}")).await;
    assert_eq!(left.trim(), "r é.txt", "no temporary file left: {left:?}");
    assert!(!left.lines().any(is_temp_name));
    client.quit().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Docker (delfer/alpine-ftp-server)"]
async fn plain_ftp() {
    let ftp = start(FtpTls::None, 21100).await;
    exercise(&ftp).await;
    let mut wrong = ftp.info(None);
    wrong.password = SecretString::from("nope");
    let err = ftp::probe(&wrong).await.unwrap_err();
    assert!(matches!(err, EngineError::Auth(_)), "{err:?}");
    let mut client = ftp::connect(&ftp.info(None)).await.unwrap();
    let err = client.list("/no/such/dir", &[], &[]).await.unwrap_err();
    assert!(matches!(err, EngineError::NotFound(_)), "{err:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Docker (delfer/alpine-ftp-server) and openssl"]
async fn explicit_ftps_with_a_pinned_certificate() {
    let ftp = start(FtpTls::Explicit, 21130).await;
    exercise(&ftp).await;
    // A self-signed certificate is unknown until it is trusted (refused before `USER`/`PASS`:
    // a wrong password still reports the certificate, it never reaches the server), and a
    // different pin fails.
    let err = ftp::probe(&ftp.info(None)).await.unwrap_err();
    assert!(
        matches!(err, EngineError::UntrustedCertificate { .. }),
        "{err:?}"
    );
    let mut wrong = ftp.info(None);
    wrong.password = SecretString::from("nope");
    assert!(matches!(
        ftp::probe(&wrong).await.unwrap_err(),
        EngineError::UntrustedCertificate { .. }
    ));
    let other = "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s".to_owned();
    let err = ftp::probe(&ftp.info(Some(other))).await.unwrap_err();
    assert!(
        matches!(err, EngineError::HostKeyMismatch { .. }),
        "{err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Docker (delfer/alpine-ftp-server) and openssl"]
async fn implicit_ftps() {
    let ftp = start(FtpTls::Implicit, 21160).await;
    exercise(&ftp).await;
}
