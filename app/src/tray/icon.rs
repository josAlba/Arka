//! The tray icon (SDD §14.15): the ship of the logo, simplified to read at 16–22 pt — a hull
//! with a raised bow and three stacks of containers — drawn here in Rust, one image per
//! state.
//!
//! | Glyph | Drawing |
//! |---|---|
//! | [`Glyph::Idle`] | the ship |
//! | [`Glyph::Copying`] | the ship and a wave travelling under the hull ([`FRAMES`] frames) |
//! | [`Glyph::Warning`] | a dot in the top-right corner |
//! | [`Glyph::Critical`] | a `!` in a disc in the corner |
//! | [`Glyph::Paused`] | two pause bars in the corner |
//!
//! On macOS the image is a *template* (black + alpha: the menu bar tints it for light and
//! dark bars) and the `!` is cut out of its disc. On Windows the ship is in the accent colour,
//! the dot amber and the disc red with a white `!`. Every badge is separated from the ship by
//! a transparent ring, so it reads at 16 px.
//!
//! Shapes are defined on a 24 × 24 grid and rendered with 4 × 4 supersampling.

use std::f32::consts::TAU;

/// Frames of the "copying" wave and time between them.
pub const FRAMES: usize = 14;
pub const FRAME_TIME: std::time::Duration = std::time::Duration::from_millis(90);

/// Side of the icon in pixels: 22 pt at 2× in the macOS menu bar; 16 px at 200 % in the
/// Windows notification area.
pub const ICON_SIZE: u32 = if cfg!(target_os = "macos") { 44 } else { 32 };

/// The menu bar tints template images (macOS); elsewhere the icon carries its colours.
pub const TEMPLATE_ICON: bool = cfg!(target_os = "macos");

/// What the icon shows (one state at a time, see `state::IconState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Glyph {
    Idle,
    /// Frame `0..FRAMES` of the wave.
    Copying(usize),
    Warning,
    Critical,
    Paused,
}

/// Colours of the icon. `None` in `mark` cuts the `!` out (template images).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub ship: [u8; 3],
    pub warning: [u8; 3],
    pub critical: [u8; 3],
    pub paused: [u8; 3],
    pub mark: Option<[u8; 3]>,
}

impl Palette {
    /// macOS: one colour (black) and alpha.
    pub const TEMPLATE: Self = Self {
        ship: [0, 0, 0],
        warning: [0, 0, 0],
        critical: [0, 0, 0],
        paused: [0, 0, 0],
        mark: None,
    };

    /// Windows: the accent of the design tokens (readable on light and dark taskbars), amber
    /// and red as in `--line-warn` / `--line-err`.
    pub const COLOR: Self = Self {
        ship: [0x16, 0xa8, 0x76],
        warning: [0xf0, 0xa0, 0x1c],
        critical: [0xe0, 0x36, 0x48],
        paused: [0x16, 0xa8, 0x76],
        mark: Some([0xff, 0xff, 0xff]),
    };

    /// The palette of this platform.
    #[must_use]
    pub const fn native() -> Self {
        if TEMPLATE_ICON {
            Self::TEMPLATE
        } else {
            Self::COLOR
        }
    }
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

/// Corner of the badges.
const BADGE: P = (20.2, 3.8);
const DOT_RADIUS: f32 = 2.6;
const DISC_RADIUS: f32 = 3.5;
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

/// The wave under the hull, `phase` in 0..1 (one wavelength per loop, so it loops seamlessly).
fn wave(p: P, phase: f32) -> bool {
    const LEFT: f32 = 1.2;
    const RIGHT: f32 = 22.8;
    if p.0 < LEFT || p.0 > RIGHT {
        return false;
    }
    let k = TAU / 6.0;
    let arg = k.mul_add(p.0, TAU * phase);
    let y = 0.9f32.mul_add(arg.sin(), 21.3);
    let slope = 0.9 * k * arg.cos();
    let distance = (p.1 - y).abs() / slope.mul_add(slope, 1.0).sqrt();
    // Thinner towards the ends.
    let edge = ((p.0 - LEFT).min(RIGHT - p.0) / 3.0).min(1.0);
    distance <= 0.85 * edge.sqrt()
}

/// What covers a point of the icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ink {
    Ship,
    Badge,
    Mark,
}

fn exclamation(p: P) -> bool {
    let (cx, cy) = BADGE;
    inside_rounded(p, (cx - 0.65, cy - 2.4, cx + 0.65, cy + 0.5), 0.6)
        || (p.0 - cx).hypot(p.1 - (cy + 1.65)) <= 0.72
}

fn sample(glyph: Glyph, p: P) -> Option<Ink> {
    let badge_distance = match glyph {
        Glyph::Warning => Some(((p.0 - BADGE.0).hypot(p.1 - BADGE.1) - DOT_RADIUS).max(0.0)),
        Glyph::Critical => Some(((p.0 - BADGE.0).hypot(p.1 - BADGE.1) - DISC_RADIUS).max(0.0)),
        Glyph::Paused => Some(
            BARS.iter()
                .map(|&(l, r)| rect_distance(p, (l, BARS_Y.0, r, BARS_Y.1)))
                .fold(f32::MAX, f32::min),
        ),
        Glyph::Idle | Glyph::Copying(_) => None,
    };
    if let Some(d) = badge_distance {
        if d <= 0.0 {
            return if glyph == Glyph::Critical && exclamation(p) {
                Some(Ink::Mark)
            } else {
                Some(Ink::Badge)
            };
        }
        if d <= GAP {
            return None;
        }
    }
    if ship(p) {
        return Some(Ink::Ship);
    }
    if let Glyph::Copying(frame) = glyph {
        #[allow(clippy::cast_precision_loss)]
        let phase = (frame % FRAMES) as f32 / FRAMES as f32;
        if wave(p, phase) {
            return Some(Ink::Ship);
        }
    }
    None
}

/// Renders `glyph` as RGBA (`size` × `size`). With [`Palette::TEMPLATE`] every visible pixel
/// is black and only alpha varies.
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub fn render(glyph: Glyph, size: u32, palette: Palette) -> Vec<u8> {
    const SUB: u32 = 4;
    let n = size as usize;
    let scale = 24.0 / size as f32;
    let badge = match glyph {
        Glyph::Warning => palette.warning,
        Glyph::Critical => palette.critical,
        _ => palette.paused,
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
                        Some(Ink::Ship) => Some(palette.ship),
                        Some(Ink::Badge) => Some(badge),
                        Some(Ink::Mark) => palette.mark,
                        None => None,
                    };
                    if let Some(c) = color {
                        hits += 1;
                        for (s, v) in sum.iter_mut().zip(c) {
                            *s += u32::from(v);
                        }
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

/// [`render`] at [`ICON_SIZE`] with the palette of this platform.
#[must_use]
pub fn native(glyph: Glyph) -> Vec<u8> {
    render(glyph, ICON_SIZE, Palette::native())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::cast_possible_truncation)]

    use super::*;

    fn alpha(rgba: &[u8]) -> u64 {
        rgba.chunks(4).map(|px| u64::from(px[3])).sum()
    }

    /// Alpha at a point of the 24-unit grid.
    fn at(rgba: &[u8], size: u32, p: P) -> u8 {
        let scale = size as f32 / 24.0;
        let (x, y) = ((p.0 * scale) as usize, (p.1 * scale) as usize);
        rgba[(y * size as usize + x) * 4 + 3]
    }

    fn every_glyph() -> Vec<Glyph> {
        let mut out = vec![Glyph::Idle, Glyph::Warning, Glyph::Critical, Glyph::Paused];
        out.extend((0..FRAMES).map(Glyph::Copying));
        out
    }

    #[test]
    fn template_images_are_one_colour_and_alpha() {
        for glyph in every_glyph() {
            for size in [16, 22, 32, 44] {
                let rgba = render(glyph, size, Palette::TEMPLATE);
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
        let idle = render(Glyph::Idle, 16, Palette::TEMPLATE);
        // Hull and the tall stack of containers are solid; the sky above the stern and the
        // water under the keel are clear.
        assert!(at(&idle, 16, (10.0, 16.0)) > 200, "hull");
        assert!(at(&idle, 16, (12.0, 6.0)) > 200, "containers");
        assert!(at(&idle, 16, (3.0, 3.0)) < 20, "sky");
        assert!(at(&idle, 16, (12.0, 22.0)) < 20, "no water when idle");
        // Between a quarter and a half of the square is ink: a silhouette, not a blob.
        let coverage = alpha(&idle) as f32 / (16.0 * 16.0 * 255.0);
        assert!((0.25..0.5).contains(&coverage), "coverage {coverage}");
        // Every badge adds ink in the corner and keeps a clear gap from the ship.
        for glyph in [Glyph::Warning, Glyph::Critical, Glyph::Paused] {
            let rgba = render(glyph, 44, Palette::TEMPLATE);
            assert!(
                at(&rgba, 44, (BADGE.0, BADGE.1 + 1.0)) > 0,
                "{glyph:?} badge"
            );
            assert!(alpha(&rgba) != alpha(&render(Glyph::Idle, 44, Palette::TEMPLATE)));
        }
        let critical = render(Glyph::Critical, 44, Palette::TEMPLATE);
        assert!(
            at(&critical, 44, (BADGE.0, BADGE.1 - 1.0)) < 40,
            "the `!` is cut out of the disc"
        );
        assert!(
            at(&critical, 44, (BADGE.0 + 2.2, BADGE.1)) > 200,
            "the disc"
        );
    }

    #[test]
    fn the_wave_travels_and_loops() {
        let frames: Vec<_> = (0..FRAMES)
            .map(|f| render(Glyph::Copying(f), 44, Palette::TEMPLATE))
            .collect();
        for pair in frames.windows(2) {
            assert_ne!(pair[0], pair[1], "consecutive frames differ");
        }
        assert_eq!(
            render(Glyph::Copying(FRAMES), 44, Palette::TEMPLATE),
            frames[0],
            "the loop is seamless"
        );
        // The ship itself does not move: only the water changes.
        let idle = render(Glyph::Idle, 44, Palette::TEMPLATE);
        for frame in &frames {
            for row in 0..30usize {
                let range = row * 44 * 4..(row + 1) * 44 * 4;
                assert_eq!(frame[range.clone()], idle[range], "row {row}");
            }
        }
    }

    #[test]
    fn windows_colours() {
        let px = |rgba: &[u8], p: P| {
            let (x, y) = ((p.0 * 32.0 / 24.0) as usize, (p.1 * 32.0 / 24.0) as usize);
            let i = (y * 32 + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        let warning = render(Glyph::Warning, 32, Palette::COLOR);
        assert_eq!(px(&warning, (10.0, 16.0))[..3], Palette::COLOR.ship);
        assert_eq!(px(&warning, BADGE)[..3], Palette::COLOR.warning);
        let critical = render(Glyph::Critical, 32, Palette::COLOR);
        assert_eq!(
            px(&critical, (BADGE.0 + 2.4, BADGE.1))[..3],
            Palette::COLOR.critical
        );
        assert_eq!(
            px(&critical, (BADGE.0, BADGE.1 - 1.2))[..3],
            [0xff, 0xff, 0xff]
        );
        let paused = render(Glyph::Paused, 32, Palette::COLOR);
        assert_eq!(px(&paused, (17.8, 4.0))[..3], Palette::COLOR.paused);
    }

    /// Writes the renders of every state (light and dark, macOS and Windows) to
    /// `docs/ui/screenshots/15x-tray-icon-*.png`: `cargo test -p arka-app -- --ignored
    /// export_tray_icon_renders`.
    #[test]
    #[ignore = "writes the PNG renders of the docs"]
    fn export_tray_icon_renders() {
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/ui/screenshots");
        std::fs::create_dir_all(&out).unwrap();
        let states = [
            ("idle", Glyph::Idle),
            ("copying", Glyph::Copying(3)),
            ("warning", Glyph::Warning),
            ("critical", Glyph::Critical),
            ("paused", Glyph::Paused),
        ];
        for (theme, bar, tint) in [
            ("light", [0xec, 0xec, 0xec], [0x1d, 0x1d, 0x1f]),
            ("dark", [0x26, 0x26, 0x28], [0xf2, 0xf2, 0xf2]),
        ] {
            for (name, glyph) in states {
                let image = sheet(glyph, bar, tint);
                write_png(
                    &out.join(format!("15x-tray-icon-{name}-{theme}.png")),
                    &image,
                );
            }
            // Every frame of the wave in one strip.
            let mut strip = Canvas::new(16 + FRAMES as u32 * 52, 64, bar);
            for f in 0..FRAMES {
                strip.blit(
                    &render(Glyph::Copying(f), 44, Palette::TEMPLATE),
                    44,
                    16 + f as u32 * 52,
                    10,
                    Some(tint),
                    1,
                );
            }
            write_png(&out.join(format!("15x-tray-icon-wave-{theme}.png")), &strip);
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

    /// macOS 22 pt @2× (template, tinted like the menu bar does), Windows 16 px @2× in its
    /// colours, and the 16 px template magnified 3× to judge it pixel by pixel.
    fn sheet(glyph: Glyph, bar: [u8; 3], tint: [u8; 3]) -> Canvas {
        let mut c = Canvas::new(212, 64, bar);
        c.blit(
            &render(glyph, 44, Palette::TEMPLATE),
            44,
            10,
            10,
            Some(tint),
            1,
        );
        c.blit(&render(glyph, 32, Palette::COLOR), 32, 70, 16, None, 1);
        c.blit(
            &render(glyph, 16, Palette::TEMPLATE),
            16,
            116,
            8,
            Some(tint),
            3,
        );
        c.blit(&render(glyph, 16, Palette::COLOR), 16, 168, 24, None, 1);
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
