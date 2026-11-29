//! Handlers of the file explorer over the in-memory fakes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use arka_domain::catalog::RepositoryPath;
use arka_domain::inventory::{Access, Server};
use futures::executor::block_on;

use super::commands::{
    CancelTransfer, CreateRemoteFolder, DeleteRemotePaths, EnqueueDownload, EnqueueUpload,
    RenameRemotePath, SaveTextFile,
};
use super::dto::{
    FsAccessDto, FsConflictChoiceDto, FsEncodingDto, FsEntryKindDto, FsLineEndingDto,
    FsPlaceKindDto, FsSaveOutcomeDto, FsTextFileDto, FsUploadChoiceDto,
};
use super::ports::TransferJob;
use super::queries::{
    GetFileExplorer, GetFileVersions, ListRemoteDir, ListTransfers, OpenTextFile, PreviewDelete,
    PreviewUpload,
};
use super::testing::FilesTestEnv;
use crate::dto::SourceKindDto;
use crate::ports::ConnectorErrorKind;
use crate::ports::{IndexFile, IndexFileKind, IndexFileStatus};
use crate::testing::{FINGERPRINT, IndexData, sftp_access, version_dto};

fn setup() -> (FilesTestEnv, Server) {
    let t = FilesTestEnv::new();
    t.env.secrets.insert("arka/web-01/sftp", "pw");
    let server = t.env.seed_server(
        "web-01",
        vec![sftp_access(Some(FINGERPRINT)), Access::local()],
    );
    t.sftp.put("/var/www/index.php", b"<?php echo 1;\n");
    t.sftp.put("/var/www/.env", b"DB_PASSWORD=secret\n");
    t.sftp.mkdir_p("/var/www/cache/a");
    t.sftp.put("/var/www/cache/a/x.bin", &[0u8; 300]);
    (t, server)
}

fn id(server: &Server) -> String {
    server.id().to_string()
}

#[test]
fn explorer_prefers_sftp_and_lists_its_places() {
    let (t, server) = setup();
    t.env.seed_files_plan(&server, "/var/www");
    let dto = block_on(t.queries.ask(GetFileExplorer {
        server_id: id(&server),
        access: None,
    }))
    .unwrap();
    assert_eq!(dto.default_access, FsAccessDto::Sftp);
    assert_eq!(dto.accesses.len(), 2);
    assert!(dto.accesses[0].transit.unwrap().encrypted);
    assert_eq!(dto.start_path, "/var/www");
    let kinds: Vec<_> = dto.places.iter().map(|p| p.kind).collect();
    assert_eq!(
        kinds,
        vec![
            FsPlaceKindDto::Plan,
            FsPlaceKindDto::Home,
            FsPlaceKindDto::Web,
            FsPlaceKindDto::Root
        ]
    );
    // A server without a files access cannot be browsed.
    let db = t
        .env
        .seed_server("db-01", vec![crate::testing::mysql_access()]);
    let err = block_on(t.queries.ask(GetFileExplorer {
        server_id: id(&db),
        access: None,
    }))
    .unwrap_err();
    assert_eq!(err.code(), "validation");
}

#[test]
fn the_local_access_opens_at_its_folder() {
    let t = FilesTestEnv::new();
    let folder = arka_domain::inventory::LocalFolder::new(
        arka_domain::tasks::RemotePath::new("/Users/ana/Fotos").unwrap(),
        None,
    );
    let server = t.env.seed_server(
        "mac",
        vec![Access::Local {
            folder: Some(folder),
        }],
    );
    // Not there (an unplugged volume): the explorer opens as before.
    let dto = block_on(t.queries.ask(GetFileExplorer {
        server_id: id(&server),
        access: Some(FsAccessDto::Local),
    }))
    .unwrap();
    assert!(dto.places.iter().all(|p| p.kind != FsPlaceKindDto::Folder));
    t.local_fs.mkdir_p("/Users/ana/Fotos");
    let dto = block_on(t.queries.ask(GetFileExplorer {
        server_id: id(&server),
        access: Some(FsAccessDto::Local),
    }))
    .unwrap();
    assert_eq!(dto.start_path, "/Users/ana/Fotos");
    assert_eq!(dto.places[0].kind, FsPlaceKindDto::Folder);
}

#[test]
fn listing_puts_folders_first_and_has_a_parent() {
    let (t, server) = setup();
    let list = block_on(t.queries.ask(ListRemoteDir {
        server_id: id(&server),
        access: Some(FsAccessDto::Sftp),
        path: "/var/www".into(),
    }))
    .unwrap();
    let names: Vec<_> = list.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["cache", ".env", "index.php"]);
    assert_eq!(list.entries[0].kind, FsEntryKindDto::Directory);
    assert_eq!(list.parent.as_deref(), Some("/var"));
    // `..` never reaches a connector.
    let err = block_on(t.queries.ask(ListRemoteDir {
        server_id: id(&server),
        access: None,
        path: "/var/www/../../etc".into(),
    }))
    .unwrap_err();
    assert_eq!(err.code(), "validation");
}

#[test]
fn folders_are_created_and_renamed_without_overwriting() {
    let (t, server) = setup();
    let created = block_on(t.commands.dispatch(CreateRemoteFolder {
        server_id: id(&server),
        access: None,
        path: "/var/www".into(),
        name: "nueva".into(),
    }))
    .unwrap();
    assert_eq!(created, "/var/www/nueva");
    assert!(t.sftp.exists("/var/www/nueva"));
    let bad = block_on(t.commands.dispatch(CreateRemoteFolder {
        server_id: id(&server),
        access: None,
        path: "/var/www".into(),
        name: "a/b".into(),
    }));
    assert_eq!(bad.unwrap_err().code(), "validation");
    // Renaming over an existing name is a conflict.
    let err = block_on(t.commands.dispatch(RenameRemotePath {
        server_id: id(&server),
        access: None,
        path: "/var/www/nueva".into(),
        new_name: "index.php".into(),
    }))
    .unwrap_err();
    assert!(err.to_string().contains("Conflict"), "{err}");
    let renamed = block_on(t.commands.dispatch(RenameRemotePath {
        server_id: id(&server),
        access: None,
        path: "/var/www/nueva".into(),
        new_name: "assets".into(),
    }))
    .unwrap();
    assert_eq!(renamed, "/var/www/assets");
    assert_eq!(
        t.activity.keys(),
        vec!["files.folderCreated", "files.renamed"]
    );
}

#[test]
fn text_files_open_with_their_encoding_and_secrets_are_flagged() {
    let (t, server) = setup();
    t.sftp.put("/var/www/latin.txt", b"caf\xE9\r\n");
    let open = |path: &str| {
        block_on(t.queries.ask(OpenTextFile {
            server_id: id(&server),
            access: None,
            path: path.into(),
        }))
        .unwrap()
    };
    let FsTextFileDto::Text {
        content,
        encoding,
        line_ending,
        ..
    } = open("/var/www/latin.txt")
    else {
        panic!("text expected");
    };
    assert_eq!(
        (content.as_str(), encoding, line_ending),
        ("café\n", FsEncodingDto::Latin1, FsLineEndingDto::Crlf)
    );
    assert!(matches!(
        open("/var/www/.env"),
        FsTextFileDto::Text {
            secret_like: true,
            ..
        }
    ));
    assert!(matches!(
        open("/var/www/cache/a/x.bin"),
        FsTextFileDto::Binary { size: 300, .. }
    ));
    t.sftp
        .put("/var/www/big.log", &vec![b'a'; 5 * 1024 * 1024 + 1]);
    assert!(matches!(
        open("/var/www/big.log"),
        FsTextFileDto::TooLarge { .. }
    ));
}

fn save(
    t: &FilesTestEnv,
    server: &Server,
    path: &str,
    content: &str,
    expected: Option<super::dto::FsStampDto>,
    force: bool,
) -> FsSaveOutcomeDto {
    block_on(t.commands.dispatch(SaveTextFile {
        server_id: id(server),
        access: None,
        path: path.into(),
        content: content.into(),
        encoding: FsEncodingDto::Utf8,
        line_ending: FsLineEndingDto::Lf,
        bom: false,
        expected,
        force,
    }))
    .unwrap()
}

#[test]
fn saving_detects_changes_made_on_the_server() {
    let (t, server) = setup();
    t.sftp.chmod("/var/www/index.php", 0o640);
    let FsTextFileDto::Text { stamp, .. } = block_on(t.queries.ask(OpenTextFile {
        server_id: id(&server),
        access: None,
        path: "/var/www/index.php".into(),
    }))
    .unwrap() else {
        panic!("text");
    };
    // Unchanged: saved, and the permissions of the old file are kept.
    let FsSaveOutcomeDto::Saved { stamp: second } = save(
        &t,
        &server,
        "/var/www/index.php",
        "<?php echo 2;\n",
        Some(stamp.clone()),
        false,
    ) else {
        panic!("saved");
    };
    assert_eq!(
        t.sftp.get("/var/www/index.php").unwrap(),
        b"<?php echo 2;\n"
    );
    assert_eq!(t.sftp.mode("/var/www/index.php"), Some(0o640));
    // With the old stamp: someone else's change (ours) is a conflict and nothing is written.
    let FsSaveOutcomeDto::Conflict { current } = save(
        &t,
        &server,
        "/var/www/index.php",
        "<?php echo 3;\n",
        Some(stamp),
        false,
    ) else {
        panic!("conflict");
    };
    assert_eq!(current.unwrap(), second);
    assert_eq!(
        t.sftp.get("/var/www/index.php").unwrap(),
        b"<?php echo 2;\n"
    );
    // "Sobrescribir".
    assert!(matches!(
        save(
            &t,
            &server,
            "/var/www/index.php",
            "<?php echo 3;\n",
            None,
            true
        ),
        FsSaveOutcomeDto::Saved { .. }
    ));
    // A new file must not exist yet.
    assert!(matches!(
        save(&t, &server, "/var/www/new.txt", "x", None, false),
        FsSaveOutcomeDto::Saved { .. }
    ));
    assert!(matches!(
        save(&t, &server, "/var/www/new.txt", "y", None, false),
        FsSaveOutcomeDto::Conflict { .. }
    ));
    // The audit has the path and the size, never the content.
    let messages = t.activity.messages();
    assert!(messages.iter().all(|m| !m.contains("echo")), "{messages:?}");
    assert!(messages.iter().any(|m| m.contains("/var/www/index.php")));
    // No temporary file left behind.
    assert!(t.sftp.paths().iter().all(|p| !p.contains(".partial")));
}

#[test]
fn deletions_are_previewed_with_the_backups_that_cover_them() {
    let (t, server) = setup();
    let plan = t.env.seed_files_plan(&server, "/var/www");
    let mut v = version_dto(plan.id(), "web-01/files-var-www/2026-11-26_031500.zip");
    v.kind = SourceKindDto::Files;
    t.env.catalog.set(vec![v.clone()]);
    let preview = block_on(t.queries.ask(PreviewDelete {
        server_id: id(&server),
        access: None,
        paths: vec!["/var/www/cache".into(), "/var/www/index.php".into()],
    }))
    .unwrap();
    assert_eq!((preview.files, preview.dirs), (2, 2));
    assert_eq!(preview.bytes, 300 + 14);
    assert_eq!(preview.covered.len(), 1);
    assert_eq!(
        preview.covered[0].version_id.as_deref(),
        Some(v.id.as_str())
    );
    // The deletion is a job of the queue; the root never.
    let job = block_on(t.commands.dispatch(DeleteRemotePaths {
        server_id: id(&server),
        access: None,
        paths: vec!["/var/www/cache".into()],
    }))
    .unwrap();
    assert!(
        matches!(&t.queue.jobs()[0], TransferJob::Delete { paths, .. } if paths[0].as_str() == "/var/www/cache")
    );
    let root = block_on(t.commands.dispatch(DeleteRemotePaths {
        server_id: id(&server),
        access: None,
        paths: vec!["/".into()],
    }));
    assert_eq!(root.unwrap_err().code(), "validation");
    assert!(
        block_on(t.commands.dispatch(CancelTransfer {
            transfer_id: job.clone()
        }))
        .unwrap()
    );
    assert_eq!(t.queue.cancelled(), vec![job]);
}

/// A path of the user's home on this computer: `/Users/ana/…` is not absolute on Windows.
fn home(rest: &str) -> String {
    let base = if cfg!(windows) {
        "C:/Users/ana"
    } else {
        "/Users/ana"
    };
    format!("{base}/{rest}")
}

#[test]
fn uploads_and_downloads_are_queued_with_their_choices() {
    let (t, server) = setup();
    t.local.add(&home("Desktop/index.php"), false, 10, 1);
    t.local.add(&home("Desktop/fotos"), true, 2_000, 3);
    let preview = block_on(t.queries.ask(PreviewUpload {
        server_id: id(&server),
        access: None,
        remote_dir: "/var/www".into(),
        local_paths: vec![home("Desktop/index.php"), home("Desktop/fotos")],
    }))
    .unwrap();
    assert!(preview.items[0].exists && !preview.items[1].exists);
    assert_eq!(preview.items[1].files, 3);
    let ids = block_on(t.commands.dispatch(EnqueueUpload {
        server_id: id(&server),
        access: None,
        remote_dir: "/var/www".into(),
        items: vec![
            FsUploadChoiceDto {
                local_path: home("Desktop/index.php"),
                conflict: FsConflictChoiceDto::KeepBoth,
            },
            FsUploadChoiceDto {
                local_path: home("Desktop/fotos"),
                conflict: FsConflictChoiceDto::Overwrite,
            },
        ],
    }))
    .unwrap();
    assert_eq!(ids.len(), 2);
    let TransferJob::Upload { item, .. } = &t.queue.jobs()[0] else {
        panic!("upload")
    };
    assert_eq!(item.target.as_str(), "/var/www/index.php");
    assert_eq!(item.conflict, FsConflictChoiceDto::KeepBoth);
    let relative = block_on(t.commands.dispatch(EnqueueUpload {
        server_id: id(&server),
        access: None,
        remote_dir: "/var/www".into(),
        items: vec![FsUploadChoiceDto {
            local_path: "Desktop/x".into(),
            conflict: FsConflictChoiceDto::Skip,
        }],
    }));
    assert_eq!(relative.unwrap_err().code(), "validation");
    block_on(t.commands.dispatch(EnqueueDownload {
        server_id: id(&server),
        access: None,
        paths: vec!["/var/www/cache".into()],
        local_dir: home("Downloads"),
    }))
    .unwrap();
    assert!(
        matches!(&t.queue.jobs()[2], TransferJob::Download { source, .. } if source.as_str() == "/var/www/cache")
    );
    assert_eq!(block_on(t.queries.ask(ListTransfers)).unwrap().len(), 3);
}

#[test]
fn versions_of_a_file_come_from_the_indexes() {
    let (t, server) = setup();
    let plan = t.env.seed_files_plan(&server, "/var/www");
    let file = |sha: &str, size: u64| IndexFile {
        size,
        sha256: Some(sha.repeat(64)),
        ..IndexFile::new("index.php", IndexFileKind::File, IndexFileStatus::Stored)
    };
    let mut rows = Vec::new();
    for (i, (sha, size)) in [("a", 10), ("a", 10), ("b", 12)].into_iter().enumerate() {
        let mut v = version_dto(
            plan.id(),
            &format!("web-01/files-var-www/2026-11-2{i}_031500.zip"),
        );
        v.created_at = format!("2026-11-2{i}T03:15:00Z");
        v.kind = SourceKindDto::Files;
        let path = RepositoryPath::new(&v.file).unwrap();
        t.env.restore.index.insert(
            &path,
            IndexData {
                files: vec![
                    file(sha, size),
                    IndexFile::new(
                        "other/index.php",
                        IndexFileKind::File,
                        IndexFileStatus::Stored,
                    ),
                ],
                finished: true,
                meta: Default::default(),
            },
        );
        rows.push(v);
    }
    rows.reverse(); // the catalog lists newest first
    t.env.catalog.set(rows);
    let dto = block_on(t.queries.ask(GetFileVersions {
        server_id: id(&server),
        path: "/var/www/index.php".into(),
    }))
    .unwrap();
    assert_eq!(dto.plans.len(), 1);
    let changed: Vec<_> = dto.versions.iter().map(|v| (v.size, v.changed)).collect();
    assert_eq!(changed, vec![(12, true), (10, false), (10, true)]);
    // Outside every task: nothing.
    let none = block_on(t.queries.ask(GetFileVersions {
        server_id: id(&server),
        path: "/etc/hosts".into(),
    }))
    .unwrap();
    assert!(none.plans.is_empty() && none.versions.is_empty());
}

#[test]
fn connector_errors_keep_their_kind() {
    let (t, server) = setup();
    t.sftp.fail_next(ConnectorErrorKind::PermissionDenied);
    let err = block_on(t.queries.ask(ListRemoteDir {
        server_id: id(&server),
        access: None,
        path: "/root".into(),
    }))
    .unwrap_err();
    assert!(err.to_string().contains("PermissionDenied"), "{err}");
}

/// SDD §6.3.2: `WriteIgnoreFile` creates `<dir>/.arkaignore` (never over one that appeared
/// meanwhile), replaces it with the stamp that was read, and leaves only the path and the
/// number of rules in the activity.
#[test]
fn ignore_files_are_written_with_the_conflict_check() {
    use super::commands::WriteIgnoreFile;
    let (t, server) = setup();
    let write = |content: &str, expected, force| {
        block_on(t.commands.dispatch(WriteIgnoreFile {
            server_id: id(&server),
            access: None,
            dir: "/var/www".into(),
            content: content.into(),
            expected,
            force,
        }))
        .unwrap()
    };
    let FsSaveOutcomeDto::Saved { stamp } = write("cache/\r\n*.log", None, false) else {
        panic!("saved");
    };
    assert_eq!(
        t.sftp.get("/var/www/.arkaignore").unwrap(),
        b"cache/\n*.log\n"
    );
    // Again as new: it exists now, so it is a conflict and nothing changes.
    let FsSaveOutcomeDto::Conflict { current } = write("*", None, false) else {
        panic!("conflict");
    };
    assert_eq!(current.as_ref(), Some(&stamp));
    assert_eq!(
        t.sftp.get("/var/www/.arkaignore").unwrap(),
        b"cache/\n*.log\n"
    );
    // With the stamp read: replaced.
    assert!(matches!(
        write("vendor/\n", Some(stamp), false),
        FsSaveOutcomeDto::Saved { .. }
    ));
    assert_eq!(t.sftp.get("/var/www/.arkaignore").unwrap(), b"vendor/\n");
    let messages = t.activity.messages();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("/var/www/.arkaignore (2 reglas)")),
        "{messages:?}"
    );
    assert!(
        !messages.iter().any(|m| m.contains("vendor/")),
        "no content"
    );
    // Too large: refused before reaching the server.
    let big = "a\n".repeat(140_000);
    assert!(
        block_on(t.commands.dispatch(WriteIgnoreFile {
            server_id: id(&server),
            access: None,
            dir: "/var/www".into(),
            content: big,
            expected: None,
            force: true,
        }))
        .is_err()
    );
}
