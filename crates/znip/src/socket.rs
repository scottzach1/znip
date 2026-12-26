//! How commands reach the daemon: one line of JSON each way, over a socket that only
//! the user can open.

use crate::daemon::App;
use crate::log::log;
use calloop::generic::Generic;
use calloop::timer::{TimeoutAction, Timer};
use calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken};
use rustix::fs::{FlockOperation, flock};
use std::cell::Cell;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use znip_core::message::{self, Done, Failure, Reply};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How long a command may take to send its request.
const PATIENCE: Duration = Duration::from_secs(2);
/// How many commands may be sending their request. Any more are turned away, so that
/// they cannot use up all files or time.
const MAX_CLIENTS: usize = 32;

/// The compositor that znip belongs to, and where its files for it are.
pub struct Session {
    dir: PathBuf,
    display: String,
}

impl Session {
    pub fn from_env() -> Result<Self, String> {
        let variable = |name| std::env::var_os(name);
        Self::new(
            variable("XDG_RUNTIME_DIR").as_deref(),
            variable("WAYLAND_DISPLAY").as_deref(),
        )
    }

    /// `display` has to be a plain name, because a path would put the files outside the
    /// private directory.
    fn new(dir: Option<&OsStr>, display: Option<&OsStr>) -> Result<Self, String> {
        let dir = dir.map(Path::new).filter(|dir| dir.is_absolute());
        let dir = dir.ok_or("XDG_RUNTIME_DIR is not set to an absolute path")?;
        let display = display
            .and_then(OsStr::to_str)
            .filter(|name| !matches!(*name, "" | "." | "..") && !name.contains('/'))
            .ok_or("WAYLAND_DISPLAY is not set to a plain name")?;
        let is_private = fs::metadata(dir).is_ok_and(|found| {
            let owner = rustix::process::getuid().as_raw();
            found.is_dir() && found.uid() == owner && found.mode() & 0o077 == 0
        });
        if !is_private {
            return Err("XDG_RUNTIME_DIR is not a directory for you alone".into());
        }
        Ok(Self {
            dir: dir.into(),
            display: display.into(),
        })
    }

    /// The socket of the compositor.
    pub fn compositor(&self) -> PathBuf {
        self.dir.join(&self.display)
    }

    pub fn socket(&self) -> PathBuf {
        self.file("sock")
    }

    /// The folder for captures that wait.
    pub fn waiting(&self) -> PathBuf {
        self.dir.join(format!("znip-{}", self.display))
    }

    /// Where a zbspwm that manages this compositor listens.
    pub fn zbspwm(&self) -> PathBuf {
        self.dir.join(format!("zbspwm-{}.sock", self.display))
    }

    /// Where the errors of a daemon go that a command started.
    pub fn log(&self) -> PathBuf {
        self.file("log")
    }

    fn file(&self, ending: &str) -> PathBuf {
        self.dir.join(format!("znip-{}.{ending}", self.display))
    }

    /// Makes this process the only daemon while the file is open, or returns nothing if
    /// there is one already. The file stays, because removing it could let two in.
    pub fn lock(&self) -> Result<Option<File>, String> {
        let error = |error: std::io::Error| format!("cannot lock: {error}");
        let mut options = OpenOptions::new();
        let options = options.write(true).create(true).mode(0o600);
        let file = options.open(self.file("lock")).map_err(error)?;
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Some(file)),
            Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
            Err(errno) => Err(error(errno.into())),
        }
    }
}

/// A command that waits for its answer.
pub struct Client(UnixStream);

impl Client {
    pub fn fail(self, error: &str) {
        self.reply(Err(Failure::Failed(error.into())));
    }

    /// The answer always fits into the socket's buffer, so this never waits. A command
    /// that is gone only loses it.
    pub fn reply(mut self, mut result: Result<Done, Failure>) {
        if let Err(failure) = &mut result {
            failure.shorten();
        }
        let version = VERSION.into();
        if let Ok(line) = message::encode(&Reply { version, result }) {
            let _ = self.0.write_all(&line);
        }
    }

    /// Does something once the command has ended without waiting for its answer. Returns
    /// nothing if it cannot be watched.
    pub fn when_gone(
        &self,
        handle: &LoopHandle<'static, App>,
        act: impl Fn(&mut App) + 'static,
    ) -> Option<RegistrationToken> {
        // It has sent its only line, so nothing but its end can follow.
        let source = Generic::new(self.0.try_clone().ok()?, Interest::READ, Mode::Level);
        let watch = handle.insert_source(source, move |_, _, app| {
            act(app);
            Ok(PostAction::Remove)
        });
        watch.ok()
    }
}

/// Starts to take requests. The caller has to hold the lock, because a socket that is
/// there is then one that a crash has left.
pub fn listen(
    session: &Session,
    handle: &LoopHandle<'static, App>,
) -> Result<RegistrationToken, String> {
    let error = |error: std::io::Error| format!("cannot make the socket: {error}");
    let path = session.socket();
    match fs::remove_file(&path) {
        Err(failed) if failed.kind() != ErrorKind::NotFound => return Err(error(failed)),
        _ => {}
    }
    let listener = UnixListener::bind(&path).map_err(error)?;
    fs::set_permissions(&path, Permissions::from_mode(0o600)).map_err(error)?;
    listener.set_nonblocking(true).map_err(error)?;
    let source = Generic::new(listener, Interest::READ, Mode::Level);
    // One copy for each client that is not done.
    let clients = Rc::new(());
    let own = Rc::new(Cell::new(None));
    let listening = own.clone();
    let token = handle.insert_source(source, move |_, listener, app: &mut App| {
        // One at a time, so that others get their turn even if there is no end of them.
        match listener.accept() {
            Ok((stream, _)) if Rc::strong_count(&clients) <= MAX_CLIENTS => {
                if let Err(error) = receive(stream, clients.clone(), app.handle()) {
                    log(&format!("cannot serve a command: {error}"));
                }
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            // The command still waits, so without a pause this would never stop.
            Err(error) => {
                log(&format!("cannot accept a command: {error}"));
                if let Some(token) = listening.get() {
                    return Ok(pause(token, app.handle()));
                }
            }
        }
        Ok(PostAction::Continue)
    });
    let token = token.map_err(|error| error.to_string())?;
    own.set(Some(token));
    Ok(token)
}

/// Stops to listen for a second, if it can go on after that.
fn pause(token: RegistrationToken, handle: &LoopHandle<'static, App>) -> PostAction {
    let timer = Timer::from_duration(Duration::from_secs(1));
    let timer = handle.insert_source(timer, move |_, (), app| {
        // Fails only if the daemon does not listen any more.
        let _ = app.handle().enable(&token);
        TimeoutAction::Drop
    });
    if timer.is_ok() {
        PostAction::Disable
    } else {
        PostAction::Continue
    }
}

/// Reads a request, and passes it on once it is complete.
fn receive(
    stream: UnixStream,
    client: Rc<()>,
    handle: &LoopHandle<'static, App>,
) -> Result<(), String> {
    stream.set_nonblocking(true).map_err(|e| e.to_string())?;
    let mut line = Vec::new();
    let limit = Rc::new(Cell::new(None));
    let own_limit = limit.clone();
    let source = Generic::new(stream, Interest::READ, Mode::Level);
    let token = handle.insert_source(source, move |_, stream, app: &mut App| {
        let _counted = &client;
        let is_open = read(&mut &**stream, &mut line);
        let is_short = line.len() <= message::MAX_BYTES;
        let is_complete = line.last() == Some(&b'\n');
        if is_open && is_short && !is_complete {
            return Ok(PostAction::Continue);
        }
        if let Some(limit) = own_limit.take() {
            app.handle().remove(limit);
        }
        if is_complete && is_short {
            // An error here would end the whole event loop.
            match stream.try_clone().map(Client) {
                Ok(client) => match message::decode(&line) {
                    Ok(request) => app.serve(client, request),
                    Err(error) => client.fail(&error),
                },
                Err(error) => log(&format!("cannot answer a command: {error}")),
            }
        }
        Ok(PostAction::Remove)
    });
    let token = token.map_err(|error| error.to_string())?;
    let late = handle.insert_source(Timer::from_duration(PATIENCE), move |_, (), app| {
        app.handle().remove(token);
        TimeoutAction::Drop
    });
    match late {
        Ok(late) => limit.set(Some(late)),
        Err(error) => {
            handle.remove(token);
            return Err(error.to_string());
        }
    }
    Ok(())
}

/// Reads what has arrived, up to one byte more than is allowed. Returns false when no more
/// can follow.
fn read(stream: &mut impl Read, line: &mut Vec<u8>) -> bool {
    let mut buffer = [0; 4096];
    while line.len() <= message::MAX_BYTES {
        let room = message::MAX_BYTES + 1 - line.len();
        let end = room.min(buffer.len());
        match stream.read(&mut buffer[..end]) {
            Ok(0) => return false,
            Ok(count) => line.extend_from_slice(&buffer[..count]),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return error.kind() == ErrorKind::WouldBlock,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_needs_a_plain_name_and_a_private_directory() {
        let dir = std::env::temp_dir().join(format!("znip-session-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let is_ok = |dir: &Path, display: &str| {
            Session::new(Some(dir.as_os_str()), Some(OsStr::new(display))).is_ok()
        };
        fs::set_permissions(&dir, Permissions::from_mode(0o700)).unwrap();
        assert!(is_ok(&dir, "wayland-1"));
        for display in ["", ".", "..", "/tmp/x", "../x", "a/b"] {
            assert!(!is_ok(&dir, display), "{display}");
        }
        assert!(Session::new(None, Some(OsStr::new("x"))).is_err());
        assert!(Session::new(Some(dir.as_os_str()), None).is_err());
        assert!(!is_ok(Path::new("relative"), "wayland-1"));
        for mode in [0o750, 0o701, 0o777] {
            fs::set_permissions(&dir, Permissions::from_mode(mode)).unwrap();
            assert!(!is_ok(&dir, "wayland-1"), "{mode:o}");
        }
        fs::remove_dir(&dir).unwrap();
    }
}
