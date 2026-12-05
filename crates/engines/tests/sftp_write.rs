//! SFTP writes of a restore (`sftp_write`) against `atmoz/sftp` in Docker: `mkdir -p`,
//! atomic writes (new file and over an existing one), modification time and permissions,
//! and nothing left behind by a cancelled or failed write.
//!
//! Requires Docker: `cargo test -p arka-engines -- --include-ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use arka_engines::CancellationToken;
use arka_engines::local_write::{WriteMeta, is_temp_name};
use arka_engines::sftp::{self, SftpAuth, SftpConnInfo};
use secrecy::SecretString;
use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio::io::AsyncReadExt;

const USER: &str = "foo";
const PASSWORD: &str = "pass-Arka1";

async fn exec(container: &ContainerAsync<GenericImage>, script: &str) -> String {
    let mut res = container
        .exec(ExecCommand::new(["sh", "-c", script]).with_cmd_ready_condition(CmdWaitFor::exit()))
        .await
        .unwrap();
    let out = String::from_utf8_lossy(&res.stdout_to_vec().await.unwrap()).into_owned();
    assert_eq!(res.exit_code().await.unwrap(), Some(0), "{script}");
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (atmoz/sftp)"]
async fn sftp_atomic_writes() {
    let container = GenericImage::new("atmoz/sftp", "latest")
        .with_exposed_port(22.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Server listening on"))
        .with_cmd([format!("{USER}:{PASSWORD}:1001:100:upload")])
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .expect("start atmoz/sftp");
    let port = container.get_host_port_ipv4(22).await.unwrap();
    let info = SftpConnInfo {
        host: "127.0.0.1".into(),
        port,
        user: USER.into(),
        auth: SftpAuth::Password(SecretString::from(PASSWORD)),
        // Confirmed first (TOFU): an unknown key is never logged into.
        expected_host_key: Some(
            arka_engines::ssh_tunnel::scan_host_key("127.0.0.1", port)
                .await
                .unwrap(),
        ),
        jump: None,
    };
    let client = sftp::connect(&info).await.unwrap();

    // mkdir -p (twice: idempotent) and a writable check.
    client.create_dir_all("/upload/site/a/b").await.unwrap();
    client.create_dir_all("/upload/site/a/b").await.unwrap();
    client.check_writable("/upload/site/new/dir").await.unwrap();
    assert!(
        client
            .stat("/upload/site/a/b")
            .await
            .unwrap()
            .unwrap()
            .is_dir
    );
    assert_eq!(client.stat("/upload/site/nope").await.unwrap(), None);

    // A new file with its date and permissions.
    let data: Vec<u8> = (0..600_000u32).map(|i| (i % 253) as u8).collect();
    let meta = WriteMeta {
        mtime: Some(1_600_000_000),
        mode: Some(0o640),
    };
    let n = client
        .write_atomic(
            "/upload/site/a/b/data.bin",
            meta,
            &data[..],
            &|_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(n, data.len() as u64);
    let st = client
        .stat("/upload/site/a/b/data.bin")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(st.size, data.len() as u64);
    assert_eq!(st.mtime, Some(1_600_000_000));
    let mut back = Vec::new();
    client
        .open("/upload/site/a/b/data.bin")
        .await
        .unwrap()
        .read_to_end(&mut back)
        .await
        .unwrap();
    assert_eq!(back, data);
    let mode = exec(&container, "stat -c %a /home/foo/upload/site/a/b/data.bin").await;
    assert_eq!(mode.trim(), "640");

    // Over an existing file: replaced atomically.
    client
        .write_atomic(
            "/upload/site/a/b/data.bin",
            WriteMeta::default(),
            &b"new"[..],
            &|_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        client
            .stat("/upload/site/a/b/data.bin")
            .await
            .unwrap()
            .unwrap()
            .size,
        3
    );

    // A cancelled write leaves nothing (not even its temporary file).
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = client
        .write_atomic(
            "/upload/site/a/b/c.txt",
            WriteMeta::default(),
            &b"x"[..],
            &|_| {},
            &cancel,
        )
        .await
        .unwrap_err();
    assert!(err.is_cancelled());
    let listing = exec(
        &container,
        "ls -A /home/foo/upload/site/a/b /home/foo/upload/site/new/dir",
    )
    .await;
    assert!(!listing.lines().any(is_temp_name), "{listing}");
    assert!(!listing.contains("c.txt"));
    // A folder that cannot be written is reported as such.
    let err = client.check_writable("/etc/x").await.unwrap_err();
    assert!(!err.is_transient(), "{err:?}");
    client.close().await;
}
