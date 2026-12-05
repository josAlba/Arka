//! `BrowseDestination` (wizard): the folders of a volume, a server or a stored destination,
//! to choose the root of the repository. Live (the store of the destination).

use arka_domain::shared::DestinationId;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::commands::test_destination::DestinationDraftInput;
use crate::storage::dto::{DestinationEntryDto, DestinationListingDto};
use crate::storage::support::load_destination;
use crate::support::parse_id;

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct BrowseDestination {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub destination_id: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub draft: Option<DestinationDraftInput>,
    /// Relative to the volume root, or absolute on the server (empty: the top).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub path: String,
}

impl Query for BrowseDestination {
    type Output = DestinationListingDto;
    const NAME: &'static str = "BrowseDestination";

    fn validate(&self) -> Result<(), AppError> {
        if let Some(id) = &self.destination_id {
            parse_id::<DestinationId>(id)?;
        }
        if self.path.contains("..") {
            return Err(arka_domain::DomainError::InvalidValue {
                field: "path",
                reason: "'..' is not allowed".into(),
            }
            .into());
        }
        Ok(())
    }
}

pub struct BrowseDestinationHandler {
    ctx: StorageContext,
}

impl BrowseDestinationHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<BrowseDestination> for BrowseDestinationHandler {
    async fn handle(&self, q: BrowseDestination) -> Result<DestinationListingDto, AppError> {
        let (destination, secrets) = match (&q.destination_id, &q.draft) {
            (Some(id), _) => (
                load_destination(&*self.ctx.destinations, parse_id(id)?).await?,
                Vec::new(),
            ),
            (None, Some(draft)) => draft.build(&self.ctx)?,
            (None, None) => {
                return Err(arka_domain::DomainError::InvalidValue {
                    field: "destination",
                    reason: "give a destination or a draft".into(),
                }
                .into());
            }
        };
        let draft = q.destination_id.is_none();
        let result = async {
            // A remote draft carries the credentials typed in the wizard: they are used from
            // memory, never written to the keychain (a query does not mutate).
            let store = if secrets.is_empty() {
                self.ctx.stores.store(&destination).await?
            } else {
                self.ctx
                    .stores
                    .store_with_secrets(&destination, &secrets)
                    .await?
            };
            store.browse(&q.path).await
        }
        .await;
        if draft {
            self.ctx.stores.forget(destination.id());
        }
        let entries = result?
            .into_iter()
            .map(|e| DestinationEntryDto {
                name: e.name,
                path: e.path,
                is_dir: e.is_dir,
                size: e.size,
                is_repository: e.is_repository,
            })
            .collect();
        Ok(DestinationListingDto {
            path: q.path,
            entries,
        })
    }
}
