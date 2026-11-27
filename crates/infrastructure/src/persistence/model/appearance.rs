//! Stored form of the appearance (SDD §6.10.1): `color` is `identity-N` or `hue:NNN`, `icon`
//! is `lib:<key>` or `img:<id>`; NULL inherits. Also the colours of the former group palette
//! (`group-1` … `group-8`) that events stored before migration 0004 still carry.

use arka_application::ports::RepoError;
use arka_domain::shared::{Appearance, IconRef, IdentityColor, PaletteColor};
use serde::{Deserialize, Serialize};

use crate::persistence::codec::valid;

/// `Option<IdentityColor>` → column.
pub(crate) fn color_to_db(color: Option<IdentityColor>) -> Option<String> {
    color.map(|c| c.to_string())
}

/// Column → `Option<IdentityColor>`.
pub(crate) fn color_from_db(raw: Option<&str>) -> Result<Option<IdentityColor>, RepoError> {
    raw.map(|r| valid(r.parse())).transpose()
}

pub(crate) fn icon_to_db(icon: Option<IconRef>) -> Option<String> {
    icon.map(|i| i.to_string())
}

pub(crate) fn icon_from_db(raw: Option<&str>) -> Result<Option<IconRef>, RepoError> {
    raw.map(|r| valid(r.parse())).transpose()
}

pub(crate) fn appearance_from_db(
    color: Option<&str>,
    icon: Option<&str>,
) -> Result<Appearance, RepoError> {
    Ok(Appearance::new(color_from_db(color)?, icon_from_db(icon)?))
}

/// The identity tone that replaces a tone of the former group palette (the same mapping as
/// migration 0004).
pub(crate) fn legacy_group_color(raw: &str) -> Option<IdentityColor> {
    let tone = match raw {
        "group-1" => PaletteColor::Identity8,
        "group-2" => PaletteColor::Identity9,
        "group-3" => PaletteColor::Identity11,
        "group-4" => PaletteColor::Identity12,
        "group-5" => PaletteColor::Identity6,
        "group-6" => PaletteColor::Identity5,
        "group-7" => PaletteColor::Identity1,
        "group-8" => PaletteColor::Identity7,
        _ => return None,
    };
    Some(IdentityColor::Palette(tone))
}

/// A colour of an event: the current form, or a legacy `group-N`.
pub(crate) fn event_color(raw: Option<&str>) -> Result<Option<IdentityColor>, RepoError> {
    match raw {
        None => Ok(None),
        Some(r) => match legacy_group_color(r) {
            Some(c) => Ok(Some(c)),
            None => color_from_db(Some(r)),
        },
    }
}

/// `Appearance` inside an event payload.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct AppearanceJson {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

impl From<&Appearance> for AppearanceJson {
    fn from(a: &Appearance) -> Self {
        Self {
            color: color_to_db(a.color),
            icon: icon_to_db(a.icon),
        }
    }
}

impl AppearanceJson {
    pub(crate) fn into_domain(self) -> Result<Appearance, RepoError> {
        Ok(Appearance::new(
            event_color(self.color.as_deref())?,
            icon_from_db(self.icon.as_deref())?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_group_colours_map_to_the_identity_palette() {
        for n in 1..=8 {
            let raw = format!("group-{n}");
            assert!(legacy_group_color(&raw).is_some(), "{raw}");
            assert!(event_color(Some(&raw)).unwrap().is_some());
        }
        assert_eq!(legacy_group_color("group-9"), None);
        assert_eq!(
            event_color(Some("identity-3")).unwrap(),
            Some(IdentityColor::Palette(PaletteColor::Identity3))
        );
        assert!(event_color(Some("nope")).is_err());
    }
}
