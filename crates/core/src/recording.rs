//! Recording a part of a monitor: what of it fits into a video, what is around it, and the
//! bar before it starts.

use crate::geometry::{Point, Rect, Size};
use serde::{Deserialize, Serialize};

/// The control with the time, in logical pixels.
pub const CONTROL: Size = Size {
    width: PAUSE + 116,
    height: 32,
};
/// How wide the button on its left is.
pub const PAUSE: u32 = 36;
/// Between the area and its frame, as a scaled monitor may round either into the other.
const GAP: i32 = 1;
/// How thick the frame is.
const LINE: i32 = 2;
/// Between the area and the control.
const SPACE: i32 = 10;

/// The bar where the user chooses what to record before it starts, in logical pixels.
pub const BAR: Size = Size {
    width: 208,
    height: 52,
};
/// Between the bar and the lower edge of the monitor.
const ABOVE_EDGE: i32 = 48;

/// What a click on the control or the bar does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// Or go on, if it is paused.
    Pause,
    Stop,
    /// On the bar, like all that follow.
    System,
    Microphone,
    Start,
    Cancel,
}

/// The buttons of the bar, with where each starts and ends.
pub const BUTTONS: [(Button, u32, u32); 4] = [
    (Button::System, 6, 54),
    (Button::Microphone, 54, 102),
    (Button::Start, 110, 162),
    (Button::Cancel, 162, 202),
];

/// What to record besides the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    /// What the computer plays.
    pub system: bool,
    pub microphone: bool,
}

/// The button at a place on the bar.
pub fn bar_button(x: f64, y: f64) -> Option<Button> {
    let is_on = (0.0..BAR.height.into()).contains(&y);
    let mut buttons = BUTTONS.iter().filter(|_| is_on);
    let found = buttons.find(|(_, from, to)| (f64::from(*from)..f64::from(*to)).contains(&x));
    found.map(|(button, ..)| *button)
}

/// Where the bar is on a monitor of that size: at the bottom, in the middle.
pub fn bar(monitor: Size) -> Point {
    let Rect { width, height, .. } = BAR.rect();
    let whole = monitor.rect();
    Point {
        x: ((whole.width - width) / 2).max(0),
        y: (whole.height - height - ABOVE_EDGE).max(0),
    }
}

/// The button at a place on the control, if it is on it at all.
pub fn button(x: f64, y: f64) -> Option<Button> {
    let is_on =
        (0.0..CONTROL.width.into()).contains(&x) && (0.0..CONTROL.height.into()).contains(&y);
    let button = if x < PAUSE.into() {
        Button::Pause
    } else {
        Button::Stop
    };
    is_on.then_some(button)
}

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
    fn the_control_has_two_buttons() {
        assert_eq!(button(0.0, 0.0), Some(Button::Pause));
        assert_eq!(button(35.9, 31.9), Some(Button::Pause));
        assert_eq!(button(36.0, 16.0), Some(Button::Stop));
        assert_eq!(button(151.9, 16.0), Some(Button::Stop));
        for (x, y) in [(-0.1, 16.0), (152.0, 16.0), (80.0, -0.1), (80.0, 32.0)] {
            assert_eq!(button(x, y), None);
        }
    }

    #[test]
    fn the_bar_is_at_the_bottom() {
        assert_eq!(bar(MONITOR), Point { x: 396, y: 500 });
        let small = Size {
            width: 100,
            height: 40,
        };
        assert_eq!(bar(small), Point { x: 0, y: 0 });
        assert_eq!(bar_button(6.0, 0.0), Some(Button::System));
        assert_eq!(bar_button(54.0, 51.9), Some(Button::Microphone));
        assert_eq!(bar_button(136.0, 20.0), Some(Button::Start));
        assert_eq!(bar_button(201.9, 20.0), Some(Button::Cancel));
        for (x, y) in [(5.9, 9.0), (105.0, 9.0), (202.0, 9.0), (60.0, 52.0)] {
            assert_eq!(bar_button(x, y), None);
        }
    }

    #[test]
    fn times_are_short() {
        let times = [0, 7, 61, 600, 3723].map(clock);
        assert_eq!(times, ["0:00", "0:07", "1:01", "10:00", "1:02:03"]);
    }
}
