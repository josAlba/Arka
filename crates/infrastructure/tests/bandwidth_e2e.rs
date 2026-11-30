//! Bandwidth limits end to end (SDD §10.17): an upload to MinIO through a destination limited
//! to 1 MB/s takes what the limit says (±10 %), and a download through it is limited too.
//! `--ignored`: needs Docker (cgr.dev/chainguard/minio).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_application::ports::{BandwidthGovernor, Delivery, DestinationStore, TransferContext};
use arka_application::testing::MemorySecretStore;
use arka_domain::catalog::RepositoryPath;
use arka_domain::inventory::SecretRef;
use arka_domain::shared::{BandwidthPolicy, DestinationId, RateLimit, Sha256};
use arka_domain::storage::{
    AccessKeyId, BucketName, DestinationLocation, HttpsUrl, RelativePath, S3Provider, S3Region,
};
use arka_infrastructure::bandwidth::{TokenBucketGovernor, TokioMonotonic, system_local_time};
use arka_infrastructure::destinations::{
    CloudDestinationStore, DestinationLimiter, TrackedStore, WriteGate,
};
use arka_infrastructure::system::SystemClock;
use futures::io::AsyncReadExt;
use secrecy::SecretString;
use testcontainers::core::IntoContainerPort;
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio_util::sync::CancellationToken;

const SHA: &str = "9f2ce41a9f2ce41a9f2ce41a9f2ce41a9f2ce41a9f2ce41a9f2ce41a9f2ce41a";
const MB: u64 = 1_000_000;

async fn start_minio(user: &str, password: &str) -> (ContainerAsync<GenericImage>, u16) {
    let container = GenericImage::new("cgr.dev/chainguard/minio", "latest")
        .with_exposed_port(9000.tcp())
        .with_env_var("MINIO_ROOT_USER", user)
        .with_env_var("MINIO_ROOT_PASSWORD", password)
        .with_cmd(["server", "/tmp/minio-data"])
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start minio");
    let port = container.get_host_port_ipv4(9000).await.unwrap();
    (container, port)
}

fn client(port: u16, user: &str, password: &str) -> arka_engines::cloud::s3::S3Client {
    use arka_engines::cloud::http::{HttpClient, Origin};
    use arka_engines::cloud::s3::{S3Client, S3Config};
    S3Client::new(
        HttpClient::new(),
        S3Config {
            endpoint: Origin {
                tls: false,
                host: "127.0.0.1".into(),
                port,
            },
            base_path: String::new(),
            bucket: "arka-copies".into(),
            path_style: true,
            credentials: arka_engines::cloud::sigv4::Credentials {
                access_key: user.into(),
                secret_key: SecretString::from(password.to_owned()),
                region: "us-east-1".into(),
            },
        },
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (cgr.dev/chainguard/minio)"]
async fn an_upload_to_minio_follows_the_limit() {
    let user = "arka-test";
    let password = format!("Arka-{}", uuid::Uuid::now_v7().simple());
    let (_container, port) = start_minio(user, &password).await;
    let s3 = client(port, user, &password);
    let cancel = CancellationToken::new();
    let mut ready = false;
    for _ in 0..120 {
        if s3.create_bucket(&cancel).await.is_ok() {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(ready, "minio never became ready");

    let id = DestinationId::new();
    let secrets = Arc::new(MemorySecretStore::default());
    secrets.insert("arka/dest/s3/secret", &password);
    let inner = CloudDestinationStore::new(
        id,
        &DestinationLocation::S3 {
            provider: S3Provider::Minio,
            endpoint: Some(HttpsUrl::new(format!("http://127.0.0.1:{port}")).unwrap()),
            region: S3Region::new("us-east-1").unwrap(),
            bucket: BucketName::new("arka-copies").unwrap(),
            prefix: RelativePath::new("limited").unwrap(),
            path_style: true,
            access_key: AccessKeyId::new(user).unwrap(),
            secret: SecretRef::new("arka/dest/s3/secret").unwrap(),
        },
        secrets,
        arka_engines::cloud::http::HttpClient::new(),
    )
    .unwrap();
    let governor = Arc::new(TokenBucketGovernor::new(
        Arc::new(SystemClock),
        Arc::new(TokioMonotonic::new()),
        system_local_time(),
    ));
    let limit = |up: Option<u64>, down: Option<u64>| {
        BandwidthPolicy::new(
            up.map(|b| RateLimit::new(b).unwrap()),
            down.map(|b| RateLimit::new(b).unwrap()),
            vec![],
        )
        .unwrap()
    };
    governor.set_destination(id, Some(limit(Some(MB), Some(4 * MB))));
    let store = TrackedStore::new(Arc::new(inner), Arc::new(WriteGate::default()))
        .limited(Some(DestinationLimiter::new(governor.clone(), id)));

    // 12 MB: two parts of a multipart upload, sent at once and sharing the 1 MB/s.
    let size = 12 * MB;
    let staging = tempfile::tempdir().unwrap();
    let file = staging.path().join("v.zip");
    let bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
    std::fs::write(&file, &bytes).unwrap();
    let target = RepositoryPath::new("web-01/files-www/2026-11-30_031500.zip").unwrap();
    let ctx = TransferContext::detached(CancellationToken::new());
    let started = Instant::now();
    store
        .store(
            &file,
            &target,
            &Sha256::new(SHA).unwrap(),
            Delivery::Copy,
            &ctx,
        )
        .await
        .unwrap();
    let secs = started.elapsed().as_secs_f64();
    // The first second of tokens goes at once: (12 − 1) MB at 1 MB/s.
    #[allow(clippy::cast_precision_loss)]
    let expected = (size - MB) as f64 / MB as f64;
    assert!(
        (secs - expected).abs() <= expected * 0.10,
        "the upload took {secs:.1} s, expected {expected:.1} s ± 10 %"
    );
    assert!(
        ctx.trace().was_throttled(),
        "the speed sample is marked as limited"
    );
    assert_eq!(ctx.trace().limit_bps(), Some(MB));

    // The download is limited to 4 MB/s: (12 − 4) MB take ~2 s.
    let started = Instant::now();
    let mut reader = store.open(&target).await.unwrap();
    let mut back = Vec::new();
    reader.read_to_end(&mut back).await.unwrap();
    let secs = started.elapsed().as_secs_f64();
    assert_eq!(back.len() as u64, size);
    assert!(
        (1.6..=3.0).contains(&secs),
        "the download took {secs:.1} s, expected ~2 s"
    );

    // Without a limit the same upload is much faster.
    governor.set_destination(id, None);
    let target = RepositoryPath::new("web-01/files-www/2026-11-30_041500.zip").unwrap();
    let started = Instant::now();
    store
        .store(
            &file,
            &target,
            &Sha256::new(SHA).unwrap(),
            Delivery::Copy,
            &TransferContext::detached(CancellationToken::new()),
        )
        .await
        .unwrap();
    assert!(started.elapsed().as_secs_f64() < expected / 2.0);
}
