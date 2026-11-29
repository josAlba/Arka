//! MongoDB, Redis and Docker volume sources end to end with the REAL pipelines (RF-56, RF-57,
//! RF-58):
//!
//! - **MongoDB** 7 (standalone): `mongodump` → restore into a new database with the same
//!   documents per collection and the same `dbHash`; `Only(collections)`; and a single-node
//!   replica set copied whole (`*`) with `--oplog`.
//! - **Redis** 7 with a password: the RDB over the network (`redis-cli --rdb`) and through SSH
//!   (`BGSAVE` through a tunnel + SFTP, Redis sharing the network and `/data` of an sshd
//!   container), and the guided restore (the RDB uploaded next to the live one).
//! - **Docker volumes** through SSH (`docker:dind` + sshd sharing `/var/lib/docker`): the files
//!   of the real mount point, the container that uses it paused during the copy and running
//!   again afterwards, and a restore back into the volume.
//!
//! `cargo test -p arka-infrastructure --test new_sources_e2e -- --include-ignored`
//! (Docker; MongoDB and `redis-cli --rdb` need `mongodump`/`mongorestore`/`redis-cli` on
//! this computer, or `ARKA_MONGO_BIN_DIR` / `ARKA_REDIS_BIN_DIR`: without them those parts
//! are skipped with a message).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

#[path = "../../engines/tests/docker_lab/mod.rs"]
mod docker_lab;
mod phase2;

use std::io::Read;
use std::time::Duration;

use arka_application::commands::{RestoreItemInput, RestoreTargetInput};
use arka_application::dto::{AccessKindDto, DbRestoreModeDto};
use arka_domain::catalog::BackupVersion;
use arka_domain::inventory::{
    Access, AccessKind, HostKeyFingerprint, Port, RedisCopy, SecretRef, Server, SshAuth, TlsMode,
    Username,
};
use arka_domain::tasks::{DbName, Source, TableFilter, TableName, TableSelection};
use arka_engines::cli_tools::{self, MONGODUMP, MONGORESTORE, REDIS_CLI};
use arka_infrastructure::connectors::{default_registry, default_restore_registry};
use phase2::{Harness, assert_succeeded, exec_ok, exec_until_ok, harness};
use testcontainers::core::{IntoContainerPort, Mount, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

const MONGO_PW: &str = "mongo-Arka1";
const REDIS_PW: &str = "redis-Arka1";
const SSH_USER: &str = "deploy";
const SSH_PW: &str = "ssh-Arka1";

async fn tools(specs: &[&cli_tools::ToolSpec]) -> bool {
    for spec in specs {
        if let Err(e) = cli_tools::find(spec).await {
            eprintln!("SKIPPED: {e}");
            return false;
        }
    }
    true
}

fn version_bytes(h: &Harness, version: &BackupVersion, suffix: &str) -> Vec<u8> {
    let zip = h
        .dir
        .path()
        .join("ArkaBackups")
        .join(version.file().as_str());
    let mut archive = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
    let name = archive
        .file_names()
        .filter_map(Result::ok)
        .find(|n| n.starts_with("db/") && n.ends_with(suffix))
        .unwrap()
        .into_owned();
    let mut out = Vec::new();
    archive
        .by_name(&name)
        .unwrap()
        .read_to_end(&mut out)
        .unwrap();
    out
}

// --- MongoDB ---------------------------------------------------------------------------------

fn mongo_access(port: u16, secret: &str) -> Access {
    Access::Mongo {
        port: Port::new(port).unwrap(),
        user: Username::new("root").unwrap(),
        secret: SecretRef::new(secret).unwrap(),
        tls: TlsMode::Disabled,
        tunnel: None,
        auth_source: DbName::new("admin").unwrap(),
    }
}

async fn mongosh(c: &ContainerAsync<GenericImage>, db: &str, js: &str) -> String {
    let js = js.replace('\'', "'\"'\"'");
    exec_ok(
        c,
        &format!(
            "mongosh --quiet -u root -p {MONGO_PW} --authenticationDatabase admin {db} --eval '{js}'"
        ),
    )
    .await
    .trim()
    .to_owned()
}

const MONGO_SEED: &str = "db.orders.insertMany(Array.from({length: 1500}, (_, i) => ({ n: i, total: NumberDecimal((i * 1.25).toFixed(2)), when: new Date(1700000000000 + i * 1000), tags: [\"a\", \"ñ\", \"😀\"], blob: BinData(0, \"AAECAwQ=\") }))); \
db.customers.insertMany(Array.from({length: 40}, (_, i) => ({ _id: i, name: \"cliente \" + i, nested: { deep: { x: i } } }))); \
db.logs.insertOne({ msg: \"hola\" }); db.orders.createIndex({ n: 1 }); print(\"ok\")";

async fn hashes(c: &ContainerAsync<GenericImage>, db: &str) -> String {
    mongosh(
        c,
        db,
        "const h = db.runCommand({dbHash: 1}).collections; print(JSON.stringify(Object.keys(h).sort().map(k => k + \"=\" + h[k])))",
    )
    .await
}

fn mongo_item(
    server: &Server,
    version: &BackupVersion,
    db: &str,
    replace: bool,
    tables: Option<Vec<&str>>,
) -> RestoreItemInput {
    RestoreItemInput {
        version_id: version.id().to_string(),
        target: RestoreTargetInput::Database {
            server_id: server.id().to_string(),
            access: Some(AccessKindDto::Mongo),
            database: db.into(),
            mode: if replace {
                DbRestoreModeDto::ReplaceExisting
            } else {
                DbRestoreModeDto::CreateNew
            },
            confirmed_name: replace.then(|| db.to_owned()),
            tables: tables.map(|t| t.into_iter().map(str::to_owned).collect()),
            file: None,
        },
    }
}

fn mongo_source(db: &str, only: Option<Vec<&str>>) -> Source {
    Source::Database {
        access: AccessKind::Mongo,
        database: DbName::new(db).unwrap(),
        selection: match only {
            None => TableSelection::all(),
            Some(list) => TableSelection::new(
                TableFilter::Only(
                    list.into_iter()
                        .map(|t| TableName::new(t).unwrap())
                        .collect(),
                ),
                vec![],
            )
            .unwrap(),
        },
        container: None,
        file: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mongo:7) and mongodump/mongorestore"]
async fn mongodb_backup_and_restores() {
    // Standalone with authentication.
    let c = GenericImage::new("mongo", "7")
        .with_exposed_port(27017.tcp())
        .with_wait_for(WaitFor::message_on_stdout("Waiting for connections"))
        .with_env_var("MONGO_INITDB_ROOT_USERNAME", "root")
        .with_env_var("MONGO_INITDB_ROOT_PASSWORD", MONGO_PW)
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .unwrap();
    let port = c.get_host_port_ipv4(27017).await.unwrap();
    if !tools(&[&MONGODUMP, &MONGORESTORE]).await {
        c.rm().await.ok();
        return;
    }
    exec_until_ok(
        &c,
        &format!("mongosh --quiet -u root -p {MONGO_PW} --authenticationDatabase admin --eval 'db.runCommand({{ping: 1}})'"),
    )
    .await;
    assert_eq!(mongosh(&c, "shop", MONGO_SEED).await, "ok");
    let original = hashes(&c, "shop").await;

    let h = harness(default_registry(), default_restore_registry());
    h.env.secrets.insert("arka/test/mongo", MONGO_PW);
    let server = h
        .server(
            "mongo-01",
            "127.0.0.1",
            vec![mongo_access(port, "arka/test/mongo")],
        )
        .await;
    let plan = h
        .env
        .seed_source_plan(&server, "shop", mongo_source("shop", None));
    let version = h.backup(&plan).await;
    let archive = version_bytes(&h, &version, ".archive.gz");
    let prelude = arka_engines::mongo::archive::prelude(&archive).unwrap();
    assert!(
        prelude.namespaces.contains(&"shop.orders".to_owned()),
        "{prelude:?}"
    );
    assert!(!prelude.has_oplog, "a standalone has no oplog");

    // A new database: the same documents, collection by collection.
    let job = h
        .restore(
            vec![mongo_item(&server, &version, "shop_copy", false, None)],
            false,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(hashes(&c, "shop_copy").await, original);
    assert_eq!(
        mongosh(&c, "shop_copy", "print(db.orders.countDocuments())").await,
        "1500"
    );

    // ReplaceExisting after changes, and Only(orders).
    mongosh(
        &c,
        "shop_copy",
        "db.orders.deleteMany({n: {$gt: 10}}); db.customers.deleteMany({})",
    )
    .await;
    let job = h
        .restore(
            vec![mongo_item(
                &server,
                &version,
                "shop_copy",
                true,
                Some(vec!["orders"]),
            )],
            false,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(
        mongosh(&c, "shop_copy", "print(db.orders.countDocuments())").await,
        "1500"
    );
    assert_eq!(
        mongosh(&c, "shop_copy", "print(db.customers.countDocuments())").await,
        "0",
        "untouched"
    );
    let job = h
        .restore(
            vec![mongo_item(&server, &version, "shop_copy", true, None)],
            false,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(hashes(&c, "shop_copy").await, original);

    // A selection of collections leaves the others out.
    let only = h.env.seed_source_plan(
        &server,
        "shop-orders",
        mongo_source("shop", Some(vec!["orders"])),
    );
    let v = h.backup(&only).await;
    let p = arka_engines::mongo::archive::prelude(&version_bytes(&h, &v, ".archive.gz")).unwrap();
    assert_eq!(p.namespaces, vec!["shop.orders"]);
    assert!(h.staging_is_empty());
    c.rm().await.ok();

    // A single-node replica set copied whole: with the oplog.
    let rs = GenericImage::new("mongo", "7")
        .with_exposed_port(27017.tcp())
        .with_wait_for(WaitFor::message_on_stdout("Waiting for connections"))
        .with_cmd(["--replSet", "rs0", "--bind_ip_all"])
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .unwrap();
    let rs_port = rs.get_host_port_ipv4(27017).await.unwrap();
    exec_until_ok(
        &rs,
        "mongosh --quiet --eval 'rs.initiate()' || mongosh --quiet --eval 'rs.status().ok'",
    )
    .await;
    exec_until_ok(
        &rs,
        "mongosh --quiet --eval 'if (!db.hello().isWritablePrimary) quit(1)'",
    )
    .await;
    exec_ok(
        &rs,
        &format!("mongosh --quiet admin --eval 'db.createUser({{user: \"root\", pwd: \"{MONGO_PW}\", roles: [\"root\"]}})'"),
    )
    .await;
    exec_ok(
        &rs,
        &format!("mongosh --quiet -u root -p {MONGO_PW} --authenticationDatabase admin shop --eval 'db.orders.insertMany([{{n: 1}}, {{n: 2}}])'"),
    )
    .await;
    let rs_server = h
        .server(
            "mongo-rs",
            "127.0.0.1",
            vec![mongo_access(rs_port, "arka/test/mongo")],
        )
        .await;
    let whole = h
        .env
        .seed_source_plan(&rs_server, "all", mongo_source("*", None));
    let v = h.backup(&whole).await;
    let p = arka_engines::mongo::archive::prelude(&version_bytes(&h, &v, ".archive.gz")).unwrap();
    assert!(
        p.has_oplog,
        "a replica set copied whole carries the oplog: {p:?}"
    );
    assert!(p.namespaces.contains(&"shop.orders".to_owned()));
    assert!(h.staging_is_empty());
    rs.rm().await.ok();
}

// --- Redis -----------------------------------------------------------------------------------

fn redis_access(port: u16, copy: RedisCopy) -> Access {
    Access::Redis {
        port: Port::new(port).unwrap(),
        user: None,
        secret: Some(SecretRef::new("arka/test/redis").unwrap()),
        copy,
    }
}

fn redis_source() -> Source {
    Source::Database {
        access: AccessKind::Redis,
        database: DbName::new("redis").unwrap(),
        selection: TableSelection::all(),
        container: None,
        file: None,
    }
}

async fn redis_seed(c: &ContainerAsync<GenericImage>) {
    exec_ok(
        c,
        &format!(
            "for i in $(seq 1 200); do echo \"SET key:$i value-$i\"; done | REDISCLI_AUTH={REDIS_PW} redis-cli >/dev/null && \
             REDISCLI_AUTH={REDIS_PW} redis-cli -n 3 SET other ñ >/dev/null"
        ),
    )
    .await;
}

/// A Redis container sharing the network namespace of another one, run with the Docker CLI
/// and removed on drop.
struct SharedNetRedis {
    id: String,
}

impl SharedNetRedis {
    async fn start(net_of: &str, volume: &str) -> Self {
        let out = std::process::Command::new("docker")
            .args(["run", "-d", "--network"])
            .arg(format!("container:{net_of}"))
            // Without the image's entrypoint, which sets `umask 0077`: the RDB must be
            // readable by the SSH user that copies it by SFTP (as on a typical server).
            .args(["--entrypoint", "redis-server"])
            .args(["-v", &format!("{volume}:/data"), "redis:7-alpine"])
            .args([
                "--requirepass",
                REDIS_PW,
                "--bind",
                "127.0.0.1",
                "--dir",
                "/data",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "docker run redis: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let me = Self {
            id: String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        };
        for _ in 0..120 {
            let logs = std::process::Command::new("docker")
                .args(["logs", &me.id])
                .output()
                .unwrap();
            if String::from_utf8_lossy(&logs.stdout).contains("Ready to accept connections") {
                return me;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        panic!("redis did not start");
    }

    async fn seed(&self) {
        let script = format!(
            "for i in $(seq 1 200); do echo \"SET key:$i value-$i\"; done | REDISCLI_AUTH={REDIS_PW} redis-cli >/dev/null && \
             REDISCLI_AUTH={REDIS_PW} redis-cli -n 3 SET other ñ >/dev/null"
        );
        let out = std::process::Command::new("docker")
            .args(["exec", &self.id, "sh", "-c", &script])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "seed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

impl Drop for SharedNetRedis {
    fn drop(&mut self) {
        let _ = std::process::Command::new("docker")
            .args(["rm", "-f", &self.id])
            .output();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (redis:7-alpine) and redis-cli"]
async fn redis_rdb_over_the_network() {
    let c = GenericImage::new("redis", "7-alpine")
        .with_exposed_port(6379.tcp())
        .with_wait_for(WaitFor::message_on_stdout("Ready to accept connections"))
        .with_cmd(["redis-server", "--requirepass", REDIS_PW])
        .start()
        .await
        .unwrap();
    let port = c.get_host_port_ipv4(6379).await.unwrap();
    if !tools(&[&REDIS_CLI]).await {
        c.rm().await.ok();
        return;
    }
    redis_seed(&c).await;
    let h = harness(default_registry(), default_restore_registry());
    h.env.secrets.insert("arka/test/redis", REDIS_PW);
    let server = h
        .server(
            "cache-01",
            "127.0.0.1",
            vec![redis_access(port, RedisCopy::Network)],
        )
        .await;
    let plan = h.env.seed_source_plan(&server, "redis", redis_source());
    let version = h.backup(&plan).await;
    let rdb = version_bytes(&h, &version, ".rdb");
    assert!(arka_engines::redis::looks_like_rdb(&rdb), "an RDB file");
    assert!(h.staging_is_empty());
    // Wrong password: rejected.
    h.env.secrets.insert("arka/test/redis", "nope");
    let run = h.run(&plan).await;
    assert!(
        format!("{:?}", run.error()).contains("Auth"),
        "{:?}",
        run.error()
    );
    c.rm().await.ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (linuxserver/openssh-server, redis:7-alpine)"]
async fn redis_rdb_through_ssh_and_guided_restore() {
    let tag = format!("{}-{}", std::process::id(), rand_suffix());
    let volume = format!("arka-redis-data-{tag}");
    let ssh = GenericImage::new("linuxserver/openssh-server", "latest")
        .with_exposed_port(2222.tcp())
        .with_wait_for(WaitFor::message_on_stdout("[ls.io-init] done."))
        .with_mount(Mount::volume_mount(&volume, "/data"))
        .with_env_var("PUID", "1000")
        .with_env_var("PGID", "1000")
        .with_env_var("USER_NAME", SSH_USER)
        .with_env_var("USER_PASSWORD", SSH_PW)
        .with_env_var("PASSWORD_ACCESS", "true")
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .unwrap();
    let ssh_port = ssh.get_host_port_ipv4(2222).await.unwrap();
    // Port forwarding to 127.0.0.1 is what the BGSAVE tunnel needs.
    exec_ok(
        &ssh,
        "sed -i 's/^AllowTcpForwarding no/AllowTcpForwarding yes/' /config/sshd/sshd_config && \
         kill -HUP $(cat /config/sshd.pid) && chmod 777 /data",
    )
    .await;
    // Redis in the network namespace of sshd: it listens on its 127.0.0.1, writes in /data.
    // Started with the Docker CLI: testcontainers tries to create a network called
    // `container:<id>`, which recent Docker engines refuse.
    let redis = SharedNetRedis::start(ssh.id(), &volume).await;
    // Docker copies the image's `/data` (redis, 0755) into the empty volume: open it again
    // for the SSH user, who uploads the guided restore there.
    exec_ok(&ssh, "chmod 777 /data").await;
    redis.seed().await;
    tokio::time::sleep(Duration::from_secs(2)).await;

    let h = harness(default_registry(), default_restore_registry());
    h.env.secrets.insert("arka/test/redis", REDIS_PW);
    h.env.secrets.insert("arka/test/sftp", SSH_PW);
    // Learn the host key (TOFU), then trust it.
    let key = arka_engines::sftp::probe(&arka_engines::sftp::SftpConnInfo {
        host: "127.0.0.1".into(),
        port: ssh_port,
        user: SSH_USER.into(),
        auth: arka_engines::sftp::SftpAuth::Password(secrecy::SecretString::from(SSH_PW)),
        expected_host_key: None,
    })
    .await
    .unwrap()
    .host_key_fingerprint;
    let sftp = Access::Sftp {
        port: Port::new(ssh_port).unwrap(),
        user: Username::new(SSH_USER).unwrap(),
        auth: SshAuth::Password(SecretRef::new("arka/test/sftp").unwrap()),
        host_key: Some(HostKeyFingerprint::new(&key).unwrap()),
    };
    let server = h
        .server(
            "cache-02",
            "127.0.0.1",
            vec![sftp, redis_access(6379, RedisCopy::SftpCredentials)],
        )
        .await;
    let plan = h.env.seed_source_plan(&server, "redis", redis_source());
    let version = h.backup(&plan).await;
    let rdb = version_bytes(&h, &version, ".rdb");
    assert!(arka_engines::redis::looks_like_rdb(&rdb));
    let live = exec_ok(&ssh, "cat /data/dump.rdb | od -An -c | head -c 20").await;
    assert!(live.contains('R'), "the live RDB exists: {live}");

    // Guided restore: uploaded next to the live one, nothing replaced.
    let job = h
        .restore(
            vec![RestoreItemInput {
                version_id: version.id().to_string(),
                target: RestoreTargetInput::Database {
                    server_id: server.id().to_string(),
                    access: Some(AccessKindDto::Redis),
                    database: "redis".into(),
                    mode: DbRestoreModeDto::CreateNew,
                    confirmed_name: None,
                    tables: None,
                    file: None,
                },
            }],
            false,
        )
        .await;
    assert_succeeded(&job);
    let uploaded = exec_ok(&ssh, "wc -c < /data/dump.rdb.arka-restore").await;
    assert_eq!(uploaded.trim(), rdb.len().to_string());
    assert!(h.staging_is_empty());
    drop(redis);
    ssh.rm().await.ok();
    let _ = std::process::Command::new("docker")
        .args(["volume", "rm", "-f", &volume])
        .output();
}

// --- Docker volumes --------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (docker:dind, linuxserver/openssh-server)"]
async fn docker_volume_through_ssh_with_its_container_paused() {
    use arka_domain::inventory::{DockerTransport, MonitoringMode, SocketPath};
    let lab = docker_lab::DockerLab::start_with(false, true).await;
    lab.docker("volume create shop_data").await;
    lab.docker(
        "run --rm -v shop_data:/d arka/mini:1 sh -c 'mkdir -p /d/img && echo hola > /d/a.txt && echo foto > /d/img/p.jpg'",
    )
    .await;
    lab.docker("run -d --name shop-web -v shop_data:/d arka/mini:1 sleep 100000")
        .await;
    // The user of sshd may read the volumes (root on a real server).
    docker_lab::exec_ok(
        &lab.dind,
        "chmod -R a+rwX /var/lib/docker/volumes && chmod a+rx /var/lib/docker",
    )
    .await;

    let h = harness(default_registry(), default_restore_registry());
    h.env
        .secrets
        .insert("arka/test/docker", docker_lab::SSH_PASSWORD);
    let key = arka_engines::sftp::probe(&arka_engines::sftp::SftpConnInfo {
        host: "127.0.0.1".into(),
        port: lab.ssh_port,
        user: docker_lab::SSH_USER.into(),
        auth: arka_engines::sftp::SftpAuth::Password(secrecy::SecretString::from(
            docker_lab::SSH_PASSWORD,
        )),
        expected_host_key: None,
    })
    .await
    .unwrap()
    .host_key_fingerprint;
    let docker = Access::Docker {
        transport: DockerTransport::Ssh {
            port: Port::new(lab.ssh_port).unwrap(),
            user: Username::new(docker_lab::SSH_USER).unwrap(),
            auth: SshAuth::Password(SecretRef::new("arka/test/docker").unwrap()),
            host_key: Some(HostKeyFingerprint::new(&key).unwrap()),
            socket: SocketPath::new(docker_lab::SOCKET).unwrap(),
        },
        monitoring: MonitoringMode::Off,
    };
    let server = h.server("docker-01", "127.0.0.1", vec![docker]).await;
    let plan = h.env.seed_volume_plan(&server, "shop_data", true);
    let version = h.backup(&plan).await;
    let zip = h
        .dir
        .path()
        .join("ArkaBackups")
        .join(version.file().as_str());
    let archive = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
    let names: Vec<String> = archive
        .file_names()
        .filter_map(Result::ok)
        .map(std::borrow::Cow::into_owned)
        .collect();
    assert!(names.contains(&"files/a.txt".to_owned()), "{names:?}");
    assert!(names.contains(&"files/img/p.jpg".to_owned()), "{names:?}");
    // Paused during the copy, running again afterwards.
    let state = lab.docker("inspect -f '{{.State.Status}}' shop-web").await;
    assert_eq!(state.trim(), "running");

    // Restore into the volume (overwriting a changed file).
    lab.docker("exec shop-web sh -c 'echo cambiado > /d/a.txt'")
        .await;
    let job = h
        .restore(
            vec![RestoreItemInput {
                version_id: version.id().to_string(),
                target: RestoreTargetInput::ServerFiles {
                    server_id: server.id().to_string(),
                    access: AccessKindDto::Docker,
                    root: "/var/lib/docker/volumes/shop_data/_data".into(),
                    conflict: arka_application::dto::ConflictPolicyDto::Overwrite,
                    subset: Vec::new(),
                },
            }],
            false,
        )
        .await;
    assert_succeeded(&job);
    let content = lab.docker("exec shop-web cat /d/a.txt").await;
    assert_eq!(content.trim(), "hola");
    assert!(h.staging_is_empty());
    lab.stop().await;
}

fn rand_suffix() -> u32 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0)
}
