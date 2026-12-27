//! What a command does: ask the daemon, which it starts if there is none, and tell the
//! user. The only place that starts programs.

use crate::log::log;
use crate::session::Session;
use crate::socket::VERSION;
use rustix::process::getpgrp;
use rustix::termios::tcgetpgrp;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use znip_core::message::{self, Failure, Reply, Request};

/// How long a daemon may take to start.
const PATIENCE: Duration = Duration::from_secs(2);
/// How soon a daemon that is about to end hangs up.
const ENDING: Duration = Duration::from_millis(500);

/// Asks the daemon, and prints where the capture was saved.
pub fn run(request: &Request) -> Result<(), Failure> {
    let session = Session::from_env().map_err(Failure::Failed)?;
    let reply = ask(&session, request).map_err(Failure::Failed)?;
    let Some(reply) = reply else {
        return Ok(());
    };
    if reply.version != VERSION && *request != Request::Quit {
        report("the background process is another version, run: znip quit");
    }
    if let Some(saved) = reply.result?.saved {
        // The capture is saved, whether or not somebody reads this.
        let _ = writeln!(std::io::stdout(), "{saved}");
    }
    Ok(())
}

/// Returns nothing if there was no daemon left to quit.
fn ask(session: &Session, request: &Request) -> Result<Option<Reply>, String> {
    // Twice, as the first daemon may just have been about to end.
    for _ in 0..2 {
        let stream = match connect(session)? {
            Some(stream) => stream,
            None if *request == Request::Quit => return Ok(None),
            None => start(session)?,
        };
        let start = Instant::now();
        let line = exchange(stream, &message::encode(request)?);
        if !line.is_empty() {
            let error = "cannot understand the background process, end it with: pkill znip";
            return message::decode(&line).map(Some).map_err(|_| error.into());
        }
        // One that ends says so at once. This one was at work, and whatever ended it
        // should not have to do it again, above all not with a selection on screen.
        if start.elapsed() > ENDING {
            break;
        }
    }
    Err("the background process ended before it was done".into())
}

/// Sends a line and returns the answer. It is empty if the daemon has ended.
fn exchange(mut stream: UnixStream, request: &[u8]) -> Vec<u8> {
    // Errors show as a missing answer.
    let _ = stream.write_all(request);
    let mut line = Vec::new();
    let limit = message::MAX_BYTES as u64;
    let _ = BufReader::new(stream.take(limit)).read_until(b'\n', &mut line);
    line
}

/// Returns nothing if there is no daemon.
fn connect(session: &Session) -> Result<Option<UnixStream>, String> {
    match UnixStream::connect(session.socket()) {
        Ok(stream) => Ok(Some(stream)),
        Err(error) => match error.kind() {
            ErrorKind::NotFound | ErrorKind::ConnectionRefused => Ok(None),
            _ => Err(format!("cannot reach the background process: {error}")),
        },
    }
}

fn start(session: &Session) -> Result<UnixStream, String> {
    let deadline = Instant::now() + PATIENCE;
    let mut daemon = spawn(session)?;
    let mut pause = Duration::from_millis(5);
    while Instant::now() < deadline {
        #[expect(clippy::disallowed_methods, reason = "a command has no event loop")]
        std::thread::sleep(pause);
        if let Some(stream) = connect(session)? {
            return Ok(stream);
        }
        match daemon.try_wait() {
            Ok(None) => {}
            // There was another one. It starts just now, or it ends and leaves none.
            Ok(Some(status)) if status.success() => {
                daemon = spawn(session)?;
                pause = (pause * 2).min(Duration::from_millis(200));
            }
            Ok(Some(_)) => return Err(last_words(session)),
            Err(error) => return Err(format!("cannot watch the background process: {error}")),
        }
    }
    Err("the background process takes too long to start".into())
}

/// Why the daemon could not start.
fn last_words(session: &Session) -> String {
    let log = std::fs::read(session.log()).unwrap_or_default();
    let log = String::from_utf8_lossy(&log);
    let last = log.lines().rfind(|line| !line.trim().is_empty());
    let last = last.unwrap_or("the background process crashed");
    last.trim_start_matches("znip: ").into()
}

/// Starts a daemon that outlives this command and its terminal.
fn spawn(session: &Session) -> Result<Child, String> {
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

/// Tells the user what went wrong, with a notification if a hotkey started the command.
pub fn report(error: &str) {
    log(error);
    // A hotkey's command can have a terminal too, the one that the session was started
    // from. But it is not in the foreground there.
    let stderr = std::io::stderr();
    if tcgetpgrp(&stderr).is_ok_and(|group| group == getpgrp()) {
        return;
    }
    notify(error);
}

/// Opens the editor for a capture. The first thing that it reads tells it to close.
pub fn edit(capture: &Path, result: &Path, socket: &Path) -> Result<Child, String> {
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
    let said = String::from_utf8_lossy(&said);
    let last = said.lines().rev().find(|line| !line.trim().is_empty());
    let last: String = last.map_or(ended.to_string(), |line| line.chars().take(300).collect());
    Err(last)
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
