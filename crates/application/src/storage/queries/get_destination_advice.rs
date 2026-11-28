//! `GetDestinationAdvice` (SDD §6.11.1): what the *Destinos* step of the task wizard (and
//! the restore wizard) shows next to each destination: how long a copy takes there, which
//! one is recommended as the primary and which as the copy out of this computer, and why a
//! destination is a poor primary. A suggestion: it never changes anything.

use arka_domain::shared::{ByteSize, DestinationId, PlanId};
use arka_domain::storage::{
    Candidate, DestinationKind, availability, primary_warning, recommend, score,
};
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::{DestinationAdviceDto, DestinationEstimateDto};
use crate::storage::queries::list;
use crate::storage::speed::write_estimate;
use crate::support::parse_id;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetDestinationAdvice {
    /// The plan being edited: its last version gives the size of the next copy.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub plan_id: Option<String>,
    /// Otherwise, the size the wizard estimated (`BrowseSource`).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub size_bytes: Option<u64>,
}

impl Query for GetDestinationAdvice {
    type Output = DestinationAdviceDto;
    const NAME: &'static str = "GetDestinationAdvice";

    fn validate(&self) -> Result<(), AppError> {
        if let Some(id) = &self.plan_id {
            parse_id::<PlanId>(id)?;
        }
        Ok(())
    }
}

pub struct GetDestinationAdviceHandler {
    ctx: StorageContext,
}

impl GetDestinationAdviceHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

/// A volume of this computer: not "fuera de este equipo".
const fn is_local(kind: DestinationKind) -> bool {
    matches!(
        kind,
        DestinationKind::ThisMac | DestinationKind::ExternalDisk | DestinationKind::UsbStick
    )
}

#[async_trait]
impl QueryHandler<GetDestinationAdvice> for GetDestinationAdviceHandler {
    async fn handle(&self, q: GetDestinationAdvice) -> Result<DestinationAdviceDto, AppError> {
        let mut next = q.size_bytes.map(ByteSize::new);
        if let Some(id) = &q.plan_id {
            let plan: PlanId = parse_id(id)?;
            let last = self
                .ctx
                .versions
                .list_by_plan(plan)
                .await?
                .into_iter()
                .filter(|v| !v.status().is_deleted())
                .max_by_key(arka_domain::catalog::BackupVersion::created_at);
            if let Some(v) = last {
                next = Some(v.stored_size());
            }
        }
        let size = next.unwrap_or(ByteSize::ZERO);
        let cards = list(&self.ctx).await?;
        let stats = self.ctx.stats.all().await?;
        let now = self.ctx.clock.now();
        let mut candidates = Vec::with_capacity(cards.len());
        let mut out = Vec::with_capacity(cards.len());
        for card in &cards {
            if !card.enabled {
                continue;
            }
            let id: DestinationId = parse_id(&card.id)?;
            let kind = DestinationKind::from(card.kind);
            let row = stats.iter().find(|r| r.destination == id);
            let room = match (card.free_bytes, card.quota.as_ref()) {
                (Some(free), Some(q)) => {
                    Some(free.min(q.max_bytes.saturating_sub(card.used_by_arka)))
                }
                (Some(free), None) => Some(free),
                (None, Some(q)) => Some(q.max_bytes.saturating_sub(card.used_by_arka)),
                (None, None) => None,
            };
            #[allow(clippy::cast_precision_loss)]
            let candidate = Candidate {
                id,
                connected: card.mounted,
                availability: row.and_then(|r| availability(&r.changes, now)),
                write_mbps: card.speed.write_bps.map(|b| b as f64 / 1_000_000.0),
                free: room.map(ByteSize::new),
                local: is_local(kind),
            };
            let (secs, approximate) = write_estimate(&card.speed, kind, size);
            let pending_bytes: u64 = self
                .ctx
                .reader
                .copies(id)
                .await?
                .iter()
                .filter(|c| c.state == "pending")
                .map(|c| c.bytes)
                .sum();
            let warning = primary_warning(&candidate);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let points = score(&candidate, size).round() as u32;
            out.push(DestinationEstimateDto {
                destination_id: card.id.clone(),
                score: points,
                copy_seconds: next.map(|_| secs),
                approximate,
                pending_seconds: (pending_bytes > 0)
                    .then(|| write_estimate(&card.speed, kind, ByteSize::new(pending_bytes)).0),
                slow_primary: warning.is_some_and(|w| w.slow),
                unreliable_primary: warning.is_some_and(|w| w.unreliable),
            });
            candidates.push(candidate);
        }
        let picked = recommend(&candidates, size);
        Ok(DestinationAdviceDto {
            next_copy_bytes: next.map(ByteSize::bytes),
            recommended_primary: picked.primary.map(|id| id.to_string()),
            recommended_offsite: picked.offsite.map(|id| id.to_string()),
            destinations: out,
        })
    }
}
