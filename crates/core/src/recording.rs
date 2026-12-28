//! Recording a part of a monitor: what of it fits into a video, what is around it, and the
//! bar before it starts.

use crate::geometry::{Point, Rect, Size};
use crate::selection;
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
/// Between the area and the control. More than the thickest frame needs.
const SPACE: i32 = 10;

/// The bar where the user chooses what to record before it starts, in logical pixels.
pub const BAR: Size = Size {
    width: 256,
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
    /// The next camera, or none after the last.
    Camera,
    Start,
    Cancel,
}

/// The buttons of the bar, with where each starts and ends.
pub const BUTTONS: [(Button, u32, u32); 5] = [
    (Button::System, 6, 54),
    (Button::Microphone, 54, 102),
    (Button::Camera, 102, 150),
    (Button::Start, 158, 210),
    (Button::Cancel, 210, 250),
];

/// What to record besides the screen.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    /// What the computer plays.
    pub system: bool,
    pub microphone: bool,
    /// The name of a camera.
    pub camera: Option<String>,
    /// Where its picture is in the area: how much of the free room is on its left and above
    /// it, in thousandths. In the lower right corner until the user moves it.
    pub place: Option<(u16, u16)>,
}

/// How large the picture of a camera is in an area, in logical pixels: a quarter of its
/// width, within limits. Nothing if the area is too small for one.
pub fn camera(area: Rect) -> Option<Size> {
    let width = (area.width / 4).clamp(120, 400);
    let width = width.min(area.width / 2).min(area.height / 3 * 2);
    // Four by three, without a rest.
    let width = u32::try_from(width).ok()? / 4 * 4;
    (width >= 32).then_some(Size {
        width,
        height: width / 4 * 3,
    })
}

/// The place for that picture, which is all in the area.
pub fn camera_place(area: Rect, camera: Size, place: Option<(u16, u16)>) -> Point {
    const SPACE: i32 = 16;
    let (right, below) = free(area, camera);
    let part = |free: i32, part: u16| (i64::from(free) * i64::from(part.min(1000)) / 1000) as i32;
    let (x, y) = match place {
        Some((x, y)) => (part(right, x), part(below, y)),
        None => ((right - SPACE).max(0), (below - SPACE).max(0)),
    };
    Point {
        x: area.x + x,
        y: area.y + y,
    }
}

/// The nearest place in the area where the picture can be.
pub fn camera_in(area: Rect, camera: Size, at: Point) -> Point {
    let (right, below) = free(area, camera);
    Point {
        x: at.x.clamp(area.x, area.x + right),
        y: at.y.clamp(area.y, area.y + below),
    }
}

/// The other way round, for another area.
pub fn camera_share(area: Rect, camera: Size, at: Point) -> (u16, u16) {
    let (right, below) = free(area, camera);
    let part = |at: i32, free: i32| {
        let part = (i64::from(at) * 1000 + i64::from(free) / 2) / i64::from(free.max(1));
        part.clamp(0, 1000) as u16
    };
    (part(at.x - area.x, right), part(at.y - area.y, below))
}

/// The room that a picture leaves in an area.
fn free(area: Rect, camera: Size) -> (i32, i32) {
    let Rect { width, height, .. } = camera.rect();
    ((area.width - width).max(0), (area.height - height).max(0))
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

/// The lines around the area, none of them in it, and how thick they are.
pub fn frame(area: Rect, line: i32) -> [Rect; 4] {
    selection::edges(framed(area, line), line)
}

/// What is around the frame on a monitor of that size.
pub fn rest(area: Rect, line: i32, monitor: Size) -> [Rect; 4] {
    selection::around(monitor.rect(), framed(area, line))
}

/// The area with its frame.
fn framed(area: Rect, line: i32) -> Rect {
    grown(area, GAP + line)
}

fn grown(area: Rect, by: i32) -> Rect {
    Rect {
        x: area.x.saturating_sub(by),
        y: area.y.saturating_sub(by),
        width: area.width.saturating_add(2 * by),
        height: area.height.saturating_add(2 * by),
    }
}

/// Where the user can take the frame to move the area: on it, and a little around it. What
/// is in the area is not part of that.
pub fn grip(area: Rect) -> Rect {
    grown(area, SPACE)
}

/// The area that many logical pixels further, but all on a monitor of that size.
pub fn moved(area: Rect, right: i32, down: i32, monitor: Size) -> Rect {
    let whole = monitor.rect();
    let start = |start: i32, by: i32, room: i32| start.saturating_add(by).clamp(0, room.max(0));
    Rect {
        x: start(area.x, right, whole.width - area.width),
        y: start(area.y, down, whole.height - area.height),
        ..area
    }
}

/// The same part of a picture for an area that was moved. A video has only one size, so it
/// keeps that, whatever a scale would make of it there. It starts with the pixel where the
/// area does, so it ends before the frame.
pub fn follow(part: Rect, area: Rect, surface: Size, picture: Size) -> Rect {
    let start = |at: i32, length: i32, surface: u32, picture: u32| {
        let start = i64::from(at) * i64::from(picture) / i64::from(surface.max(1));
        let last = (i64::from(picture) - i64::from(length)).max(0);
        i32::try_from(start.clamp(0, last)).unwrap_or(0)
    };
    Rect {
        x: start(area.x, part.width, surface.width, picture.width),
        y: start(area.y, part.height, surface.height, picture.height),
        ..part
    }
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
            for line in frame(area, 8) {
                assert!(line.intersection(area).is_empty());
            }
        }
        assert_eq!(control(MONITOR.rect(), MONITOR), None);
    }

    #[test]
    fn an_area_moves_within_the_monitor() {
        let area = rect(100, 50, 300, 200);
        assert_eq!(moved(area, 20, -10, MONITOR), rect(120, 40, 300, 200));
        assert_eq!(moved(area, -200, i32::MIN, MONITOR), rect(0, 0, 300, 200));
        let (width, height) = (MONITOR.rect().width, MONITOR.rect().height);
        assert_eq!(
            moved(area, i32::MAX, i32::MAX, MONITOR),
            rect(width - 300, height - 200, 300, 200)
        );
        assert_eq!(moved(MONITOR.rect(), 5, 5, MONITOR), MONITOR.rect());
    }

    #[test]
    fn a_moved_area_never_reaches_its_frame() {
        let surface = Size {
            width: 1024,
            height: 1152,
        };
        for (numerator, denominator) in [(1, 1), (5, 4), (3, 2), (7, 4), (2, 1)] {
            let scaled = |length: u32| length * numerator / denominator;
            let picture = Size {
                width: scaled(surface.width),
                height: scaled(surface.height),
            };
            for width in 60..70 {
                let first = rect(10, 10, width, width);
                let part = even(selection::to_pixels(first, surface, picture)).unwrap();
                for at in 0..=(1024 - width) {
                    let area = rect(at, at, width, width);
                    let now = follow(part, area, surface, picture);
                    assert_eq!((now.width, now.height), (part.width, part.height));
                    assert_eq!(now.intersection(picture.rect()), now);
                    for line in frame(area, 1) {
                        let line = selection::to_pixels(line, surface, picture);
                        assert!(now.intersection(line).is_empty(), "{now:?} {line:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_rest_starts_at_the_frame() {
        let area = rect(100, 50, 300, 200);
        let rest = rest(area, 3, MONITOR);
        for part in rest {
            for other in frame(area, 3).into_iter().chain([area]) {
                assert!(part.intersection(other).is_empty());
            }
        }
        // Together with the area, the frame and the gap, that is all.
        let size = |rect: &Rect| rect.width * rect.height;
        let sum: i32 = rest.iter().map(size).sum();
        assert_eq!(sum + 308 * 208, size(&MONITOR.rect()));
        // In a corner, two sides of the frame are not on the monitor.
        let corner = super::rest(rect(0, 0, 300, 200), 3, MONITOR);
        let sum: i32 = corner.iter().map(size).sum();
        assert_eq!(sum + 304 * 204, size(&MONITOR.rect()));
        let nothing = super::rest(MONITOR.rect(), 3, MONITOR);
        assert!(nothing.iter().all(|part| part.is_empty()));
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
    fn the_camera_stays_in_the_area() {
        let point = |x, y| Point { x, y };
        for (area, width) in [
            (rect(10, 20, 800, 600), 200),
            (rect(0, 0, 5120, 1440), 400),
            (rect(100, 50, 300, 200), 120),
            (rect(100, 50, 200, 100), 64),
        ] {
            let camera = camera(area).unwrap();
            assert_eq!((camera.width, camera.height), (width, width / 4 * 3));
            let is_in = |at: Point| {
                let place = Rect {
                    x: at.x,
                    y: at.y,
                    ..camera.rect()
                };
                place.intersection(area) == place
            };
            for place in [None, Some((0, 0)), Some((1000, 1000)), Some((u16::MAX, 7))] {
                assert!(
                    is_in(camera_place(area, camera, place)),
                    "{area:?} {place:?}"
                );
            }
            for at in [point(-9000, 9000), point(9000, -9000), point(110, 60)] {
                let at = camera_in(area, camera, at);
                assert!(is_in(at));
                // It comes back to about the same place.
                let again = camera_share(area, camera, at);
                let again = camera_place(area, camera, Some(again));
                assert!(again.x.abs_diff(at.x) <= 3 && again.y.abs_diff(at.y) <= 3);
            }
        }
        assert_eq!(camera(rect(0, 0, 50, 800)), None);
        assert_eq!(camera(rect(0, 0, 800, 20)), None);
        // As large as it can be, so there is nowhere else to go.
        let whole = rect(5, 5, 40, 30);
        let camera = Size {
            width: 40,
            height: 30,
        };
        assert_eq!(camera_in(whole, camera, point(90, 90)), point(5, 5));
        assert_eq!(camera_share(whole, camera, point(5, 5)), (0, 0));
    }

    #[test]
    fn the_bar_is_at_the_bottom() {
        assert_eq!(bar(MONITOR), Point { x: 372, y: 500 });
        let small = Size {
            width: 100,
            height: 40,
        };
        assert_eq!(bar(small), Point { x: 0, y: 0 });
        assert_eq!(bar_button(6.0, 0.0), Some(Button::System));
        assert_eq!(bar_button(54.0, 51.9), Some(Button::Microphone));
        assert_eq!(bar_button(102.0, 20.0), Some(Button::Camera));
        assert_eq!(bar_button(184.0, 20.0), Some(Button::Start));
        assert_eq!(bar_button(249.9, 20.0), Some(Button::Cancel));
        for (x, y) in [(5.9, 9.0), (153.0, 9.0), (250.0, 9.0), (60.0, 52.0)] {
            assert_eq!(bar_button(x, y), None);
        }
    }

    #[test]
    fn times_are_short() {
        let times = [0, 7, 61, 600, 3723].map(clock);
        assert_eq!(times, ["0:00", "0:07", "1:01", "10:00", "1:02:03"]);
    }
}
