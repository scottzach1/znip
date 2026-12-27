//! A window for the tests, with another colour in each quarter: red and green above,
//! blue and white below. Prints its size whenever the compositor has it, and
//! `enter` and `click` to the errors when the mouse does that. With the last two, it takes
//! what is dropped on it as that type, and writes it into a file.
//! Usage: window APP_ID [FILE TYPE]

use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::xdg::XdgShell;
use smithay_client_toolkit::shell::xdg::window::{
    Window, WindowConfigure, WindowDecorations, WindowHandler,
};
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_dispatch2, delegate_registry, registry_handlers};
use std::error::Error;
use std::io::Read;
use std::os::fd::AsFd;
use std::sync::Arc;
use wayland_client::backend::ObjectData;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface};
use wayland_client::{Connection, Proxy, QueueHandle};

struct App {
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    pointer: Option<wl_pointer::WlPointer>,
    shm: Shm,
    pool: SlotPool,
    window: Window,
    is_closed: bool,
    /// The type that it takes.
    wanted: Option<String>,
    offer: Option<WlDataOffer>,
    /// Let go over it.
    dropped: Option<WlDataOffer>,
    drawn: Option<(u32, u32)>,
}

fn main() -> Result<(), Box<dyn Error>> {
    let app_id = std::env::args().nth(1).ok_or("usage: window APP_ID")?;
    let connection = Connection::connect_to_env()?;
    let (globals, mut events) = registry_queue_init(&connection)?;
    let queue = events.handle();
    let compositor = CompositorState::bind(&globals, &queue)?;
    let shell = XdgShell::bind(&globals, &queue)?;
    let shm = Shm::bind(&globals, &queue)?;
    let surface = compositor.create_surface(&queue);
    let window = shell.create_window(surface, WindowDecorations::None, &queue);
    window.set_app_id(app_id);
    window.commit();
    let mut app = App {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &queue),
        seats: SeatState::new(&globals, &queue),
        pointer: None,
        pool: SlotPool::new(4, &shm)?,
        shm,
        window,
        is_closed: false,
        wanted: std::env::args().nth(3),
        offer: None,
        dropped: None,
        drawn: None,
    };
    let drags: WlDataDeviceManager = globals.bind(&queue, 3..=3, Drags)?;
    let seat: wl_seat::WlSeat = globals.bind(&queue, 1..=1, Drags)?;
    let _device = drags.get_data_device(&seat, &queue, Drags);
    while !app.is_closed {
        events.blocking_dispatch(&mut app)?;
        if let Some((width, height)) = app.drawn.take() {
            events.roundtrip(&mut app)?;
            println!("{width} {height}");
        }
        if let (Some(offer), Some(wanted)) = (app.dropped.take(), &app.wanted) {
            let (mut from, to) = std::io::pipe()?;
            offer.receive(wanted.clone(), to.as_fd());
            drop(to);
            connection.flush()?;
            let mut bytes = Vec::new();
            from.read_to_end(&mut bytes)?;
            let file = std::env::args().nth(2).ok_or("no file")?;
            std::fs::write(format!("{file}.part"), bytes)?;
            std::fs::rename(format!("{file}.part"), file)?;
            offer.finish();
            offer.destroy();
        }
    }
    Ok(())
}

/// Marks the objects for dropping something.
struct Drags;

impl Dispatch2<WlDataDevice, App> for Drags {
    fn event(
        &self,
        app: &mut App,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        match event {
            wl_data_device::Event::Enter {
                serial,
                id: Some(offer),
                ..
            } => {
                offer.accept(serial, app.wanted.clone());
                if app.wanted.is_some() {
                    offer.set_actions(DndAction::Copy, DndAction::Copy);
                }
                eprintln!("dragged");
                app.offer = Some(offer);
            }
            wl_data_device::Event::Leave => {
                if let Some(offer) = app.offer.take() {
                    offer.destroy();
                }
            }
            wl_data_device::Event::Drop => app.dropped = app.offer.take(),
            _ => {}
        }
    }

    fn event_created_child(_: u16, queue: &QueueHandle<App>) -> Arc<dyn ObjectData> {
        queue.make_data::<WlDataOffer, _>(Drags)
    }
}

macro_rules! ignore {
    ($($object:ty),*) => {$(
        impl Dispatch2<$object, App> for Drags {
            fn event(
                &self,
                _: &mut App,
                _: &$object,
                _: <$object as Proxy>::Event,
                _: &Connection,
                _: &QueueHandle<App>,
            ) {
            }
        }
    )*};
}
ignore!(WlDataOffer, WlDataDeviceManager, wl_seat::WlSeat);

impl App {
    fn draw(&mut self, width: u32, height: u32) -> Result<(), Box<dyn Error>> {
        let (columns, rows) = (i32::try_from(width)?, i32::try_from(height)?);
        let format = wl_shm::Format::Xrgb8888;
        let (buffer, pixels) = self
            .pool
            .create_buffer(columns, rows, columns * 4, format)?;
        for (place, pixel) in (0..).zip(pixels.as_chunks_mut::<4>().0) {
            let (is_right, is_below) = (place % width >= width / 2, place / width >= height / 2);
            let colour: u32 = match (is_right, is_below) {
                (false, false) => 0xff0000,
                (true, false) => 0x00ff00,
                (false, true) => 0x0000ff,
                (true, true) => 0xffffff,
            };
            *pixel = colour.to_le_bytes();
        }
        let surface = self.window.wl_surface();
        buffer.attach_to(surface)?;
        surface.damage_buffer(0, 0, columns, rows);
        surface.commit();
        self.drawn = Some((width, height));
        Ok(())
    }
}

impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.is_closed = true;
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &Window,
        configure: WindowConfigure,
        _: u32,
    ) {
        let (width, height) = configure.new_size;
        let side = |length: Option<std::num::NonZeroU32>| length.map_or(200, |l| l.get());
        if let Err(error) = self.draw(side(width), side(height)) {
            eprintln!("cannot draw: {error}");
            self.is_closed = true;
        }
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: i32,
    ) {
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(
        &mut self,
        _: &Connection,
        queue: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seats.get_pointer(queue, &seat).ok();
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer {
            self.pointer = None;
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            match event.kind {
                PointerEventKind::Enter { .. } => eprintln!("enter"),
                PointerEventKind::Release { .. } => eprintln!("click"),
                _ => {}
            }
        }
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
delegate_dispatch2!(App);
