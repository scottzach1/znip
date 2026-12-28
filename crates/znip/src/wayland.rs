//! The connection to the compositor: what it offers, its monitors, and the windows.

use crate::clipboard::Clipboard;
use crate::card_view::Wish;
use crate::daemon::App;
use crate::select_view::Keys;
use crate::session::Session;
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::foreign_toplevel_list::{
    ForeignToplevelList, ForeignToplevelListHandler,
};
use smithay_client_toolkit::output::{OutputHandler, OutputInfo, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::pointer::cursor_shape::CursorShapeManager;
use smithay_client_toolkit::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::wlr_layer::{
    LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_dispatch2, delegate_registry, registry_handlers};
use std::os::unix::net::UnixStream;
use tiny_skia::Pixmap;
use wayland_client::globals::{BindError, GlobalList, registry_queue_init};
use wayland_client::protocol::wl_data_device::WlDataDevice;
use wayland_client::protocol::wl_data_device_manager::WlDataDeviceManager;
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::protocol::wl_keyboard::WlKeyboard;
use wayland_client::protocol::wl_output::{Transform, WlOutput};
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_shm;
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, EventQueue, Proxy, QueueHandle};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_device_v1::ExtDataControlDeviceV1;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1;
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1;
use wayland_protocols::ext::image_capture_source::v1::client::ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1;
use wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1;
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1;
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    Shape, WpCursorShapeDeviceV1,
};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use znip_core::geometry::Size;

/// A monitor, with what is known about it.
pub type Monitor = (WlOutput, OutputInfo);

pub struct Wayland {
    pub queue: QueueHandle<App>,
    pub shm: Shm,
    pub captures: ExtImageCopyCaptureManagerV1,
    pub output_sources: ExtOutputImageCaptureSourceManagerV1,
    /// Missing in compositors that can only capture monitors.
    pub window_sources: Option<ExtForeignToplevelImageCaptureSourceManagerV1>,
    pub compositor: CompositorState,
    pub layers: LayerShell,
    pub subcompositor: WlSubcompositor,
    /// This and `pixels` are only needed to select and to record.
    pub viewports: Option<WpViewporter>,
    pub pixels: Option<WpSinglePixelBufferManagerV1>,
    /// Without it the pointer keeps the look that it had before.
    cursors: Option<CursorShapeManager>,
    pub seats: SeatState,
    pub clipboard: Option<ExtDataControlManagerV1>,
    pub clipboard_device: Option<ExtDataControlDeviceV1>,
    pub drags: Option<WlDataDeviceManager>,
    pub drag_device: Option<WlDataDevice>,
    /// Something that is dragged over a card.
    pub drag_offer: Option<WlDataOffer>,
    pointer: Option<Pointer>,
    registry: RegistryState,
    outputs: OutputState,
    windows: ForeignToplevelList,
}

struct Pointer {
    pointer: WlPointer,
    shape: Option<WpCursorShapeDeviceV1>,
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
            captures: globals.bind(&queue, 1..=1, Silent)?,
            output_sources: globals.bind(&queue, 1..=1, Silent)?,
            window_sources: globals.bind(&queue, 1..=1, Silent).ok(),
            compositor: CompositorState::bind(globals, &queue)?,
            layers: LayerShell::bind(globals, &queue)?,
            subcompositor: globals.bind(&queue, 1..=1, Silent)?,
            viewports: globals.bind(&queue, 1..=1, Silent).ok(),
            pixels: globals.bind(&queue, 1..=1, Silent).ok(),
            cursors: CursorShapeManager::bind(globals, &queue).ok(),
            seats: SeatState::new(globals, &queue),
            clipboard: globals.bind(&queue, 1..=1, Clipboard).ok(),
            clipboard_device: None,
            // Before this version nobody says whether a drop has worked.
            drags: globals.bind(&queue, 3..=3, Silent).ok(),
            drag_device: None,
            drag_offer: None,
            pointer: None,
            registry: RegistryState::new(globals),
            outputs: OutputState::new(globals, &queue),
            windows: ForeignToplevelList::new(globals, &queue),
            queue,
        })
    }

    /// The monitors that are fully known.
    pub fn outputs(&self) -> impl Iterator<Item = Monitor> {
        let outputs = self.outputs.outputs();
        outputs.filter_map(|output| self.outputs.info(&output).map(|info| (output, info)))
    }

    /// For the small pictures of cards, which can move to any monitor.
    pub fn largest_scale(&self) -> u32 {
        let scales = self.outputs().map(|(_, info)| info.scale_factor);
        scales.max().unwrap_or(1).clamp(1, 4).unsigned_abs()
    }

    /// The keyboard of the first seat, if it has one.
    pub fn keyboard(&self, keys: Keys) -> Option<WlKeyboard> {
        let seat = self.seats.seats().next()?;
        let info = self.seats.info(&seat)?;
        info.has_keyboard
            .then(|| seat.get_keyboard(&self.queue, keys))
    }

    /// The window that zbspwm means with `identifier`.
    pub fn window(&self, identifier: &str) -> Option<&ExtForeignToplevelHandleV1> {
        self.windows.toplevels().iter().find(|window| {
            let info = self.windows.info(window);
            info.is_some_and(|info| info.identifier == identifier)
        })
    }
}

/// Marks Wayland objects without events that matter.
pub struct Silent;

impl<Object: Proxy> Dispatch2<Object, App> for Silent {
    fn event(
        &self,
        _: &mut App,
        _: &Object,
        _: Object::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.wayland.registry
    }
    registry_handlers![OutputState, SeatState];
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: i32,
    ) {
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        self.view.closed(layer);
        self.on_select_closed(layer);
        self.on_record_closed(layer);
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let (width, height) = configure.new_size;
        let size = Size { width, height };
        if !self.on_select_configured(layer, size) && !self.on_record_configured(layer, size) {
            self.view.configured(layer, size);
        }
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.wayland.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
    fn new_capability(
        &mut self,
        _: &Connection,
        queue: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard {
            self.on_keyboard();
        }
        let wayland = &mut self.wayland;
        if capability != Capability::Pointer || wayland.pointer.is_some() {
            return;
        }
        if let Ok(pointer) = wayland.seats.get_pointer(queue, &seat) {
            let cursors = wayland.cursors.as_ref();
            let shape = cursors.map(|cursors| cursors.get_shape_device(&pointer, queue));
            wayland.pointer = Some(Pointer { pointer, shape });
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer
            && let Some(Pointer { pointer, shape }) = self.wayland.pointer.take()
        {
            if let Some(shape) = shape {
                shape.destroy();
            }
            pointer.release();
            self.view.pointer_gone();
            self.on_pointer_gone();
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {
        // The next drag makes another one.
        if let Some(device) = self.wayland.drag_device.take() {
            device.release();
        }
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            let mut view = self.select_view();
            let is_selecting = view.as_ref().is_some_and(|v| v.has(&event.surface));
            let choice = view.as_mut().and_then(|view| view.on_pointer(event));
            if let PointerEventKind::Enter { serial } = event.kind
                && let Some(Pointer {
                    shape: Some(shape), ..
                }) = &self.wayland.pointer
            {
                let look = if is_selecting {
                    Shape::Crosshair
                } else if self.is_camera(&event.surface) {
                    Shape::Grab
                } else if self.is_frame(&event.surface) {
                    Shape::Move
                } else {
                    Shape::Default
                };
                shape.set_shape(serial, look);
            }
            if let Some(choice) = choice {
                self.choose(choice);
            }
            self.on_record_pointer(event);
            let now = self.now();
            match self.view.on_pointer(event, now) {
                Some(Wish::Click(card, action)) => {
                    let effects = self.cards.act(card, action, now);
                    self.carry_out(effects);
                }
                Some(Wish::Drag { card, serial }) => self.drag(card, serial, &event.surface),
                None => {}
            }
        }
    }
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

/// Puts a picture on a surface.
pub fn show(
    surface: &WlSurface,
    pool: &mut SlotPool,
    picture: &Pixmap,
    scale: u32,
) -> Result<(), String> {
    let side = |length: u32| i32::try_from(length).map_err(|error| error.to_string());
    let (width, height) = (side(picture.width())?, side(picture.height())?);
    let format = wl_shm::Format::Argb8888;
    let buffer = pool.create_buffer(width, height, width * 4, format);
    let (buffer, canvas) = buffer.map_err(|error| error.to_string())?;
    let pixels = canvas.as_chunks_mut::<4>().0.iter_mut();
    for (to, &[red, green, blue, alpha]) in pixels.zip(picture.data().as_chunks::<4>().0) {
        *to = [blue, green, red, alpha];
    }
    surface.set_buffer_scale(side(scale)?);
    buffer
        .attach_to(surface)
        .map_err(|error| error.to_string())?;
    surface.damage_buffer(0, 0, width, height);
    surface.commit();
    Ok(())
}
