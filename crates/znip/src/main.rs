//! znip, screenshots and recordings for Wayland that wait in a corner. See docs/architecture.md.

// They panic if they cannot write. log.rs does not. Not in Cargo.toml, as tests may.
#![warn(clippy::print_stderr, clippy::print_stdout)]

mod camera;
mod capture;
mod card_view;
mod cli;
mod client;
mod clipboard;
mod daemon;
mod desktop;
mod drag;
mod draw;
mod editing;
mod jobs;
mod log;
mod programs;
mod record_view;
mod recording;
mod select_view;
mod session;
mod socket;
mod sound;
mod store;
mod wayland;
mod work;

use cli::Command;
use session::Session;
use std::io::Write;
use std::process::ExitCode;
use znip_core::message::Failure;

fn main() -> ExitCode {
    let result = match cli::parse(std::env::args_os().skip(1)) {
        Ok(Command::Help) => {
            let _ = write!(std::io::stdout(), "{}", cli::USAGE);
            Ok(())
        }
        Ok(Command::Version) => {
            let _ = writeln!(std::io::stdout(), "znip {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Ok(Command::Daemon) => {
            // The command that started this one reads the last line.
            return match Session::from_env().and_then(|session| daemon::run(&session)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    log::log(&error);
                    ExitCode::FAILURE
                }
            };
        }
        Ok(Command::Ask(request)) => client::run(&request),
        // Not `Failure::Config`'s doing, but it has the same exit code.
        Err(error) => Err(Failure::Config(error)),
    };
    let Err(failure) = result else {
        return ExitCode::SUCCESS;
    };
    match &failure {
        Failure::Failed(error) | Failure::Config(error) => client::report(error),
        Failure::Cancelled => {}
    }
    ExitCode::from(failure.exit_code())
}
