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
    }
}
