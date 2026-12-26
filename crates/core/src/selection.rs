//! Selecting a part of a monitor by dragging. Everything is in logical pixels of the
//! surface that covers it, except what [`to_pixels`] returns.

use crate::geometry::{Point, Rect, Size};

/// Anything smaller was a click and not a drag.
const MIN: i32 = 4;
/// The same where a click means a window, so that an unsteady hand does not miss it.
const MIN_ON_WINDOWS: i32 = 10;

#[derive(Clone, Debug)]
pub struct Selection {
    size: Size,
    /// How long one side has to be for a drag.
    least: i32,
    start: Option<Point>,
    rect: Option<Rect>,
}

impl Selection {
    pub fn new(size: Size) -> Self {
        Self {
            size,
            least: MIN,
            start: None,
            rect: None,
        }
    }

    /// Where a click means a window.
    pub fn on_windows(size: Size) -> Self {
        Self {
            least: MIN_ON_WINDOWS,
            ..Self::new(size)
        }
    }

    pub fn press(&mut self, at: Point) {
        self.start = Some(self.inside(at));
        self.rect = None;
    }

    /// The pointer may leave the monitor, and the selection then ends at the edge.
    pub fn drag(&mut self, to: Point) {
        self.rect = self
            .start
            .map(|start| Rect::between(start, self.inside(to)));
    }

    /// What was selected, or nothing if it was only a click. Then another drag can follow.
    pub fn release(&mut self) -> Option<Rect> {
        let rect = self.dragged();
        (self.start, self.rect) = (None, None);
        rect.filter(|rect| rect.width >= MIN && rect.height >= MIN)
    }

    fn inside(&self, Point { x, y }: Point) -> Point {
        let Rect { width, height, .. } = self.size.rect();
        Point {
            x: x.clamp(0, (width - 1).max(0)),
            y: y.clamp(0, (height - 1).max(0)),
        }
    }

    /// What is being dragged over, unless it is still a click.
    pub fn dragged(&self) -> Option<Rect> {
        self.rect
            .filter(|rect| rect.width >= self.least || rect.height >= self.least)
    }
}

/// What is around a part of a rectangle: above, below, left and right of it. All of the
/// rectangle if the part is empty.
pub fn around(whole: Rect, part: Rect) -> [Rect; 4] {
    let part = part.intersection(whole);
    if part.is_empty() {
        return [whole, Rect::default(), Rect::default(), Rect::default()];
    }
    let (above, left) = (
        part.y.saturating_sub(whole.y),
        part.x.saturating_sub(whole.x),
    );
    let row = Rect {
        x: whole.x,
        width: left,
        ..part
    };
    [
        Rect {
            height: above,
            ..whole
        },
        Rect {
            y: part.y.saturating_add(part.height),
            height: whole
                .height
                .saturating_sub(above)
                .saturating_sub(part.height),
            ..whole
        },
        row,
        Rect {
            x: part.x.saturating_add(part.width),
            width: whole.width.saturating_sub(left).saturating_sub(part.width),
            ..part
        },
    ]
}

/// The lines along the edges of a rectangle, which cover some of it.
pub fn edges(rect: Rect, thickness: i32) -> [Rect; 4] {
    if rect.is_empty() {
        return Default::default();
    }
    let (width, height) = (thickness.min(rect.width), thickness.min(rect.height));
    [
        Rect { height, ..rect },
        Rect {
            y: rect.y.saturating_add(rect.height - height),
            height,
            ..rect
        },
        Rect { width, ..rect },
        Rect {
            x: rect.x.saturating_add(rect.width - width),
            width,
            ..rect
        },
    ]
}

/// The lines just outside of a rectangle, which cover none of it. None if it is empty.
pub fn frame(rect: Rect) -> [Rect; 4] {
    if rect.is_empty() {
        return Default::default();
    }
    let flat = |y| Rect {
        x: rect.x - 1,
        y,
        width: rect.width + 2,
        height: 1,
    };
    let upright = |x| Rect {
        x,
        width: 1,
        ..rect
    };
    [
        flat(rect.y - 1),
        flat(rect.y + rect.height),
        upright(rect.x - 1),
        upright(rect.x + rect.width),
    ]
}

/// Finds what was selected on a surface in the picture that it shows, which has other
/// pixels if the monitor has a scale. Rounds as compositors do.
pub fn to_pixels(rect: Rect, surface: Size, picture: Size) -> Rect {
    let span = |start: i32, length: i32, surface: u32, picture: u32| {
        let (surface, picture) = (i64::from(surface.max(1)), i64::from(picture));
        let edge = |at: i64| ((at * picture * 2 + surface) / (surface * 2)).clamp(0, picture);
        let start = i64::from(start);
        let (from, to) = (edge(start), edge(start + i64::from(length)));
        let small = |number: i64| i32::try_from(number).unwrap_or(i32::MAX);
        (small(from), small(to - from))
    };
    let (x, width) = span(rect.x, rect.width, surface.width, picture.width);
    let (y, height) = span(rect.y, rect.height, surface.height, picture.height);
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Size = Size {
        width: 30,
        height: 20,
    };

    fn point(x: i32, y: i32) -> Point {
        Point { x, y }
    }

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_drag_in_any_direction_selects() {
        for (from, to) in [((5, 6), (14, 12)), ((14, 12), (5, 6)), ((5, 12), (14, 6))] {
            let mut selection = Selection::new(SIZE);
            selection.press(point(from.0, from.1));
            selection.drag(point(1, 1));
            selection.drag(point(to.0, to.1));
            assert_eq!(selection.release(), Some(rect(5, 6, 10, 7)));
            assert_eq!(selection.release(), None);
        }
    }

    #[test]
    fn it_ends_at_the_edges() {
        let mut selection = Selection::new(SIZE);
        selection.press(point(10, 10));
        selection.drag(point(i32::MAX, i32::MIN));
        assert_eq!(selection.release(), Some(rect(10, 0, 20, 11)));
    }

    #[test]
    fn a_click_selects_nothing() {
        let mut selection = Selection::new(SIZE);
        selection.drag(point(9, 9));
        assert_eq!(selection.release(), None);
        selection.press(point(5, 5));
        assert_eq!(selection.release(), None);
        selection.press(point(5, 5));
        assert_eq!(selection.dragged(), None);
        selection.drag(point(7, 7));
        assert_eq!(selection.dragged(), None);
        // Too thin to keep, but not a click either.
        selection.drag(point(7, 19));
        assert_eq!(selection.dragged(), Some(rect(5, 5, 3, 15)));
        assert_eq!(selection.release(), None);
        selection.press(point(5, 5));
        selection.drag(point(8, 8));
        assert_eq!(selection.release(), Some(rect(5, 5, 4, 4)));
    }

    #[test]
    fn a_click_on_a_window_may_be_unsteady() {
        let mut selection = Selection::on_windows(SIZE);
        selection.press(point(5, 5));
        selection.drag(point(13, 0));
        assert_eq!(selection.dragged(), None);
        assert_eq!(selection.release(), None);
        selection.press(point(5, 5));
        selection.drag(point(14, 8));
        assert_eq!(selection.dragged(), Some(rect(5, 5, 10, 4)));
        assert_eq!(selection.release(), Some(rect(5, 5, 10, 4)));
    }

    #[test]
    fn every_pixel_is_either_selected_or_dark() {
        let mut selection = Selection::new(SIZE);
        let check = |selection: &Selection, selected: Rect| {
            let shown = selection.rect.unwrap_or_default();
            for (x, y) in (0..30).flat_map(|x| (0..20).map(move |y| (x, y))) {
                let is_in = |rect: &&Rect| rect.contains(point(x, y));
                let dark = around(SIZE.rect(), shown).iter().filter(is_in).count();
                let line = frame(shown).iter().filter(is_in).count();
                let is_selected = selected.contains(point(x, y));
                assert_eq!(dark, usize::from(!is_selected), "{x} {y}");
                assert!(!is_selected || line == 0, "{x} {y}");
            }
        };
        check(&selection, Rect::default());
        for (from, to) in [((0, 0), (29, 19)), ((3, 4), (3, 4)), ((0, 5), (12, 19))] {
            selection.press(point(from.0, from.1));
            selection.drag(point(to.0, to.1));
            check(
                &selection,
                Rect::between(point(from.0, from.1), point(to.0, to.1)),
            );
        }
    }

    #[test]
    fn a_scale_keeps_neighbours_together() {
        let same = rect(3, 4, 5, 6);
        assert_eq!(to_pixels(same, SIZE, SIZE), same);
        // As at a scale of 1.25.
        let (surface, picture) = (
            Size {
                width: 512,
                height: 288,
            },
            Size {
                width: 640,
                height: 360,
            },
        );
        for middle in 1..511 {
            let left = to_pixels(rect(0, 0, middle, 288), surface, picture);
            let right = to_pixels(rect(middle, 0, 512 - middle, 288), surface, picture);
            assert_eq!(left.x + left.width, right.x);
            assert_eq!(right.x + right.width, 640);
            assert_eq!(left.height, 360);
        }
        assert_eq!(
            to_pixels(rect(4, 8, 40, 80), surface, picture),
            rect(5, 10, 50, 100)
        );
    }
}
