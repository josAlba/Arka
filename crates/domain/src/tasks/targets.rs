//! The destinations of a plan (SDD §6.3, §7.4, ADR-011 §3).

use super::RetentionPolicy;
use crate::shared::{DestinationId, DomainError};
use crate::storage::THIS_MAC_DESTINATION;

/// The role of a destination in a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetRole {
    /// A run only succeeds once the copy of the primary is written and checked; pending
    /// copies are delivered from it.
    Primary,
    /// Delivered in the same run if the destination is available, or later by the
    /// synchronizer. A failed copy never fails the run.
    Copy,
}

impl TargetRole {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Copy => "copy",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        match raw {
            "primary" => Ok(Self::Primary),
            "copy" => Ok(Self::Copy),
            other => Err(DomainError::invalid(
                "target_role",
                format!("unknown '{other}'"),
            )),
        }
    }
}

/// A destination assigned to a plan, with its role and its retention (`None` = the one of
/// the plan).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlanTarget {
    destination: DestinationId,
    role: TargetRole,
    retention: Option<RetentionPolicy>,
}

impl PlanTarget {
    #[must_use]
    pub const fn new(
        destination: DestinationId,
        role: TargetRole,
        retention: Option<RetentionPolicy>,
    ) -> Self {
        Self {
            destination,
            role,
            retention,
        }
    }

    #[must_use]
    pub const fn primary(destination: DestinationId) -> Self {
        Self::new(destination, TargetRole::Primary, None)
    }

    #[must_use]
    pub const fn copy(destination: DestinationId) -> Self {
        Self::new(destination, TargetRole::Copy, None)
    }

    #[must_use]
    pub const fn with_retention(mut self, retention: Option<RetentionPolicy>) -> Self {
        self.retention = retention;
        self
    }

    #[must_use]
    pub const fn destination(&self) -> DestinationId {
        self.destination
    }

    #[must_use]
    pub const fn role(&self) -> TargetRole {
        self.role
    }

    #[must_use]
    pub const fn is_primary(&self) -> bool {
        matches!(self.role, TargetRole::Primary)
    }

    /// Its own retention, if it does not inherit the plan's.
    #[must_use]
    pub const fn own_retention(&self) -> Option<&RetentionPolicy> {
        self.retention.as_ref()
    }

    /// The retention that applies to this destination.
    #[must_use]
    pub fn retention_or<'a>(&'a self, plan: &'a RetentionPolicy) -> &'a RetentionPolicy {
        self.retention.as_ref().unwrap_or(plan)
    }
}

/// The destinations of a plan: **exactly one** primary (kept first) and up to
/// [`Self::MAX`] − 1 copies, no destination twice.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlanTargets(Vec<PlanTarget>);

impl PlanTargets {
    /// More would not make sense on one Mac (and keeps the schematic readable).
    pub const MAX: usize = 8;

    pub fn new(targets: Vec<PlanTarget>) -> Result<Self, DomainError> {
        let primaries = targets.iter().filter(|t| t.is_primary()).count();
        if primaries == 0 {
            return Err(DomainError::InvalidTargets(
                "a primary destination is required",
            ));
        }
        if primaries > 1 {
            return Err(DomainError::InvalidTargets("only one primary destination"));
        }
        if targets.len() > Self::MAX {
            return Err(DomainError::InvalidTargets("too many destinations"));
        }
        for (i, t) in targets.iter().enumerate() {
            if targets[..i].iter().any(|o| o.destination == t.destination) {
                return Err(DomainError::InvalidTargets("a destination appears twice"));
            }
        }
        let mut sorted = targets;
        // Stable: the primary first, the copies in the order given.
        sorted.sort_by_key(|t| !t.is_primary());
        Ok(Self(sorted))
    }

    /// The default: only *Este Mac*, as primary, with the retention of the plan.
    #[must_use]
    pub fn this_mac() -> Self {
        Self(vec![PlanTarget::primary(THIS_MAC_DESTINATION)])
    }

    #[must_use]
    pub fn primary(&self) -> &PlanTarget {
        // `new` guarantees a primary in the first position.
        &self.0[0]
    }

    pub fn copies(&self) -> impl Iterator<Item = &PlanTarget> {
        self.0.iter().filter(|t| !t.is_primary())
    }

    pub fn iter(&self) -> impl Iterator<Item = &PlanTarget> {
        self.0.iter()
    }

    #[must_use]
    pub fn get(&self, destination: DestinationId) -> Option<&PlanTarget> {
        self.0.iter().find(|t| t.destination == destination)
    }

    #[must_use]
    pub fn contains(&self, destination: DestinationId) -> bool {
        self.get(destination).is_some()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Only *Este Mac*, without a retention of its own (the configuration of v0.3).
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::this_mac()
    }

    #[must_use]
    pub fn as_slice(&self) -> &[PlanTarget] {
        &self.0
    }

    /// The destinations after a transfer from `from` to `to` (SDD §6.11.2): `to` takes the
    /// place of `from` with the same role and retention; when the plan already had `to`, the
    /// repeated entry goes (and `to` becomes the primary if `from` was). `None` when the plan
    /// does not use `from`.
    #[must_use]
    pub fn retarget(&self, from: DestinationId, to: DestinationId) -> Option<Self> {
        let source = *self.get(from)?;
        let existing = self.get(to).copied();
        let mut out: Vec<PlanTarget> = Vec::with_capacity(self.0.len());
        for t in &self.0 {
            if t.destination == to {
                continue;
            }
            if t.destination == from {
                let replacement = match existing {
                    // `to` keeps its own entry unless `from` was the primary.
                    Some(e) if !source.is_primary() => e,
                    _ => PlanTarget::new(to, source.role, source.retention),
                };
                out.push(replacement);
            } else {
                out.push(*t);
            }
        }
        Self::new(out).ok()
    }
}

impl Default for PlanTargets {
    fn default() -> Self {
        Self::this_mac()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retarget_replaces_the_source_with_the_same_role() {
        let (mac, old, new, usb) = (
            THIS_MAC_DESTINATION,
            DestinationId::new(),
            DestinationId::new(),
            DestinationId::new(),
        );
        let t = PlanTargets::new(vec![PlanTarget::primary(old), PlanTarget::copy(usb)]).unwrap();
        let r = t.retarget(old, new).unwrap();
        assert_eq!(r.primary().destination(), new);
        assert!(r.contains(usb) && !r.contains(old));
        // The new one was already a copy and the old one the primary: it becomes the primary.
        let t = PlanTargets::new(vec![PlanTarget::primary(old), PlanTarget::copy(new)]).unwrap();
        let r = t.retarget(old, new).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r.primary().destination(), new);
        // Both copies: one entry left.
        let t = PlanTargets::new(vec![
            PlanTarget::primary(mac),
            PlanTarget::copy(old),
            PlanTarget::copy(new),
        ])
        .unwrap();
        let r = t.retarget(old, new).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r.primary().destination(), mac);
        // The old one was a copy and the new one the primary: the copy goes.
        let t = PlanTargets::new(vec![PlanTarget::primary(new), PlanTarget::copy(old)]).unwrap();
        assert_eq!(t.retarget(old, new).unwrap().len(), 1);
        assert!(t.retarget(usb, new).is_none());
    }

    #[test]
    fn exactly_one_primary_and_no_repetitions() {
        let (a, b) = (DestinationId::new(), DestinationId::new());
        assert!(PlanTargets::new(vec![]).is_err());
        assert!(PlanTargets::new(vec![PlanTarget::copy(a)]).is_err());
        assert!(PlanTargets::new(vec![PlanTarget::primary(a), PlanTarget::primary(b)]).is_err());
        assert!(PlanTargets::new(vec![PlanTarget::primary(a), PlanTarget::copy(a)]).is_err());
        let t = PlanTargets::new(vec![PlanTarget::copy(b), PlanTarget::primary(a)]).unwrap();
        assert_eq!(t.primary().destination(), a);
        assert_eq!(t.copies().count(), 1);
        assert!(t.contains(b));
        assert!(PlanTargets::this_mac().is_default());
    }
}
