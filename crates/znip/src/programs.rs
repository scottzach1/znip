//! The programs that znip starts: itself, its editor and `notify-send`. The only place
//! that may, so that nothing else can run what an app id or a path says.

use crate::session::Session;
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// Starts a daemon that outlives this command and its terminal.
pub fn daemon(session: &Session) -> Result<Child, String> {
    let error = |error: std::io::Error| format!("cannot start the background process: {error}");
    let mut options = OpenOptions::new();
    let options = options.append(true).create(true).mode(0o600);
    let log = options.open(session.log()).map_err(error)?;
    let program = std::env::current_exe().map_err(error)?;
    Command::new(program)
        .arg("daemon")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .process_group(0)
        .spawn()
        .map_err(error)
}

/// Opens the editor for a capture. The first thing that it reads tells it to close.
pub fn editor(capture: &Path, result: &Path, socket: &Path) -> Result<Child, String> {
    let error = |error: std::io::Error| format!("cannot start znip-edit: {error}");
    // Next to this program, so that both are from the same version.
    let program = std::env::current_exe().map_err(error)?;
    Command::new(program.with_file_name("znip-edit"))
        .args([capture, result, socket])
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        // Libraries could write without end into the log.
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(error)
}

/// Waits for the editor. The error is the last thing it said.
pub fn wait_for_editor(mut editor: Child) -> Result<(), String> {
    let mut said = Vec::new();
    if let Some(mut stderr) = editor.stderr.take() {
        let mut part = [0; 4096];
        while let Ok(length @ 1..) = stderr.read(&mut part) {
            said.extend_from_slice(&part[..length]);
            // Only the end counts, and there is no limit to it all.
            said.drain(..said.len().saturating_sub(part.len()));
        }
    }
    #[expect(clippy::disallowed_methods, reason = "it has its own thread")]
    let ended = editor.wait().map_err(|error| error.to_string())?;
    // Done, or closed by the user.
    if matches!(ended.code(), Some(0 | 3)) {
        return Ok(());
    }
    let last = last_line(&said).unwrap_or_else(|| ended.to_string());
    Err(last.chars().take(300).collect())
}

/// Shows a failure in a notification.
pub fn notify(error: &str) {
    // Notifications can have markup.
    let text = error.replace('&', "&amp;").replace('<', "&lt;");
    let started = Command::new("notify-send")
        .args(["--app-name=znip", "--", "znip", &text])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = started {
        // For the daemon, where it would stay as a zombie.
        std::thread::spawn(move || {
            #[expect(clippy::disallowed_methods, reason = "it has its own thread")]
            child.wait()
        });
    }
}

/// The last thing that a program said, if it said anything.
pub fn last_line(said: &[u8]) -> Option<String> {
    let said = String::from_utf8_lossy(said);
    let last = said.lines().rfind(|line| !line.trim().is_empty());
    last.map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_line_is_the_last_with_a_text() {
        let last = |said: &[u8]| last_line(said);
        assert_eq!(last(b"a\nb c\n\n  \n"), Some("b c".into()));
        assert_eq!(last(b"half \xff"), Some("half \u{fffd}".into()));
        assert_eq!(last(b" \n"), None);
    }
}
