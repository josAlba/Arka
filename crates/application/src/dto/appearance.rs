//! Appearance of servers and groups (SDD §6.10.1, §6.13): the colour and icon chosen by the
//! user, and the identity already resolved (server → group → accent) the screens paint with.

use arka_domain::DomainError;
use arka_domain::inventory::{IdentitySource, ResolvedIdentity};
use arka_domain::shared::{Appearance, IconKey, IconRef, IdentityColor, ImageId, PaletteColor};

/// `'identity-1' | … | 'identity-12'`: a tone of the palette (CSS token `--identity-N`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type)
)]
pub enum PaletteColorDto {
    #[cfg_attr(feature = "ipc", serde(rename = "identity-1"))]
    Identity1,
    #[cfg_attr(feature = "ipc", serde(rename = "identity-2"))]
    Identity2,
    #[cfg_attr(feature = "ipc", serde(rename = "identity-3"))]
    Identity3,
    #[cfg_attr(feature = "ipc", serde(rename = "identity-4"))]
    Identity4,
    #[cfg_attr(feature = "ipc", serde(rename = "identity-5"))]
    Identity5,
    #[cfg_attr(feature = "ipc", serde(rename = "identity-6"))]
    Identity6,
    #[cfg_attr(feature = "ipc", serde(rename = "identity-7"))]
    Identity7,
    #[cfg_attr(feature = "ipc", serde(rename = "identity-8"))]
    Identity8,
    #[cfg_attr(feature = "ipc", serde(rename = "identity-9"))]
    Identity9,
    #[cfg_attr(feature = "ipc", serde(rename = "identity-10"))]
    Identity10,
    #[cfg_attr(feature = "ipc", serde(rename = "identity-11"))]
    Identity11,
    #[cfg_attr(feature = "ipc", serde(rename = "identity-12"))]
    Identity12,
}

const PAIRS: [(PaletteColor, PaletteColorDto); 12] = [
    (PaletteColor::Identity1, PaletteColorDto::Identity1),
    (PaletteColor::Identity2, PaletteColorDto::Identity2),
    (PaletteColor::Identity3, PaletteColorDto::Identity3),
    (PaletteColor::Identity4, PaletteColorDto::Identity4),
    (PaletteColor::Identity5, PaletteColorDto::Identity5),
    (PaletteColor::Identity6, PaletteColorDto::Identity6),
    (PaletteColor::Identity7, PaletteColorDto::Identity7),
    (PaletteColor::Identity8, PaletteColorDto::Identity8),
    (PaletteColor::Identity9, PaletteColorDto::Identity9),
    (PaletteColor::Identity10, PaletteColorDto::Identity10),
    (PaletteColor::Identity11, PaletteColorDto::Identity11),
    (PaletteColor::Identity12, PaletteColorDto::Identity12),
];

impl From<PaletteColor> for PaletteColorDto {
    fn from(c: PaletteColor) -> Self {
        PAIRS[c.index()].1
    }
}

impl From<PaletteColorDto> for PaletteColor {
    fn from(c: PaletteColorDto) -> Self {
        PAIRS
            .iter()
            .find(|(_, dto)| *dto == c)
            .map_or(Self::Identity1, |(domain, _)| *domain)
    }
}

/// A colour: `{ kind: 'palette', color }` or `{ kind: 'custom', hue }` (0..360, OKLCH).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(tag = "kind", rename_all = "camelCase")
)]
pub enum IdentityColorDto {
    Palette {
        color: PaletteColorDto,
    },
    /// A free hue. On input, a reserved hue (reds and ambers) is shifted to the nearest
    /// allowed one; on output it is always allowed.
    Custom {
        hue: u16,
    },
}

impl From<IdentityColor> for IdentityColorDto {
    fn from(c: IdentityColor) -> Self {
        match c {
            IdentityColor::Palette(p) => Self::Palette { color: p.into() },
            IdentityColor::Custom { hue } => Self::Custom { hue: hue.degrees() },
        }
    }
}

impl TryFrom<IdentityColorDto> for IdentityColor {
    type Error = DomainError;

    fn try_from(c: IdentityColorDto) -> Result<Self, Self::Error> {
        match c {
            IdentityColorDto::Palette { color } => Ok(Self::Palette(color.into())),
            IdentityColorDto::Custom { hue } => Self::custom(hue),
        }
    }
}

/// An icon: `{ kind: 'library', key }` (one of the closed list) or `{ kind: 'image', id }`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(tag = "kind", rename_all = "camelCase")
)]
pub enum IconRefDto {
    Library {
        key: String,
    },
    /// An uploaded image (`arka-image://localhost/<id>`).
    Image {
        id: String,
    },
}

impl From<IconRef> for IconRefDto {
    fn from(icon: IconRef) -> Self {
        match icon {
            IconRef::Library(key) => Self::Library {
                key: key.as_str().to_owned(),
            },
            IconRef::Image(id) => Self::Image { id: id.to_string() },
        }
    }
}

impl TryFrom<&IconRefDto> for IconRef {
    type Error = DomainError;

    fn try_from(icon: &IconRefDto) -> Result<Self, Self::Error> {
        match icon {
            IconRefDto::Library { key } => IconKey::new(key).map(Self::Library),
            IconRefDto::Image { id } => id.parse::<ImageId>().map(Self::Image),
        }
    }
}

/// Where a resolved colour comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum IdentitySourceDto {
    /// Its own colour.
    Own,
    /// Inherited from its group.
    Group,
    /// Nobody chose one: the app accent.
    Accent,
}

impl From<IdentitySource> for IdentitySourceDto {
    fn from(s: IdentitySource) -> Self {
        match s {
            IdentitySource::Own => Self::Own,
            IdentitySource::Group => Self::Group,
            IdentitySource::Accent => Self::Accent,
        }
    }
}

/// The identity a server, a resource or a group is painted with (already resolved).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct IdentityDto {
    /// The resolved colour (absent = the app accent).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub color: Option<IdentityColorDto>,
    /// OKLCH hue to paint with (the accent's when there is no colour).
    pub hue: u16,
    pub source: IdentitySourceDto,
    /// Its own icon (absent = the default icon of its kind).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub icon: Option<IconRefDto>,
}

impl IdentityDto {
    /// From a resolved colour and the own icon.
    #[must_use]
    pub fn new(resolved: ResolvedIdentity, icon: Option<IconRef>) -> Self {
        Self {
            color: resolved.color.map(Into::into),
            hue: resolved.hue(),
            source: resolved.source.into(),
            icon: icon.map(Into::into),
        }
    }

    /// The app accent, no icon.
    #[must_use]
    pub fn accent() -> Self {
        Self::new(
            arka_domain::inventory::IdentityResolver::color_for(None, None),
            None,
        )
    }
}

/// Input of `SetServerAppearance` / `SetServerGroupAppearance`: absent fields inherit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct AppearanceDto {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub color: Option<IdentityColorDto>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub icon: Option<IconRefDto>,
}

impl TryFrom<&AppearanceDto> for Appearance {
    type Error = DomainError;

    fn try_from(a: &AppearanceDto) -> Result<Self, Self::Error> {
        Ok(Self::new(
            a.color.map(TryInto::try_into).transpose()?,
            a.icon.as_ref().map(TryInto::try_into).transpose()?,
        ))
    }
}

/// Output of `UploadImage`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct UploadedImageDto {
    /// Id to use in `IconRefDto::Image` (the same for identical images).
    pub id: String,
    /// Side of the normalised square PNG (256).
    pub size: u32,
    /// Size of the normalised PNG.
    pub bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_maps_both_ways() {
        for c in PaletteColor::ALL {
            assert_eq!(PaletteColor::from(PaletteColorDto::from(c)), c);
        }
    }

    #[test]
    fn custom_input_hues_are_shifted() {
        let c = IdentityColor::try_from(IdentityColorDto::Custom { hue: 20 }).unwrap();
        assert_eq!(c.hue(), 349);
        assert!(IdentityColor::try_from(IdentityColorDto::Custom { hue: 400 }).is_err());
    }

    #[test]
    fn appearance_input_is_validated() {
        let ok = AppearanceDto {
            color: Some(IdentityColorDto::Palette {
                color: PaletteColorDto::Identity3,
            }),
            icon: Some(IconRefDto::Library {
                key: "store".into(),
            }),
        };
        assert!(Appearance::try_from(&ok).is_ok());
        let bad = AppearanceDto {
            color: None,
            icon: Some(IconRefDto::Library { key: "nope".into() }),
        };
        assert!(Appearance::try_from(&bad).is_err());
        assert_eq!(
            Appearance::try_from(&AppearanceDto::default()).unwrap(),
            Appearance::default()
        );
    }

    #[test]
    fn identity_of_the_accent() {
        let a = IdentityDto::accent();
        assert_eq!(a.source, IdentitySourceDto::Accent);
        assert_eq!(a.color, None);
        assert_eq!(a.hue, arka_domain::shared::ACCENT_HUE);
    }
}
