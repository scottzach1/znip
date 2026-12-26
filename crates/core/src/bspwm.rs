//! Questions for zbspwm in the wire format of bspwm, and reading its answers.

use crate::geometry::{Point, Rect};
use crate::selection::around;
use serde::Deserialize;

/// How far the edges of a drag may be from those of a window that it means.
const SNAP: i64 = 20;
const FAILURE: u8 = 7;
/// An answer about one window or monitor is far shorter.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

/// So that the reason fits into a reply of the daemon.
const MAX_REASON: usize = 1024;

pub const FOCUSED_WINDOW: &[&str] = &["query", "-T", "-n", "focused"];
pub const FOCUSED_MONITOR: &[&str] = &["query", "-T", "-m", "focused"];

/// The windows on screen, from the bottom to the top. Not in bspwm itself.
pub const PLACEMENTS: &[&str] = &["query", "--placements"];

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

/// The bytes to send for the arguments of `bspc`.
pub fn question(arguments: &[&str]) -> Vec<u8> {
    let ended = arguments.iter().flat_map(|a| a.bytes().chain([0]));
    ended.collect()
}

pub fn window(answer: &[u8]) -> Result<Window, String> {
    #[derive(Deserialize)]
    struct Node {
        client: Option<Client>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Client {
        identifier: String,
        #[serde(default)]
        class_name: String,
    }
    // bspwm fails without a text if nothing has the focus.
    let answer = success(answer)?.ok_or("no window has the focus")?;
    let node: Node = read(answer)?;
    // A split has none, and neither has an empty place for a window.
    let client = node.client.ok_or("the focus is not on a single window")?;
    if client.identifier.is_empty() {
        return Err("zbspwm cannot name the focused window".into());
    }
    Ok(Window {
        identifier: client.identifier,
        app_id: client.class_name,
    })
}

/// Where the monitor is. The user can change its name, but not that.
pub fn monitor(answer: &[u8]) -> Result<Rect, String> {
    #[derive(Deserialize)]
    struct Monitor {
        rectangle: Rect,
    }
    let answer = success(answer)?.ok_or("no monitor has the focus")?;
    let rectangle = read::<Monitor>(answer)?.rectangle;
    if rectangle.is_empty() {
        return Err("the focused monitor has no size".into());
    }
    Ok(rectangle)
}

/// The windows that can be captured, from the bottom to the top.
pub fn placements(answer: &[u8]) -> Result<Vec<Placed>, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Entry {
        identifier: String,
        #[serde(default)]
        class_name: String,
        rectangle: Rect,
        #[serde(default)]
        border_width: i32,
    }
    let answer = success(answer).map_err(|error| {
        if error.contains("--placements") {
            "zbspwm is too old to say where windows are, so update it first".into()
        } else {
            error
        }
    })?;
    let entries: Vec<Entry> = read(answer.unwrap_or(b"[]"))?;
    let known = entries.into_iter().filter(|entry| {
        let is_named = !entry.identifier.is_empty();
        is_named && !entry.rectangle.is_empty()
    });
    let placed = known.map(|entry| Placed {
        window: Window {
            identifier: entry.identifier,
            app_id: entry.class_name,
        },
        content: entry.rectangle,
        border: entry.border_width.clamp(0, 1000),
    });
    Ok(placed.collect())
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

/// Nothing if it failed without saying why.
fn success(answer: &[u8]) -> Result<Option<&[u8]>, String> {
    let [FAILURE, why @ ..] = answer else {
        return Ok(Some(answer));
    };
    let why = String::from_utf8_lossy(&why[..why.len().min(MAX_REASON)]);
    match why.trim() {
        "" => Ok(None),
        why => Err(format!("zbspwm refused: {why}")),
    }
}

fn read<'a, T: Deserialize<'a>>(answer: &'a [u8]) -> Result<T, String> {
    serde_json::from_slice(answer).map_err(|error| format!("zbspwm's answer is odd: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_argument_ends_with_nul() {
        assert_eq!(question(&["query", "-N"]), b"query\0-N\0");
    }

    #[test]
    fn reads_the_focused_window() {
        // Shortened from zbspwm a2c6a5e.
        let answer = br#"{"client":{"className":"google-chrome","floatingRectangle":null,
            "identifier":"8eff3a0301caf82077a3e03fe545e331","state":"tiled","title":"x"},
            "emphasis":2.0,"firstChild":null,"hidden":false,"id":18,
            "rectangle":{"height":1403,"width":2046,"x":5,"y":37}}"#;
        let window = window(answer).unwrap();
        assert_eq!(window.identifier, "8eff3a0301caf82077a3e03fe545e331");
        assert_eq!(window.app_id, "google-chrome");
    }

    #[test]
    fn a_drag_around_a_window_snaps_to_it() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let placed = |content| Placed {
            window: Window {
                identifier: "a".into(),
                app_id: "a".into(),
            },
            content,
            border: 1,
        };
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
        // From zbspwm 8a8716b, with one window that cannot be named and one without a size.
        let answer = br#"[
            {"id":1,"identifier":"a","className":"foot","borderWidth":2,
             "rectangle":{"x":2,"y":2,"width":96,"height":96}},
            {"id":2,"identifier":"","className":"x","borderWidth":0,
             "rectangle":{"x":0,"y":0,"width":500,"height":500}},
            {"id":3,"identifier":"c","className":"mpv","borderWidth":2,
             "rectangle":{"x":52,"y":52,"width":20,"height":20}},
            {"id":4,"identifier":"d","className":"y","borderWidth":2,
             "rectangle":{"x":0,"y":0,"width":0,"height":9}}]"#;
        let windows = placements(answer).unwrap();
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
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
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
        let mut three = windows.clone();
        three.push(windows[1].clone());
        three[2].content.x = 10;
        assert_eq!(uncovered(&three, 0)[2], rect(2, 50, 6, 24));
        three[0].content = rect(i32::MAX - 5, i32::MIN, i32::MAX, i32::MAX);
        three[1].content = rect(i32::MAX - 2, i32::MIN, i32::MAX, i32::MAX);
        uncovered(&three, 0);
        assert_eq!(placements(b"[]"), Ok(Vec::new()));
        assert_eq!(placements(b"\x07"), Ok(Vec::new()));
        assert!(placements(b"{}").is_err());
        let old = b"\x07query: Unknown or unsupported option: '--placements'.\n";
        assert!(placements(old).unwrap_err().contains("too old"));
        assert_eq!(placements(b"\x07no\n"), Err("zbspwm refused: no".into()));
    }

    #[test]
    fn no_single_window_is_an_error() {
        for nothing in [&b"\x07"[..], b"\x07\n"] {
            assert!(window(nothing).unwrap_err().contains("no window"));
        }
        let split = br#"{"client":null,"firstChild":{"client":null}}"#;
        assert!(window(split).unwrap_err().contains("single window"));
        let refused = window(b"\x07query -n: Invalid descriptor\n").unwrap_err();
        assert_eq!(refused, "zbspwm refused: query -n: Invalid descriptor");
        for answer in [
            &b""[..],
            b"{}{}",
            b"\xff",
            br#"{"client":{}}"#,
            br#"{"client":{"identifier":""}}"#,
        ] {
            assert!(window(answer).is_err());
        }
    }

    #[test]
    fn reads_the_focused_monitor() {
        let answer = br#"{"name":"DP-1","rectangle":{"height":1440,"width":5120,"x":-9,"y":0}}"#;
        let expected = Rect {
            x: -9,
            y: 0,
            width: 5120,
            height: 1440,
        };
        assert_eq!(monitor(answer), Ok(expected));
        let empty = br#"{"rectangle":{"height":0,"width":-5,"x":0,"y":0}}"#;
        assert!(monitor(empty).is_err());
    }
}
