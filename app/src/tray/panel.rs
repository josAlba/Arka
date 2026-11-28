//! The quick panel (SDD §14.15): a second window (`tray-panel`), frameless, 360 px wide and up
//! to 520 px tall, anchored to the tray icon and hidden when it loses the focus.
//!
//! [`place`] is the pure geometry (physical pixels): the bar the icon lives in is the strip
//! between the monitor and its work area (the macOS menu bar at the top, the Windows taskbar
//! at any edge), and the panel opens away from it, centred on the icon and clamped to the work
//! area. `tauri-plugin-positioner` is not used: it is not in the offline cache and this is all
//! it would do.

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

/// The physical size of the panel for a logical content height.
#[must_use]
pub fn physical_size(height: f64, scale: f64) -> (f64, f64) {
    (
        PANEL_WIDTH * scale,
        height.clamp(PANEL_MIN_HEIGHT, PANEL_MAX_HEIGHT) * scale,
    )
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
        assert_eq!(physical_size(300.0, 2.0), (720.0, 600.0));
        assert_eq!(physical_size(900.0, 1.0), (360.0, 520.0), "520 at most");
        assert_eq!(physical_size(10.0, 1.0), (360.0, 160.0));
    }

    #[test]
    fn the_click_that_hides_does_not_reopen() {
        let state = PanelState::default();
        assert!(!state.just_hidden());
        state.hidden_now();
        assert!(state.just_hidden());
    }
}
