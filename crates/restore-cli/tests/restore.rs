//! `arka-restore` end to end, running the binary: the frozen vectors of the format
//! (`crates/dedup/tests/vectors/`, format §10) laid out as a repository, and small
//! repositories generated deterministically here, in clear and encrypted (password and
//! recovery key), with zip versions next to them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use age::secrecy::ExposeSecret;
use arka_dedup::crypto::Sealer;
use arka_dedup::pack::{BlobCompressor, PackHeader, PackReader, PackWriter};
use arka_dedup::repo::{KeyFile, RepoConfig, pack_path};
use arka_dedup::segment::{Segment, SegmentKind, SegmentPack};
use arka_dedup::tree::{TreeBackup, TreeDedup, TreeFile, TreeWriter, chunker_text};
use arka_dedup::{ChunkId, DedupKey, PackId, hex};
use arka_restore::error::{EXIT_DAMAGED, EXIT_OK, EXIT_PASSWORD, EXIT_USAGE};
use sha2::{Digest, Sha256};

const PASSWORD: &str = "Tr3s-Tigres-Tristes-2026";
/// The recovery key of 32 zero bytes (BIP-39): 23 × "abandon" and "art".
fn recovery_key() -> String {
    let mut k = "abandon ".repeat(23);
    k.push_str("art");
    k
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(&Sha256::digest(bytes))
}

/// SplitMix64 bytes (format §10).
fn splitmix(seed: u64, len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 8);
    let mut state = seed;
    while out.len() < len {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        out.extend_from_slice(&z.to_le_bytes());
    }
    out.truncate(len);
    out
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_arka-restore"))
        .args(args)
        .env_remove(arka_restore::unlock::PASSWORD_ENV)
        .env_remove(arka_restore::unlock::RECOVERY_KEY_ENV)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn hashes(root: &Path) -> BTreeMap<String, String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, sha(&fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// Writes `bytes` with its `.sha256` next to it.
fn write_with_sidecar(path: &Path, bytes: &[u8]) {
    write(path, bytes);
    let mut side = path.as_os_str().to_owned();
    side.push(".sha256");
    write(Path::new(&side), format!("{}\n", sha(bytes)).as_bytes());
}

// ------------------------------------------------------------------- the frozen vectors

fn vectors() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../dedup/tests/vectors")
}

const VECTOR_REPO_ID: [u8; 16] = [
    0x01, 0x93, 0x7a, 0x2e, 0x5c, 0x1f, 0x7c, 0x3e, 0x9a, 0x10, 0x2b, 0x6f, 0x0d, 0x8e, 0x4c, 0x11,
];

/// The vectors of format §10 as a repository in clear.
fn vector_repository(root: &Path) {
    let config = RepoConfig::new(
        VECTOR_REPO_ID,
        chrono::DateTime::from_timestamp(1_764_558_900, 0).unwrap(),
        false,
    );
    write(
        &root.join(".arka/dedup/repo.json"),
        &config.to_json().unwrap(),
    );
    let pack = fs::read(vectors().join("pack-1.pack")).unwrap();
    let id = PackId(Sha256::digest(&pack).into());
    write(&root.join(pack_path(&id, false)), &pack);
    write(
        &root.join(".arka/dedup/index/20251201T031500Z-01937a2e-5c1f-7c3e-9a10-2b6f0d8e4c11.idx"),
        &fs::read(vectors().join("segment-1.idx")).unwrap(),
    );
    write_with_sidecar(
        &root.join("srv/files-web/2025-12-01_031500.tree.zst"),
        &fs::read(vectors().join("tree-1.tree.zst")).unwrap(),
    );
}

fn vector_contents() -> (Vec<u8>, Vec<u8>) {
    let a: Vec<u8> = b"Arka ".iter().copied().cycle().take(10_000).collect();
    let b = splitmix(0xFEED_FACE_CAFE_BEEF, 3_000);
    ([a.clone(), b.clone()].concat(), b)
}

#[test]
fn restores_the_frozen_vectors_of_the_format() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    vector_repository(&repo);

    let listed = run(&["list", s(&repo)]);
    assert_eq!(code(&listed), EXIT_OK, "{listed:?}");
    assert!(stdout(&listed).contains("srv/files-web/2025-12-01_031500"));
    assert!(stdout(&listed).contains("incremental"));

    let ls = run(&["ls", s(&repo), "2025-12-01_031500"]);
    assert_eq!(code(&ls), EXIT_OK, "{ls:?}");
    assert!(stdout(&ls).contains("a.txt") && stdout(&ls).contains("b/c.bin"));

    let out = dir.path().join("out");
    let restored = run(&[
        "restore",
        s(&repo),
        "srv/files-web/2025-12-01_031500",
        s(&out),
    ]);
    assert_eq!(code(&restored), EXIT_OK, "{restored:?}");
    let (a, b) = vector_contents();
    assert_eq!(fs::read(out.join("a.txt")).unwrap(), a);
    assert_eq!(fs::read(out.join("b/c.bin")).unwrap(), b);
    // The date of the row.
    let mtime = fs::metadata(out.join("a.txt")).unwrap().modified().unwrap();
    assert_eq!(
        mtime
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
        1_764_000_000
    );

    // A selection, and nothing overwritten without --overwrite.
    let only = dir.path().join("only");
    let sel = run(&[
        "restore",
        s(&repo),
        "2025-12-01_031500",
        s(&only),
        "--include",
        "b",
    ]);
    assert_eq!(code(&sel), EXIT_OK, "{sel:?}");
    assert_eq!(hashes(&only).keys().collect::<Vec<_>>(), vec!["b/c.bin"]);
    let again = run(&[
        "restore",
        s(&repo),
        "2025-12-01_031500",
        s(&only),
        "--include",
        "b",
    ]);
    assert!(stdout(&again).contains("ya existían"), "{again:?}");

    let checked = run(&["check", s(&repo), "--read-data"]);
    assert_eq!(code(&checked), EXIT_OK, "{checked:?}");
}

#[test]
fn rebuilds_a_lost_index_from_the_packs() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    vector_repository(&repo);
    fs::remove_dir_all(repo.join(".arka/dedup/index")).unwrap();

    // Restoring still works (the tables of the packs are read)…
    let out = dir.path().join("out");
    let restored = run(&["restore", s(&repo), "2025-12-01_031500", s(&out)]);
    assert_eq!(code(&restored), EXIT_OK, "{restored:?}");
    // …and check reports the missing chunks until the index is rebuilt.
    assert_eq!(code(&run(&["check", s(&repo)])), EXIT_DAMAGED);
    let rebuilt = run(&["check", s(&repo), "--rebuild-index"]);
    assert_eq!(code(&rebuilt), EXIT_OK, "{rebuilt:?}");
    let segments: Vec<_> = fs::read_dir(repo.join(".arka/dedup/index"))
        .unwrap()
        .collect();
    assert_eq!(segments.len(), 1);
    assert_eq!(code(&run(&["check", s(&repo)])), EXIT_OK);
}

#[test]
fn a_damaged_pack_fails_with_its_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    vector_repository(&repo);
    let pack = fs::read_dir(repo.join(".arka/dedup/packs"))
        .unwrap()
        .flatten()
        .flat_map(|d| fs::read_dir(d.path()).unwrap().flatten())
        .next()
        .unwrap()
        .path();
    let mut bytes = fs::read(&pack).unwrap();
    bytes[40] ^= 0xff; // Inside the first (zstd) blob.
    fs::write(&pack, bytes).unwrap();
    let out = dir.path().join("out");
    let restored = run(&["restore", s(&repo), "2025-12-01_031500", s(&out)]);
    assert_eq!(code(&restored), EXIT_DAMAGED, "{restored:?}");
    assert!(
        !out.join("a.txt").exists(),
        "nothing half-written with its name"
    );
    assert_eq!(code(&run(&["check", s(&repo)])), EXIT_DAMAGED);
}

#[test]
fn wrong_usage_has_its_exit_code() {
    assert_eq!(code(&run(&["nope"])), EXIT_USAGE);
    assert_eq!(code(&run(&["restore", "/x"])), EXIT_USAGE);
    let help = run(&["--help"]);
    assert_eq!(code(&help), EXIT_OK);
    assert!(stdout(&help).contains("CÓDIGOS DE SALIDA"));
}

// ------------------------------------------------- a generated repository (clear and encrypted)

struct Generated {
    files: BTreeMap<String, Vec<u8>>,
}

/// Writes a repository with one task and two versions (the second shares chunks with the
/// first) and a zip version, encrypted like a destination of Arka if `encrypt`.
fn generated_repository(root: &Path, encrypt: bool) -> Generated {
    let key = DedupKey::from_bytes([7u8; 32]);
    let keys = key.derive();
    let repo_id = [0x42u8; 16];
    let when = chrono::DateTime::from_timestamp(1_780_000_000, 0).unwrap();
    let config = RepoConfig::new(repo_id, when, encrypt);
    write(
        &root.join(".arka/dedup/repo.json"),
        &config.to_json().unwrap(),
    );
    write(&root.join(".arka-repository.json"), b"{}");

    // Keys of the destination (SDD §16.1): identity sealed with the password and with the
    // recovery key, public key in recipients.txt; key.age with the deduplication key.
    let sealer = if encrypt {
        let identity = age::x25519::Identity::generate();
        let recipient = identity.to_public().to_string();
        let text = format!("# test\n{}\n", identity.to_string().expose_secret());
        for (file, secret) in [
            ("identity.age", PASSWORD.to_owned()),
            ("identity.recovery.age", recovery_key()),
        ] {
            let mut r = age::scrypt::Recipient::new(age::secrecy::SecretString::from(secret));
            r.set_work_factor(10);
            write(
                &root.join(".arka/keys").join(file),
                &age::encrypt(&r, text.as_bytes()).unwrap(),
            );
        }
        write(
            &root.join(".arka/keys/recipients.txt"),
            format!("{recipient}\n").as_bytes(),
        );
        let sealer = Sealer::new([recipient.as_str()]).unwrap();
        let mut key_file = KeyFile::default();
        key_file.push(&key, when);
        write(
            &root.join(".arka/dedup/key.age"),
            &sealer.seal_bytes(&key_file.to_json().unwrap()).unwrap(),
        );
        Some(sealer)
    } else {
        None
    };
    let seal = |bytes: Vec<u8>| match &sealer {
        Some(s) => s.seal_bytes(&bytes).unwrap(),
        None => bytes,
    };

    // Contents: a big file in 3 chunks, a small one, an empty one, in folders.
    let big = splitmix(1, 2_500_000);
    let mut files = BTreeMap::new();
    files.insert("docs/informe.pdf".to_owned(), big.clone());
    files.insert("notas.txt".to_owned(), b"hola, Arka\n".repeat(50));
    files.insert("vacio/nada.txt".to_owned(), Vec::new());
    let pieces: Vec<&[u8]> = vec![
        &big[..1_000_000],
        &big[1_000_000..2_000_000],
        &big[2_000_000..],
    ];
    let small = files["notas.txt"].clone();

    let mut c = BlobCompressor::new().unwrap();
    let mut w = PackWriter::new(
        Vec::new(),
        PackHeader {
            key_id: keys.key_id(),
            repo_id,
        },
    )
    .unwrap();
    let mut ids: Vec<ChunkId> = Vec::new();
    for p in pieces.iter().copied().chain([&small[..]]) {
        let id = keys.chunk_id(p);
        w.add(&mut c, id, p).unwrap();
        ids.push(id);
    }
    let (plain_pack, _) = w.finish().unwrap();
    let reader = PackReader::open(std::io::Cursor::new(&plain_pack[..])).unwrap();
    let entries = reader.entries().to_vec();
    let stored_pack = seal(plain_pack);
    let pack_id = PackId(Sha256::digest(&stored_pack).into());
    write(&root.join(pack_path(&pack_id, encrypt)), &stored_pack);
    let segment = Segment {
        repo_id,
        kind: SegmentKind::Write,
        created_at: 1_780_000_000,
        packs: vec![SegmentPack {
            pack_id,
            stored_size: stored_pack.len() as u64,
            key_id: keys.key_id(),
            entries,
        }],
    };
    write(
        &root
            .join(".arka/dedup/index")
            .join(arka_dedup::segment::file_name(
                1_780_000_000,
                [9u8; 16],
                encrypt,
            )),
        &seal(segment.encode().unwrap()),
    );

    // Two versions: the first without notas.txt.
    for (n, name) in ["2026-05-28_031500", "2026-05-29_031500"]
        .iter()
        .enumerate()
    {
        let scratch = tempfile::tempdir().unwrap();
        let t = TreeWriter::create(&scratch.path().join("t.sqlite")).unwrap();
        t.set_backup(&TreeBackup {
            version_id: format!("01970000-0000-7000-8000-00000000000{n}"),
            run_id: "01970000-0000-7000-8000-0000000000ff".into(),
            kind: "files".into(),
            format_version: 3,
            ..TreeBackup::default()
        })
        .unwrap();
        let row = |path: &str, kind: &str, data: &[u8], chunks: Option<Vec<ChunkId>>| TreeFile {
            path: path.into(),
            kind: kind.into(),
            size: data.len() as i64,
            mode: Some(0o640),
            mtime: Some(1_779_000_000),
            sha256: (kind == "file").then(|| sha(data)),
            status: "stored".into(),
            chunks,
            ..TreeFile::default()
        };
        t.add_file(&row("docs", "dir", b"", None)).unwrap();
        t.add_file(&row(
            "docs/informe.pdf",
            "file",
            &big,
            Some(ids[..3].to_vec()),
        ))
        .unwrap();
        t.add_file(&row("vacio", "dir", b"", None)).unwrap();
        t.add_file(&row("vacio/nada.txt", "file", b"", Some(vec![])))
            .unwrap();
        t.add_file(&TreeFile {
            path: "enlace".into(),
            kind: "symlink".into(),
            symlink_target: Some("docs".into()),
            status: "skipped".into(),
            ..TreeFile::default()
        })
        .unwrap();
        if n == 1 {
            t.add_file(&row("notas.txt", "file", &small, Some(vec![ids[3]])))
                .unwrap();
        }
        t.set_dedup(&TreeDedup {
            repo_id: arka_dedup::repo::uuid_text(&repo_id),
            key_id: keys.key_id().to_hex(),
            chunker: chunker_text(),
            ..TreeDedup::default()
        })
        .unwrap();
        let tree = scratch.path().join("t.tree.zst");
        t.seal(&tree).unwrap();
        let stored = seal(fs::read(&tree).unwrap());
        write_with_sidecar(
            &root
                .join("web-01/files-www")
                .join(arka_dedup::repo::tree_file_name(name, encrypt)),
            &stored,
        );
    }

    // A zip version of another task (the bytes are opaque to arka-restore).
    let zip = b"PK\x05\x06"
        .iter()
        .copied()
        .chain([0u8; 18])
        .collect::<Vec<_>>();
    let zip_name = if encrypt {
        "2026-05-29_040000.zip.age"
    } else {
        "2026-05-29_040000.zip"
    };
    write_with_sidecar(&root.join("web-01/db-shop").join(zip_name), &seal(zip));
    Generated { files }
}

#[test]
fn restores_a_generated_repository_in_clear() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let g = generated_repository(&repo, false);
    let listed = stdout(&run(&["list", s(&repo)]));
    assert!(
        listed.contains("web-01/files-www/2026-05-28_031500"),
        "{listed}"
    );
    assert!(
        listed.contains("web-01/db-shop/2026-05-29_040000"),
        "{listed}"
    );

    let out = dir.path().join("out");
    let r = run(&["restore", s(&repo), "2026-05-29_031500", s(&out)]);
    assert_eq!(code(&r), EXIT_OK, "{r:?}");
    assert!(stdout(&r).contains("enlaces simbólicos"), "{r:?}");
    let expected: BTreeMap<String, String> =
        g.files.iter().map(|(k, v)| (k.clone(), sha(v))).collect();
    assert_eq!(hashes(&out), expected);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(out.join("notas.txt"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o640);
    }

    // The zip version is copied out.
    let zips = dir.path().join("zips");
    let z = run(&["restore", s(&repo), "2026-05-29_040000", s(&zips)]);
    assert_eq!(code(&z), EXIT_OK, "{z:?}");
    assert!(zips.join("2026-05-29_040000.zip").is_file());

    assert_eq!(code(&run(&["check", s(&repo), "--read-data"])), EXIT_OK);
}

#[test]
fn restores_a_generated_repository_encrypted_with_the_password_or_the_recovery_key() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let g = generated_repository(&repo, true);
    let expected: BTreeMap<String, String> =
        g.files.iter().map(|(k, v)| (k.clone(), sha(v))).collect();
    let password = dir.path().join("password.txt");
    fs::write(&password, format!("{PASSWORD}\n")).unwrap();
    let words = dir.path().join("words.txt");
    fs::write(&words, recovery_key().to_uppercase()).unwrap();
    let wrong = dir.path().join("wrong.txt");
    fs::write(&wrong, "otra-contraseña").unwrap();

    // Listing needs no password.
    let listed = run(&["list", s(&repo)]);
    assert_eq!(code(&listed), EXIT_OK);
    assert!(stdout(&listed).contains("cifrada"));
    // Neither does the light check.
    assert_eq!(code(&run(&["check", s(&repo)])), EXIT_OK);

    let out = dir.path().join("out");
    let bad = run(&[
        "restore",
        s(&repo),
        "2026-05-29_031500",
        s(&out),
        "--password-file",
        s(&wrong),
    ]);
    assert_eq!(code(&bad), EXIT_PASSWORD, "{bad:?}");
    assert!(!out.exists() || hashes(&out).is_empty());

    let r = run(&[
        "restore",
        s(&repo),
        "2026-05-29_031500",
        s(&out),
        "--password-file",
        s(&password),
    ]);
    assert_eq!(code(&r), EXIT_OK, "{r:?}");
    assert_eq!(hashes(&out), expected);

    let by_words = dir.path().join("by-words");
    let r = run(&[
        "restore",
        s(&repo),
        "2026-05-29_031500",
        s(&by_words),
        "--recovery-key-file",
        s(&words),
    ]);
    assert_eq!(code(&r), EXIT_OK, "{r:?}");
    assert_eq!(hashes(&by_words), expected);

    // The same key as an environment variable, and the encrypted zip decrypted.
    let zips = dir.path().join("zips");
    let z = Command::new(env!("CARGO_BIN_EXE_arka-restore"))
        .args(["restore", s(&repo), "2026-05-29_040000", s(&zips)])
        .env(arka_restore::unlock::RECOVERY_KEY_ENV, recovery_key())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(code(&z), EXIT_OK, "{z:?}");
    assert!(
        fs::read(zips.join("2026-05-29_040000.zip"))
            .unwrap()
            .starts_with(b"PK")
    );

    let deep = run(&[
        "check",
        s(&repo),
        "--read-data",
        "--password-file",
        s(&password),
    ]);
    assert_eq!(code(&deep), EXIT_OK, "{deep:?}");
    assert!(
        stdout(&deep).contains("Fragmentos leídos y comprobados: 4"),
        "{deep:?}"
    );
    let ls = run(&[
        "ls",
        s(&repo),
        "2026-05-28_031500",
        "docs",
        "--password-file",
        s(&password),
    ]);
    assert_eq!(code(&ls), EXIT_OK, "{ls:?}");
    assert!(stdout(&ls).contains("docs/informe.pdf") && !stdout(&ls).contains("notas.txt"));
}
