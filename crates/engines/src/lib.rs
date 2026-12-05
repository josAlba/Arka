//! Motores de bajo nivel independientes del dominio: volcado MySQL, zip, SFTP y FS local.
//!
//! Este crate no conoce `arka-domain` ni `arka-application`: expone tipos
//! primitivos propios que la capa de infraestructura adapta a los puertos del
//! SDD §11.1.

pub mod archive;
pub mod cli_tools;
pub mod cloud;
pub mod common;
pub mod docker;
pub mod dump_to_sqlite;
pub mod files;
pub mod ftp;
pub mod git_cli;
pub mod git_readonly;
pub mod local_fs;
pub mod local_write;
pub mod mongo;
pub mod mysql_dump;
pub mod mysql_restore;
pub mod pace;
pub mod postgres;
pub mod process;
pub mod redis;
pub mod sftp;
pub mod sftp_fs;
pub mod sftp_write;
pub mod sqlite;
pub mod ssh_auth;
pub mod ssh_exec;
pub mod ssh_pty;
pub mod ssh_tunnel;
pub mod tls_pin;

pub use common::{CancellationToken, EngineError, NoProgress, Progress, ProgressSink, Result};
pub use files::{
    CopyStats, CopyWarning, EntryKind, FileReader, FileStat, IgnoreFileContent, IgnoreHook,
    ListHooks, ListOptions, Listing, PathFilter, RemoteEntry, ScanProgress, ScanSink,
    copy_files_to_zip,
};

/// Los futuros públicos deben ser `Send` para poder envolverlos en los puertos
/// `#[async_trait]` de la capa de aplicación (SDD §11.1).
#[cfg(test)]
mod send_bounds {
    use super::*;

    fn is_send<T: Send>(_: &T) {}

    #[test]
    #[allow(clippy::let_underscore_future)]
    fn public_futures_are_send() {
        let mysql = mysql_dump::MySqlConnInfo::new("h", 1, "u", secrecy::SecretString::from("p"));
        let opts = mysql_dump::DumpOptions::default();
        let cancel = CancellationToken::new();
        let mut writer: Box<dyn tokio::io::AsyncWrite + Unpin + Send> = Box::new(tokio::io::sink());
        let f = mysql_dump::dump(&mysql, "db", &opts, writer.as_mut(), &NoProgress, &cancel);
        is_send(&f);
        drop(f);
        is_send(&mysql_dump::inspect(&mysql, "db"));
        is_send(&mysql_dump::estimate(&mysql, "db", &opts));
        is_send(&mysql_dump::list_databases(&mysql));

        let sftp_info = sftp::SftpConnInfo {
            host: "h".into(),
            port: 22,
            user: "u".into(),
            auth: sftp::SftpAuth::Password(secrecy::SecretString::from("p")),
            expected_host_key: None,
            jump: None,
        };
        is_send(&sftp::connect(&sftp_info));
        is_send(&sftp::probe(&sftp_info));
        is_send(&local_fs::list(std::path::Path::new("/"), &[], &[]));

        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _guard = rt.enter();
        let dir = std::env::temp_dir().join("arka-send-check.zip");
        let (mut tx, handle) =
            archive::spawn_streaming_zip(&dir, archive::ArchiveOptions::default());
        let reader = local_fs::LocalFs::new();
        let copy = copy_files_to_zip(&reader, &[], &mut tx, "files/", &NoProgress, &cancel);
        is_send(&copy);
        drop(copy);
        drop(tx);
        drop(handle);
    }
}
