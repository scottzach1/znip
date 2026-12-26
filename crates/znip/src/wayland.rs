//! The connection to the compositor: what it offers, its monitors, and the windows.

use crate::capture::Captured;
use crate::daemon::App;
use crate::socket::Session;
use smithay_client_toolkit::foreign_toplevel_list::{
    ForeignToplevelList, ForeignToplevelListHandler,
};
use smithay_client_toolkit::output::{OutputHandler, OutputInfo, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_dispatch2, delegate_registry, registry_handlers};
use std::os::unix::net::UnixStream;
use wayland_client::globals::{BindError, GlobalList, registry_queue_init};
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::{Connection, EventQueue, QueueHandle};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1;
use wayland_protocols::ext::image_capture_source::v1::client::ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1;
use wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1;
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1;

pub struct Wayland {
    pub queue: QueueHandle<App>,
    pub shm: Shm,
    pub captures: ExtImageCopyCaptureManagerV1,
    pub output_sources: ExtOutputImageCaptureSourceManagerV1,
    /// Missing in compositors that can only capture monitors.
    pub window_sources: Option<ExtForeignToplevelImageCaptureSourceManagerV1>,
    registry: RegistryState,
    outputs: OutputState,
    windows: ForeignToplevelList,
}

/// Connects by the names in `session`, so that the files are always for the compositor
/// that is captured. `WAYLAND_SOCKET` could name another.
pub fn connect(session: &Session) -> Result<(Connection, EventQueue<App>, Wayland), String> {
    let error = |error: &dyn std::fmt::Display| format!("cannot reach the compositor: {error}");
    let stream = UnixStream::connect(session.compositor()).map_err(|e| error(&e))?;
    let connection = Connection::from_socket(stream).map_err(|e| error(&e))?;
    let (globals, events) = registry_queue_init(&connection).map_err(|e| error(&e))?;
    let wayland = Wayland::new(&globals, events.handle())
        .map_err(|error| format!("the compositor cannot do what znip needs: {error}"))?;
    Ok((connection, events, wayland))
}

impl Wayland {
    fn new(globals: &GlobalList, queue: QueueHandle<App>) -> Result<Self, BindError> {
        Ok(Self {
            shm: Shm::bind(globals, &queue)?,
            captures: globals.bind(&queue, 1..=1, Captured)?,
            output_sources: globals.bind(&queue, 1..=1, Captured)?,
            window_sources: globals.bind(&queue, 1..=1, Captured).ok(),
            registry: RegistryState::new(globals),
            outputs: OutputState::new(globals, &queue),
            windows: ForeignToplevelList::new(globals, &queue),
            queue,
        })
    }

    /// The monitors that are fully known.
    pub fn outputs(&self) -> impl Iterator<Item = (WlOutput, OutputInfo)> {
        let outputs = self.outputs.outputs();
        outputs.filter_map(|output| self.outputs.info(&output).map(|info| (output, info)))
    }

    /// The window that zbspwm means with `identifier`.
    pub fn window(&self, identifier: &str) -> Option<&ExtForeignToplevelHandleV1> {
        self.windows.toplevels().iter().find(|window| {
            let info = self.windows.info(window);
            info.is_some_and(|info| info.identifier == identifier)
        })
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.wayland.registry
    }
    registry_handlers![OutputState];
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.wayland.shm
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.wayland.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
}

impl ForeignToplevelListHandler for App {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelList {
        &mut self.wayland.windows
    }
    fn new_toplevel(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: ExtForeignToplevelHandleV1,
    ) {
    }
    fn update_toplevel(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: ExtForeignToplevelHandleV1,
    ) {
    }
    fn toplevel_closed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: ExtForeignToplevelHandleV1,
    ) {
    }
}

delegate_registry!(App);
delegate_dispatch2!(App);
