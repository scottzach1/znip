//! The windows on screen, and which of them somebody means.

use crate::geometry::{Point, Rect};
use crate::selection::around;

/// How far the edges of a drag may be from those of a window that it means.
const SNAP: i64 = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    /// The same as in `ext-foreign-toplevel-list-v1`.
    pub identifier: String,
    pub app_id: String,
}

/// A window on screen. Several can be at the same place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub window: Window,
    /// Without the border, which goes around it.
    pub content: Rect,
    border: i32,
}

/// The highest window at a place on the screen.
pub fn window_at(windows: &[Placed], at: Point) -> Option<usize> {
    windows
        .iter()
        .rposition(|placed| placed.outer().contains(at))
}

/// The window that somebody means who drags over `selected`: the highest one with all
/// four edges near those. Only what is on `monitor` counts, where the drag has to end.
/// One that is hidden below another cannot be meant.
pub fn snap(windows: &[Placed], selected: Rect, monitor: Rect) -> Option<usize> {
    let is_meant = |index: usize, placed: &Placed| {
        let seen = placed.content.intersection(monitor);
        let mut higher = windows.iter().skip(index + 1);
        let near = |a: i32, a_length: i32, b: i32, b_length: i32| {
            // Less for small windows, of which any part would be near.
            let reach = SNAP.min(i64::from(b_length) / 8);
            let (start, end) = (i64::from(a), i64::from(a) + i64::from(a_length));
            let (b, b_end) = (i64::from(b), i64::from(b) + i64::from(b_length));
            (start - b).abs() <= reach && (end - b_end).abs() <= reach
        };
        !seen.is_empty()
            && near(selected.x, selected.width, seen.x, seen.width)
            && near(selected.y, selected.height, seen.y, seen.height)
            && !higher.any(|higher| higher.outer().intersection(seen) == seen)
    };
    let mut indexed = windows.iter().enumerate();
    let meant = indexed.rfind(|&(index, placed)| is_meant(index, placed));
    meant.map(|(index, _)| index)
}

/// The parts of a window that no higher one covers. Without all of what is between them,
/// if there are several.
pub fn uncovered(windows: &[Placed], index: usize) -> [Rect; 4] {
    let Some((window, higher)) = windows.get(index..).and_then(|rest| rest.split_first()) else {
        return Default::default();
    };
    let covers = higher
        .iter()
        .map(|placed| placed.outer().intersection(window.content));
    let covers = covers.filter(|rect| !rect.is_empty());
    let end = i32::saturating_add;
    let covered = covers.reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Rect {
            x,
            y,
            width: end(a.x, a.width).max(end(b.x, b.width)).saturating_sub(x),
            height: end(a.y, a.height).max(end(b.y, b.height)).saturating_sub(y),
        }
    });
    around(window.content, covered.unwrap_or_default())
}

impl Placed {
    pub fn new(window: Window, content: Rect, border: i32) -> Self {
        Self {
            window,
            content,
            // Nobody has more, and an odd one could not be added up.
            border: border.clamp(0, 1000),
        }
    }

    /// With its border.
    fn outer(&self) -> Rect {
        let (rect, border) = (self.content, self.border);
        Rect {
            x: rect.x.saturating_sub(border),
            y: rect.y.saturating_sub(border),
            width: rect.width.saturating_add(2 * border),
            height: rect.height.saturating_add(2 * border),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn placed(app_id: &str, content: Rect, border: i32) -> Placed {
        let window = Window {
            identifier: app_id.into(),
            app_id: app_id.into(),
        };
        Placed::new(window, content, border)
    }

    #[test]
    fn a_drag_around_a_window_snaps_to_it() {
        let placed = |content| placed("a", content, 1);
        let windows = [
            placed(rect(7, 7, 600, 400)),
            placed(rect(614, 7, 600, 400)),
            placed(rect(100, 100, 40, 40)),
            // Half of it is on another monitor.
            placed(rect(1000, 500, 600, 400)),
        ];
        let monitor = rect(0, 0, 1300, 900);
        let at = |x, y, width, height| snap(&windows, rect(x, y, width, height), monitor);
        assert_eq!(at(7, 7, 600, 400), Some(0));
        assert_eq!(at(0, 0, 625, 425), Some(0));
        assert_eq!(at(25, 25, 565, 365), Some(0));
        assert_eq!(at(620, 0, 600, 410), Some(1));
        // One edge is too far.
        assert_eq!(at(7, 7, 570, 400), None);
        assert_eq!(at(30, 7, 577, 400), None);
        assert_eq!(at(7, 7, 1207, 400), None);
        // Small ones need more care.
        assert_eq!(at(97, 97, 45, 45), Some(2));
        assert_eq!(at(90, 90, 60, 60), None);
        assert_eq!(at(995, 495, 305, 405), Some(3));
        let far = rect(i32::MIN, i32::MAX, i32::MAX, i32::MAX);
        assert_eq!(snap(&[placed(far)], far, monitor), None);
        assert_eq!(snap(&[placed(far)], far, far), Some(0));
        // Below another, even if only the border of that covers the last of it.
        let on = |top| {
            snap(
                &[placed(rect(7, 7, 600, 400)), top],
                rect(7, 7, 600, 400),
                monitor,
            )
        };
        assert_eq!(on(placed(monitor)), None);
        assert_eq!(on(placed(rect(8, 8, 598, 398))), Some(1));
        assert_eq!(on(placed(rect(8, 7, 900, 800))), None);
        assert_eq!(on(placed(rect(9, 7, 900, 800))), Some(0));
    }

    #[test]
    fn the_highest_window_is_found() {
        let windows = [
            placed("foot", rect(2, 2, 96, 96), 2),
            placed("mpv", rect(52, 52, 20, 20), 2),
        ];
        let at = |x, y| {
            let found = window_at(&windows, Point { x, y })?;
            Some(windows[found].window.app_id.as_str())
        };
        assert_eq!(at(0, 0), Some("foot"));
        assert_eq!(at(49, 60), Some("foot"));
        assert_eq!(at(50, 50), Some("mpv"));
        assert_eq!(at(73, 73), Some("mpv"));
        assert_eq!(at(74, 73), Some("foot"));
        assert_eq!(at(100, 50), None);
        assert_eq!(at(-1, 50), None);
        // Around the outer edge of the higher one, which nothing covers.
        assert_eq!(
            uncovered(&windows, 0),
            [
                rect(2, 2, 96, 48),
                rect(2, 74, 96, 24),
                rect(2, 50, 48, 24),
                rect(74, 50, 24, 24)
            ]
        );
        assert_eq!(uncovered(&windows, 1)[0], windows[1].content);
        assert_eq!(uncovered(&windows, 2), [Rect::default(); 4]);
        // Several count as one, and odd places do no harm.
        let mut three = windows.to_vec();
        three.push(windows[1].clone());
        three[2].content.x = 10;
        assert_eq!(uncovered(&three, 0)[2], rect(2, 50, 6, 24));
        three[0].content = rect(i32::MAX - 5, i32::MIN, i32::MAX, i32::MAX);
        three[1].content = rect(i32::MAX - 2, i32::MIN, i32::MAX, i32::MAX);
        uncovered(&three, 0);
    }
}
