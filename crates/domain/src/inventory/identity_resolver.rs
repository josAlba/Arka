//! `IdentityResolver` (SDD §6.13): the colour a server, its resources and its lines are
//! painted with. Pure: the read side uses it so the UI receives the colour already resolved.

use crate::shared::{ACCENT_HUE, IdentityColor};

/// Where a resolved colour comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentitySource {
    /// The server's (or the group's) own colour.
    Own,
    /// The server has none: its group's.
    Group,
    /// Neither has one: the app accent.
    Accent,
}

/// A resolved identity colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedIdentity {
    /// `None` = the app accent.
    pub color: Option<IdentityColor>,
    pub source: IdentitySource,
}

impl ResolvedIdentity {
    /// OKLCH hue to paint with.
    #[must_use]
    pub fn hue(&self) -> u16 {
        self.color.map_or(ACCENT_HUE, IdentityColor::hue)
    }
}

/// Inheritance server → group → accent.
#[derive(Debug, Clone, Copy, Default)]
pub struct IdentityResolver;

impl IdentityResolver {
    /// The colour of a server with colour `own` in a group with colour `group` (`None` when
    /// it has no group or the group has no colour).
    #[must_use]
    pub fn color_for(own: Option<IdentityColor>, group: Option<IdentityColor>) -> ResolvedIdentity {
        match (own, group) {
            (Some(c), _) => ResolvedIdentity {
                color: Some(c),
                source: IdentitySource::Own,
            },
            (None, Some(c)) => ResolvedIdentity {
                color: Some(c),
                source: IdentitySource::Group,
            },
            (None, None) => ResolvedIdentity {
                color: None,
                source: IdentitySource::Accent,
            },
        }
    }

    /// The colour of a group (its own or the accent).
    #[must_use]
    pub fn color_for_group(own: Option<IdentityColor>) -> ResolvedIdentity {
        Self::color_for(own, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::PaletteColor;

    #[test]
    fn server_then_group_then_accent() {
        let own = IdentityColor::Palette(PaletteColor::Identity7);
        let group = IdentityColor::custom(140).unwrap();
        let r = IdentityResolver::color_for(Some(own), Some(group));
        assert_eq!((r.color, r.source), (Some(own), IdentitySource::Own));
        assert_eq!(r.hue(), 255);
        let r = IdentityResolver::color_for(None, Some(group));
        assert_eq!((r.color, r.source), (Some(group), IdentitySource::Group));
        assert_eq!(r.hue(), 140);
        let r = IdentityResolver::color_for(None, None);
        assert_eq!((r.color, r.source), (None, IdentitySource::Accent));
        assert_eq!(r.hue(), ACCENT_HUE);
        let r = IdentityResolver::color_for_group(Some(group));
        assert_eq!(r.source, IdentitySource::Own);
    }
}
