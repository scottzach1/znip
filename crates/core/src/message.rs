//! What commands and the daemon say to each other: one line of JSON each way.

use crate::cards::CardId;
use serde::{Deserialize, Serialize};

/// A longer line is refused without reading it to the end.
pub const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Capture(Capture),
    /// Pause the recording, or go on with it.
    Pause,
    Clear,
    /// From the editor: the result for that card is there.
    Edited(CardId),
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    pub target: Target,
    pub copy: bool,
    pub save: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    /// The focused monitor, or the one with this name.
    Screen { output: Option<String> },
    /// The focused window.
    Window,
    /// The window that the user clicks.
    Pick,
    /// The part of a monitor that the user selects.
    Region,
    /// The window that the user clicks, or the part of a monitor that they drag over.
    Select,
    /// The same, but as a video, which starts at once with `now`. While there is a
    /// recording, it ends that instead.
    Record { now: bool },
}

/// Has the version so that a command can tell when the daemon is an older one. Unknown
/// fields are allowed, for the same reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub version: String,
    pub result: Result<Done, Failure>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    /// Where the capture was saved, if it was.
    pub saved: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Failed(String),
    /// A mistake in the config file.
    Config(String),
    /// The user changed their mind.
    Cancelled,
}

/// Much longer than any reason that helps somebody.
const MAX_REASON: usize = 1024;

impl Failure {
    /// A reason can repeat what somebody sent, and a reply has to stay below [`MAX_BYTES`].
    pub fn shorten(&mut self) {
        if let Self::Failed(reason) | Self::Config(reason) = self {
            reason.truncate(reason.floor_char_boundary(MAX_REASON));
        }
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Failed(_) => 1,
            Self::Config(_) => 2,
            Self::Cancelled => 3,
        }
    }
}

/// The line for a message, with its end.
pub fn encode(message: &impl Serialize) -> Result<Vec<u8>, String> {
    let mut line = serde_json::to_vec(message).map_err(|error| error.to_string())?;
    line.push(b'\n');
    Ok(line)
}

pub fn decode<'a, T: Deserialize<'a>>(line: &'a [u8]) -> Result<T, String> {
    serde_json::from_slice(line).map_err(|error| format!("unknown message: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_short() {
        // Not one that would be cut within a letter, or that needs several bytes as JSON.
        for text in ["\u{1}", "€"] {
            let mut failure = Failure::Config(text.repeat(100_000));
            failure.shorten();
            let line = encode(&failure).unwrap();
            assert!((1000..MAX_BYTES / 4).contains(&line.len()));
            assert!(decode::<Failure>(&line).is_ok());
        }
    }

    #[test]
    fn messages_survive_the_way() {
        let output = Some("HDMI-A-1\n".to_string());
        for target in [
            Target::Screen { output },
            Target::Record { now: true },
            Target::Select,
        ] {
            let (copy, save) = (true, false);
            let request = Request::Capture(Capture { target, copy, save });
            let line = encode(&request).unwrap();
            assert_eq!(line.iter().position(|&b| b == b'\n'), Some(line.len() - 1));
            assert_eq!(decode(&line), Ok(request));
        }
        let failures = [Failure::Failed("no\nwindow".into()), Failure::Cancelled];
        for failure in failures {
            let reply = Reply {
                version: "1".into(),
                result: Err(failure),
            };
            assert_eq!(decode(&encode(&reply).unwrap()), Ok(reply));
        }
    }

    #[test]
    fn damaged_messages_are_errors() {
        for line in ["", "{", "[]", "\"quit\"x", r#"{"capture":{}}"#, "\u{0}"] {
            assert!(decode::<Request>(line.as_bytes()).is_err(), "{line}");
        }
        let deep = "[".repeat(10_000);
        assert!(decode::<Request>(deep.as_bytes()).is_err());
    }

    #[test]
    fn a_newer_daemon_can_say_more() {
        let line = br#"{"version":"9","result":{"Ok":{"saved":null,"more":1}},"extra":2}"#;
        let reply: Reply = decode(line).unwrap();
        assert_eq!(reply.result, Ok(Done::default()));
    }
}
