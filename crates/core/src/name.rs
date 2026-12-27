//! Names for saved files. A program chooses its own app id, so it may only ever become
//! a harmless part of a name.

use jiff::ZonedDateTime;

/// File systems allow 255 bytes. This leaves room for a number and `.png`.
const MAX_BYTES: usize = 200;
/// Of an app id, so that the time after it still fits.
const MAX_APP_BYTES: usize = 100;

/// Whether a pattern can be used. The error continues a sentence about it.
pub(crate) fn check(pattern: &str) -> Result<(), String> {
    if pattern.contains('/') {
        return Err("cannot contain /, use save.directory for the folder".into());
    }
    if pattern.is_empty() || pattern.len() > MAX_BYTES {
        return Err(format!("has to have from 1 to {MAX_BYTES} bytes"));
    }
    time(pattern, &ZonedDateTime::default()).map(drop)
}

/// The name without `.png` for a capture of `app`, which is an app id, `screen` or
/// `region`.
pub fn stem(pattern: &str, app: &str, now: &ZonedDateTime) -> Result<String, String> {
    let app = shorten(app, MAX_APP_BYTES);
    // The app id comes last, so that a % in it means nothing.
    let name = time(pattern, now)?.replace("{app}", app);
    let clean: String = name
        .chars()
        .map(|c| if c == '/' || is_odd(c) { '_' } else { c })
        .collect();
    let clean = shorten(clean.trim_start_matches(['.', '-', ' ']), MAX_BYTES).trim_end();
    Ok(if clean.is_empty() { "capture" } else { clean }.into())
}

/// The address of a file for other programs.
pub fn uri(path: &[u8]) -> String {
    let mut uri = String::from("file://");
    for &byte in path {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

fn time(pattern: &str, now: &ZonedDateTime) -> Result<String, String> {
    jiff::fmt::strtime::format(pattern, now).map_err(|error| format!("is not valid: {error}"))
}

/// Characters that do not show, or that change how the text around them reads.
fn is_odd(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn shorten(text: &str, bytes: usize) -> &str {
    &text[..text.floor_char_boundary(bytes)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noon() -> ZonedDateTime {
        "2026-12-27T12:03:09+00:00[+00:00]".parse().unwrap()
    }

    #[test]
    fn has_the_app_and_the_time() {
        let name = stem("{app}_%Y-%m-%d_%H-%M-%S", "org.mozilla.firefox", &noon());
        assert_eq!(name.unwrap(), "org.mozilla.firefox_2026-12-27_12-03-09");
        assert_eq!(stem("shot", "x", &noon()).unwrap(), "shot");
        assert_eq!(stem("%D", "x", &noon()).unwrap(), "12_27_26");
    }

    #[test]
    fn an_app_id_cannot_leave_the_folder() {
        for (app, expected) in [
            ("../../.bashrc", "_.._.bashrc"),
            ("/etc/passwd", "_etc_passwd"),
            ("..", "capture"),
            (".", "capture"),
            ("", "capture"),
            ("-rf", "rf"),
            ("a\0b\nc\x1b[1m", "a_b_c_[1m"),
            ("gnp.\u{202e}cod", "gnp._cod"),
            ("\u{61c}abc", "_abc"),
            ("%Y{app}", "%Y{app}"),
        ] {
            assert_eq!(stem("{app}", app, &noon()).unwrap(), expected, "{app:?}");
        }
    }

    #[test]
    fn long_names_are_cut_between_characters() {
        let name = stem("{app}_%Y", &"é".repeat(500), &noon()).unwrap();
        assert_eq!(name, format!("{}_2026", "é".repeat(50)));
        let name = stem("{app}{app}{app}", &"é".repeat(500), &noon()).unwrap();
        assert_eq!(name.len(), MAX_BYTES);
    }

    #[test]
    fn an_address_has_no_odd_characters() {
        let uri = uri("/run/a b/é%\n#.png".as_bytes());
        assert_eq!(uri, "file:///run/a%20b/%C3%A9%25%0A%23.png");
    }

    #[test]
    fn bad_patterns_are_refused() {
        for pattern in ["", "a/b", "%", "%!", &"x".repeat(201)] {
            assert!(check(pattern).is_err(), "{pattern}");
        }
        check("{app} %F %T").unwrap();
    }
}
