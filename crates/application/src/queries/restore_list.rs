//! `ListRestores`: the history under the wizard (SDD §14.9), newest first, from the read
//! model `rm_restores`.

use std::sync::Arc;

use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{Page, RestoreSummaryDto};
use crate::error::AppError;
use crate::execution::RestoreContext;
use crate::ports::{PageRequest, RestoreReader};
use crate::support::parse_id;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListRestores {
    /// Only the restores that wrote to this server.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub server_id: Option<String>,
    /// 0-based.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub page: u32,
    /// Default 50, at most 500.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub page_size: Option<u32>,
}

impl Query for ListRestores {
    type Output = Page<RestoreSummaryDto>;
    const NAME: &'static str = "ListRestores";

    fn validate(&self) -> Result<(), AppError> {
        if let Some(id) = &self.server_id {
            parse_id::<ServerId>(id)?;
        }
        Ok(())
    }
}

pub struct ListRestoresHandler {
    reader: Arc<dyn RestoreReader>,
}

impl ListRestoresHandler {
    #[must_use]
    pub fn new(_ctx: &AppContext, restore: &RestoreContext) -> Self {
        Self {
            reader: restore.reader.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListRestores> for ListRestoresHandler {
    async fn handle(&self, q: ListRestores) -> Result<Page<RestoreSummaryDto>, AppError> {
        let server = q
            .server_id
            .as_deref()
            .map(parse_id::<ServerId>)
            .transpose()?;
        let page_size = q
            .page_size
            .unwrap_or(50)
            .clamp(1, PageRequest::MAX_PAGE_SIZE);
        let request = PageRequest {
            page: q.page,
            page_size,
        };
        let (items, total) = self.reader.list(server, request).await?;
        Ok(Page {
            items,
            total,
            page: q.page,
            page_size,
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::TestEnv;

    #[test]
    fn pages_the_history() {
        let env = TestEnv::new();
        env.restore.reader.push(env.sample_summary("a"));
        env.restore.reader.push(env.sample_summary("b"));
        let page = block_on(env.restore_queries().ask(ListRestores {
            page_size: Some(1),
            ..ListRestores::default()
        }))
        .unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.page_size, 1);
        assert!(
            block_on(env.restore_queries().ask(ListRestores {
                server_id: Some("x".into()),
                ..ListRestores::default()
            }))
            .is_err()
        );
    }
}
