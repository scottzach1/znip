//! A program for the tests that asks for the picture in the clipboard again and again, and
//! never reads it. Usage: greedy COUNT [broken]
//!
//! With `broken` it sends something that cannot be written to, so that every one fails.

use std::error::Error;
use std::io::Read;
use std::os::fd::AsFd;
use std::sync::Arc;
use wayland_client::backend::ObjectData;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_device_v1::{
    self as device, ExtDataControlDeviceV1,
};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_offer_v1::ExtDataControlOfferV1;

#[derive(Default)]
struct App {
    offer: Option<ExtDataControlOfferV1>,
}

fn main() -> Result<(), Box<dyn Error>> {
    let count: u32 = std::env::args()
        .nth(1)
        .ok_or("usage: greedy COUNT")?
        .parse()?;
    let connection = Connection::connect_to_env()?;
    let (globals, mut events) = registry_queue_init::<App>(&connection)?;
    let queue = events.handle();
    let manager: ExtDataControlManagerV1 = globals.bind(&queue, 1..=1, ())?;
    let seat: WlSeat = globals.bind(&queue, 1..=1, ())?;
    let _device = manager.get_data_device(&seat, &queue, ());
    let mut app = App::default();
    events.roundtrip(&mut app)?;
    let offer = app.offer.take().ok_or("nothing was copied")?;
    let (from, to) = std::io::pipe()?;
    let is_broken = std::env::args().nth(2).is_some();
    let to = if is_broken { from.as_fd() } else { to.as_fd() };
    for done in 0..count {
        offer.receive("image/png".into(), to);
        // Only so many files fit into one message.
        if done % 20 == 0 {
            events.roundtrip(&mut app)?;
        }
    }
    events.roundtrip(&mut app)?;
    println!("done");
    // Keeps the pipe until the test is over.
    std::io::stdin().read_to_end(&mut Vec::new())?;
    Ok(())
}

impl Dispatch<ExtDataControlDeviceV1, ()> for App {
    fn event(
        app: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: device::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let device::Event::Selection { id } = event {
            app.offer = id;
        }
    }

    fn event_created_child(_: u16, queue: &QueueHandle<Self>) -> Arc<dyn ObjectData> {
        queue.make_data::<ExtDataControlOfferV1, _>(())
    }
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

delegate_noop!(App: ignore WlSeat);
delegate_noop!(App: ignore ExtDataControlOfferV1);
delegate_noop!(App: ExtDataControlManagerV1);
