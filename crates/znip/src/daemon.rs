//! The background process.

use crate::socket::{self, Client, Session};
use crate::wayland;
use calloop::{EventLoop, LoopHandle};
use calloop_wayland_source::WaylandSource;
use std::fs::OpenOptions;
use std::io::IsTerminal;
use znip_core::message::{Done, Failure, Request};

pub struct App {
    handle: LoopHandle<'static, App>,
    /// Whoever asked the daemon to end. They are told once it has.
    quitting: Vec<Client>,
}

/// Runs until `znip quit` or the end of the compositor. Returns at once if there is
/// another daemon.
pub fn run(session: &Session) -> Result<(), String> {
    let Some(lock) = session.lock()? else {
        // Not into the log, which belongs to the other one.
        if std::io::stderr().is_terminal() {
            eprintln!("znip: the background process is already there");
        }
        return Ok(());
    };
    // Only what this daemon says matters from now on.
    let _ = OpenOptions::new()
        .write(true)
        .open(session.log())
        .and_then(|log| log.set_len(0));
    let (connection, _globals, queue) = wayland::connect(session)?;
    let mut event_loop: EventLoop<App> = EventLoop::try_new().map_err(|e| e.to_string())?;
    let handle = event_loop.handle();
    WaylandSource::new(connection, queue)
        .insert(handle.clone())
        .map_err(|error| error.to_string())?;
    // Last, so that nobody reaches a daemon that cannot start.
    let listener = socket::listen(session, &handle)?;
    let mut app = App {
        handle: handle.clone(),
        quitting: Vec::new(),
    };
    let mut result = Ok(());
    while app.quitting.is_empty() && result.is_ok() {
        result = event_loop.dispatch(None, &mut app);
    }
    if let Err(error) = std::fs::remove_file(session.socket()) {
        eprintln!("znip: cannot remove the socket: {error}");
    }
    drop(lock);
    // Only now, as this also tells commands that are still in line that it has ended.
    handle.remove(listener);
    for client in app.quitting {
        client.reply(Ok(Done::default()));
    }
    result.map_err(|error| format!("lost the compositor: {error}"))
}

impl App {
    pub fn handle(&self) -> &LoopHandle<'static, App> {
        &self.handle
    }

    /// Does what a command asks for, and answers when it is done.
    pub fn serve(&mut self, client: Client, request: Request) {
        match request {
            Request::Capture(_) => {
                client.reply(Err(Failure::Failed("znip cannot capture yet".into())));
            }
            Request::Clear => client.reply(Ok(Done::default())),
            Request::Quit => self.quitting.push(client),
        }
    }
}
