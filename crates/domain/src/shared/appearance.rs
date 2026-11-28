//! Appearance of servers and groups (SDD §6.10.1): an optional identity colour and an
//! optional icon (a key of the closed icon library or an uploaded image).

use std::fmt;
use std::str::FromStr;

use super::{DomainError, IdentityColor, ImageId};

/// The closed icon library (lucide names, kebab-case). The UI maps each key to its component
/// and shows its name in i18n. Grouped for the picker: infrastructure, business, content,
/// people and places, symbols.
pub const ICON_KEYS: [&str; 60] = [
    // Infrastructure.
    "server",
    "database",
    "cloud",
    "hard-drive",
    "container",
    "cpu",
    "network",
    "router",
    "terminal",
    "code",
    "git-branch",
    "globe",
    "webhook",
    "blocks",
    "layers",
    "shield",
    // Business.
    "store",
    "shopping-cart",
    "building",
    "landmark",
    "briefcase",
    "factory",
    "warehouse",
    "truck",
    "wallet",
    "credit-card",
    "chart",
    "scale",
    "ticket",
    "gift",
    // Content and communication.
    "mail",
    "message-square",
    "file-text",
    "folder",
    "archive",
    "package",
    "book",
    "newspaper",
    "image",
    "film",
    "music",
    "camera",
    // People and places.
    "users",
    "user",
    "house",
    "hospital",
    "graduation-cap",
    "utensils",
    "coffee",
    "map-pin",
    "plane",
    "car",
    // Symbols.
    "rocket",
    "flask",
    "bot",
    "bug",
    "zap",
    "heart",
    "star",
    "leaf",
];

/// A key of [`ICON_KEYS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IconKey(&'static str);

impl IconKey {
    /// The key `raw` if it is in the library.
    pub fn new(raw: &str) -> Result<Self, DomainError> {
        let raw = raw.trim();
        ICON_KEYS
            .iter()
            .find(|k| **k == raw)
            .map(|k| Self(k))
            .ok_or_else(|| DomainError::invalid("icon_key", format!("unknown icon '{raw}'")))
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for IconKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// The icon of a server or a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconRef {
    Library(IconKey),
    /// An image uploaded by the user (normalised PNG 256 × 256).
    Image(ImageId),
}

impl IconRef {
    /// The uploaded image, if any.
    #[must_use]
    pub const fn image(self) -> Option<ImageId> {
        match self {
            Self::Image(id) => Some(id),
            Self::Library(_) => None,
        }
    }
}

/// Stored form: `lib:<key>` or `img:<uuid>`.
impl fmt::Display for IconRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Library(key) => write!(f, "lib:{key}"),
            Self::Image(id) => write!(f, "img:{id}"),
        }
    }
}

impl FromStr for IconRef {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if let Some(key) = s.strip_prefix("lib:") {
            return IconKey::new(key).map(Self::Library);
        }
        if let Some(id) = s.strip_prefix("img:") {
            return id.parse().map(Self::Image);
        }
        Err(DomainError::invalid("icon", format!("unknown icon '{s}'")))
    }
}

/// Colour and icon of a server or a group. `None` inherits: the colour of a server comes from
/// its group, then from the app accent ([`crate::inventory::IdentityResolver`]); the icon
/// falls back to the default of its kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Appearance {
    pub color: Option<IdentityColor>,
    pub icon: Option<IconRef>,
}

impl Appearance {
    #[must_use]
    pub const fn new(color: Option<IdentityColor>, icon: Option<IconRef>) -> Self {
        Self { color, icon }
    }

    /// Only a colour.
    #[must_use]
    pub const fn colored(color: IdentityColor) -> Self {
        Self {
            color: Some(color),
            icon: None,
        }
    }

    /// The uploaded image the icon points to, if any.
    #[must_use]
    pub fn image(&self) -> Option<ImageId> {
        self.icon.and_then(IconRef::image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::PaletteColor;

    #[test]
    fn icon_keys_are_unique_and_kebab_case() {
        for (i, key) in ICON_KEYS.iter().enumerate() {
            assert!(!ICON_KEYS[..i].contains(key), "duplicated {key}");
            assert!(
                key.chars().all(|c| c.is_ascii_lowercase() || c == '-'),
                "{key}"
            );
            assert_eq!(IconKey::new(key).unwrap().as_str(), *key);
        }
    }

    #[test]
    fn unknown_icons_are_rejected() {
        assert!(IconKey::new("skull").is_err());
        assert!(IconKey::new("").is_err());
        assert!(IconKey::new("Server").is_err());
        assert!("lib:skull".parse::<IconRef>().is_err());
        assert!("img:nope".parse::<IconRef>().is_err());
        assert!("database".parse::<IconRef>().is_err());
    }

    #[test]
    fn icon_refs_roundtrip() {
        let lib = IconRef::Library(IconKey::new("store").unwrap());
        assert_eq!(lib.to_string(), "lib:store");
        assert_eq!(lib.to_string().parse::<IconRef>().unwrap(), lib);
        let id = ImageId::new();
        let img = IconRef::Image(id);
        assert_eq!(img.to_string().parse::<IconRef>().unwrap(), img);
        assert_eq!(img.image(), Some(id));
        assert_eq!(lib.image(), None);
    }

    #[test]
    fn appearance_knows_its_image() {
        let id = ImageId::new();
        let a = Appearance::new(
            Some(IdentityColor::Palette(PaletteColor::Identity3)),
            Some(IconRef::Image(id)),
        );
        assert_eq!(a.image(), Some(id));
        assert_eq!(Appearance::default().image(), None);
    }
}
