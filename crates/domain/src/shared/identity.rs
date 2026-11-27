//! Identity colour of servers and groups (SDD §6.10.1, §14.3 "Color de identidad", §14.5).
//!
//! A colour is only a **hue** (OKLCH, degrees): the app fixes lightness and chroma, so every
//! choice keeps the contrast and the state tonalities of the schematic lines. The hues that
//! would be confused with the state colours of the badges (the red ✕ and the amber ⚠) are
//! **reserved** and never used as an identity colour:
//!
//! | Zone | OKLCH hue | Why |
//! |---|---|---|
//! | Red | `[350°, 360°) ∪ [0°, 45°)` | error ✕ (`--line-err` ≈ 22°) and the pinks/oranges next to it |
//! | Amber | `[45°, 110°)` | warning ⚠ (`--line-warn` ≈ 84°), oranges and yellows |
//!
//! Both zones touch, so the allowed hues are the single arc `[110°, 349°]`. A free hue inside
//! the reserved arc **shifts** to the nearest allowed end ([`Hue::shift`]). The split point is
//! the middle of the reserved arc (`350° + 120° / 2 = 50°`): `[50°, 110°)` → 110°, and
//! `[350°, 360°) ∪ [0°, 50°)` → 349°.

use std::fmt;
use std::str::FromStr;

use super::DomainError;

/// First allowed hue (degrees, inclusive).
pub const ALLOWED_HUE_MIN: u16 = 110;
/// Last allowed hue (degrees, inclusive).
pub const ALLOWED_HUE_MAX: u16 = 349;
/// Middle of the reserved arc: reserved hues below it shift to [`ALLOWED_HUE_MAX`], the rest
/// to [`ALLOWED_HUE_MIN`].
const RESERVED_SPLIT: u16 = 50;
/// Hue of the app accent (`--accent`, emerald), the colour of whatever has none.
pub const ACCENT_HUE: u16 = 163;

/// A hue in degrees (`0..360`) outside the reserved zones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Hue(u16);

/// Result of [`Hue::shift`]: the allowed hue and, when it moved, the hue asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HueShift {
    pub hue: Hue,
    /// `Some(raw)` when `raw` was in a reserved zone and was moved.
    pub shifted_from: Option<u16>,
}

impl Hue {
    /// The hue `raw` (`0..360`) moved out of the reserved zones. Fails only when `raw ≥ 360`.
    pub fn shift(raw: u16) -> Result<HueShift, DomainError> {
        if raw >= 360 {
            return Err(DomainError::invalid(
                "hue",
                format!("{raw} is not in 0..360"),
            ));
        }
        let hue = if is_reserved(raw) {
            if raw < RESERVED_SPLIT {
                ALLOWED_HUE_MAX
            } else if raw < ALLOWED_HUE_MIN {
                ALLOWED_HUE_MIN
            } else {
                ALLOWED_HUE_MAX
            }
        } else {
            raw
        };
        Ok(HueShift {
            hue: Self(hue),
            shifted_from: (hue != raw).then_some(raw),
        })
    }

    /// An allowed hue, or an error if `raw` is reserved or out of range (rehydration: the
    /// stored hue was already shifted).
    pub fn new(raw: u16) -> Result<Self, DomainError> {
        if raw >= 360 || is_reserved(raw) {
            return Err(DomainError::invalid(
                "hue",
                format!("{raw} is reserved for the state colours or out of range"),
            ));
        }
        Ok(Self(raw))
    }

    #[must_use]
    pub const fn degrees(self) -> u16 {
        self.0
    }
}

/// `true` when `hue` (`0..360`) is in the red or amber zone.
#[must_use]
pub const fn is_reserved(hue: u16) -> bool {
    !(hue >= ALLOWED_HUE_MIN && hue <= ALLOWED_HUE_MAX)
}

macro_rules! palette {
    ($($variant:ident => $name:literal, $hue:literal;)*) => {
        /// One of the 12 identity tones (`--identity-1` … `--identity-12`), spread over the
        /// allowed arc in hue order.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum PaletteColor {
            $($variant,)*
        }

        impl PaletteColor {
            /// The palette, in order.
            pub const ALL: [Self; 12] = [$(Self::$variant,)*];

            /// Stable name (`identity-1` …), the suffix of the CSS token.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }

            /// OKLCH hue of the tone (degrees, always allowed).
            #[must_use]
            pub const fn hue(self) -> u16 {
                match self {
                    $(Self::$variant => $hue,)*
                }
            }
        }
    };
}

palette! {
    Identity1 => "identity-1", 128;   // lima
    Identity2 => "identity-2", 150;   // verde
    Identity3 => "identity-3", 170;   // esmeralda
    Identity4 => "identity-4", 190;   // turquesa
    Identity5 => "identity-5", 210;   // cian
    Identity6 => "identity-6", 232;   // celeste
    Identity7 => "identity-7", 255;   // azul
    Identity8 => "identity-8", 275;   // índigo
    Identity9 => "identity-9", 295;   // violeta
    Identity10 => "identity-10", 312; // púrpura
    Identity11 => "identity-11", 328; // fucsia
    Identity12 => "identity-12", 345; // rosa
}

impl PaletteColor {
    /// Position in the palette (0-based).
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The tone at `index`, cycling through the palette (suggested colour of a new group). The
    /// order jumps around the wheel so consecutive groups look different.
    #[must_use]
    pub const fn cycle(index: usize) -> Self {
        const ORDER: [PaletteColor; 12] = [
            PaletteColor::Identity8,
            PaletteColor::Identity11,
            PaletteColor::Identity5,
            PaletteColor::Identity2,
            PaletteColor::Identity9,
            PaletteColor::Identity6,
            PaletteColor::Identity12,
            PaletteColor::Identity3,
            PaletteColor::Identity7,
            PaletteColor::Identity10,
            PaletteColor::Identity4,
            PaletteColor::Identity1,
        ];
        ORDER[index % ORDER.len()]
    }
}

impl fmt::Display for PaletteColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PaletteColor {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|c| c.as_str() == s.trim())
            .ok_or_else(|| DomainError::invalid("palette_color", format!("unknown colour '{s}'")))
    }
}

/// The colour of a server or a group: a tone of the palette or a free hue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IdentityColor {
    Palette(PaletteColor),
    Custom { hue: Hue },
}

impl IdentityColor {
    /// A free hue, shifted out of the reserved zones (see the module docs).
    pub fn custom(raw: u16) -> Result<Self, DomainError> {
        Hue::shift(raw).map(|s| Self::Custom { hue: s.hue })
    }

    /// The OKLCH hue the app paints with.
    #[must_use]
    pub const fn hue(self) -> u16 {
        match self {
            Self::Palette(p) => p.hue(),
            Self::Custom { hue } => hue.degrees(),
        }
    }
}

/// Stored form: `identity-N` or `hue:NNN`.
impl fmt::Display for IdentityColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Palette(p) => f.write_str(p.as_str()),
            Self::Custom { hue } => write!(f, "hue:{}", hue.degrees()),
        }
    }
}

impl FromStr for IdentityColor {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if let Some(raw) = s.strip_prefix("hue:") {
            let raw: u16 = raw
                .parse()
                .map_err(|_| DomainError::invalid("identity_color", format!("bad hue '{s}'")))?;
            return Hue::new(raw).map(|hue| Self::Custom { hue });
        }
        s.parse().map(Self::Palette)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_roundtrips_and_avoids_reserved_hues() {
        for (i, color) in PaletteColor::ALL.into_iter().enumerate() {
            assert_eq!(color.index(), i);
            assert_eq!(color.as_str().parse::<PaletteColor>().unwrap(), color);
            assert!(!is_reserved(color.hue()), "{color} is reserved");
            let c = IdentityColor::Palette(color);
            assert_eq!(c.to_string().parse::<IdentityColor>().unwrap(), c);
        }
        // In hue order, at least 15° apart.
        for pair in PaletteColor::ALL.windows(2) {
            assert!(pair[1].hue() >= pair[0].hue() + 15);
        }
    }

    #[test]
    fn cycle_visits_every_tone() {
        let mut seen: Vec<_> = (0..12).map(PaletteColor::cycle).collect();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), 12);
        assert_eq!(PaletteColor::cycle(12), PaletteColor::cycle(0));
    }

    #[test]
    fn reserved_zones() {
        for hue in [0, 22, 44, 45, 84, 100, 109, 350, 359] {
            assert!(is_reserved(hue), "{hue}");
        }
        for hue in [110, 163, 200, 300, 349] {
            assert!(!is_reserved(hue), "{hue}");
        }
    }

    #[test]
    fn free_hues_shift_to_the_nearest_allowed_end() {
        let cases = [
            (200, 200, false),
            (110, 110, false),
            (349, 349, false),
            (355, 349, true),
            (0, 349, true),
            (22, 349, true),
            (49, 349, true),
            (50, 110, true),
            (84, 110, true),
            (109, 110, true),
        ];
        for (raw, expected, moved) in cases {
            let s = Hue::shift(raw).unwrap();
            assert_eq!(s.hue.degrees(), expected, "{raw}");
            assert_eq!(s.shifted_from.is_some(), moved, "{raw}");
        }
        assert!(Hue::shift(360).is_err());
        assert_eq!(IdentityColor::custom(30).unwrap().hue(), 349);
    }

    #[test]
    fn stored_form() {
        let c = IdentityColor::custom(212).unwrap();
        assert_eq!(c.to_string(), "hue:212");
        assert_eq!("hue:212".parse::<IdentityColor>().unwrap(), c);
        // A stored hue is already shifted: a reserved one is corrupt.
        assert!("hue:30".parse::<IdentityColor>().is_err());
        assert!("hue:x".parse::<IdentityColor>().is_err());
        assert!("group-1".parse::<IdentityColor>().is_err());
        assert!("#ff0000".parse::<IdentityColor>().is_err());
    }
}
