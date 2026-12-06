//! A Docker engine reachable only through SSH, for the container tests (ADR-010):
//!
//! - `docker:dind` (privileged, isolated: its own engine, nothing of the host's) with its
//!   `/var/run` in a volume of its own;
//! - `linuxserver/openssh-server` with that volume at `/run/docker-host` (the socket is
//!   `/run/docker-host/docker.sock`), password login and, optionally, the `docker` CLI
//!   copied from the dind image (for the `exec` fallback).
//!
//! The containers inside dind run a tiny image built offline from the dind filesystem
//! (`docker import` of busybox + musl), so the tests need no registry.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, Mount, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

pub const SSH_USER: &str = "deploy";
pub const SSH_PASSWORD: &str = "docker-Arka1";
pub const SOCKET: &str = "/run/docker-host/docker.sock";

pub struct DockerLab {
    pub dind: ContainerAsync<GenericImage>,
    pub ssh: ContainerAsync<GenericImage>,
    pub ssh_port: u16,
    volume: String,
    /// The `/var/lib/docker` of dind, also mounted (read-only) in sshd (`start_with`).
    data: Option<String>,
}

pub async fn exec(container: &ContainerAsync<GenericImage>, script: &str) -> (i64, String, String) {
    let mut res = container
        .exec(ExecCommand::new(["sh", "-c", script]).with_cmd_ready_condition(CmdWaitFor::exit()))
        .await
        .unwrap();
    let stdout = String::from_utf8_lossy(&res.stdout_to_vec().await.unwrap()).into_owned();
    let stderr = String::from_utf8_lossy(&res.stderr_to_vec().await.unwrap()).into_owned();
    (res.exit_code().await.unwrap().unwrap_or(-1), stdout, stderr)
}

pub async fn exec_ok(container: &ContainerAsync<GenericImage>, script: &str) -> String {
    let (code, out, err) = exec(container, script).await;
    assert_eq!(code, 0, "{script}\n{out}\n{err}");
    out
}

impl DockerLab {
    /// Starts dind + sshd. `with_cli`: the `docker` CLI is also available over SSH.
    pub async fn start(with_cli: bool) -> Self {
        Self::start_with(with_cli, false).await
    }

    /// Like [`Self::start`]; `share_data`: the volumes of dind are visible in sshd at the
    /// same path (`/var/lib/docker`), for the copies of Docker volumes (RF-58).
    pub async fn start_with(with_cli: bool, share_data: bool) -> Self {
        let tag = format!("{}-{}", std::process::id(), rand_suffix());
        let volume = format!("arka-docker-run-{tag}");
        let network = format!("arka-docker-{tag}");
        let data = share_data.then(|| format!("arka-docker-data-{tag}"));
        let mut dind = GenericImage::new("docker", "dind")
            .with_wait_for(WaitFor::message_on_stderr(
                "API listen on /var/run/docker.sock",
            ))
            .with_privileged(true)
            .with_network(&network)
            .with_env_var("DOCKER_TLS_CERTDIR", "")
            .with_mount(Mount::volume_mount(&volume, "/var/run"))
            .with_startup_timeout(Duration::from_secs(180));
        if let Some(data) = &data {
            dind = dind.with_mount(Mount::volume_mount(data, "/var/lib/docker"));
        }
        let dind = dind.start().await.expect("start docker:dind");
        // The ssh user is not in the socket's group: open it (only inside this lab).
        exec_ok(
            &dind,
            "chmod 666 /var/run/docker.sock && cp /usr/local/bin/docker /var/run/docker-cli",
        )
        .await;
        // An image built offline: busybox and musl of the dind filesystem.
        exec_ok(
            &dind,
            "tar -C / -cf /tmp/mini.tar bin lib && docker import /tmp/mini.tar arka/mini:1 >/dev/null",
        )
        .await;
        let mut ssh = GenericImage::new("linuxserver/openssh-server", "latest")
            .with_exposed_port(2222.tcp())
            .with_wait_for(WaitFor::message_on_stdout("[ls.io-init] done."))
            .with_network(&network)
            .with_mount(Mount::volume_mount(&volume, "/run/docker-host"))
            .with_env_var("PUID", "1000")
            .with_env_var("PGID", "1000")
            .with_env_var("USER_NAME", SSH_USER)
            .with_env_var("USER_PASSWORD", SSH_PASSWORD)
            .with_env_var("PASSWORD_ACCESS", "true")
            .with_startup_timeout(Duration::from_secs(120));
        if let Some(data) = &data {
            ssh = ssh.with_mount(Mount::volume_mount(data, "/var/lib/docker"));
        }
        let ssh = ssh.start().await.expect("start sshd");
        let ssh_port = ssh.get_host_port_ipv4(2222).await.unwrap();
        // The image forbids forwarding (OpenSSH also checks `AllowTcpForwarding` for sockets).
        exec_ok(
            &ssh,
            "sed -i 's/^AllowTcpForwarding no/AllowTcpForwarding yes/' /config/sshd/sshd_config && \
             kill -HUP $(cat /config/sshd.pid)",
        )
        .await;
        wait_for_login(ssh_port).await;
        if with_cli {
            exec_ok(
                &ssh,
                "ln -sf /run/docker-host/docker-cli /usr/local/bin/docker && \
                 ln -sf /run/docker-host/docker.sock /var/run/docker.sock",
            )
            .await;
        }
        Self {
            dind,
            ssh,
            ssh_port,
            volume,
            data,
        }
    }

    /// Runs `docker …` inside dind.
    pub async fn docker(&self, args: &str) -> String {
        exec_ok(&self.dind, &format!("docker {args}")).await
    }

    /// `AllowStreamLocalForwarding yes|no` and reload sshd.
    pub async fn set_forwarding(&self, allowed: bool) {
        let value = if allowed { "yes" } else { "no" };
        exec_ok(
            &self.ssh,
            &format!(
                "sed -i '/^AllowStreamLocalForwarding/d' /config/sshd/sshd_config && \
                 echo 'AllowStreamLocalForwarding {value}' >> /config/sshd/sshd_config && \
                 kill -HUP $(cat /config/sshd.pid)"
            ),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    /// The sample containers: a compose project `shop` (db healthy + api), a stopped one with
    /// an error, a clean exit and a container restarting in a loop.
    pub async fn seed(&self) {
        self.docker(
            "run -d --name shop-db --label com.docker.compose.project=shop \
             --label com.docker.compose.service=db --health-cmd true --health-interval 1s \
             -e MYSQL_ROOT_PASSWORD=hunter2 -p 13306:3306 arka/mini:1 sleep 100000",
        )
        .await;
        self.docker(
            "run -d --name shop-api --label com.docker.compose.project=shop \
             --label com.docker.compose.service=api arka/mini:1 sleep 100000",
        )
        .await;
        self.docker("run --name broken arka/mini:1 sh -c 'exit 3' || true")
            .await;
        self.docker("run --name done arka/mini:1 true").await;
    }

    pub async fn stop(self) {
        let _ = self.ssh.rm().await;
        let _ = self.dind.rm().await;
        let _ = std::process::Command::new("docker")
            .args(["volume", "rm", "-f", &self.volume])
            .output();
        if let Some(data) = &self.data {
            let _ = std::process::Command::new("docker")
                .args(["volume", "rm", "-f", data])
                .output();
        }
    }
}

fn rand_suffix() -> u32 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0)
}

/// Waits until sshd (reloaded above) accepts the password and forwards the socket: under load
/// the reload and the init of the image can lag behind the "done" line.
async fn wait_for_login(port: u16) {
    use arka_engines::docker::{DockerClient, DockerTarget};
    use arka_engines::sftp::SftpAuth;
    use arka_engines::ssh_tunnel::SshTunnelInfo;
    let mut last = String::new();
    for _ in 0..60 {
        // The key is confirmed first (TOFU): an unknown one is never logged into.
        let key = match arka_engines::ssh_tunnel::scan_host_key("127.0.0.1", port).await {
            Ok(key) => key,
            Err(e) => {
                last = e.to_string();
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
        };
        let target = DockerTarget::Ssh {
            ssh: SshTunnelInfo {
                host: "127.0.0.1".into(),
                port,
                user: SSH_USER.into(),
                auth: SftpAuth::Password(secrecy::SecretString::from(SSH_PASSWORD.to_owned())),
                expected_host_key: Some(key),
                jump: None,
            },
            socket: SOCKET.into(),
        };
        match DockerClient::connect(&target).await {
            Ok(client) => {
                client.close().await;
                return;
            }
            Err(e) => last = e.to_string(),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("sshd never accepted the lab login: {last}");
}
