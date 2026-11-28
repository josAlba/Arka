//! The tray icon (SDD §14.15): the ship of the logo, simplified to read at 16–22 pt — a hull
//! with a raised bow and three stacks of containers — drawn here in Rust, one still image per
//! state (no animation).
//!
//! | Glyph | Drawing |
//! |---|---|
//! | [`Glyph::Idle`] | the ship |
//! | [`Glyph::Copying`] | the ship and a green dot in the top-right corner |
//! | [`Glyph::Warning`] | an amber dot |
//! | [`Glyph::Critical`] | a red dot |
//! | [`Glyph::Paused`] | two pause bars in the corner |
//!
//! On macOS the plain ship and the pause bars are a *template* image (black + alpha: the menu
//! bar tints it for light and dark bars). A template cannot carry colour, so a glyph with a dot
//! is a normal image: the ship in the ink of the menu bar ([`MenuBar`]: near black on a light
//! bar, near white on a dark one, as the bar tints templates) plus the coloured dot. On Windows
//! and Linux the ship is in the accent colour and the dot is drawn on top. Every badge is
//! separated from the ship by a transparent ring, so it reads at 16 px.
//!
//! Shapes are defined on a 24 × 24 grid and rendered with 4 × 4 supersampling.

/// Side of the icon in pixels: 22 pt at 2× in the macOS menu bar; 16 px at 200 % in the
/// Windows notification area.
pub const ICON_SIZE: u32 = if cfg!(target_os = "macos") { 44 } else { 32 };

/// The menu bar tints template images (macOS); elsewhere the icon carries its colours.
pub const TEMPLATE_ICON: bool = cfg!(target_os = "macos");

/// What the icon shows (one state at a time, see `state::IconState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Glyph {
    Idle,
    Copying,
    Warning,
    Critical,
    Paused,
}

/// Colours of the dots, as the system colours of macOS (`systemGreen`, `systemRed`,
/// `systemOrange`): saturated enough to tell apart at 16 px on light and dark bars, and the
/// same meaning as `--line-active`, `--line-err` and `--line-warn` of the design tokens.
pub const DOT_OK: [u8; 3] = [0x34, 0xc7, 0x59];
pub const DOT_ERR: [u8; 3] = [0xff, 0x3b, 0x30];
pub const DOT_WARN: [u8; 3] = [0xff, 0x9f, 0x0a];

/// The accent of the design tokens (Windows and Linux: readable on light and dark taskbars).
pub const ACCENT: [u8; 3] = [0x16, 0xa8, 0x76];
/// The ink of the macOS menu bar, the colour it tints a template with.
pub const LIGHT_BAR_INK: [u8; 3] = [0x1d, 0x1d, 0x1f];
pub const DARK_BAR_INK: [u8; 3] = [0xf2, 0xf2, 0xf2];

impl Glyph {
    /// The colour of its dot, if it has one.
    #[must_use]
    pub const fn dot(self) -> Option<[u8; 3]> {
        match self {
            Self::Copying => Some(DOT_OK),
            Self::Critical => Some(DOT_ERR),
            Self::Warning => Some(DOT_WARN),
            Self::Idle | Self::Paused => None,
        }
    }
}

/// The appearance of the macOS menu bar (it follows the system theme and, with a translucent
/// bar, the wallpaper).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MenuBar {
    #[default]
    Light,
    Dark,
}

/// How an image is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// macOS template: black + alpha, tinted by the menu bar.
    Template,
    /// macOS, a glyph with a dot: the ship in the ink of the bar.
    Bar(MenuBar),
    /// Windows and Linux: the ship in the accent.
    Accent,
}

impl Style {
    /// The style of `glyph` on a platform with (`template_platform`) or without template
    /// images, on a menu bar `bar`.
    #[must_use]
    pub const fn of(glyph: Glyph, bar: MenuBar, template_platform: bool) -> Self {
        if !template_platform {
            Self::Accent
        } else if glyph.dot().is_some() {
            Self::Bar(bar)
        } else {
            Self::Template
        }
    }

    /// The style of `glyph` on this platform.
    #[must_use]
    pub const fn native(glyph: Glyph, bar: MenuBar) -> Self {
        Self::of(glyph, bar, TEMPLATE_ICON)
    }

    #[must_use]
    pub const fn is_template(self) -> bool {
        matches!(self, Self::Template)
    }

    const fn ink(self) -> [u8; 3] {
        match self {
            Self::Template => [0, 0, 0],
            Self::Bar(MenuBar::Light) => LIGHT_BAR_INK,
            Self::Bar(MenuBar::Dark) => DARK_BAR_INK,
            Self::Accent => ACCENT,
        }
    }
}

/// Whether the image of `glyph` depends on the menu bar (it must be redrawn when the bar
/// turns light or dark): only a glyph with a dot on macOS.
#[must_use]
pub const fn follows_menu_bar(glyph: Glyph) -> bool {
    matches!(Style::native(glyph, MenuBar::Light), Style::Bar(_))
}

type P = (f32, f32);

/// Hull: flat deck, raised bow on the right, slanted stern and keel.
const HULL: [P; 5] = [
    (1.5, 13.0),
    (19.0, 13.0),
    (22.6, 10.4),
    (20.2, 18.4),
    (4.6, 18.4),
];

/// Stacks of containers: `(left, top, right, bottom)`. The middle one is two rows tall.
const STACKS: [(f32, f32, f32, f32); 3] = [
    (3.4, 8.6, 8.6, 12.2),
    (9.4, 4.4, 14.4, 12.2),
    (15.2, 7.6, 18.8, 12.2),
];
/// The seam between the two rows of the middle stack.
const SEAM: (f32, f32) = (8.0, 8.6);

/// Centre of the dot and its radius.
const DOT: P = (20.0, 4.0);
const DOT_RADIUS: f32 = 3.3;
/// Transparent gap between a badge and the ship.
const GAP: f32 = 1.2;
/// Pause bars: `(left, right)` of each, and their top and bottom.
const BARS: [(f32, f32); 2] = [(16.0, 18.3), (20.3, 22.6)];
const BARS_Y: (f32, f32) = (0.5, 6.3);

fn inside_polygon(p: P, poly: &[P]) -> bool {
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Inside a rectangle with rounded corners of radius `r`.
fn inside_rounded(p: P, (l, t, r_, b): (f32, f32, f32, f32), r: f32) -> bool {
    let cx = p.0.clamp(l + r, r_ - r);
    let cy = p.1.clamp(t + r, b - r);
    (p.0 - cx).hypot(p.1 - cy) <= r
}

/// Distance from `p` to the rectangle (0 inside).
fn rect_distance(p: P, (l, t, r, b): (f32, f32, f32, f32)) -> f32 {
    let dx = (l - p.0).max(p.0 - r).max(0.0);
    let dy = (t - p.1).max(p.1 - b).max(0.0);
    dx.hypot(dy)
}

fn ship(p: P) -> bool {
    if inside_polygon(p, &HULL) {
        return true;
    }
    STACKS.iter().enumerate().any(|(i, stack)| {
        inside_rounded(p, *stack, 0.5) && !(i == 1 && p.1 > SEAM.0 && p.1 < SEAM.1)
    })
}

/// What covers a point of the icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ink {
    Ship,
    Badge,
}

fn sample(glyph: Glyph, p: P) -> Option<Ink> {
    let badge_distance = match glyph {
        Glyph::Copying | Glyph::Warning | Glyph::Critical => {
            Some(((p.0 - DOT.0).hypot(p.1 - DOT.1) - DOT_RADIUS).max(0.0))
        }
        Glyph::Paused => Some(
            BARS.iter()
                .map(|&(l, r)| rect_distance(p, (l, BARS_Y.0, r, BARS_Y.1)))
                .fold(f32::MAX, f32::min),
        ),
        Glyph::Idle => None,
    };
    if let Some(d) = badge_distance {
        if d <= 0.0 {
            return Some(Ink::Badge);
        }
        if d <= GAP {
            return None;
        }
    }
    ship(p).then_some(Ink::Ship)
}

/// Renders `glyph` as RGBA (`size` × `size`) in `style`. With [`Style::Template`] every visible
/// pixel is black and only alpha varies (the pause bars are in the ink of the ship; a dot keeps
/// its colour in the other styles).
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub fn render(glyph: Glyph, size: u32, style: Style) -> Vec<u8> {
    const SUB: u32 = 4;
    let n = size as usize;
    let scale = 24.0 / size as f32;
    let ink = style.ink();
    let badge = match (style, glyph.dot()) {
        (Style::Template, _) | (_, None) => ink,
        (_, Some(dot)) => dot,
    };
    let mut rgba = vec![0u8; n * n * 4];
    for y in 0..size {
        for x in 0..size {
            let mut sum = [0u32; 3];
            let mut hits = 0u32;
            for sy in 0..SUB {
                for sx in 0..SUB {
                    let p = (
                        (x as f32 + (sx as f32 + 0.5) / SUB as f32) * scale,
                        (y as f32 + (sy as f32 + 0.5) / SUB as f32) * scale,
                    );
                    let color = match sample(glyph, p) {
                        Some(Ink::Ship) => ink,
                        Some(Ink::Badge) => badge,
                        None => continue,
                    };
                    hits += 1;
                    for (s, v) in sum.iter_mut().zip(color) {
                        *s += u32::from(v);
                    }
                }
            }
            if hits == 0 {
                continue;
            }
            let px = (y as usize * n + x as usize) * 4;
            for (i, s) in sum.iter().enumerate() {
                rgba[px + i] = (s / hits) as u8;
            }
            rgba[px + 3] = ((hits * 255 + SUB * SUB / 2) / (SUB * SUB)) as u8;
        }
    }
    rgba
}

/// [`render`] at [`ICON_SIZE`] in the style of this platform, and whether it is a template.
#[must_use]
pub fn native(glyph: Glyph, bar: MenuBar) -> (Vec<u8>, bool) {
    let style = Style::native(glyph, bar);
    (render(glyph, ICON_SIZE, style), style.is_template())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::cast_possible_truncation)]

    use super::*;

    const ALL: [Glyph; 5] = [
        Glyph::Idle,
        Glyph::Copying,
        Glyph::Warning,
        Glyph::Critical,
        Glyph::Paused,
    ];

    fn alpha(rgba: &[u8]) -> u64 {
        rgba.chunks(4).map(|px| u64::from(px[3])).sum()
    }

    /// The pixel at a point of the 24-unit grid.
    fn px(rgba: &[u8], size: u32, p: P) -> [u8; 4] {
        let scale = size as f32 / 24.0;
        let (x, y) = ((p.0 * scale) as usize, (p.1 * scale) as usize);
        let i = (y * size as usize + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn styles_per_platform() {
        for bar in [MenuBar::Light, MenuBar::Dark] {
            // macOS: the plain ship and the pause bars stay templates; a dot cannot be one.
            assert_eq!(Style::of(Glyph::Idle, bar, true), Style::Template);
            assert_eq!(Style::of(Glyph::Paused, bar, true), Style::Template);
            for glyph in [Glyph::Copying, Glyph::Warning, Glyph::Critical] {
                assert_eq!(Style::of(glyph, bar, true), Style::Bar(bar));
                assert!(!Style::of(glyph, bar, true).is_template());
            }
            // Windows and Linux: always in colour.
            for glyph in ALL {
                assert_eq!(Style::of(glyph, bar, false), Style::Accent);
            }
        }
        assert_eq!(
            follows_menu_bar(Glyph::Copying),
            cfg!(target_os = "macos"),
            "only macOS redraws on a theme change"
        );
        assert!(!follows_menu_bar(Glyph::Idle));
        assert!(!follows_menu_bar(Glyph::Paused));
    }

    #[test]
    fn the_dots_are_distinct() {
        assert_eq!(Glyph::Copying.dot(), Some(DOT_OK));
        assert_eq!(Glyph::Critical.dot(), Some(DOT_ERR));
        assert_eq!(Glyph::Warning.dot(), Some(DOT_WARN));
        assert_eq!(Glyph::Idle.dot(), None);
        assert_eq!(Glyph::Paused.dot(), None);
        let dots = [DOT_OK, DOT_ERR, DOT_WARN];
        for (i, a) in dots.iter().enumerate() {
            for b in &dots[i + 1..] {
                let distance: u32 = a
                    .iter()
                    .zip(b)
                    .map(|(x, y)| u32::from(x.abs_diff(*y)))
                    .sum();
                assert!(distance > 120, "{a:?} and {b:?} are too close");
            }
        }
    }

    #[test]
    fn template_images_are_one_colour_and_alpha() {
        for glyph in [Glyph::Idle, Glyph::Paused] {
            for size in [16, 22, 32, 44] {
                let rgba = render(glyph, size, Style::Template);
                assert_eq!(rgba.len(), (size * size * 4) as usize);
                assert!(
                    rgba.chunks(4).all(|px| px[..3] == [0, 0, 0]),
                    "{glyph:?} at {size}: only black"
                );
                assert!(alpha(&rgba) > 0, "{glyph:?} at {size} is not empty");
            }
        }
    }

    #[test]
    fn readable_at_16_px() {
        let idle = render(Glyph::Idle, 16, Style::Template);
        // Hull and the tall stack of containers are solid; the sky above the stern is clear.
        assert!(px(&idle, 16, (10.0, 16.0))[3] > 200, "hull");
        assert!(px(&idle, 16, (12.0, 6.0))[3] > 200, "containers");
        assert!(px(&idle, 16, (3.0, 3.0))[3] < 20, "sky");
        assert!(
            px(&idle, 16, (12.0, 22.0))[3] < 20,
            "nothing under the keel"
        );
        // Between a quarter and a half of the square is ink: a silhouette, not a blob.
        let coverage = alpha(&idle) as f32 / (16.0 * 16.0 * 255.0);
        assert!((0.25..0.5).contains(&coverage), "coverage {coverage}");
        // Every badge adds ink in the corner and keeps a clear ring around it.
        for glyph in [
            Glyph::Copying,
            Glyph::Warning,
            Glyph::Critical,
            Glyph::Paused,
        ] {
            for size in [16, 32, 44] {
                let rgba = render(glyph, size, Style::Bar(MenuBar::Dark));
                assert!(px(&rgba, size, (21.5, 3.0))[3] > 200, "{glyph:?} badge");
            }
        }
        // The transparent ring: no part of the ship comes closer to the dot than the gap.
        for i in 0..240 {
            for j in 0..240 {
                #[allow(clippy::cast_precision_loss)]
                let p = (i as f32 / 10.0, j as f32 / 10.0);
                if sample(Glyph::Copying, p) == Some(Ink::Ship) {
                    assert!((p.0 - DOT.0).hypot(p.1 - DOT.1) > DOT_RADIUS + GAP);
                }
            }
        }
    }

    #[test]
    fn a_still_image_per_state() {
        // No frames: rendering twice gives the same image, and every state looks different.
        let images: Vec<_> = ALL
            .iter()
            .map(|&g| render(g, 44, Style::Bar(MenuBar::Dark)))
            .collect();
        for (i, a) in images.iter().enumerate() {
            assert_eq!(a, &render(ALL[i], 44, Style::Bar(MenuBar::Dark)));
            for b in &images[i + 1..] {
                assert_ne!(a, b);
            }
        }
        // The ship itself is the same in every state (only the corner changes).
        let idle = &images[0];
        for image in &images[1..] {
            for row in 10..44usize {
                let range = row * 44 * 4..(row * 44 + 26) * 4;
                assert_eq!(image[range.clone()], idle[range], "row {row}");
            }
        }
    }

    #[test]
    fn colours_of_the_ship_and_the_dot() {
        for (style, ink) in [
            (Style::Accent, ACCENT),
            (Style::Bar(MenuBar::Light), LIGHT_BAR_INK),
            (Style::Bar(MenuBar::Dark), DARK_BAR_INK),
        ] {
            for size in [32, 44] {
                for glyph in ALL {
                    let rgba = render(glyph, size, style);
                    assert_eq!(px(&rgba, size, (10.0, 16.0))[..3], ink, "{glyph:?} ship");
                    let corner = px(&rgba, size, DOT);
                    match glyph.dot() {
                        Some(dot) => assert_eq!(corner[..3], dot, "{glyph:?} dot"),
                        None if glyph == Glyph::Paused => {
                            assert_eq!(px(&rgba, size, (17.2, 3.0))[..3], ink, "pause bars");
                        }
                        None => assert_eq!(corner[3], 0, "no dot when idle"),
                    }
                }
            }
        }
    }

    /// Writes the renders of every state (light and dark menu bars, macOS and Windows) to
    /// `docs/ui/screenshots/15x-tray-icon-*.png`: `cargo test -p arka-app -- --ignored
    /// export_tray_icon_renders`.
    #[test]
    #[ignore = "writes the PNG renders of the docs"]
    fn export_tray_icon_renders() {
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/ui/screenshots");
        std::fs::create_dir_all(&out).unwrap();
        // The animation is gone: so is the strip of its frames.
        for theme in ["light", "dark"] {
            let _ = std::fs::remove_file(out.join(format!("15x-tray-icon-wave-{theme}.png")));
        }
        let states = [
            ("idle", Glyph::Idle),
            ("copying", Glyph::Copying),
            ("warning", Glyph::Warning),
            ("critical", Glyph::Critical),
            ("paused", Glyph::Paused),
        ];
        for (theme, bar, colour, menu_bar) in [
            ("light", [0xec, 0xec, 0xec], LIGHT_BAR_INK, MenuBar::Light),
            ("dark", [0x26, 0x26, 0x28], DARK_BAR_INK, MenuBar::Dark),
        ] {
            for (name, glyph) in states {
                let image = sheet(glyph, bar, colour, menu_bar);
                write_png(
                    &out.join(format!("15x-tray-icon-{name}-{theme}.png")),
                    &image,
                );
            }
        }
    }

    struct Canvas {
        w: u32,
        h: u32,
        rgb: Vec<u8>,
    }

    impl Canvas {
        fn new(w: u32, h: u32, bg: [u8; 3]) -> Self {
            Self {
                w,
                h,
                rgb: bg.repeat((w * h) as usize),
            }
        }

        /// Composites an RGBA image at `(x, y)`, tinted (template) or with its colours,
        /// magnified `zoom` times (nearest neighbour).
        #[allow(clippy::too_many_arguments)]
        fn blit(
            &mut self,
            rgba: &[u8],
            size: u32,
            x: u32,
            y: u32,
            tint: Option<[u8; 3]>,
            zoom: u32,
        ) {
            for sy in 0..size * zoom {
                for sx in 0..size * zoom {
                    let src = (((sy / zoom) * size + sx / zoom) * 4) as usize;
                    let a = u32::from(rgba[src + 3]);
                    let color = tint.unwrap_or([rgba[src], rgba[src + 1], rgba[src + 2]]);
                    let dst = (((y + sy) * self.w + x + sx) * 3) as usize;
                    for i in 0..3 {
                        let bg = u32::from(self.rgb[dst + i]);
                        self.rgb[dst + i] =
                            ((u32::from(color[i]) * a + bg * (255 - a)) / 255) as u8;
                    }
                }
            }
        }
    }

    /// macOS 22 pt @2× as the menu bar shows it (a template tinted with the ink of the bar, or
    /// the image in its colours), Windows 16 px @2× in its colours, the 16 px macOS image
    /// magnified 3× to judge it pixel by pixel, and Windows at 16 px.
    fn sheet(glyph: Glyph, bar: [u8; 3], ink: [u8; 3], menu_bar: MenuBar) -> Canvas {
        let mut c = Canvas::new(212, 64, bar);
        let mac = Style::of(glyph, menu_bar, true);
        let tint = mac.is_template().then_some(ink);
        c.blit(&render(glyph, 44, mac), 44, 10, 10, tint, 1);
        c.blit(&render(glyph, 32, Style::Accent), 32, 70, 16, None, 1);
        c.blit(&render(glyph, 16, mac), 16, 116, 8, tint, 3);
        c.blit(&render(glyph, 16, Style::Accent), 16, 168, 24, None, 1);
        c
    }

    fn write_png(path: &std::path::Path, canvas: &Canvas) {
        let file = std::fs::File::create(path).unwrap();
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), canvas.w, canvas.h);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&canvas.rgb).unwrap();
        assert!(canvas.h > 0);
    }
}
