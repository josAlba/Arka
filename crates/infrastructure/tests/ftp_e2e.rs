//! FTP and FTPS end to end with the REAL pipelines (vsftpd in Docker): a backup whose listing
//! loses a file before it is copied (a warning, not a failure), and restores over FTP with the
//! three conflict policies (Skip, KeepBoth, Overwrite) and atomic writes (no temporary file
//! left, dates and permissions kept).
//!
//! `cargo test -p arka-infrastructure --test ftp_e2e -- --include-ignored` (Docker, openssl).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

mod phase2;
mod tofu;

use std::sync::Arc;
use std::time::Duration;

use arka_application::commands::{RestoreItemInput, RestoreTargetInput};
use arka_application::dto::{AccessKindDto, ConflictPolicyDto};
use arka_application::ports::{
    AccessTester, ConnectorError, ConnectorRegistry, FileFilter, FileListing, FileSource,
    RemoteEntry, ResolvedAccess, RestoreRegistry,
};
use arka_domain::inventory::{Access, AccessKind, FtpSecurity, Host, Port, SecretRef, Username};
use arka_domain::shared::ServerId;
use arka_domain::tasks::{RemotePath, Source};
use arka_infrastructure::connectors::FtpConnector;
use async_trait::async_trait;
use futures::io::AsyncRead;
use phase2::{assert_succeeded, exec_ok, harness, wait_banner};
use secrecy::SecretString;
use testcontainers::core::IntoContainerPort;
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio_util::sync::CancellationToken;

const SITE: &str = "/home/arka/site";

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

async fn start(pasv: u16, tls: bool) -> ContainerAsync<GenericImage> {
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
    exec_ok(
        &container,
        &format!(
            "set -e; R={SITE}; mkdir -p $R/src/app $R/empty; printf '<?php echo 1;' > $R/index.php; \
             printf 'a' > $R/src/app/a.php; printf 'h\\303\\251llo' > \"$R/üñí.txt\"; \
             printf 'gone' > $R/vanish.txt; dd if=/dev/urandom of=$R/big.bin bs=1024 count=512 2>/dev/null; \
             chmod 640 $R/src/app/a.php; chown -R 1000:1000 /home/arka"
        ),
    )
    .await;
    container
}

/// The FTP connector, but `vanish.txt` is deleted on the server right after the listing.
struct Vanishing {
    inner: Arc<FtpConnector>,
    container_id: String,
}

#[async_trait]
impl FileSource for Vanishing {
    fn supports(&self, access: AccessKind) -> bool {
        FileSource::supports(&*self.inner, access)
    }

    async fn list(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
    ) -> Result<FileListing, ConnectorError> {
        let listing = self.inner.list(conn, root, filter, cancel).await?;
        let status = tokio::process::Command::new("docker")
            .args([
                "exec",
                &self.container_id,
                "rm",
                "-f",
                &format!("{SITE}/vanish.txt"),
            ])
            .status()
            .await
            .unwrap();
        assert!(status.success());
        Ok(listing)
    }

    async fn read_dir(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        self.inner.read_dir(conn, path).await
    }

    async fn open(
        &self,
        conn: &ResolvedAccess,
        path: &str,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        self.inner.open(conn, path).await
    }
}

async fn scenario(security: FtpSecurity, pasv: u16) {
    let container = start(pasv, security != FtpSecurity::Plain).await;
    let port = pasv + 10;
    let ftp = Arc::new(FtpConnector::new());
    let secret = SecretRef::new("arka/test/ftp").unwrap();
    let access = |certificate| Access::Ftp {
        port: Port::new(port).unwrap(),
        user: Username::new("arka").unwrap(),
        secret: secret.clone(),
        security,
        certificate,
    };
    // TOFU of the certificate (FTPS): what "Probar acceso" + "Confiar" store.
    let probe = |certificate| {
        ResolvedAccess::new(
            ServerId::new(),
            Host::parse("127.0.0.1").unwrap(),
            access(certificate),
            Duration::from_secs(20),
            vec![(secret.clone(), SecretString::from("ftp-Arka1"))],
        )
    };
    let certificate = if security == FtpSecurity::Plain {
        // Plain FTP has no certificate to confirm: the first test logs in.
        let report = ftp.test(&probe(None)).await.unwrap();
        assert!(
            report.authenticated && report.host_key.is_none(),
            "{report:?}"
        );
        None
    } else {
        Some(tofu::trust_on_first_use(ftp.as_ref(), probe).await.0)
    };

    let registry = ConnectorRegistry::new()
        .with_file_source(Arc::new(Vanishing {
            inner: ftp.clone(),
            container_id: container.id().to_owned(),
        }))
        .with_tester(ftp.clone());
    let h = harness(registry, RestoreRegistry::new().with_writer(ftp.clone()));
    h.env.secrets.insert("arka/test/ftp", "ftp-Arka1");
    let server = h
        .server("ftp-01", "127.0.0.1", vec![access(certificate)])
        .await;
    let plan = h.env.seed_source_plan(
        &server,
        "site",
        Source::Files {
            access: AccessKind::Ftp,
            root: RemotePath::new(SITE).unwrap(),
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            preserve_metadata: true,
            volume: None,
            selection: arka_domain::tasks::FileSelectionOptions::default(),
            docker_volume: None,
        },
    );

    // Backup: the vanished file is a warning of the version.
    let version = h.backup(&plan).await;
    assert_eq!(
        version.warnings(),
        1,
        "vanish.txt disappeared during the copy"
    );
    assert!(h.staging_is_empty());

    let item = |root: &str, conflict| RestoreItemInput {
        version_id: version.id().to_string(),
        target: RestoreTargetInput::ServerFiles {
            server_id: server.id().to_string(),
            access: AccessKindDto::Ftp,
            root: root.into(),
            conflict,
            subset: vec![],
        },
    };
    let remote = |path: &str| {
        let path = format!("/home/arka/restored{path}");
        let c = &container;
        async move { exec_ok(c, &format!("cat \"{path}\"")).await }
    };
    exec_ok(
        &container,
        "mkdir -p /home/arka/restored && printf 'remote' > /home/arka/restored/index.php && chown -R 1000:1000 /home/arka/restored",
    )
    .await;

    // Skip: the existing file stays, the rest is written.
    let job = h
        .restore(
            vec![item("/home/arka/restored", ConflictPolicyDto::Skip)],
            false,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(job.items()[0].outcome().skipped, 1);
    assert_eq!(remote("/index.php").await, "remote");
    assert_eq!(remote("/src/app/a.php").await, "a");
    assert_eq!(remote("/üñí.txt").await, "héllo");
    let mode = exec_ok(&container, "stat -c %a /home/arka/restored/src/app/a.php").await;
    assert_eq!(mode.trim(), "640", "permissions kept (SITE CHMOD)");
    let size = exec_ok(&container, "stat -c %s /home/arka/restored/big.bin").await;
    assert_eq!(size.trim(), "524288");

    // KeepBoth: the restored copy gets another name.
    let job = h
        .restore(
            vec![item("/home/arka/restored", ConflictPolicyDto::KeepBoth)],
            false,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(remote("/index.php").await, "remote");
    let listing = exec_ok(&container, "ls -A /home/arka/restored").await;
    assert!(listing.contains("index (restaurado "), "{listing}");

    // Overwrite: replaced atomically, nothing temporary left anywhere.
    let job = h
        .restore(
            vec![item("/home/arka/restored", ConflictPolicyDto::Overwrite)],
            false,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(remote("/index.php").await, "<?php echo 1;");
    let partials = exec_ok(
        &container,
        "find /home/arka/restored -name '*.partial' | wc -l",
    )
    .await;
    assert_eq!(partials.trim(), "0");
    assert!(h.staging_is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (delfer/alpine-ftp-server)"]
async fn plain_ftp_backup_and_restore() {
    scenario(FtpSecurity::Plain, 21300).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (delfer/alpine-ftp-server) and openssl"]
async fn ftps_backup_and_restore() {
    scenario(FtpSecurity::ExplicitTls, 21330).await;
}
