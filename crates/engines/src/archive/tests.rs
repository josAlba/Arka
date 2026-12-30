use std::io::{Read, Seek, SeekFrom, Write};

use bytes::Bytes;

use super::*;

fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.max(1);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x & 0xff) as u8
        })
        .collect()
}

fn extract_all(path: &Path) -> Vec<(String, Vec<u8>, Option<u32>, bool)> {
    let mut archive = ZipArchive::new(File::open(path).unwrap()).unwrap();
    let mut out = Vec::new();
    for i in 0..archive.len() {
        let mut f = archive.by_index(i).unwrap();
        let mut data = Vec::new();
        f.read_to_end(&mut data).unwrap();
        out.push((
            f.name().unwrap().into_owned(),
            data,
            f.unix_mode(),
            f.is_symlink(),
        ));
    }
    out
}

#[test]
fn civil_date_conversion() {
    assert_eq!(civil_from_unix(0), (1970, 1, 1, 0, 0, 0));
    // 2026-11-26T03:15:00Z
    assert_eq!(civil_from_unix(1_795_662_900), (2026, 11, 26, 3, 15, 0));
    // 2000-02-29T23:59:59Z (bisiesto)
    assert_eq!(civil_from_unix(951_868_799), (2000, 2, 29, 23, 59, 59));
    assert!(dos_datetime(0).is_none(), "1970 no cabe en fecha DOS");
    assert!(dos_datetime(1_795_662_900).is_some());
}

#[test]
fn entry_name_validation() {
    for ok in [
        "db/shop.sql",
        "files/a b/c.txt",
        "manifest.json",
        "dir/",
        "a\\b",
    ] {
        assert!(validate_entry_name(ok).is_ok(), "{ok}");
    }
    for bad in ["", "/etc/passwd", "../x", "a/../b", "a//b", "a\0b", "./a"] {
        assert!(validate_entry_name(bad).is_err(), "{bad}");
    }
}

#[test]
fn builder_roundtrip_with_all_entry_kinds() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("dump.sql");
    let sql = noise(3 * CHUNK_SIZE + 17, 7);
    std::fs::write(&src, &sql).unwrap();
    let zip_path = dir.path().join("v.zip.partial");

    let mut b = ZipBuilder::create(&zip_path, ArchiveOptions::default()).unwrap();
    let calls = std::sync::atomic::AtomicU64::new(0);
    let progress = |_p: Progress| {
        calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    };
    let e1 = b.add_path("db/shop.sql", &src, &progress).unwrap();
    assert_eq!(e1.size, sql.len() as u64);
    assert_eq!(e1.crc32, crc32fast::hash(&sql));
    assert!(calls.load(std::sync::atomic::Ordering::Relaxed) >= 3);

    let text = "hola 🎉\n".repeat(1000);
    b.add_reader(
        "files/readme.txt",
        text.as_bytes(),
        EntryMeta {
            mtime: Some(1_795_662_900),
            unix_mode: Some(0o640),
            size_hint: None,
        },
    )
    .unwrap();
    b.add_directory("files/empty", EntryMeta::default())
        .unwrap();
    b.add_symlink("files/link", "readme.txt", EntryMeta::default())
        .unwrap();
    b.add_bytes("manifest.json", br#"{"format":"arka-backup"}"#)
        .unwrap();
    assert!(matches!(
        b.add_bytes("manifest.json", b"dup"),
        Err(EngineError::InvalidInput(_))
    ));
    assert_eq!(b.entries().len(), 5);
    let summary = b.finish().unwrap();
    assert_eq!(summary.entries.len(), 5);
    assert_eq!(
        summary.original_size,
        sql.len() as u64 + text.len() as u64 + "readme.txt".len() as u64 + 24
    );
    assert_eq!(
        summary.stored_size,
        std::fs::metadata(&zip_path).unwrap().len()
    );

    let verified = verify(&zip_path, &NoProgress).unwrap();
    assert_eq!(verified.entries.len(), 5);
    assert_eq!(verified.sha256_hex.len(), 64);
    for (s, v) in summary.entries.iter().zip(&verified.entries) {
        assert_eq!(s.name, v.name);
        assert_eq!(s.size, v.size);
        assert_eq!(s.crc32, v.crc32, "{}", s.name);
    }
    // El SHA-256 coincide con el de un cálculo independiente.
    let bytes = std::fs::read(&zip_path).unwrap();
    assert_eq!(
        verified.sha256_hex,
        crate::common::to_hex(&Sha256::digest(&bytes))
    );

    let files = extract_all(&zip_path);
    assert_eq!(files[0].0, "db/shop.sql");
    assert_eq!(files[0].1, sql);
    assert_eq!(files[1].1, text.as_bytes());
    assert_eq!(files[1].2.map(|m| m & 0o7777), Some(0o640));
    assert_eq!(files[2].0, "files/empty/");
    assert!(files[3].3, "symlink");
    assert_eq!(files[3].1, b"readme.txt");
    assert_eq!(files[4].1, br#"{"format":"arka-backup"}"#);
}

#[test]
fn zstd_and_stored_roundtrip() {
    for method in [CompressionMethod::Zstd, CompressionMethod::Stored] {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("v.zip");
        let data = noise(500_000, 3);
        let mut b = ZipBuilder::create(
            &zip_path,
            ArchiveOptions {
                method,
                level: (method == CompressionMethod::Zstd).then_some(3),
            },
        )
        .unwrap();
        b.add_bytes("a.bin", &data).unwrap();
        b.finish().unwrap();
        verify(&zip_path, &NoProgress).unwrap();
        assert_eq!(extract_all(&zip_path)[0].1, data, "{method:?}");
    }
}

#[test]
fn aborted_entry_is_not_in_archive() {
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("v.zip");
    let mut b = ZipBuilder::create(&zip_path, ArchiveOptions::default()).unwrap();
    b.add_bytes("keep1", b"one").unwrap();
    b.start_entry("gone", EntryMeta::default()).unwrap();
    b.write_chunk(&noise(100_000, 1)).unwrap();
    b.abort_entry().unwrap();
    b.add_bytes("keep2", b"two").unwrap();
    b.finish().unwrap();
    verify(&zip_path, &NoProgress).unwrap();
    let names: Vec<String> = extract_all(&zip_path).into_iter().map(|e| e.0).collect();
    assert_eq!(names, ["keep1", "keep2"]);
}

fn flip_byte(path: &Path, offset: u64) {
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    f.seek(SeekFrom::Start(offset)).unwrap();
    let mut b = [0u8; 1];
    f.read_exact(&mut b).unwrap();
    f.seek(SeekFrom::Start(offset)).unwrap();
    f.write_all(&[b[0] ^ 0xff]).unwrap();
}

#[test]
fn corrupt_zip_is_detected() {
    for method in [CompressionMethod::Stored, CompressionMethod::Deflate] {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("v.zip");
        let mut b = ZipBuilder::create(
            &zip_path,
            ArchiveOptions {
                method,
                level: None,
            },
        )
        .unwrap();
        b.add_bytes("data.bin", &noise(200_000, 9)).unwrap();
        b.finish().unwrap();
        let good = verify(&zip_path, &NoProgress).unwrap();

        // Un byte en medio de los datos de la entrada.
        flip_byte(&zip_path, 100_000);
        let err = verify(&zip_path, &NoProgress).unwrap_err();
        assert!(
            matches!(err, EngineError::CorruptArchive(_)),
            "{method:?}: {err:?}"
        );
        assert!(err.is_permanent());

        // Restaurado, vuelve a verificar con el mismo SHA.
        flip_byte(&zip_path, 100_000);
        assert_eq!(verify(&zip_path, &NoProgress).unwrap(), good);

        // El CRC guardado en el directorio central.
        let bytes = std::fs::read(&zip_path).unwrap();
        let cd = bytes.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap() as u64;
        flip_byte(&zip_path, cd + 16);
        let err = verify(&zip_path, &NoProgress).unwrap_err();
        assert!(
            matches!(err, EngineError::CorruptArchive(_)),
            "{method:?}: {err:?}"
        );
    }
}

#[test]
fn truncated_zip_is_detected() {
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("v.zip");
    let mut b = ZipBuilder::create(&zip_path, ArchiveOptions::default()).unwrap();
    b.add_bytes("data.bin", &noise(50_000, 2)).unwrap();
    b.finish().unwrap();
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open(&zip_path)
        .unwrap();
    f.set_len(30_000).unwrap();
    assert!(matches!(
        verify(&zip_path, &NoProgress),
        Err(EngineError::CorruptArchive(_))
    ));
}

#[test]
fn builder_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("v.zip");
    let mut b = ZipBuilder::create(&zip_path, ArchiveOptions::default()).unwrap();
    let cancel = CancellationToken::new();
    b.set_cancellation(cancel.clone());
    b.add_bytes("first", b"ok").unwrap();
    // Se cancela a mitad de un lector largo.
    struct CancelAfter<'a>(&'a CancellationToken, usize);
    impl Read for CancelAfter<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.1 += 1;
            if self.1 == 3 {
                self.0.cancel();
            }
            let n = buf.len().min(1000);
            buf[..n].fill(b'x');
            Ok(n)
        }
    }
    let err = b
        .add_reader("endless", CancelAfter(&cancel, 0), EntryMeta::default())
        .unwrap_err();
    assert!(err.is_cancelled());
    assert_eq!(b.entries().len(), 1);

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let err = verify_with_cancel(&zip_path, &NoProgress, &cancelled).unwrap_err();
    assert!(err.is_cancelled() || matches!(err, EngineError::CorruptArchive(_)));
}

#[test]
fn sidecar_has_shasum_format() {
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("2026-11-26_031500.zip");
    std::fs::write(&zip_path, b"x").unwrap();
    let hex = "a".repeat(64);
    let sidecar = write_sha256_sidecar(&zip_path, &hex).unwrap();
    assert_eq!(sidecar, dir.path().join("2026-11-26_031500.zip.sha256"));
    assert_eq!(
        std::fs::read_to_string(&sidecar).unwrap(),
        format!("{hex}  2026-11-26_031500.zip\n")
    );
    assert!(write_sha256_sidecar(&zip_path, "nothex").is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streaming_zip_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("files.zip.partial");
    let (mut tx, handle) = spawn_streaming_zip(&zip_path, ArchiveOptions::default());

    let mut expected = Vec::new();
    for (i, len) in [0usize, 1, 70_000, 1_000_000].into_iter().enumerate() {
        let data = noise(len, i as u64 + 11);
        let name = format!("files/dir{i}/f{i}.bin");
        tx.start_entry(
            &name,
            EntryMeta {
                mtime: Some(1_700_000_000),
                unix_mode: Some(0o600),
                size_hint: Some(len as u64),
            },
        )
        .await
        .unwrap();
        for chunk in data.chunks(65_536) {
            tx.send_chunk(Bytes::copy_from_slice(chunk)).await.unwrap();
        }
        let s = tx.end_entry().await.unwrap();
        assert_eq!(s.size, len as u64);
        assert_eq!(s.crc32, crc32fast::hash(&data));
        expected.push((name, data));
    }
    // Una entrada que se aborta a medias no aparece.
    tx.start_entry("files/vanished", EntryMeta::default())
        .await
        .unwrap();
    tx.send_chunk(Bytes::from_static(b"partial")).await.unwrap();
    tx.abort_entry().await.unwrap();
    tx.add_directory("files/empty", EntryMeta::default())
        .await
        .unwrap();
    let manifest = Bytes::from_static(b"{}");
    tx.add_bytes("manifest.json", manifest).await.unwrap();
    assert_eq!(tx.entries().len(), 6);
    tx.finish().await.unwrap();
    let summary = handle.await.unwrap().unwrap();
    assert_eq!(summary.entries.len(), 6);

    let path = zip_path.clone();
    let verified = tokio::task::spawn_blocking(move || verify(&path, &NoProgress))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(verified.entries.len(), 6);
    let files = extract_all(&zip_path);
    for ((name, data), got) in expected.iter().zip(&files) {
        assert_eq!(name, &got.0);
        assert_eq!(data, &got.1);
        assert_eq!(got.2.map(|m| m & 0o7777), Some(0o600));
    }
    assert_eq!(files[4].0, "files/empty/");
    assert_eq!(files[5].0, "manifest.json");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streaming_zip_dropped_sender_cancels_and_cleans_up() {
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("files.zip.partial");
    let (mut tx, handle) = spawn_streaming_zip(&zip_path, ArchiveOptions::default());
    tx.start_entry("a", EntryMeta::default()).await.unwrap();
    tx.send_chunk(Bytes::from_static(b"abc")).await.unwrap();
    drop(tx);
    let err = handle.await.unwrap().unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");
    assert!(!zip_path.exists(), "partial zip must be removed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streaming_zip_reports_writer_errors() {
    let dir = tempfile::tempdir().unwrap();
    // El directorio padre no existe: el escritor falla al crear el fichero.
    let zip_path = dir.path().join("missing").join("x.zip");
    let (mut tx, handle) = spawn_streaming_zip(&zip_path, ArchiveOptions::default());
    let err = handle.await.unwrap().unwrap_err();
    assert!(matches!(err, EngineError::NotFound(_)), "{err:?}");
    let err = tx.add_bytes("a", Bytes::new()).await.unwrap_err();
    assert!(matches!(err, EngineError::NotFound(_)), "{err:?}");
}

/// Entrada de más de 4 GiB (zip64). Lento: ~4,3 GiB a comprimir y verificar.
#[test]
#[ignore = "slow: writes and verifies a >4 GiB entry"]
fn zip64_entry_larger_than_4gib() {
    struct Zeros(u64);
    impl Read for Zeros {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = (buf.len() as u64).min(self.0) as usize;
            buf[..n].fill(0);
            self.0 -= n as u64;
            Ok(n)
        }
    }
    let size: u64 = (1 << 32) + 5 * 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("big.zip");
    let mut b = ZipBuilder::create(
        &zip_path,
        ArchiveOptions {
            method: CompressionMethod::Deflate,
            level: Some(1),
        },
    )
    .unwrap();
    b.add_bytes("small.txt", b"before").unwrap();
    let s = b
        .add_reader("big.bin", Zeros(size), EntryMeta::default())
        .unwrap();
    assert_eq!(s.size, size);
    b.add_bytes("after.txt", b"after").unwrap();
    let summary = b.finish().unwrap();
    assert!(summary.stored_size < size / 100);
    let v = verify(&zip_path, &NoProgress).unwrap();
    assert_eq!(v.entries.len(), 3);
    assert_eq!(v.entries[1].size, size);
    assert_eq!(v.entries[1].crc32, s.crc32);
}

/// SHA-256 per entry is computed while compressing, and the compressed size of every closed
/// entry matches what the zip records (SDD §12.3).
#[test]
fn entries_carry_their_sha256_and_compressed_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.zip");
    let mut b = ZipBuilder::create(&path, ArchiveOptions::default()).unwrap();
    let random = noise(300_000, 7);
    let repetitive = vec![b'a'; 200_000];
    let s1 = b
        .add_reader("files/random.bin", &random[..], EntryMeta::default())
        .unwrap();
    b.add_directory("files/empty", EntryMeta::default())
        .unwrap();
    // An aborted entry leaves no trace in the sizes.
    b.start_entry("files/gone.txt", EntryMeta::default())
        .unwrap();
    b.write_chunk(b"partial").unwrap();
    b.abort_entry().unwrap();
    let s2 = b
        .add_reader("files/a.txt", &repetitive[..], EntryMeta::default())
        .unwrap();
    b.add_bytes("manifest.json", b"{}").unwrap();
    let sizes = b.stored_sizes();
    b.add_bytes(".arka/index.sqlite", b"index").unwrap();
    b.finish().unwrap();

    let digest = |d: &[u8]| -> [u8; 32] { Sha256::digest(d).into() };
    assert_eq!(s1.sha256, Some(digest(&random)));
    assert_eq!(s2.sha256, Some(digest(&repetitive)));
    let names: Vec<&str> = sizes.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        vec!["files/random.bin", "files/empty/", "files/a.txt"]
    );
    let mut zip = ZipArchive::new(File::open(&path).unwrap()).unwrap();
    for (name, size) in &sizes {
        assert_eq!(
            *size,
            zip.by_name(name).unwrap().compressed_size(),
            "{name}"
        );
    }
    assert!(sizes[2].1 < 2_000, "repetitive data compresses");

    let out = dir.path().join("index.sqlite");
    assert!(extract_entry(&path, ".arka/index.sqlite", &out).unwrap());
    assert_eq!(std::fs::read(&out).unwrap(), b"index");
    assert!(!extract_entry(&path, "missing", &out).unwrap());
}

/// `\` is an ordinary character of a POSIX name (issue #168).
#[test]
fn names_with_backslashes_are_stored_encoded_and_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.zip");
    let mut b = ZipBuilder::create(&path, ArchiveOptions::default()).unwrap();
    // The last two: names that look encoded and are not.
    let names = [
        "files/a\\b.txt",
        "files/50%\\25%5C.txt",
        "files/c%5Cd.txt",
        "files/%25",
    ];
    for name in names {
        assert_eq!(b.add_bytes(name, name.as_bytes()).unwrap().name, name);
    }
    b.add_directory("files/d\\e", EntryMeta::default()).unwrap();
    // The same entry of the zip as `a\b.txt`: refused, never one over the other.
    assert!(matches!(
        b.add_bytes("files/a%5Cb.txt", b"x"),
        Err(EngineError::InvalidInput(_))
    ));
    b.finish().unwrap();

    // Any other tool sees one file, not a folder.
    let raw = ZipArchive::new(File::open(&path).unwrap()).unwrap();
    assert!(raw.file_names().all(|n| !n.unwrap().contains('\\')));
    let verified: Vec<_> = verify(&path, &NoProgress)
        .unwrap()
        .entries
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(verified[..4], names);
    assert_eq!(verified[4], "files/d\\e/");
    let listed: Vec<_> = extract::list_entries(&path)
        .unwrap()
        .into_iter()
        .map(|e| e.path)
        .collect();
    if cfg!(windows) {
        assert_eq!(listed[0], "files/a%5Cb.txt");
    } else {
        assert_eq!(listed[..4], names);
        assert_eq!(listed[4], "files/d\\e");
    }
}
