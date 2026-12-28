//! The command line.

use std::ffi::OsString;
use znip_core::message::{Capture, Request, Target};

pub const USAGE: &str = "\
usage: znip COMMAND

  screen [--output NAME]  capture the focused monitor, or the one named
  window [--pick]         capture the focused window, or the one clicked
  region                  capture a part of the screen
  select                  capture the window you click, or the part you drag over
  record [--now]          record the window you click, or the part you drag over.
                          Run it again to start, and to stop. With --now it
                          starts at once, with the sound and the camera of
                          the last time
  pause                   pause the recording, or go on with it
  clear                   close every card, unsaved ones too
  quit                    end the background process
  daemon                  be the background process, which captures start

screen, window, region, select and record also take --copy and --save.
";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Ask(Request),
    Daemon,
    Help,
    Version,
}

/// Reads the arguments after the program's name.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, String> {
    let args: Result<Vec<_>, _> = args.into_iter().map(OsString::into_string).collect();
    let args = args.map_err(|_| "arguments must be UTF-8")?;
    let mut args = args.iter().map(String::as_str);
    let command = args.next().ok_or("no command, see znip --help")?;
    let rest: Vec<_> = args.collect();
    let is_help = |arg: &&str| matches!(*arg, "-h" | "--help");
    if is_help(&command) || rest.iter().any(is_help) {
        return Ok(Command::Help);
    }
    let target = match command {
        "screen" => Target::Screen { output: None },
        "window" => Target::Window,
        "region" => Target::Region,
        "select" => Target::Select,
        "record" => Target::Record { now: false },
        _ => {
            let command = match command {
                "pause" => Command::Ask(Request::Pause),
                "clear" => Command::Ask(Request::Clear),
                "quit" => Command::Ask(Request::Quit),
                "daemon" => Command::Daemon,
                "--version" => Command::Version,
                _ => return Err(format!("unknown command '{command}', see znip --help")),
            };
            return match rest.first() {
                Some(arg) => Err(unknown(arg)),
                None => Ok(command),
            };
        }
    };
    capture(target, &rest).map(|capture| Command::Ask(Request::Capture(capture)))
}

fn capture(target: Target, args: &[&str]) -> Result<Capture, String> {
    let mut capture = Capture {
        target,
        copy: false,
        save: false,
    };
    let mut args = args.iter();
    while let Some(&arg) = args.next() {
        match (arg, &mut capture.target) {
            ("--copy", _) => capture.copy = true,
            ("--save", _) => capture.save = true,
            ("--output", Target::Screen { output }) => {
                let name = args.next().ok_or("--output needs the name of a monitor")?;
                *output = Some((*name).to_string());
            }
            ("--pick", target @ (Target::Window | Target::Pick)) => *target = Target::Pick,
            ("--now", Target::Record { now }) => *now = true,
            _ => return Err(unknown(arg)),
        }
    }
    Ok(capture)
}

fn unknown(arg: &str) -> String {
    format!("unknown argument '{arg}', see znip --help")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Command, String> {
        parse(line.split_whitespace().map(OsString::from))
    }

    fn asks(line: &str, target: Target, copy: bool, save: bool) {
        let capture = Capture { target, copy, save };
        assert_eq!(read(line), Ok(Command::Ask(Request::Capture(capture))));
    }

    #[test]
    fn captures() {
        let screen = |name: Option<&str>| Target::Screen {
            output: name.map(Into::into),
        };
        asks("screen", screen(None), false, false);
        asks(
            "screen --save --output DP-1 --copy",
            screen(Some("DP-1")),
            true,
            true,
        );
        asks("window --copy", Target::Window, true, false);
        asks("window --pick --save", Target::Pick, false, true);
        asks("region", Target::Region, false, false);
        asks("select --copy", Target::Select, true, false);
        asks("record --save", Target::Record { now: false }, false, true);
        asks("record --now", Target::Record { now: true }, false, false);
    }

    #[test]
    fn other_commands() {
        assert_eq!(read("pause"), Ok(Command::Ask(Request::Pause)));
        assert_eq!(read("clear"), Ok(Command::Ask(Request::Clear)));
        assert_eq!(read("quit"), Ok(Command::Ask(Request::Quit)));
        assert_eq!(read("daemon"), Ok(Command::Daemon));
        assert_eq!(read("--help"), Ok(Command::Help));
        assert_eq!(read("window --save -h"), Ok(Command::Help));
        assert_eq!(read("--version"), Ok(Command::Version));
    }

    #[test]
    fn mistakes_are_errors() {
        for line in [
            "",
            "shot",
            "quit now",
            "clear --save",
            "screen --pick",
            "window --output DP-1",
            "region --pick",
            "select --now",
            "screen --output",
            "screen DP-1",
        ] {
            assert!(read(line).is_err(), "{line}");
        }
    }
}
