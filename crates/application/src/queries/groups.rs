//! Helpers of the queries that know about server groups: the group filter of the screens and
//! the aggregates of each group (counts, state and space).

use std::collections::{HashMap, HashSet};

use arka_domain::shared::{ServerGroupId, ServerId};

use super::line_state::aggregate_line_state;
use crate::dto::{LineState, ResourceNodeDto, ServerGroupDto};
use crate::error::AppError;
use crate::ports::{ServerGroupRow, ServerRow};
use crate::support::parse_id;

/// Value of the `groupId` filter that selects the servers without a group ("Sin grupo").
pub const UNGROUPED: &str = "ungrouped";

/// The `groupId` filter of `ListPlans`, `ListServers`, `ListVersions` and `ListActivity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GroupFilter {
    Group(ServerGroupId),
    Ungrouped,
}

impl GroupFilter {
    /// `None`: no filter. `"ungrouped"`: "Sin grupo". Otherwise a group id.
    pub(crate) fn parse(raw: Option<&str>) -> Result<Option<Self>, AppError> {
        match raw.map(str::trim) {
            None | Some("") => Ok(None),
            Some(UNGROUPED) => Ok(Some(Self::Ungrouped)),
            Some(id) => parse_id(id).map(|g| Some(Self::Group(g))),
        }
    }

    pub(crate) fn matches(self, group: Option<ServerGroupId>) -> bool {
        match self {
            Self::Group(id) => group == Some(id),
            Self::Ungrouped => group.is_none(),
        }
    }

    /// The servers of the read model that pass the filter.
    pub(crate) fn servers(self, rows: &[ServerRow]) -> Vec<ServerId> {
        rows.iter()
            .filter(|s| self.matches(s.group_id))
            .map(|s| s.id)
            .collect()
    }
}

/// Aggregates every group from its servers and their resource nodes (state with the same
/// priority as a folded server).
pub(crate) fn group_summaries(
    groups: &[ServerGroupRow],
    servers: &[ServerRow],
    resources: &[ResourceNodeDto],
) -> Vec<ServerGroupDto> {
    let group_of: HashMap<String, ServerGroupId> = servers
        .iter()
        .filter_map(|s| s.group_id.map(|g| (s.id.to_string(), g)))
        .collect();
    groups
        .iter()
        .map(|g| {
            let members: HashSet<String> = servers
                .iter()
                .filter(|s| s.group_id == Some(g.id))
                .map(|s| s.id.to_string())
                .collect();
            let tasks: Vec<_> = resources
                .iter()
                .filter(|r| group_of.get(&r.server_id) == Some(&g.id))
                .collect();
            let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
            ServerGroupDto {
                id: g.id.to_string(),
                name: g.name.clone(),
                identity: g.identity(),
                position: g.position,
                server_count: count(members.len()),
                plan_count: count(tasks.len()),
                enabled_plan_count: count(tasks.iter().filter(|r| r.enabled).count()),
                copying_count: count(
                    tasks
                        .iter()
                        .filter(|r| r.line_state == LineState::Copying)
                        .count(),
                ),
                state: aggregate_line_state(tasks.iter().map(|r| r.line_state)),
                stored_bytes: tasks.iter().map(|r| r.stored_bytes).sum(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_filter() {
        assert_eq!(GroupFilter::parse(None).unwrap(), None);
        assert_eq!(GroupFilter::parse(Some("")).unwrap(), None);
        assert_eq!(
            GroupFilter::parse(Some("ungrouped")).unwrap(),
            Some(GroupFilter::Ungrouped)
        );
        let id = ServerGroupId::new();
        assert_eq!(
            GroupFilter::parse(Some(&id.to_string())).unwrap(),
            Some(GroupFilter::Group(id))
        );
        assert!(GroupFilter::parse(Some("nope")).is_err());
        assert!(GroupFilter::Ungrouped.matches(None));
        assert!(!GroupFilter::Group(id).matches(None));
    }
}
