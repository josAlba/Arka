//! Linux/OpenSSH reference workload for #79. No Docker or privileged port.
use super::*;
use arka_domain::inventory::KeyFilePath;
use std::io::Write;
use std::process::{Child, Command};
use tokio::io::AsyncReadExt;

struct TestServer(Child);

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn server(dir: &Path, max_sessions: usize, rtt_ms: u64) -> (TestServer, Access) {
    let key = dir.join("client");
    let host = dir.join("host");
    for path in [&key, &host] {
        assert!(
            Command::new("ssh-keygen")
                .args(["-qt", "ed25519", "-N", "", "-f"])
                .arg(path)
                .status()
                .unwrap()
                .success()
        );
    }
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut cmd = Command::new("/usr/sbin/sshd");
    cmd.args(["-o", &format!("MaxSessions={max_sessions}")]);
    cmd.args(["-D", "-e", "-f", "/dev/null", "-p", &port.to_string(), "-h"])
        .arg(&host);
    for option in [
        "ListenAddress=127.0.0.1",
        "PasswordAuthentication=no",
        "KbdInteractiveAuthentication=no",
        "StrictModes=no",
        "ForceCommand=internal-sftp",
        "Subsystem=sftp internal-sftp",
        "DisableForwarding=yes",
    ] {
        cmd.args(["-o", option]);
    }
    cmd.args([
        "-o",
        &format!("PidFile={}", dir.join("pid").display()),
        "-o",
        &format!("AuthorizedKeysFile={}.pub", key.display()),
    ]);
    let child = TestServer(cmd.spawn().unwrap());
    let port = if rtt_ms == 0 {
        port
    } else {
        delayed_port(port, rtt_ms).await
    };
    let fp = Command::new("ssh-keygen")
        .arg("-lf")
        .arg(host.with_extension("pub"))
        .output()
        .unwrap();
    let fp = String::from_utf8(fp.stdout).unwrap();
    let access = Access::Sftp {
        port: Port::new(port).unwrap(),
        user: Username::new(std::env::var("USER").unwrap()).unwrap(),
        host_key: Some(HostKeyFingerprint::new(fp.split_whitespace().nth(1).unwrap()).unwrap()),
        auth: SshAuth::PrivateKey {
            path: KeyFilePath::new(key.to_str().unwrap()).unwrap(),
            passphrase: None,
        },
        jump: None,
    };
    (child, access)
}

/// Delay each server-to-client byte by one reference RTT. Independent reader/writer
/// tasks preserve pipelining: several responses in flight pay the same delay.
async fn delayed_port(server: u16, rtt_ms: u64) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(async move {
                let remote = TcpStream::connect(("127.0.0.1", server)).await.unwrap();
                client.set_nodelay(true).unwrap();
                remote.set_nodelay(true).unwrap();
                let (mut client_in, mut client_out) = client.into_split();
                let (mut remote_in, mut remote_out) = remote.into_split();
                let (send, mut receive) = tokio::sync::mpsc::channel(128);
                let upstream = tokio::io::copy(&mut client_in, &mut remote_out);
                let read = async {
                    let mut buf = vec![0; 65536];
                    while let Ok(n) = remote_in.read(&mut buf).await {
                        let due = tokio::time::Instant::now() + Duration::from_millis(rtt_ms);
                        if n == 0 || send.send((due, buf[..n].to_vec())).await.is_err() {
                            break;
                        }
                    }
                    drop(send);
                };
                let write = async {
                    while let Some((due, bytes)) = receive.recv().await {
                        tokio::time::sleep_until(due).await;
                        if client_out.write_all(&bytes).await.is_err() {
                            break;
                        }
                    }
                };
                tokio::select! { _ = upstream => {}, _ = async { tokio::join!(read, write); } => {} }
            });
        }
    });
    port
}

fn checksum(mut input: impl Read) -> Vec<u8> {
    let mut hash = sha2::Sha256::new();
    let mut buf = [0; 32_768];
    loop {
        let n = input.read(&mut buf).unwrap();
        if n == 0 {
            return hash.finalize().to_vec();
        }
        hash.update(&buf[..n]);
    }
}

async fn reference(files: usize, bytes: usize, max_sessions: usize, rtt_ms: u64) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("site");
    let (_sshd, access) = server(dir.path(), max_sessions, rtt_ms).await;
    // Alternate repeated text and deterministic pseudo-random data.
    let mut state = 1u32;
    let noise: Vec<_> = (0..10_000)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect();
    let text = vec![b'x'; noise.len()];
    let relative = |i| format!("vendor/pkg{}/{i}.php", i / 200);
    for i in 0..files {
        let path = root.join(relative(i));
        if i % 200 == 0 {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        }
        let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        f.write_all(&(i as u64).to_le_bytes()).unwrap();
        let block = if i % 2 == 0 { &text } else { &noise };
        let mut remaining = bytes - 8;
        while remaining > 0 {
            let n = remaining.min(block.len());
            f.write_all(&block[..n]).unwrap();
            remaining -= n;
        }
        f.flush().unwrap();
    }
    let governor = arka_infrastructure::bandwidth::TokenBucketGovernor::new(
        Arc::new(arka_infrastructure::system::SystemClock),
        Arc::new(arka_infrastructure::bandwidth::TokioMonotonic::new()),
        arka_infrastructure::bandwidth::system_local_time(),
    );
    let h = harness(arka_infrastructure::connectors::limited_registry(Some(
        Arc::new(governor),
    )));
    let server = h.server("reference", vec![access]).await;
    let plan = h.env.seed_files_plan(&server, root.to_str().unwrap());
    let start = Instant::now();
    let run = h.run_with_timeout(&plan, Duration::from_secs(3600)).await;
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "files={files} bytes={} seconds={elapsed:.2} files/s={:.2}",
        files * bytes,
        files as f64 / elapsed
    );
    if rtt_ms == 20 {
        assert!(elapsed <= 1800.0, "30 minute budget: {elapsed}s");
    }
    assert_eq!(run.state(), RunState::Succeeded, "{:?}", run.error());
    let version = h.env.version(run.produced_version().unwrap());
    assert_eq!(version.warnings(), 0);
    let zip = std::fs::File::open(h.root.join(version.file().as_str())).unwrap();
    let mut zip = zip::ZipArchive::new(zip).unwrap();
    assert_eq!(zip.len(), files + 2);
    let restored = dir.path().join("restored");
    zip.extract(&restored).unwrap();
    for i in 0..files {
        let name = relative(i);
        assert_eq!(
            checksum(std::fs::File::open(restored.join("files").join(&name)).unwrap()),
            checksum(std::fs::File::open(root.join(&name)).unwrap()),
            "{name}"
        );
    }
    assert!(h.staging_is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "1 GB OpenSSH reference workload"]
async fn web_small() {
    reference(100_000, 10_000, 2, 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "1 GB OpenSSH reference workload with 20 ms RTT"]
async fn web_small_20ms() {
    reference(100_000, 10_000, 2, 20).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "paired OpenSSH latency measurement"]
async fn sample_20ms() {
    reference(1_000, 10_000, 2, 20).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "1 GB OpenSSH reference workload"]
async fn web_large() {
    reference(8, 125_000_000, 2, 0).await;
}

#[tokio::test]
#[ignore = "requires OpenSSH server"]
async fn refuses_extra_channel() {
    reference(32, 1024, 1, 0).await;
}

/// A server with `MaxSessions=1` rejects the prefetch channel: the copy must fall back to
/// normal reads without failing. This asserts the fallback itself, not only that the run ends.
#[tokio::test]
#[ignore = "requires OpenSSH server"]
async fn a_server_that_refuses_a_second_channel_reads_normally() {
    use arka_engines::sftp::{SftpAuth, SftpConnInfo};

    fn engine_info(access: &Access) -> SftpConnInfo {
        let Access::Sftp {
            port,
            user,
            auth,
            host_key,
            ..
        } = access
        else {
            panic!("not an SFTP access");
        };
        let auth = match auth {
            SshAuth::PrivateKey { path, .. } => SftpAuth::PrivateKey {
                path: PathBuf::from(path.as_str()),
                passphrase: None,
            },
            SshAuth::Password(_) => panic!("the reference server uses a key"),
        };
        SftpConnInfo {
            host: "127.0.0.1".into(),
            port: port.get(),
            user: user.as_str().to_owned(),
            auth,
            expected_host_key: host_key.as_ref().map(|k| k.as_str().to_owned()),
            jump: None,
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("site");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("small.txt");
    std::fs::write(&path, vec![b'x'; 4096]).unwrap();
    let (_sshd, access) = server(dir.path(), 1, 0).await;
    let client = arka_engines::sftp::connect(&engine_info(&access))
        .await
        .unwrap();
    let path = path.to_str().unwrap();
    let fetched = client.prefetch_small(&[path]).await.unwrap();
    assert!(
        fetched.is_empty(),
        "the second channel must be refused, so nothing is prefetched"
    );
    let mut reader = client.open(path).await.unwrap();
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).await.unwrap();
    assert_eq!(bytes, vec![b'x'; 4096]);
}
