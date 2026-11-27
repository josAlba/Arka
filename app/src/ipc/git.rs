//! Git on the servers (SDD §6.14, §14.10, §15): repositories, capability of the accesses,
//! live state, graph, commit, impact preview and operations.

use arka_application::dto::AccessKindDto;
use arka_application::source_control::commands::{
    AddGitRepository, DetectGitRepositories, ProbeExecCapability, RemoveGitRepository,
    RunGitOperation,
};
use arka_application::source_control::dto::{
    ExecCapabilityDto, GitCommitDetailDto, GitDetectionDto, GitGraphDto, GitOperationDto,
    GitOperationResultDto, GitPreviewDto, GitRepositoriesDto, GitStatusDto,
};
use arka_application::source_control::queries::{
    GetGitCommit, GetGitGraph, GetGitStatus, ListGitRepositories, PreviewGitOperation,
};
use tauri::State;

use super::{AppState, IpcError, backend};

/// `ListGitRepositories`: of a server, or of every server (`serverId` absent).
#[tauri::command]
#[specta::specta]
pub async fn list_git_repositories(
    state: State<'_, AppState>,
    server_id: Option<String>,
) -> Result<GitRepositoriesDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(ListGitRepositories { server_id })
        .await?)
}

/// `DetectGitRepositories`: walks the server (task roots, `/var/www`, `/srv`, `/home`, `~`).
#[tauri::command]
#[specta::specta]
pub async fn detect_git_repositories(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<GitDetectionDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(DetectGitRepositories { server_id })
        .await?)
}

/// `AddGitRepository`: a path typed by the user. Resolves with the id.
#[tauri::command]
#[specta::specta]
pub async fn add_git_repository(
    state: State<'_, AppState>,
    server_id: String,
    path: String,
    access: Option<AccessKindDto>,
) -> Result<String, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(AddGitRepository {
            server_id,
            path,
            access,
        })
        .await?
        .to_string())
}

/// `RemoveGitRepository`: Arka forgets it (the files stay on the server).
#[tauri::command]
#[specta::specta]
pub async fn remove_git_repository(
    state: State<'_, AppState>,
    repo_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(RemoveGitRepository { repo_id })
        .await?)
}

/// `ProbeExecCapability`: `git --version` through exec (also after `TestAccess`).
#[tauri::command]
#[specta::specta]
pub async fn probe_exec_capability(
    state: State<'_, AppState>,
    server_id: String,
    access: AccessKindDto,
) -> Result<ExecCapabilityDto, IpcError> {
    let backend = backend(&state).await?;
    let out = backend
        .dispatch(ProbeExecCapability { server_id, access })
        .await?;
    backend.git_changed();
    Ok(out)
}

/// `GetGitStatus`: branch, `HEAD`, ahead/behind and the changes (live).
#[tauri::command]
#[specta::specta]
pub async fn get_git_status(
    state: State<'_, AppState>,
    repo_id: String,
) -> Result<GitStatusDto, IpcError> {
    Ok(backend(&state).await?.ask(GetGitStatus { repo_id }).await?)
}

/// `GetGitGraph`: a page of the commit graph (200 by default, 1000 at most).
#[tauri::command]
#[specta::specta]
pub async fn get_git_graph(
    state: State<'_, AppState>,
    repo_id: String,
    skip: Option<u32>,
    limit: Option<u32>,
) -> Result<GitGraphDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetGitGraph {
            repo_id,
            skip,
            limit,
        })
        .await?)
}

/// `GetGitCommit`: the side panel of a commit.
#[tauri::command]
#[specta::specta]
pub async fn get_git_commit(
    state: State<'_, AppState>,
    repo_id: String,
    commit: String,
) -> Result<GitCommitDetailDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetGitCommit { repo_id, commit })
        .await?)
}

/// `PreviewGitOperation`: impact, confirmation word and safety copy.
#[tauri::command]
#[specta::specta]
pub async fn preview_git_operation(
    state: State<'_, AppState>,
    repo_id: String,
    operation: GitOperationDto,
) -> Result<GitPreviewDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(PreviewGitOperation { repo_id, operation })
        .await?)
}

/// `RunGitOperation`: fetch, pull, checkout or force, with confirmation and safety copy.
#[tauri::command]
#[specta::specta]
pub async fn run_git_operation(
    state: State<'_, AppState>,
    repo_id: String,
    operation: GitOperationDto,
    confirmation: Option<String>,
    safety_backup: bool,
) -> Result<GitOperationResultDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(RunGitOperation {
            repo_id,
            operation,
            confirmation,
            safety_backup,
        })
        .await?)
}
