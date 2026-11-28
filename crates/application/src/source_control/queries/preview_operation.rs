//! `PreviewGitOperation`: what an operation would change, whether it is destructive, what to
//! type to confirm it and which safety copy would be taken. Nothing runs on the working tree.

use arka_domain::shared::GitRepoId;
use arka_domain::source_control::{BranchName, GitMode, GitOperation};
use async_trait::async_trait;

use super::open;
use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::source_control::SourceControlContext;
use crate::source_control::dto::{
    GitImpactDto, GitOperationDto, GitPreviewDto, SafetyKindDto, SafetyOptionDto,
};
use crate::source_control::support::{covering_plan, detached};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewGitOperation {
    pub repo_id: String,
    pub operation: GitOperationDto,
}

impl Query for PreviewGitOperation {
    type Output = GitPreviewDto;
    const NAME: &'static str = "PreviewGitOperation";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<GitRepoId>(&self.repo_id)?;
        GitOperation::try_from(&self.operation).map(drop)
    }
}

pub struct PreviewGitOperationHandler {
    ctx: SourceControlContext,
}

impl PreviewGitOperationHandler {
    #[must_use]
    pub fn new(ctx: &SourceControlContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<PreviewGitOperation> for PreviewGitOperationHandler {
    async fn handle(&self, q: PreviewGitOperation) -> Result<GitPreviewDto, AppError> {
        let operation = GitOperation::try_from(&q.operation)?;
        let (repo, conn) = open(&self.ctx, &q.repo_id).await?;
        repo.ensure_operable()?;
        let ctx = detached();
        let status = self
            .ctx
            .engines
            .reader(GitMode::Commands)
            .status(&conn, repo.path(), &ctx)
            .await?;
        let current = status
            .branch
            .as_deref()
            .and_then(|b| BranchName::new(b).ok());
        let impact = self
            .ctx
            .engines
            .operator
            .preview(&conn, repo.path(), &operation, &ctx)
            .await?;
        let destructive = operation.is_destructive(&impact);
        let safety = if destructive {
            match covering_plan(&*self.ctx.plans, repo.server(), repo.path()).await? {
                Some(plan) => SafetyOptionDto {
                    kind: SafetyKindDto::Backup,
                    plan_id: Some(plan.id().to_string()),
                    plan_name: Some(plan.name().to_string()),
                },
                None => SafetyOptionDto {
                    kind: SafetyKindDto::Stash,
                    plan_id: None,
                    plan_name: None,
                },
            }
        } else {
            SafetyOptionDto {
                kind: SafetyKindDto::None,
                plan_id: None,
                plan_name: None,
            }
        };
        Ok(GitPreviewDto {
            operation: q.operation,
            impact: GitImpactDto::from(&impact),
            destructive,
            confirmation_word: destructive.then(|| operation.confirmation_word(current.as_ref())),
            safety,
            current_branch: status.branch,
        })
    }
}
