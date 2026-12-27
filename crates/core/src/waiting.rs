//! What is kept about a capture that waits, next to its picture.

use serde::{Deserialize, Serialize};

/// How much waiting captures may take up together. They are in memory, in a folder that
/// other programs need too.
pub const MAX_TOTAL: u64 = 500_000_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    /// For the name of a saved file: an app id, `screen` or `region`.
    pub subject: String,
    /// When it was captured, with the time zone.
    pub taken: String,
    /// The name of the monitor that shows its card.
    pub output: String,
    /// Only for a recording. The picture next to it is a small one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<Video>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Video {
    pub width: u32,
    pub height: u32,
    /// Unknown until it is over.
    pub seconds: Option<u32>,
}

/// How much has to stay free on the disk with the recordings.
const MIN_FREE: u64 = 1_000_000_000;

/// Whether a recording may begin, or go on, with this many bytes free.
pub fn check_disk(free: u64) -> Result<(), String> {
    if free >= MIN_FREE {
        return Ok(());
    }
    Err("less than 1 GB is free on the disk".into())
}

/// Whether another capture may be made when the waiting ones have this many bytes.
pub fn check_room(total: u64) -> Result<(), String> {
    if total < MAX_TOTAL {
        return Ok(());
    }
    let error = "waiting captures take up 500 MB. Save or close some, or run: znip clear";
    Err(error.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_a_limit() {
        assert!(check_room(0).is_ok());
        assert!(check_room(MAX_TOTAL - 1).is_ok());
        assert!(check_room(MAX_TOTAL).unwrap_err().contains("znip clear"));
        assert!(check_disk(MIN_FREE).is_ok());
        assert!(check_disk(MIN_FREE - 1).is_err());
    }

    #[test]
    fn captures_from_before_recordings_can_be_read() {
        let old = r#"{"subject":"foot","taken":"now","output":"A"}"#;
        let waiting: Waiting = serde_json::from_str(old).unwrap();
        assert_eq!(waiting.video, None);
        assert_eq!(serde_json::to_string(&waiting).unwrap(), old);
    }
}
