//! What znip says when something goes wrong. The log of the daemon is in memory that all
//! programs share, so none of them may be able to fill it.

use std::io::Write;
use std::sync::{Mutex, PoisonError};

const MAX_BYTES: usize = 256 * 1024;

static LOG: Mutex<Log> = Mutex::new(Log {
    left: MAX_BYTES,
    last: String::new(),
});

struct Log {
    left: usize,
    last: String,
}

/// Writes a line to stderr. Unlike `eprintln!` it does not panic if that fails, as it does
/// when the disk is full.
pub fn log(message: &str) {
    let mut log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(line) = log.line(message) {
        let _ = std::io::stderr().write_all(line.as_bytes());
    }
}

impl Log {
    /// Nothing for what was just said, or when enough was.
    fn line(&mut self, message: &str) -> Option<String> {
        if self.left == 0 || message == self.last {
            return None;
        }
        self.last = message.into();
        let line = format!("znip: {message}\n");
        self.left = self.left.saturating_sub(line.len());
        Some(if self.left == 0 {
            "znip: too many errors, so no more are logged\n".into()
        } else {
            line
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_ends_and_does_not_repeat_itself() {
        let mut log = Log {
            left: MAX_BYTES,
            last: String::new(),
        };
        assert_eq!(log.line("a").as_deref(), Some("znip: a\n"));
        assert_eq!(log.line("a"), None);
        assert!(log.line("b").is_some());
        assert!(log.line("a").is_some());
        let lines = (0..100_000).filter_map(|number| log.line(&number.to_string()));
        let lines: Vec<_> = lines.collect();
        assert!(lines.concat().len() < MAX_BYTES + 100);
        assert!(lines.last().unwrap().contains("no more"));
        assert_eq!(log.line("c"), None);
    }
}
