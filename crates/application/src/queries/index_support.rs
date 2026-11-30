//! Shared by the queries over the index of a version (SDD §12.3): port rows → DTOs and the
//! report itself (used by `GetVersionReport` and `ExportVersionReport`).

use arka_domain::catalog::BackupVersion;
use arka_domain::execution::BackupRun;
use chrono::{DateTime, Utc};

use crate::dto::{
    BreakdownItemDto, FileChangeDto, IndexEntryDto, IndexFileDto, IndexFileKindDto,
    IndexFileStatusDto, ReportHostDto, ReportIgnoreDto, ReportIgnoreFileDto, ReportLogLineDto,
    ReportObjectDto, ReportPhaseDto, ReportPlanDto, ReportServerDto, ReportStatusCountDto,
    ReportSummaryDto, ReportTableDto, ReportTreeDto, ReportWarningDto, SourceKindDto, TriggerDto,
    VersionReportDto, VersionStatusDto, timestamp,
};
use crate::error::AppError;
use crate::ports::{
    FileChange, IndexDirEntry, IndexError, IndexFile, IndexFileKind, IndexFileStatus, IndexReport,
    RunRepository, VersionIndexReader,
};

/// How many file types the report lists (the rest are grouped as "otros").
const TYPES_SHOWN: usize = 12;

pub(crate) fn time(at: Option<DateTime<Utc>>) -> Option<String> {
    at.map(timestamp)
}

pub(crate) const fn status_dto(status: IndexFileStatus) -> IndexFileStatusDto {
    match status {
        IndexFileStatus::Stored => IndexFileStatusDto::Stored,
        IndexFileStatus::Skipped => IndexFileStatusDto::Skipped,
        IndexFileStatus::Vanished => IndexFileStatusDto::Vanished,
        IndexFileStatus::Unreadable => IndexFileStatusDto::Unreadable,
        IndexFileStatus::Changed => IndexFileStatusDto::Changed,
    }
}

pub(crate) const fn change_dto(change: FileChange) -> FileChangeDto {
    match change {
        FileChange::Added => FileChangeDto::Added,
        FileChange::Removed => FileChangeDto::Removed,
        FileChange::Modified => FileChangeDto::Modified,
    }
}

pub(crate) const fn change_port(change: FileChangeDto) -> FileChange {
    match change {
        FileChangeDto::Added => FileChange::Added,
        FileChangeDto::Removed => FileChange::Removed,
        FileChangeDto::Modified => FileChange::Modified,
    }
}

pub(crate) fn file_dto(f: &IndexFile) -> IndexFileDto {
    IndexFileDto {
        path: f.path.clone(),
        kind: match f.kind {
            IndexFileKind::File => IndexFileKindDto::File,
            IndexFileKind::Dir => IndexFileKindDto::Dir,
            IndexFileKind::Symlink => IndexFileKindDto::Symlink,
        },
        size: f.size,
        mode: f.mode,
        uid: f.uid,
        gid: f.gid,
        owner: f.owner.clone(),
        group: f.group_name.clone(),
        mtime: time(f.mtime),
        ctime: time(f.ctime),
        btime: time(f.btime),
        atime: time(f.atime),
        symlink_target: f.symlink_target.clone(),
        sha256: f.sha256.clone(),
        stored_size: f.stored_size,
        status: status_dto(f.status),
        note: f.note.clone(),
    }
}

pub(crate) fn entry_dto(e: &IndexDirEntry) -> IndexEntryDto {
    IndexEntryDto {
        name: e.name.clone(),
        path: e.path.clone(),
        is_dir: e.is_dir,
        size: e.size,
        files: e.files,
        file: e.file.as_ref().map(file_dto),
    }
}

/// An unavailable destination (disk unplugged) is not an error for the reading queries:
/// the version is shown without its index.
pub(crate) fn or_unavailable<T>(
    result: Result<Option<T>, IndexError>,
) -> Result<Option<T>, AppError> {
    match result {
        Ok(value) => Ok(value),
        Err(IndexError::Unavailable(m)) => {
            tracing::info!(reason = %m, "version index unavailable");
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// The summary of a version from the registry (and its run, when it still exists).
pub(crate) fn summary(version: &BackupVersion, run: Option<&BackupRun>) -> ReportSummaryDto {
    let (plan_name, server_name, trigger, duration_ms) = run.map_or_else(
        || (String::new(), String::new(), "manual".to_owned(), 0),
        |r| {
            let trigger = match TriggerDto::from(&r.trigger()) {
                TriggerDto::Manual => "manual",
                TriggerDto::Scheduled => "scheduled",
                TriggerDto::Retry => "retry",
            };
            (
                r.plan().plan_name().as_str().to_owned(),
                r.plan().server_name().as_str().to_owned(),
                trigger.to_owned(),
                r.duration()
                    .and_then(|d| u64::try_from(d.num_milliseconds()).ok())
                    .unwrap_or(0),
            )
        },
    );
    ReportSummaryDto {
        version_id: version.id().to_string(),
        run_id: version.run_id().to_string(),
        plan_id: version.plan_id().to_string(),
        plan_name,
        server_id: version.server_id().to_string(),
        server_name,
        kind: SourceKindDto::from(version.kind()),
        status: VersionStatusDto::from(&version.status()),
        created_at: timestamp(version.created_at()),
        finished_at: None,
        trigger,
        file: version.file().as_str().to_owned(),
        app_version: None,
        compression: None,
        encryption: None,
        original_bytes: version.original_size().bytes(),
        stored_bytes: version.stored_size().bytes(),
        sha256: version.sha256().as_str().to_owned(),
        sha256_of_content: None,
        contents: crate::format::contents_label(version.contents()),
        warnings: version.warnings(),
        duration_ms,
    }
}

fn extension_label(ext: &str) -> String {
    if ext.is_empty() {
        "sin extensión".to_owned()
    } else {
        format!(".{ext}")
    }
}

fn tree_dto(report: &IndexReport) -> Option<ReportTreeDto> {
    let t = &report.tree;
    if t.files == 0 && t.directories == 0 && t.symlinks == 0 {
        return None;
    }
    let mut by_type: Vec<BreakdownItemDto> = t
        .by_extension
        .iter()
        .take(TYPES_SHOWN)
        .map(|(ext, files, bytes)| BreakdownItemDto {
            label: extension_label(ext),
            bytes: *bytes,
            items: Some(*files),
        })
        .collect();
    let rest = t.by_extension.iter().skip(TYPES_SHOWN);
    let (files, bytes) = rest.fold((0u64, 0u64), |(f, b), (_, files, bytes)| {
        (f + files, b + bytes)
    });
    if files > 0 {
        by_type.push(BreakdownItemDto {
            label: "otros".to_owned(),
            bytes,
            items: Some(files),
        });
    }
    Some(ReportTreeDto {
        files: t.files,
        directories: t.directories,
        symlinks: t.symlinks,
        bytes: t.bytes,
        by_type,
        by_status: t
            .by_status
            .iter()
            .map(|(status, count)| ReportStatusCountDto {
                status: status_dto(*status),
                count: *count,
            })
            .collect(),
        largest: t.largest.iter().map(file_dto).collect(),
        has_ctime: t.has_ctime,
        has_btime: t.has_btime,
    })
}

/// The report of a version: the summary of the registry, completed with its index.
pub(crate) async fn build_report(
    version: &BackupVersion,
    runs: &dyn RunRepository,
    index: &dyn VersionIndexReader,
) -> Result<VersionReportDto, AppError> {
    let run = runs.get(version.run_id()).await?;
    let mut summary = summary(version, run.as_ref());
    let report = if version.status().is_deleted() {
        None
    } else {
        or_unavailable(index.report(version.file()).await)?
    };
    let Some(report) = report else {
        return Ok(VersionReportDto {
            has_index: false,
            format_version: None,
            summary,
            host: None,
            server: None,
            plan: None,
            phases: Vec::new(),
            tables: Vec::new(),
            objects: Vec::new(),
            warnings: Vec::new(),
            log: Vec::new(),
            tree: None,
            ignore: None,
            dedup: version.dedup().map(Into::into),
        });
    };
    let m = &report.meta;
    summary.finished_at = time(m.backup.finished_at);
    summary.app_version = Some(m.backup.app_version.clone()).filter(|v| !v.is_empty());
    summary.compression = Some(m.backup.compression.clone()).filter(|v| !v.is_empty());
    summary.encryption.clone_from(&m.backup.encryption);
    summary
        .sha256_of_content
        .clone_from(&m.backup.sha256_of_content);
    if !m.backup.trigger.is_empty() {
        summary.trigger.clone_from(&m.backup.trigger);
    }
    if summary.plan_name.is_empty() {
        summary.plan_name.clone_from(&m.plan.name);
    }
    if summary.server_name.is_empty() {
        summary.server_name.clone_from(&m.server.name);
    }
    let b = &m.backup;
    let ignore =
        (!m.ignore_files.is_empty() || b.ignored_files > 0 || b.ignored_dirs > 0).then(|| {
            ReportIgnoreDto {
                files: m
                    .ignore_files
                    .iter()
                    .map(|f| ReportIgnoreFileDto {
                        path: f.path.clone(),
                        sha256: f.sha256.clone(),
                        rules: f.rules.lines().map(str::to_owned).collect(),
                    })
                    .collect(),
                ignored_files: b.ignored_files,
                ignored_bytes: b.ignored_bytes,
                ignored_dirs: b.ignored_dirs,
            }
        });
    Ok(VersionReportDto {
        has_index: true,
        format_version: Some(report.format_version),
        tree: tree_dto(&report),
        ignore,
        dedup: version.dedup().map(Into::into),
        summary,
        host: Some(ReportHostDto {
            name: m.host.name.clone(),
            os: m.host.os.clone(),
            os_version: m.host.os_version.clone(),
            model: m.host.model.clone(),
        }),
        server: Some(ReportServerDto {
            name: m.server.name.clone(),
            host: m.server.host.clone(),
            group_name: m.server.group_name.clone(),
            access_kind: m.server.access_kind.clone(),
            server_version: m.server.server_version.clone(),
            latency_ms: m.server.latency_ms,
        }),
        plan: Some(ReportPlanDto {
            name: m.plan.name.clone(),
            source_json: m.plan.source_json.clone(),
            schedule_json: m.plan.schedule_json.clone(),
            retention_json: m.plan.retention_json.clone(),
            options_json: m.plan.options_json.clone(),
        }),
        phases: m
            .phases
            .iter()
            .map(|p| ReportPhaseDto {
                phase: p.phase.clone(),
                attempt: p.attempt,
                started_at: timestamp(p.started_at),
                finished_at: time(p.finished_at),
                duration_ms: p
                    .finished_at
                    .and_then(|f| u64::try_from((f - p.started_at).num_milliseconds()).ok())
                    .unwrap_or(0),
                bytes: p.bytes,
                items: p.items,
                outcome: p.outcome.clone(),
            })
            .collect(),
        tables: m
            .tables
            .iter()
            .map(|t| ReportTableDto {
                name: t.name.clone(),
                kind: t.kind.clone(),
                engine: t.engine.clone(),
                collation: t.collation.clone(),
                rows: t.rows,
                data_bytes: t.data_bytes,
                index_bytes: t.index_bytes,
                dump_bytes: t.dump_bytes,
                dump_sha256: t.dump_sha256.clone(),
                create_sql: t.create_sql.clone(),
            })
            .collect(),
        objects: m
            .objects
            .iter()
            .map(|o| ReportObjectDto {
                kind: o.kind.clone(),
                name: o.name.clone(),
                definition_sha256: o.definition_sha256.clone(),
                definer: o.definer.clone(),
            })
            .collect(),
        warnings: m
            .warnings
            .iter()
            .map(|w| ReportWarningDto {
                at: timestamp(w.at),
                code: w.code.clone(),
                path: w.path.clone(),
                message: w.message.clone(),
            })
            .collect(),
        log: m
            .log
            .iter()
            .map(|l| ReportLogLineDto {
                at: timestamp(l.at),
                level: l.level.clone(),
                message: l.message.clone(),
            })
            .collect(),
    })
}
