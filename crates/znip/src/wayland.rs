//! The connection to the compositor.

use crate::daemon::App;
use crate::socket::Session;
use std::os::unix::net::UnixStream;
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};

/// Connects by the names in `session`, so that the files are always for the compositor
/// that is captured. `WAYLAND_SOCKET` could name another.
pub fn connect(session: &Session) -> Result<(Connection, GlobalList, EventQueue<App>), String> {
    let error = |error: &dyn std::fmt::Display| format!("cannot reach the compositor: {error}");
    let stream = UnixStream::connect(session.compositor()).map_err(|e| error(&e))?;
    let connection = Connection::from_socket(stream).map_err(|e| error(&e))?;
    let (globals, queue) = registry_queue_init(&connection).map_err(|e| error(&e))?;
    Ok((connection, globals, queue))
}

impl Dispatch<WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
