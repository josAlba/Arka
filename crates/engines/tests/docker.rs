//! The Docker engine client against a real engine (`docker:dind`) reachable only through
//! SSH (`linuxserver/openssh-server`): the API over the forwarded socket, the CLI fallback
//! over `exec` when forwarding is forbidden, TOFU of the host key, the read-only allowlist,
//! no environment variables, and concurrent requests over one connection.
//!
//! `cargo test -p arka-engines --test docker -- --include-ignored` (Docker).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod docker_lab;

use arka_engines::EngineError;
use arka_engines::docker::{
    CpuStats, DockerClient, DockerFailure, DockerTarget, Transport, failure_of,
};
use arka_engines::sftp::SftpAuth;
use arka_engines::ssh_tunnel::{SshTunnelInfo, scan_host_key};
use docker_lab::{DockerLab, SOCKET, SSH_PASSWORD, SSH_USER};
use secrecy::SecretString;

fn target(lab: &DockerLab, expected: Option<String>, password: &str) -> DockerTarget {
    DockerTarget::Ssh {
        ssh: SshTunnelInfo {
            host: "127.0.0.1".into(),
            port: lab.ssh_port,
            user: SSH_USER.into(),
            auth: SftpAuth::Password(SecretString::from(password.to_owned())),
            expected_host_key: expected,
            jump: None,
        },
        socket: SOCKET.into(),
    }
}

async fn read_everything(client: &DockerClient) {
    let version = client.version().await.unwrap();
    assert!(!version.version.is_empty());
    let info = client.info().await.unwrap();
    assert!(info.cpus >= 1);
    assert_eq!(info.containers, 4);
    let list = client.list().await.unwrap();
    let names: Vec<_> = list.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["broken", "done", "shop-api", "shop-db"]);
    let db = list.iter().find(|c| c.name == "shop-db").unwrap();
    assert_eq!(db.id.len(), 64, "full ids");
    assert_eq!(db.state, "running");
    assert_eq!(db.label("com.docker.compose.project"), Some("shop"));
    assert_eq!(db.label("com.docker.compose.service"), Some("db"));
    assert!(
        db.ports
            .iter()
            .any(|p| p.private == 3306 && p.public == Some(13306))
    );
    let broken = list.iter().find(|c| c.name == "broken").unwrap();
    assert_eq!(broken.state, "exited");
    assert_eq!(broken.exit_code(), Some(3));
    // Inspect: started, labels and ports, and never the environment.
    let inspect = client.inspect(&db.id).await.unwrap();
    assert!(inspect.started_at.is_some());
    assert_eq!(inspect.labels["com.docker.compose.project"], "shop");
    assert!(
        !format!("{inspect:?}").contains("hunter2"),
        "no environment variables"
    );
    let broken = client.inspect(&broken.id).await.unwrap();
    assert_eq!(broken.exit_code, 3);
    // Stats of a running container.
    let stats = client.stats(&db.id).await.unwrap();
    match (client.transport(), stats.cpu) {
        (Transport::Api, CpuStats::Counters { online_cpus, .. }) => assert!(online_cpus >= 1),
        (Transport::Cli, CpuStats::Percent(p)) => assert!(p >= 0.0),
        other => panic!("unexpected {other:?}"),
    }
    assert!(stats.memory_used > 0 || client.transport() == Transport::Cli);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn the_api_over_the_forwarded_socket_and_the_cli_fallback() {
    let lab = DockerLab::start(true).await;
    lab.seed().await;

    // First use: no expected key, the fingerprint is reported without authenticating (TOFU).
    let err = DockerClient::connect(&target(&lab, None, SSH_PASSWORD))
        .await
        .unwrap_err();
    let EngineError::HostKeyUnconfirmed { fingerprint } = err else {
        panic!("expected the fingerprint to confirm, got {err:?}");
    };
    assert!(fingerprint.starts_with("SHA256:"));
    assert_eq!(
        scan_host_key("127.0.0.1", lab.ssh_port).await.unwrap(),
        fingerprint
    );
    // Once confirmed, it connects.
    let client = DockerClient::connect(&target(&lab, Some(fingerprint.clone()), SSH_PASSWORD))
        .await
        .unwrap();
    assert_eq!(client.transport(), Transport::Api);
    assert_eq!(client.host_key_fingerprint(), Some(fingerprint.as_str()));
    read_everything(&client).await;

    // Read-only: anything off the allowlist is refused before it is sent.
    let db = client
        .list()
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.name == "shop-db")
        .unwrap();
    for (method, path) in [
        ("POST", format!("/containers/{}/stop", db.id)),
        ("POST", format!("/containers/{}/restart", db.id)),
        ("DELETE", format!("/containers/{}?force=1", db.id)),
        ("GET", format!("/containers/{}/logs?stdout=1", db.id)),
        ("GET", "/images/json".to_owned()),
    ] {
        let err = client.request(method, &path).await.unwrap_err();
        assert!(
            matches!(err, EngineError::InvalidInput(_)),
            "{method} {path}: {err:?}"
        );
    }
    let running = lab.docker("ps -q --filter name=shop-db").await;
    assert!(
        !running.trim().is_empty(),
        "still running: nothing reached the engine"
    );

    // Concurrency: many requests at once over one SSH connection (≤ 8 channels).
    let ids: Vec<_> = client
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    let calls = (0..24).map(|i| {
        let id = ids[i % ids.len()].clone();
        let client = &client;
        async move { client.inspect(&id).await.map(|d| d.id) }
    });
    let results = futures_util::future::join_all(calls).await;
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    client.close().await;
    assert!(client.list().await.is_err(), "closed");

    // The trusted key is accepted; another one is refused before authenticating.
    let trusted = DockerClient::connect(&target(&lab, Some(fingerprint.clone()), SSH_PASSWORD))
        .await
        .unwrap();
    trusted.close().await;
    let err = DockerClient::connect(&target(
        &lab,
        Some("SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s".into()),
        SSH_PASSWORD,
    ))
    .await
    .unwrap_err();
    assert_eq!(failure_of(&err), DockerFailure::HostKey);
    let err = DockerClient::connect(&target(&lab, Some(fingerprint.clone()), "wrong"))
        .await
        .unwrap_err();
    assert_eq!(failure_of(&err), DockerFailure::Auth);

    // The server forbids socket forwarding: the same answers through the CLI over `exec`.
    lab.set_forwarding(false).await;
    let cli = DockerClient::connect(&target(&lab, Some(fingerprint), SSH_PASSWORD))
        .await
        .unwrap();
    assert_eq!(cli.transport(), Transport::Cli);
    read_everything(&cli).await;
    cli.close().await;
    lab.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn errors_explain_why_docker_does_not_answer() {
    // No CLI on the server: forwarding forbidden is reported as such.
    let lab = DockerLab::start(false).await;
    let key = scan_host_key("127.0.0.1", lab.ssh_port).await.unwrap();
    lab.set_forwarding(false).await;
    let err = DockerClient::connect(&target(&lab, Some(key.clone()), SSH_PASSWORD))
        .await
        .unwrap_err();
    assert_eq!(
        failure_of(&err),
        DockerFailure::ForwardingForbidden,
        "{err:?}"
    );
    lab.set_forwarding(true).await;
    // A socket that does not exist: Docker stopped.
    let missing = DockerTarget::Ssh {
        ssh: match target(&lab, Some(key.clone()), SSH_PASSWORD) {
            DockerTarget::Ssh { ssh, .. } => ssh,
            DockerTarget::Local { .. } => unreachable!(),
        },
        socket: "/run/docker-host/nope.sock".into(),
    };
    let err = DockerClient::connect(&missing).await.unwrap_err();
    assert_eq!(failure_of(&err), DockerFailure::DockerStopped, "{err:?}");
    // The socket without permission (only inside this lab).
    lab.docker("version >/dev/null && chmod 600 /var/run/docker.sock")
        .await;
    let err = DockerClient::connect(&target(&lab, Some(key), SSH_PASSWORD))
        .await
        .unwrap_err();
    assert!(
        failure_of(&err) == DockerFailure::SocketPermission,
        "{err:?}"
    );
    lab.stop().await;
}
