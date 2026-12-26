//! Questions for zbspwm in the wire format of bspwm, and reading its answers.

use crate::geometry::Rect;
use serde::Deserialize;

const FAILURE: u8 = 7;
/// An answer about one window or monitor is far shorter.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

/// So that the reason fits into a reply of the daemon.
const MAX_REASON: usize = 1024;

pub const FOCUSED_WINDOW: &[&str] = &["query", "-T", "-n", "focused"];
pub const FOCUSED_MONITOR: &[&str] = &["query", "-T", "-m", "focused"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    /// The same as in `ext-foreign-toplevel-list-v1`.
    pub identifier: String,
    pub app_id: String,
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
