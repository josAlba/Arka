//! The `RemoteFs` battery (`tests/remote_fs`) on every adapter of the file explorer: this
//! computer (always), and SFTP, FTP and FTPS against Docker.
//!
//! `cargo test -p arka-infrastructure --test remote_fs_contracts -- --include-ignored`
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod phase2;
mod remote_fs;
mod tofu;

use std::time::Duration;

use arka_application::ports::ResolvedAccess;
use arka_domain::inventory::{
    Access, FtpSecurity, Host, HostKeyFingerprint, Port, SecretRef, SshAuth, Username,
};
use arka_domain::shared::ServerId;
use arka_infrastructure::connectors::{FtpConnector, LocalConnector, SftpConnector};
use phase2::{exec_ok, wait_banner};
use secrecy::SecretString;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

fn resolved(access: Access, secrets: Vec<(&str, &str)>) -> ResolvedAccess {
    ResolvedAccess::new(
        ServerId::new(),
        Host::parse("127.0.0.1").unwrap(),
        access,
        Duration::from_secs(30),
        secrets
            .into_iter()
            .map(|(r, s)| (SecretRef::new(r).unwrap(), SecretString::from(s)))
            .collect(),
    )
}

#[tokio::test]
async fn local_follows_the_remote_fs_contract() {
    let dir = tempfile::tempdir().unwrap();
    let root = format!(
        "{}/explorer",
        dir.path().to_str().unwrap().replace('\\', "/")
    );
    let conn = resolved(Access::local(), vec![]);
    remote_fs::remote_fs(&LocalConnector::new(), &conn, &root, cfg!(unix)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (atmoz/sftp)"]
async fn sftp_follows_the_remote_fs_contract() {
    let container = GenericImage::new("atmoz/sftp", "latest")
        .with_exposed_port(22.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Server listening on"))
        .with_cmd(["foo:pass-Arka1:1001:100:upload"])
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(22).await.unwrap();
    let access = |host_key| Access::Sftp {
        port: Port::new(port).unwrap(),
        user: Username::new("foo").unwrap(),
        auth: SshAuth::Password(SecretRef::new("arka/test/sftp").unwrap()),
        host_key,
        jump: None,
    };
    let secrets = vec![("arka/test/sftp", "pass-Arka1")];
    let sftp = SftpConnector::new();
    let (key, _) =
        tofu::trust_on_first_use(&sftp, |key| resolved(access(key), secrets.clone())).await;
    let conn = resolved(access(Some(key)), secrets);
    remote_fs::remote_fs(&sftp, &conn, "/upload/explorer", true).await;
}

async fn start_ftp(pasv: u16, tls: bool) -> ContainerAsync<GenericImage> {
    let mut image = GenericImage::new("delfer/alpine-ftp-server", "latest")
        .with_mapped_port(pasv + 10, 21.tcp())
        .with_env_var("USERS", "arka|ftp-Arka1|/home/arka|1000")
        .with_env_var("MIN_PORT", pasv.to_string())
        .with_env_var("MAX_PORT", (pasv + 9).to_string())
        .with_startup_timeout(Duration::from_secs(120));
    for p in pasv..pasv + 10 {
        image = image.with_mapped_port(p, p.tcp());
    }
    if tls {
        let (key, cert) = self_signed();
        image = image
            .with_copy_to("/etc/ssl/arka/key.pem", key)
            .with_copy_to("/etc/ssl/arka/cert.pem", cert)
            .with_env_var("TLS_KEY", "/etc/ssl/arka/key.pem")
            .with_env_var("TLS_CERT", "/etc/ssl/arka/cert.pem");
    }
    let container = image.start().await.expect("start vsftpd");
    wait_banner(pasv + 10, "220").await;
    exec_ok(&container, "chown -R 1000:1000 /home/arka").await;
    container
}

fn self_signed() -> (Vec<u8>, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let (key, cert) = (dir.path().join("k.pem"), dir.path().join("c.pem"));
    let ok = std::process::Command::new("openssl")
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
        .expect("openssl")
        .success();
    assert!(ok);
    (std::fs::read(key).unwrap(), std::fs::read(cert).unwrap())
}

fn ftp_access(port: u16, security: FtpSecurity, certificate: Option<HostKeyFingerprint>) -> Access {
    Access::Ftp {
        port: Port::new(port).unwrap(),
        user: Username::new("arka").unwrap(),
        secret: SecretRef::new("arka/test/ftp").unwrap(),
        security,
        certificate,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (delfer/alpine-ftp-server) and openssl"]
async fn ftp_and_ftps_follow_the_remote_fs_contract() {
    let plain = start_ftp(21400, false).await;
    let tls = start_ftp(21430, true).await;
    let secrets = vec![("arka/test/ftp", "ftp-Arka1")];
    let ftp = FtpConnector::new();
    let conn = resolved(ftp_access(21410, FtpSecurity::Plain, None), secrets.clone());
    remote_fs::remote_fs(&ftp, &conn, "/home/arka/explorer", false).await;
    let (cert, _) = tofu::trust_on_first_use(&ftp, |cert| {
        resolved(
            ftp_access(21440, FtpSecurity::ExplicitTls, cert),
            secrets.clone(),
        )
    })
    .await;
    let conn = resolved(
        ftp_access(21440, FtpSecurity::ExplicitTls, Some(cert)),
        secrets,
    );
    remote_fs::remote_fs(&ftp, &conn, "/home/arka/explorer-tls", false).await;
    drop((plain, tls));
}
