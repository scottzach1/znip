//! Places and sizes, in pixels.

use serde::Deserialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    /// All of it, from its corner.
    pub fn rect(self) -> Rect {
        let side = |length: u32| i32::try_from(length).unwrap_or(i32::MAX);
        Rect {
            x: 0,
            y: 0,
            width: side(self.width),
            height: side(self.height),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    /// The smallest rectangle with both points in it, whichever comes first.
    pub fn between(a: Point, b: Point) -> Self {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Self {
            x,
            y,
            width: a.x.max(b.x).saturating_sub(x).saturating_add(1),
            height: a.y.max(b.y).saturating_sub(y).saturating_add(1),
        }
    }

    pub fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub fn contains(self, point: Point) -> bool {
        let (right, bottom) = self.end();
        point.x >= self.x
            && point.y >= self.y
            && i64::from(point.x) < right
            && i64::from(point.y) < bottom
    }

    /// The part that is in both. Empty if there is none.
    pub fn intersection(self, other: Self) -> Self {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let (right, bottom) = self.end();
        let (other_right, other_bottom) = other.end();
        let length = |start: i32, end: i64| {
            let length = (end - i64::from(start)).max(0);
            i32::try_from(length).unwrap_or(i32::MAX)
        };
        Self {
            x,
            y,
            width: length(x, right.min(other_right)),
            height: length(y, bottom.min(other_bottom)),
        }
    }

    /// The first place after it, to the right and below. Can be more than an `i32`.
    fn end(self) -> (i64, i64) {
        let end = |start: i32, length: i32| i64::from(start) + i64::from(length);
        (end(self.x, self.width), end(self.y, self.height))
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

    #[test]
    fn between_does_not_care_about_the_order() {
        let (a, b) = (Point { x: 5, y: 9 }, Point { x: 2, y: 10 });
        assert_eq!(Rect::between(a, b), rect(2, 9, 4, 2));
        assert_eq!(Rect::between(b, a), rect(2, 9, 4, 2));
        assert_eq!(Rect::between(a, a), rect(5, 9, 1, 1));
    }

    #[test]
    fn contains_ends_before_the_far_edge() {
        let area = rect(2, 3, 4, 5);
        assert!(area.contains(Point { x: 2, y: 3 }));
        assert!(area.contains(Point { x: 5, y: 7 }));
        assert!(!area.contains(Point { x: 6, y: 7 }));
        assert!(!area.contains(Point { x: 5, y: 8 }));
    }

    #[test]
    fn intersection_can_be_empty() {
        let area = rect(0, 0, 10, 10);
        assert_eq!(area.intersection(rect(5, -5, 10, 10)), rect(5, 0, 5, 5));
        assert!(area.intersection(rect(10, 0, 5, 5)).is_empty());
        assert!(area.intersection(rect(50, 50, 5, 5)).is_empty());
    }

    #[test]
    fn extreme_numbers_do_not_overflow() {
        let (low, high) = (Point { x: i32::MIN, y: 0 }, Point { x: i32::MAX, y: 0 });
        assert_eq!(Rect::between(low, high).width, i32::MAX);
        let far = rect(i32::MAX, i32::MAX, i32::MAX, i32::MAX);
        assert!(far.intersection(rect(0, 0, 9, 9)).is_empty());
        assert!(far.contains(Point {
            x: i32::MAX,
            y: i32::MAX
        }));
        assert_eq!(far.intersection(far), far);
    }
}
