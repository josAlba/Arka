//! The quick panel (SDD §14.15): a second window (`tray-panel`), frameless, 360 px wide and up
//! to 520 px tall (logical pixels: CSS px, macOS points), anchored to the tray icon and hidden
//! when it loses the focus.
//!
//! [`place`] is the pure geometry, in the physical pixels of the monitor of the icon (the space
//! of the tray rect, the monitor and its work area): the bar the icon lives in is the strip
//! between the monitor and its work area (the macOS menu bar at the top, the Windows taskbar
//! at any edge), and the panel opens away from it, centred on the icon and clamped to the work
//! area. [`placement`] turns an [`Anchor`] into what the window is given: its size is always
//! logical (the content is laid out in CSS px), and its position is physical for Windows (whose
//! screen coordinates are physical) and logical for macOS and Linux (points and GTK
//! coordinates), both derived with the scale factor **of that monitor** — never the one of the
//! window, which may still be on another screen. `tauri-plugin-positioner` is not used: it is
//! not in the offline cache and this is all it would do.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Label of the window.
pub const PANEL_WINDOW: &str = "tray-panel";
/// Logical width and maximum height.
pub const PANEL_WIDTH: f64 = 360.0;
pub const PANEL_MAX_HEIGHT: f64 = 520.0;
pub const PANEL_MIN_HEIGHT: f64 = 160.0;
/// Logical gap between the icon and the panel, and margin to the edges of the work area.
pub const GAP: f64 = 6.0;
pub const MARGIN: f64 = 8.0;
/// A click on the icon right after the panel lost the focus (that same click) does not open
/// it again: it toggles.
pub const REOPEN_GUARD: Duration = Duration::from_millis(350);

/// A rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    #[must_use]
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    fn right(&self) -> f64 {
        self.x + self.w
    }

    fn bottom(&self) -> f64 {
        self.y + self.h
    }

    fn cx(&self) -> f64 {
        self.x + self.w / 2.0
    }

    fn cy(&self) -> f64 {
        self.y + self.h / 2.0
    }
}

/// Where the bar of the icon is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// The edge of the bar of `icon`: the strip of `monitor` outside `work` that holds it, or,
/// when the bar hides itself (no strip), the nearest edge.
#[must_use]
pub fn edge_of(icon: Rect, monitor: Rect, work: Rect) -> Edge {
    let (cx, cy) = (icon.cx(), icon.cy());
    if work.y > monitor.y && cy <= work.y {
        return Edge::Top;
    }
    if work.bottom() < monitor.bottom() && cy >= work.bottom() {
        return Edge::Bottom;
    }
    if work.x > monitor.x && cx <= work.x {
        return Edge::Left;
    }
    if work.right() < monitor.right() && cx >= work.right() {
        return Edge::Right;
    }
    let distances = [
        (cy - monitor.y, Edge::Top),
        (monitor.bottom() - cy, Edge::Bottom),
        (cx - monitor.x, Edge::Left),
        (monitor.right() - cx, Edge::Right),
    ];
    distances
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(Edge::Top, |(_, e)| e)
}

/// Top-left corner of a panel of `size` (physical) for `icon`, and the edge it opens from.
/// `scale` turns the logical gap and margin into physical pixels.
#[must_use]
pub fn place(
    icon: Rect,
    size: (f64, f64),
    monitor: Rect,
    work: Rect,
    scale: f64,
) -> (f64, f64, Edge) {
    let (w, h) = size;
    let gap = GAP * scale;
    let margin = MARGIN * scale;
    let edge = edge_of(icon, monitor, work);
    let (x, y) = match edge {
        Edge::Top => (icon.cx() - w / 2.0, icon.bottom().max(work.y) + gap),
        Edge::Bottom => (icon.cx() - w / 2.0, icon.y.min(work.bottom()) - gap - h),
        Edge::Left => (icon.right().max(work.x) + gap, icon.cy() - h / 2.0),
        Edge::Right => (icon.x.min(work.right()) - gap - w, icon.cy() - h / 2.0),
    };
    let clamp = |v: f64, lo: f64, hi: f64| if hi < lo { lo } else { v.clamp(lo, hi) };
    // Along the bar, a margin to the corners; away from it, only inside the work area (the
    // gap to the icon is kept).
    let (mx, my) = match edge {
        Edge::Top | Edge::Bottom => (margin, 0.0),
        Edge::Left | Edge::Right => (0.0, margin),
    };
    (
        clamp(x, work.x + mx, work.right() - mx - w),
        clamp(y, work.y + my, work.bottom() - my - h),
        edge,
    )
}

/// A usable scale factor (a broken monitor report counts as 1×).
#[must_use]
pub fn sane_scale(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

/// The logical size of the panel for a logical content height (CSS px, as the panel measures
/// it): 360 wide and 160–520 tall. A height that is not a number is the default one.
#[must_use]
pub fn logical_size(height: f64) -> (f64, f64) {
    let height = if height.is_finite() {
        height
    } else {
        DEFAULT_HEIGHT
    };
    (
        PANEL_WIDTH,
        height.clamp(PANEL_MIN_HEIGHT, PANEL_MAX_HEIGHT),
    )
}

/// Logical height of the panel before its content reports one.
pub const DEFAULT_HEIGHT: f64 = 420.0;

/// Where the window goes and how big it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Size in logical pixels: what the window is given on every platform.
    pub logical_size: (f64, f64),
    /// The same size in the physical pixels of the monitor (logical × its scale).
    pub physical_size: (f64, f64),
    /// Top-left corner in the physical pixels of the monitor (Windows).
    pub physical: (f64, f64),
    /// The same corner in logical units: physical ÷ the scale of the monitor (macOS, Linux).
    pub logical: (f64, f64),
    pub edge: Edge,
}

/// The placement of the panel for `anchor` (see the module docs).
#[must_use]
pub fn placement(anchor: &Anchor) -> Placement {
    let scale = sane_scale(anchor.scale);
    let logical_size = logical_size(anchor.height);
    let physical_size = (logical_size.0 * scale, logical_size.1 * scale);
    let (x, y, edge) = place(
        anchor.icon,
        physical_size,
        anchor.monitor,
        anchor.work,
        scale,
    );
    Placement {
        logical_size,
        physical_size,
        physical: (x, y),
        logical: (x / scale, y / scale),
        edge,
    }
}

/// Where the panel was last anchored (to keep the anchor when its content grows).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    pub icon: Rect,
    pub monitor: Rect,
    pub work: Rect,
    pub scale: f64,
    /// Logical height of the content.
    pub height: f64,
}

/// Shared state of the panel.
#[derive(Debug, Default)]
pub struct PanelState {
    anchor: Mutex<Option<Anchor>>,
    hidden_at: Mutex<Option<Instant>>,
}

impl PanelState {
    pub fn set_anchor(&self, anchor: Anchor) {
        *lock(&self.anchor) = Some(anchor);
    }

    #[must_use]
    pub fn anchor(&self) -> Option<Anchor> {
        *lock(&self.anchor)
    }

    /// The panel lost the focus and was hidden.
    pub fn hidden_now(&self) {
        *lock(&self.hidden_at) = Some(Instant::now());
    }

    /// Whether a click now is the one that just hid the panel.
    #[must_use]
    pub fn just_hidden(&self) -> bool {
        lock(&self.hidden_at).is_some_and(|at| at.elapsed() < REOPEN_GUARD)
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANEL: (f64, f64) = (720.0, 1040.0); // 360 × 520 at 2×

    /// macOS: a 1512 × 982 pt screen at 2×, the menu bar 24 pt at the top.
    fn mac() -> (Rect, Rect) {
        (
            Rect::new(0.0, 0.0, 3024.0, 1964.0),
            Rect::new(0.0, 48.0, 3024.0, 1916.0),
        )
    }

    #[test]
    fn under_the_menu_bar_centred_on_the_icon() {
        let (monitor, work) = mac();
        let icon = Rect::new(2000.0, 0.0, 44.0, 48.0);
        let (x, y, edge) = place(icon, PANEL, monitor, work, 2.0);
        assert_eq!(edge, Edge::Top);
        assert!((x - (2022.0 - 360.0)).abs() < f64::EPSILON);
        assert!((y - 60.0).abs() < f64::EPSILON, "48 + 6 pt gap");
    }

    #[test]
    fn clamped_at_the_right_end_of_the_menu_bar() {
        let (monitor, work) = mac();
        let icon = Rect::new(2960.0, 0.0, 44.0, 48.0);
        let (x, _, _) = place(icon, PANEL, monitor, work, 2.0);
        assert!((x - (3024.0 - 16.0 - 720.0)).abs() < f64::EPSILON);
    }

    #[test]
    fn above_a_bottom_taskbar() {
        // Windows at 100 %: 1920 × 1080, taskbar of 48 px at the bottom.
        let monitor = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let work = Rect::new(0.0, 0.0, 1920.0, 1032.0);
        let icon = Rect::new(1700.0, 1040.0, 24.0, 32.0);
        let (x, y, edge) = place(icon, (360.0, 520.0), monitor, work, 1.0);
        assert_eq!(edge, Edge::Bottom);
        assert!((y - (1032.0 - 6.0 - 520.0)).abs() < f64::EPSILON);
        assert!((x - (1712.0 - 180.0)).abs() < f64::EPSILON);
        // In the overflow corner: clamped to the right.
        let icon = Rect::new(1890.0, 1040.0, 24.0, 32.0);
        let (x, _, _) = place(icon, (360.0, 520.0), monitor, work, 1.0);
        assert!((x - (1920.0 - 8.0 - 360.0)).abs() < f64::EPSILON);
    }

    #[test]
    fn beside_a_vertical_taskbar() {
        let monitor = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        // Left taskbar of 62 px.
        let work = Rect::new(62.0, 0.0, 1858.0, 1080.0);
        let icon = Rect::new(19.0, 990.0, 24.0, 24.0);
        let (x, y, edge) = place(icon, (360.0, 520.0), monitor, work, 1.0);
        assert_eq!(edge, Edge::Left);
        assert!((x - 68.0).abs() < f64::EPSILON);
        assert!(
            (y - (1080.0 - 8.0 - 520.0)).abs() < f64::EPSILON,
            "clamped up"
        );
        // Right taskbar.
        let work = Rect::new(0.0, 0.0, 1858.0, 1080.0);
        let icon = Rect::new(1877.0, 400.0, 24.0, 24.0);
        let (x, y, edge) = place(icon, (360.0, 520.0), monitor, work, 1.0);
        assert_eq!(edge, Edge::Right);
        assert!((x - (1858.0 - 6.0 - 360.0)).abs() < f64::EPSILON);
        assert!((y - (412.0 - 260.0)).abs() < f64::EPSILON);
    }

    #[test]
    fn a_second_monitor_and_an_auto_hidden_bar() {
        // A monitor to the left of the main one (negative coordinates), taskbar at the top.
        let monitor = Rect::new(-2560.0, 0.0, 2560.0, 1440.0);
        let work = Rect::new(-2560.0, 40.0, 2560.0, 1400.0);
        let icon = Rect::new(-300.0, 8.0, 24.0, 24.0);
        let (x, y, edge) = place(icon, (360.0, 520.0), monitor, work, 1.0);
        assert_eq!(edge, Edge::Top);
        assert!((x - (-288.0 - 180.0)).abs() < f64::EPSILON);
        assert!((y - 46.0).abs() < f64::EPSILON);
        // An auto-hidden taskbar: no strip, the nearest edge (bottom).
        let monitor = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let icon = Rect::new(1700.0, 1050.0, 24.0, 24.0);
        let (_, y, edge) = place(icon, (360.0, 520.0), monitor, monitor, 1.0);
        assert_eq!(edge, Edge::Bottom);
        assert!((y - (1050.0 - 6.0 - 520.0)).abs() < f64::EPSILON);
    }

    #[test]
    fn a_panel_taller_than_the_work_area_sticks_to_its_top() {
        let monitor = Rect::new(0.0, 0.0, 800.0, 400.0);
        let work = Rect::new(0.0, 24.0, 800.0, 376.0);
        let icon = Rect::new(700.0, 0.0, 22.0, 24.0);
        let (_, y, _) = place(icon, (360.0, 520.0), monitor, work, 1.0);
        assert!((y - 24.0).abs() < f64::EPSILON);
    }

    #[test]
    fn sizes() {
        assert_eq!(logical_size(300.0), (360.0, 300.0));
        assert_eq!(logical_size(900.0), (360.0, 520.0), "520 at most");
        assert_eq!(logical_size(10.0), (360.0, 160.0));
        assert_eq!(logical_size(f64::NAN), (360.0, DEFAULT_HEIGHT));
        assert!((sane_scale(f64::NAN) - 1.0).abs() < f64::EPSILON);
        assert!((sane_scale(0.0) - 1.0).abs() < f64::EPSILON);
        assert!((sane_scale(1.5) - 1.5).abs() < f64::EPSILON);
    }

    /// A screen of `w` × `h` logical pixels at `scale`, its bar of `bar` logical pixels at the
    /// top (macOS) or at the bottom (Windows), in physical pixels.
    fn screen(w: f64, h: f64, bar: f64, top: bool, scale: f64) -> (Rect, Rect) {
        let monitor = Rect::new(0.0, 0.0, w * scale, h * scale);
        let work = if top {
            Rect::new(0.0, bar * scale, w * scale, (h - bar) * scale)
        } else {
            Rect::new(0.0, 0.0, w * scale, (h - bar) * scale)
        };
        (monitor, work)
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// The regression of 0.1.0: on a 2× screen the panel was half its size. Whatever the scale,
    /// the window gets 360 logical pixels (720 physical at 2×) and lands at the same logical
    /// place under the icon.
    #[test]
    fn the_same_logical_panel_at_1x_and_2x() {
        let mut seen = Vec::new();
        for scale in [1.0, 2.0] {
            let (monitor, work) = screen(1512.0, 982.0, 24.0, true, scale);
            // The icon at x = 1000 pt, 22 × 24 pt.
            let icon = Rect::new(1000.0 * scale, 0.0, 22.0 * scale, 24.0 * scale);
            let p = placement(&Anchor {
                icon,
                monitor,
                work,
                scale,
                height: 300.0,
            });
            assert_eq!(p.edge, Edge::Top);
            assert_eq!(p.logical_size, (360.0, 300.0), "at {scale}×");
            assert_eq!(
                p.physical_size,
                (360.0 * scale, 300.0 * scale),
                "at {scale}×"
            );
            assert!(
                close(p.logical.0, 1011.0 - 180.0),
                "centred: {:?}",
                p.logical
            );
            assert!(
                close(p.logical.1, 24.0 + GAP),
                "under the bar: {:?}",
                p.logical
            );
            assert!(close(p.physical.0, p.logical.0 * scale));
            seen.push(p.logical);
        }
        assert_eq!(seen[0], seen[1]);
    }

    /// An icon at the right end of the bar: the panel keeps its full width and stops at the
    /// margin, at every scale (macOS 1× and 2×, Windows 125 % and 150 %).
    #[test]
    fn near_the_right_edge_of_the_screen() {
        for (scale, top) in [(1.0, true), (2.0, true), (1.25, false), (1.5, false)] {
            let (w, h, bar) = if top {
                (1512.0, 982.0, 24.0)
            } else {
                (1536.0, 864.0, 48.0)
            };
            let (monitor, work) = screen(w, h, bar, top, scale);
            let (iy, ih) = if top { (0.0, 24.0) } else { (h - 40.0, 32.0) };
            let icon = Rect::new((w - 30.0) * scale, iy * scale, 24.0 * scale, ih * scale);
            let p = placement(&Anchor {
                icon,
                monitor,
                work,
                scale,
                height: 520.0,
            });
            assert_eq!(p.edge, if top { Edge::Top } else { Edge::Bottom });
            assert_eq!(p.logical_size, (360.0, 520.0));
            let right = p.logical.0 + p.logical_size.0;
            assert!(close(right, w - MARGIN), "{scale}×: right edge at {right}");
            // Physical: the same, and inside the work area.
            let right = p.physical.0 + p.physical_size.0;
            assert!(close(right, work.right() - MARGIN * scale), "{scale}×");
            assert!(p.physical.1 >= work.y - 1e-9);
            assert!(
                p.physical.1 + p.physical_size.1 <= work.bottom() + 1e-9,
                "{scale}×"
            );
            if !top {
                // Above the taskbar, the gap kept.
                assert!(
                    close(p.logical.1 + 520.0, h - bar - GAP),
                    "{scale}×: {:?}",
                    p.logical
                );
            }
        }
    }

    /// The logical position is the physical one over the scale of the monitor of the icon, also
    /// for a monitor that is not at the origin (a second screen at 1× next to a 2× one).
    #[test]
    fn logical_position_on_a_second_monitor() {
        // macOS: a 1× display of 2560 × 1440 pt to the right of a 1512 pt wide 2× one. Its
        // physical rect is its points × 1.
        let monitor = Rect::new(1512.0, 0.0, 2560.0, 1440.0);
        let work = Rect::new(1512.0, 25.0, 2560.0, 1415.0);
        let icon = Rect::new(3800.0, 0.0, 22.0, 25.0);
        let p = placement(&Anchor {
            icon,
            monitor,
            work,
            scale: 1.0,
            height: 400.0,
        });
        assert_eq!(p.logical, p.physical);
        assert!(close(p.logical.0, 3811.0 - 180.0));
        // The same layout at 2× (a Retina external display) gives the same points.
        let s = 2.0;
        let q = placement(&Anchor {
            icon: Rect::new(3800.0 * s, 0.0, 22.0 * s, 25.0 * s),
            monitor: Rect::new(1512.0 * s, 0.0, 2560.0 * s, 1440.0 * s),
            work: Rect::new(1512.0 * s, 25.0 * s, 2560.0 * s, 1415.0 * s),
            scale: s,
            height: 400.0,
        });
        assert!(close(q.logical.0, p.logical.0) && close(q.logical.1, p.logical.1));
        // A broken scale never produces a degenerate panel.
        let r = placement(&Anchor {
            icon,
            monitor,
            work,
            scale: f64::NAN,
            height: f64::INFINITY,
        });
        assert_eq!(r.logical_size, (360.0, DEFAULT_HEIGHT));
        assert_eq!(r.physical_size, (360.0, DEFAULT_HEIGHT));
    }

    #[test]
    fn the_click_that_hides_does_not_reopen() {
        let state = PanelState::default();
        assert!(!state.just_hidden());
        state.hidden_now();
        assert!(state.just_hidden());
    }
}
