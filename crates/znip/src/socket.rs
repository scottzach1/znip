//! How commands reach the daemon: one line of JSON each way, over a socket that only
//! the user can open.

use crate::daemon::App;
use crate::log::log;
use crate::session::Session;
use calloop::generic::Generic;
use calloop::timer::{TimeoutAction, Timer};
use calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken};
use std::cell::Cell;
use std::fs::{self, Permissions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::rc::Rc;
use std::time::Duration;
use znip_core::message::{self, Done, Failure, Reply};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How long a command may take to send its request.
const PATIENCE: Duration = Duration::from_secs(2);
/// How many commands may be sending their request. Any more are turned away, so that
/// they cannot use up all files or time.
const MAX_CLIENTS: usize = 32;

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
