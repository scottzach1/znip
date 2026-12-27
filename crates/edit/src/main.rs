//! The editor for captures, in a window of its own. The daemon starts it, so that nothing
//! of it is in there. See docs/architecture.md.

mod edits;
mod paint;
mod window;

use std::path::PathBuf;
use std::process::ExitCode;

/// Ends with 0 only if the user is done and the result is written.
fn main() -> ExitCode {
    let mut paths = std::env::args_os().skip(1).map(PathBuf::from);
    let (Some(from), Some(to), None) = (paths.next(), paths.next(), paths.next()) else {
        eprintln!("usage: znip-edit CAPTURE RESULT");
        return ExitCode::from(2);
    };
    match window::run(from, to) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(3),
        Err(error) => {
            eprintln!("znip-edit: {error}");
            ExitCode::FAILURE
        }
    }
}
