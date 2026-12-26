//! Selecting a part of a monitor by dragging. Everything is in logical pixels of the
//! surface that covers it, except what [`to_pixels`] returns.

use crate::geometry::{Point, Rect, Size};

/// Anything smaller was a click and not a drag.
const MIN: i32 = 4;

#[derive(Clone, Debug)]
pub struct Selection {
    size: Size,
    start: Option<Point>,
    rect: Option<Rect>,
}

impl Selection {
    pub fn new(size: Size) -> Self {
        Self {
            size,
            start: None,
            rect: None,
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
        self.start = None;
        let rect = self.rect.take();
        rect.filter(|rect| rect.width >= MIN && rect.height >= MIN)
    }

    fn inside(&self, Point { x, y }: Point) -> Point {
        let last = |length| side(length).saturating_sub(1).max(0);
        Point {
            x: x.clamp(0, last(self.size.width)),
            y: y.clamp(0, last(self.size.height)),
        }
    }

    /// What is around the selection: above, below, left and right of it.
    pub fn around(&self) -> [Rect; 4] {
        let (width, height) = (side(self.size.width), side(self.size.height));
        let place = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let Some(rect) = self.rect else {
            let none = Rect::default();
            return [place(0, 0, width, height), none, none, none];
        };
        // Within the surface, so this cannot overflow.
        let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
        [
            place(0, 0, width, rect.y),
            place(0, bottom, width, height - bottom),
            place(0, rect.y, rect.x, rect.height),
            place(right, rect.y, width - right, rect.height),
        ]
    }

    /// The lines around the selection, which cover none of it.
    pub fn lines(&self) -> [Rect; 4] {
        let Some(rect) = self.rect else {
            return [Rect::default(); 4];
        };
        let whole = Rect {
            x: 0,
            y: 0,
            width: side(self.size.width),
            height: side(self.size.height),
        };
        frame(rect).map(|line| line.intersection(whole))
    }
}

/// The lines just outside of a rectangle.
fn frame(rect: Rect) -> [Rect; 4] {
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

fn side(length: u32) -> i32 {
    i32::try_from(length).unwrap_or(i32::MAX)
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
        selection.drag(point(7, 19));
        assert_eq!(selection.release(), None);
        selection.press(point(5, 5));
        selection.drag(point(8, 8));
        assert_eq!(selection.release(), Some(rect(5, 5, 4, 4)));
    }

    #[test]
    fn every_pixel_is_either_selected_or_dark() {
        let mut selection = Selection::new(SIZE);
        let check = |selection: &Selection, selected: Rect| {
            for (x, y) in (0..30).flat_map(|x| (0..20).map(move |y| (x, y))) {
                let is_in = |rect: &&Rect| rect.contains(point(x, y));
                let dark = selection.around().iter().filter(is_in).count();
                let line = selection.lines().iter().filter(is_in).count();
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
