//! The contract battery of `RemoteFs` (SDD §11.6): every adapter (local, SFTP, FTP/FTPS) must
//! pass it unchanged (LSP).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, dead_code)]

use arka_application::dto::EntryKind;
use arka_application::files::ports::{ByteRange, Precondition, RemoteFs};
use arka_application::ports::{ConnectorErrorKind, EntryMeta, ResolvedAccess, TransferContext};
use arka_domain::tasks::RemotePath;
use arka_infrastructure::connectors::hex_digest;
use futures::io::{AsyncReadExt, Cursor};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

fn p(s: &str) -> RemotePath {
    RemotePath::new(s).unwrap()
}

fn ctx() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

fn data(bytes: &[u8]) -> Box<dyn futures::io::AsyncRead + Unpin + Send> {
    Box::new(Cursor::new(bytes.to_vec()))
}

fn meta(mode: Option<u32>) -> EntryMeta {
    EntryMeta {
        size: None,
        modified: None,
        unix_mode: mode,
    }
}

async fn read(
    fs: &dyn RemoteFs,
    conn: &ResolvedAccess,
    path: &RemotePath,
    range: Option<ByteRange>,
) -> Vec<u8> {
    let mut out = Vec::new();
    fs.read(conn, path, range)
        .await
        .unwrap()
        .read_to_end(&mut out)
        .await
        .unwrap();
    out
}

async fn names(fs: &dyn RemoteFs, conn: &ResolvedAccess, dir: &RemotePath) -> Vec<String> {
    let mut names: Vec<String> = fs
        .list(conn, dir)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.path.rsplit('/').next().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

/// Runs the battery inside `root` (created by the battery; its parent must exist).
/// `modes`: the server keeps Unix permissions (SFTP, local on Unix).
pub async fn remote_fs(fs: &dyn RemoteFs, conn: &ResolvedAccess, root: &str, modes: bool) {
    let root = p(root);
    let at = |name: &str| p(&format!("{root}/{name}"));

    // The home folder is absolute.
    assert!(fs.home(conn).await.unwrap().as_str().starts_with('/'));

    // Folders: one level, never twice.
    fs.create_dir(conn, &root).await.unwrap();
    assert_eq!(
        fs.create_dir(conn, &root).await.unwrap_err().kind,
        ConnectorErrorKind::Conflict
    );
    assert!(fs.stat(conn, &root).await.unwrap().unwrap().is_dir);
    assert!(fs.stat(conn, &at("nope")).await.unwrap().is_none());
    assert_eq!(
        fs.list(conn, &at("nope")).await.unwrap_err().kind,
        ConnectorErrorKind::NotFound
    );

    // A new file: `NotExists` once.
    let a = at("a.txt");
    let stat = fs
        .write_atomic(
            conn,
            &a,
            &meta(if modes { Some(0o640) } else { None }),
            data(b"hello"),
            Precondition::NotExists,
            &ctx(),
        )
        .await
        .unwrap();
    assert_eq!((stat.is_dir, stat.size), (false, 5));
    let err = fs
        .write_atomic(
            conn,
            &a,
            &meta(None),
            data(b"other"),
            Precondition::NotExists,
            &ctx(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ConnectorErrorKind::Conflict);
    assert_eq!(read(fs, conn, &a, None).await, b"hello");

    // Listing: one level, names relative, no `.`/`..`.
    let listed = fs.list(conn, &root).await.unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].kind, EntryKind::File);
    assert_eq!(listed[0].size, 5);
    assert_eq!(listed[0].path, a.as_str());

    // Ranges.
    assert_eq!(
        read(
            fs,
            conn,
            &a,
            Some(ByteRange {
                offset: 1,
                length: Some(3)
            })
        )
        .await,
        b"ell"
    );
    assert_eq!(
        read(
            fs,
            conn,
            &a,
            Some(ByteRange {
                offset: 3,
                length: None
            })
        )
        .await,
        b"lo"
    );
    assert_eq!(
        fs.read(conn, &root, None).await.err().unwrap().kind,
        ConnectorErrorKind::InvalidInput
    );

    // `Unchanged`: the stamp read before must still hold.
    let current = fs.stat(conn, &a).await.unwrap().unwrap();
    let sha = hex_digest(&Sha256::digest(b"hello"));
    let stale = Precondition::Unchanged {
        size: 5,
        modified: current.modified,
        sha256: Some("0".repeat(64)),
    };
    let err = fs
        .write_atomic(conn, &a, &meta(None), data(b"stale"), stale, &ctx())
        .await
        .unwrap_err();
    assert_eq!(err.kind, ConnectorErrorKind::Conflict);
    let resized = Precondition::Unchanged {
        size: 4,
        modified: current.modified,
        sha256: None,
    };
    assert_eq!(
        fs.write_atomic(conn, &a, &meta(None), data(b"x"), resized, &ctx())
            .await
            .unwrap_err()
            .kind,
        ConnectorErrorKind::Conflict
    );
    assert_eq!(read(fs, conn, &a, None).await, b"hello");
    let fresh = Precondition::Unchanged {
        size: 5,
        modified: current.modified,
        sha256: Some(sha),
    };
    let stat = fs
        .write_atomic(conn, &a, &meta(None), data(b"hello, world"), fresh, &ctx())
        .await
        .unwrap();
    assert_eq!(stat.size, 12);
    assert_eq!(read(fs, conn, &a, None).await, b"hello, world");
    if modes {
        // The file that was replaced kept its permissions.
        let mode =
            fs.list(conn, &root).await.unwrap()[0]
                .mode
                .or(fs.list(conn, &root).await.unwrap()[0].stat.mode);
        assert_eq!(mode.map(|m| m & 0o777), Some(0o640));
    }

    // Bytes travel untouched (Latin-1, a BOM, CRLF).
    let bytes = b"\xEF\xBB\xBFcaf\xE9\r\nni\xF1o\r\n";
    fs.write_atomic(
        conn,
        &a,
        &meta(None),
        data(bytes),
        Precondition::Any,
        &ctx(),
    )
    .await
    .unwrap();
    assert_eq!(read(fs, conn, &a, None).await, bytes);

    // A cancelled write leaves the old file and no temporary one.
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let err = fs
        .write_atomic(
            conn,
            &a,
            &meta(None),
            data(&vec![b'z'; 1 << 20]),
            Precondition::Any,
            &TransferContext::detached(cancelled),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ConnectorErrorKind::Cancelled);
    assert_eq!(read(fs, conn, &a, None).await, bytes);
    assert_eq!(names(fs, conn, &root).await, vec!["a.txt"]);

    // Renames never replace by accident.
    let b = at("b.txt");
    let c = at("c.txt");
    fs.rename(conn, &a, &b, false).await.unwrap();
    fs.write_atomic(
        conn,
        &c,
        &meta(None),
        data(b"c"),
        Precondition::NotExists,
        &ctx(),
    )
    .await
    .unwrap();
    assert_eq!(
        fs.rename(conn, &b, &c, false).await.unwrap_err().kind,
        ConnectorErrorKind::Conflict
    );
    assert_eq!(read(fs, conn, &c, None).await, b"c");
    fs.rename(conn, &b, &c, true).await.unwrap();
    assert_eq!(read(fs, conn, &c, None).await, bytes);
    assert_eq!(names(fs, conn, &root).await, vec!["c.txt"]);

    // Removals: a folder with entries needs `recursive`; a cancelled one stops.
    let tree = at("tree");
    fs.create_dir(conn, &tree).await.unwrap();
    fs.create_dir(conn, &at("tree/x")).await.unwrap();
    fs.create_dir(conn, &at("tree/x/y")).await.unwrap();
    for (name, body) in [
        ("tree/one.txt", &b"1"[..]),
        ("tree/x/y/two.txt", &b"22"[..]),
    ] {
        fs.write_atomic(
            conn,
            &at(name),
            &meta(None),
            data(body),
            Precondition::NotExists,
            &ctx(),
        )
        .await
        .unwrap();
    }
    assert!(fs.remove(conn, &tree, false, &ctx()).await.is_err());
    let stopped = CancellationToken::new();
    stopped.cancel();
    assert_eq!(
        fs.remove(conn, &tree, true, &TransferContext::detached(stopped))
            .await
            .unwrap_err()
            .kind,
        ConnectorErrorKind::Cancelled
    );
    let stats = fs.remove(conn, &tree, true, &ctx()).await.unwrap();
    assert_eq!((stats.files, stats.dirs, stats.bytes), (2, 3, 3));
    assert!(fs.stat(conn, &tree).await.unwrap().is_none());
    let file = fs.remove(conn, &c, false, &ctx()).await.unwrap();
    assert_eq!((file.files, file.bytes), (1, bytes.len() as u64));
    assert_eq!(
        fs.remove(conn, &c, false, &ctx()).await.unwrap_err().kind,
        ConnectorErrorKind::NotFound
    );
    fs.remove(conn, &root, false, &ctx()).await.unwrap();
    assert!(fs.stat(conn, &root).await.unwrap().is_none());
}
