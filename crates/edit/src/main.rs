//! The editor for captures, in a window of its own. The daemon starts it, so that nothing
//! of it is in there. See docs/architecture.md.

mod daemon;
mod edits;
mod paint;
mod window;

use daemon::Daemon;
use std::path::PathBuf;
use std::process::ExitCode;

/// Ends with 0 only if the user is done and the result is written.
fn main() -> ExitCode {
    let mut paths = std::env::args_os().skip(1).map(PathBuf::from);
    let (Some(from), Some(to)) = (paths.next(), paths.next()) else {
        eprintln!("usage: znip-edit CAPTURE RESULT");
        return ExitCode::from(2);
    };
    // Only the daemon gives its socket.
    let daemon = paths.next().map(|socket| Daemon::new(socket, &from));
    match window::run(from, to, daemon) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(3),
        Err(error) => {
            eprintln!("znip-edit: {error}");
            ExitCode::FAILURE
        }
    }
}
