//! Integración SFTP contra `atmoz/sftp` en Docker: TOFU, host key distinta,
//! autenticación (contraseña y clave con passphrase), listado con globs,
//! `open` y streaming al zip.
//!
//! Requiere Docker y `ssh-keygen`. Ejecutar con
//! `cargo test -p arka-engines -- --include-ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Read;
use std::time::Duration;

use arka_engines::archive::{ArchiveOptions, spawn_streaming_zip, verify};
use arka_engines::sftp::{self, SftpAuth, SftpConnInfo};
use arka_engines::{
    CancellationToken, EngineError, EntryKind, ListOptions, NoProgress, copy_files_to_zip,
};
use secrecy::SecretString;
use sha2::{Digest, Sha256};
use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio::io::AsyncReadExt;

const USER: &str = "foo";
const PASSWORD: &str = "pass-Arka1";
const KEY_PASSPHRASE: &str = "s3cret-phrase";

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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

struct Fixture {
    container: ContainerAsync<GenericImage>,
    port: u16,
    key_path: std::path::PathBuf,
    _keys: tempfile::TempDir,
}

async fn start() -> Fixture {
    // Clave ed25519 cifrada con passphrase para probar la autenticación por clave.
    let keys = tempfile::tempdir().unwrap();
    let key_path = keys.path().join("id_ed25519");
    let status = std::process::Command::new("ssh-keygen")
        .args([
            "-q",
            "-t",
            "ed25519",
            "-N",
            KEY_PASSPHRASE,
            "-C",
            "arka-test",
            "-f",
        ])
        .arg(&key_path)
        .status()
        .expect("ssh-keygen must be installed");
    assert!(status.success());
    let pubkey = std::fs::read(key_path.with_extension("pub")).unwrap();

    let container = GenericImage::new("atmoz/sftp", "latest")
        .with_exposed_port(22.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Server listening on"))
        .with_copy_to("/home/foo/.ssh/keys/id_ed25519.pub", pubkey)
        .with_cmd([format!("{USER}:{PASSWORD}:1001:100:upload")])
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .expect("start atmoz/sftp");
    let port = container.get_host_port_ipv4(22).await.unwrap();

    // Árbol de prueba (el usuario está en un chroot: /home/foo → /).
    exec_ok(
        &container,
        "set -e; R=/home/foo/upload/site; \
         mkdir -p $R/src/app $R/cache/tmp $R/empty $R/node_modules/pkg; \
         printf '<?php echo 1;' > $R/index.php; \
         printf 'a' > $R/src/app/a.php; printf 'bb' > $R/src/app/b.js; \
         printf 'log' > $R/debug.log; printf 'c' > $R/cache/tmp/x.bin; \
         printf 'x' > $R/node_modules/pkg/x.js; \
         printf 'h\\303\\251llo \\360\\237\\216\\211' > \"$R/üñí cödé 🎉.txt\"; \
         dd if=/dev/urandom of=$R/big.bin bs=1024 count=3072 2>/dev/null; \
         printf 'gone soon' > $R/vanish.txt; \
         ln -s index.php $R/link.php; \
         chown -R 1001:100 /home/foo/upload",
    )
    .await;

    Fixture {
        container,
        port,
        key_path,
        _keys: keys,
    }
}

fn info(port: u16, expected: Option<String>) -> SftpConnInfo {
    SftpConnInfo {
        host: "127.0.0.1".into(),
        port,
        user: USER.into(),
        auth: SftpAuth::Password(SecretString::from(PASSWORD)),
        expected_host_key: expected,
        jump: None,
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (atmoz/sftp)"]
async fn sftp_end_to_end() {
    let fx = start().await;

    // --- TOFU: sin huella esperada se corta tras el intercambio de claves, sin autenticarse,
    // y se devuelve la huella (como OpenSSH): ni la contraseña buena ni una mala llegan.
    let fp = match sftp::probe(&info(fx.port, None)).await.unwrap_err() {
        EngineError::HostKeyUnconfirmed { fingerprint } => fingerprint,
        other => panic!("expected HostKeyUnconfirmed, got {other:?}"),
    };
    assert!(fp.starts_with("SHA256:"), "{fp}");
    let mut wrong_first = info(fx.port, None);
    wrong_first.auth = SftpAuth::Password(SecretString::from("nope"));
    assert!(matches!(
        sftp::probe(&wrong_first).await.unwrap_err(),
        EngineError::HostKeyUnconfirmed { .. }
    ));
    assert_eq!(
        arka_engines::ssh_tunnel::scan_host_key("127.0.0.1", fx.port)
            .await
            .unwrap(),
        fp
    );
    // sshd never saw a login attempt.
    let logs = String::from_utf8_lossy(&fx.container.stderr_to_vec().await.unwrap()).into_owned();
    assert!(
        !logs.contains("password for") && !logs.contains("Accepted"),
        "the first test must not authenticate:\n{logs}"
    );

    let probe = sftp::probe(&info(fx.port, Some(fp.clone()))).await.unwrap();
    assert_eq!(probe.host_key_fingerprint, fp);
    assert!(probe.banner.starts_with("SSH-2.0-"), "{probe:?}");

    // Con la huella guardada, conecta.
    let client = sftp::connect(&info(fx.port, Some(fp.clone())))
        .await
        .unwrap();
    assert_eq!(client.host_key_fingerprint(), fp);

    // Con otra huella: HostKeyMismatch (antes de autenticar).
    let bogus = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned();
    let err = sftp::connect(&info(fx.port, Some(bogus.clone())))
        .await
        .unwrap_err();
    match err {
        EngineError::HostKeyMismatch { expected, actual } => {
            assert_eq!(expected, bogus);
            assert_eq!(actual, fp);
        }
        other => panic!("expected HostKeyMismatch, got {other:?}"),
    }

    // Contraseña incorrecta: Auth (permanente).
    let mut wrong = info(fx.port, Some(fp.clone()));
    wrong.auth = SftpAuth::Password(SecretString::from("nope"));
    let err = sftp::connect(&wrong).await.unwrap_err();
    assert!(matches!(err, EngineError::Auth(_)), "{err:?}");
    assert!(err.is_permanent());

    // Clave privada con passphrase.
    let mut by_key = info(fx.port, Some(fp.clone()));
    by_key.auth = SftpAuth::PrivateKey {
        path: fx.key_path.clone(),
        passphrase: Some(SecretString::from(KEY_PASSPHRASE)),
    };
    let key_client = sftp::connect(&by_key).await.unwrap();
    assert_eq!(
        key_client
            .list("/upload/site", &s(&["index.php"]), &[])
            .await
            .unwrap()
            .len(),
        1
    );
    key_client.close().await;
    by_key.auth = SftpAuth::PrivateKey {
        path: fx.key_path.clone(),
        passphrase: Some(SecretString::from("bad passphrase")),
    };
    let err = sftp::connect(&by_key).await.unwrap_err();
    assert!(matches!(err, EngineError::Auth(_)), "{err:?}");

    // --- list con globs.
    let all = client
        .list(
            "/upload/site",
            &[],
            &s(&["node_modules", "*.log", "cache/**"]),
        )
        .await
        .unwrap();
    let names: Vec<(&str, EntryKind)> = all.iter().map(|e| (e.rel_path.as_str(), e.kind)).collect();
    assert_eq!(
        names,
        [
            ("big.bin", EntryKind::File),
            ("cache", EntryKind::Dir),
            ("empty", EntryKind::Dir),
            ("index.php", EntryKind::File),
            ("link.php", EntryKind::Symlink),
            ("src", EntryKind::Dir),
            ("src/app", EntryKind::Dir),
            ("src/app/a.php", EntryKind::File),
            ("src/app/b.js", EntryKind::File),
            ("vanish.txt", EntryKind::File),
            ("üñí cödé 🎉.txt", EntryKind::File),
        ]
    );
    let big = all.iter().find(|e| e.rel_path == "big.bin").unwrap();
    assert_eq!(big.size, 3 * 1024 * 1024);
    assert!(big.mtime.is_some() && big.mode.is_some());
    assert_eq!(big.path, "/upload/site/big.bin");
    let link = all.iter().find(|e| e.rel_path == "link.php").unwrap();
    assert_eq!(link.link_target.as_deref(), Some("index.php"));

    let php = client
        .list("/upload/site", &s(&["*.php"]), &[])
        .await
        .unwrap();
    let names: Vec<&str> = php.iter().map(|e| e.rel_path.as_str()).collect();
    assert_eq!(names, ["index.php", "link.php", "src/app/a.php"]);

    let followed = client
        .list_detailed(
            "/upload/site",
            &s(&["link.php"]),
            &[],
            ListOptions {
                follow_symlinks: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(followed.entries.len(), 1);
    assert_eq!(followed.entries[0].kind, EntryKind::File);
    assert_eq!(followed.entries[0].size, 13);

    let err = client.list("/upload/missing", &[], &[]).await.unwrap_err();
    assert!(matches!(err, EngineError::NotFound(_)), "{err:?}");

    // --- open: contenido idéntico al del servidor.
    let remote_sha = exec_ok(&fx.container, "sha256sum /home/foo/upload/site/big.bin").await;
    let remote_sha = remote_sha.split_whitespace().next().unwrap().to_owned();
    let mut reader = client.open("/upload/site/big.bin").await.unwrap();
    let mut data = Vec::new();
    reader.read_to_end(&mut data).await.unwrap();
    assert_eq!(data.len(), 3 * 1024 * 1024);
    assert_eq!(hex(&Sha256::digest(&data)), remote_sha);
    let err = client.open("/upload/site/nope.txt").await.unwrap_err();
    assert!(matches!(err, EngineError::NotFound(_)), "{err:?}");

    // --- streaming al zip, con un fichero que desaparece entre el listado y la copia.
    exec_ok(&fx.container, "rm /home/foo/upload/site/vanish.txt").await;
    let out = tempfile::tempdir().unwrap();
    let zip_path = out.path().join("files.zip.partial");
    let (mut tx, handle) = spawn_streaming_zip(&zip_path, ArchiveOptions::default());
    let stats = copy_files_to_zip(
        &client,
        &all,
        &mut tx,
        "files/",
        &NoProgress,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    tx.finish().await.unwrap();
    let summary = handle.await.unwrap().unwrap();
    assert_eq!(stats.files, 5, "{stats:?}");
    assert_eq!(stats.symlinks, 1);
    assert_eq!(stats.dirs, 4);
    assert_eq!(stats.warnings.len(), 1, "{:?}", stats.warnings);
    assert_eq!(stats.warnings[0].rel_path, "vanish.txt");
    assert_eq!(summary.entries.len(), 10);

    let path = zip_path.clone();
    let verified = tokio::task::spawn_blocking(move || verify(&path, &NoProgress))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(verified.entries.len(), 10);
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
    let mut extracted = Vec::new();
    archive
        .by_name("files/big.bin")
        .unwrap()
        .read_to_end(&mut extracted)
        .unwrap();
    assert_eq!(hex(&Sha256::digest(&extracted)), remote_sha);
    let mut text = String::new();
    archive
        .by_name("files/üñí cödé 🎉.txt")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert_eq!(text, "héllo 🎉");
    assert!(archive.by_name("files/link.php").unwrap().is_symlink());

    // --- cancelación durante la copia.
    let (mut tx, handle) =
        spawn_streaming_zip(&out.path().join("c.zip.partial"), ArchiveOptions::default());
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let cancel_on_progress = move |p: arka_engines::Progress| {
        if p.bytes_done > 0 {
            token.cancel();
        }
    };
    // ~150 MB (el mismo fichero 50 veces) para que la copia dure lo bastante.
    let many_big: Vec<_> = (0..50)
        .map(|i| {
            let mut e = big.clone();
            e.rel_path = format!("big{i}.bin");
            e
        })
        .collect();
    let err = copy_files_to_zip(
        &client,
        &many_big,
        &mut tx,
        "files/",
        &cancel_on_progress,
        &cancel,
    )
    .await
    .unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");
    drop(tx);
    assert!(handle.await.unwrap().unwrap_err().is_cancelled());

    client.close().await;
}

/// A TCP proxy that delays every chunk by `one_way` in each direction (a server across the
/// internet): `RTT = 2 · one_way`.
async fn slow_proxy(target: u16, one_way: Duration) -> u16 {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((inbound, _)) = listener.accept().await {
            let outbound = tokio::net::TcpStream::connect(("127.0.0.1", target))
                .await
                .unwrap();
            let _ = inbound.set_nodelay(true);
            let _ = outbound.set_nodelay(true);
            let (ri, wi) = inbound.into_split();
            let (ro, wo) = outbound.into_split();
            for (mut r, mut w) in [
                (
                    Box::new(ri) as Box<dyn tokio::io::AsyncRead + Unpin + Send>,
                    Box::new(wo) as Box<dyn tokio::io::AsyncWrite + Unpin + Send>,
                ),
                (Box::new(ro), Box::new(wi)),
            ] {
                let (tx, mut rx) =
                    tokio::sync::mpsc::unbounded_channel::<(tokio::time::Instant, Vec<u8>)>();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 64 * 1024];
                    loop {
                        match r.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                let due = tokio::time::Instant::now() + one_way;
                                if tx.send((due, buf[..n].to_vec())).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });
                tokio::spawn(async move {
                    while let Some((due, bytes)) = rx.recv().await {
                        tokio::time::sleep_until(due).await;
                        if w.write_all(&bytes).await.is_err() {
                            break;
                        }
                    }
                    let _ = w.shutdown().await;
                });
            }
        }
    });
    port
}

/// A tree of many folders behind a 20 ms round trip: the parallel listing reads several
/// folders at once and finds exactly what the one-by-one listing finds. Prints the times
/// (`--nocapture`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (atmoz/sftp)"]
async fn sftp_lists_folders_in_parallel() {
    use std::sync::{Arc, Mutex};

    struct Last(Mutex<Option<arka_engines::ScanProgress>>);
    impl arka_engines::ScanSink for Last {
        fn scanned(&self, progress: &arka_engines::ScanProgress) {
            *self.0.lock().unwrap() = Some(progress.clone());
        }
    }

    let fx = start().await;
    // 12 × 12 folders with two files each.
    exec_ok(
        &fx.container,
        "set -e; R=/home/foo/upload/tree; \
         for a in $(seq 1 12); do for b in $(seq 1 12); do \
           mkdir -p $R/a$a/b$b; printf 'x' > $R/a$a/b$b/one; printf 'yy' > $R/a$a/b$b/two; \
         done; done; chown -R 1001:100 /home/foo/upload",
    )
    .await;
    let port = slow_proxy(fx.port, Duration::from_millis(10)).await;
    let key = arka_engines::ssh_tunnel::scan_host_key("127.0.0.1", port)
        .await
        .unwrap();
    let client = sftp::connect(&info(port, Some(key))).await.unwrap();

    let walk = |concurrency: usize| {
        let client = client.clone();
        async move {
            let last = Arc::new(Last(Mutex::new(None)));
            let start = std::time::Instant::now();
            let listing = client
                .list_walking_with(
                    "/upload/tree",
                    &[],
                    &[],
                    ListOptions::default(),
                    arka_engines::ListHooks {
                        ignore: None,
                        progress: Some(last.clone()),
                    },
                    concurrency,
                )
                .await
                .unwrap();
            let report = last.0.lock().unwrap().clone().unwrap();
            (start.elapsed(), listing, report)
        }
    };
    let (sequential, one_by_one, _) = walk(1).await;
    let (parallel, listing, report) = walk(sftp::LIST_CONCURRENCY).await;
    println!(
        "sftp listing of 157 folders at 20 ms RTT: one by one {sequential:?}, {} at a time {parallel:?} ({:.1}× faster)",
        sftp::LIST_CONCURRENCY,
        sequential.as_secs_f64() / parallel.as_secs_f64()
    );
    // The first walk updates the access time of the folders: compare the rest.
    let shape = |l: &arka_engines::Listing| {
        l.entries
            .iter()
            .map(|e| (e.rel_path.clone(), e.kind, e.size, e.mtime))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        shape(&listing),
        shape(&one_by_one),
        "same entries, same order"
    );
    assert_eq!(listing.warnings, one_by_one.warnings);
    assert_eq!(listing.entries.len(), 12 + 144 + 288);
    assert_eq!(
        (report.dirs, report.files, report.bytes),
        (157, 288, 144 * 3)
    );
    assert!(parallel * 3 < sequential, "{parallel:?} vs {sequential:?}");
    client.close().await;
}
