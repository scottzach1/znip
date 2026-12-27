//! Recording a part of a monitor: which frame goes where, and what is around it.

use crate::geometry::{Point, Rect, Size};

/// The control with the time, in logical pixels.
pub const CONTROL: Size = Size {
    width: 96,
    height: 32,
};
/// Between the area and its frame, as a scaled monitor may round either into the other.
const GAP: i32 = 1;
/// How thick the frame is.
const LINE: i32 = 2;
/// Between the area and the control.
const SPACE: i32 = 10;

/// The video format halves the colours in both directions, so it needs even sides. At
/// most one row and one column are left out. Nothing if that leaves none.
pub fn even(area: Rect) -> Option<Rect> {
    let area = Rect {
        width: area.width & !1,
        height: area.height & !1,
        ..area
    };
    (!area.is_empty()).then_some(area)
}

/// How many frames have begun after some microseconds.
pub fn frames(microseconds: u128, rate: u32) -> u64 {
    u64::try_from(microseconds * u128::from(rate) / 1_000_000).unwrap_or(u64::MAX)
}

/// The lines around the area, none of them in it.
pub fn frame(area: Rect) -> [Rect; 4] {
    let grow = |rect: Rect, by: i32| Rect {
        x: rect.x.saturating_sub(by),
        y: rect.y.saturating_sub(by),
        width: rect.width.saturating_add(2 * by),
        height: rect.height.saturating_add(2 * by),
    };
    crate::selection::edges(grow(area, GAP + LINE), LINE)
}

/// Where the control is on a monitor of that size: below the area, above it, or next to
/// it. Nothing if it would be in the recording everywhere.
pub fn control(area: Rect, monitor: Size) -> Option<Point> {
    let Rect { width, height, .. } = CONTROL.rect();
    let whole = monitor.rect();
    let x = area.x + (area.width - width) / 2;
    let y = area.y + (area.height - height) / 2;
    // Moves along the area as far as needed to be all on the monitor.
    let x = x.clamp(0, (whole.width - width).max(0));
    let y = y.clamp(0, (whole.height - height).max(0));
    let places = [
        (x, area.y + area.height + SPACE),
        (x, area.y - SPACE - height),
        (area.x + area.width + SPACE, y),
        (area.x - SPACE - width, y),
    ];
    let mut places = places.into_iter().map(|(x, y)| Point { x, y });
    places.find(|&Point { x, y }| {
        let place = Rect {
            x,
            y,
            width,
            height,
        };
        place.intersection(whole) == place
    })
}

/// A time as people read it, such as 0:07 or 1:02:03.
pub fn clock(seconds: u32) -> String {
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    let (hours, minutes) = (minutes / 60, minutes % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITOR: Size = Size {
        width: 1000,
        height: 600,
    };

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn sides_become_even() {
        assert_eq!(even(rect(3, 5, 7, 8)), Some(rect(3, 5, 6, 8)));
        assert_eq!(even(rect(3, 5, 1, 8)), None);
        assert_eq!(even(Rect::default()), None);
    }

    #[test]
    fn frames_follow_the_time() {
        assert_eq!(frames(0, 30), 0);
        assert_eq!(frames(33_333, 30), 0);
        assert_eq!(frames(33_334, 30), 1);
        assert_eq!(frames(3_600_000_000, 60), 216_000);
    }

    #[test]
    fn nothing_around_the_area_is_in_it() {
        for area in [
            rect(100, 100, 300, 200),
            rect(0, 0, 1000, 500),
            rect(0, 100, 1000, 500),
            rect(0, 0, 800, 600),
            rect(200, 0, 800, 600),
            rect(990, 590, 10, 10),
        ] {
            let Point { x, y } = control(area, MONITOR).unwrap();
            let place = Rect {
                x,
                y,
                ..CONTROL.rect()
            };
            assert!(place.intersection(area).is_empty(), "{area:?}: {place:?}");
            assert_eq!(place.intersection(MONITOR.rect()), place);
            for line in frame(area) {
                assert!(line.intersection(area).is_empty());
            }
        }
        assert_eq!(control(MONITOR.rect(), MONITOR), None);
    }

    #[test]
    fn times_are_short() {
        let times = [0, 7, 61, 600, 3723].map(clock);
        assert_eq!(times, ["0:00", "0:07", "1:01", "10:00", "1:02:03"]);
    }
}
