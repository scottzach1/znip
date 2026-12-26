//! A mouse for the tests. Reads `move X Y`, `press` and `release` from its input, and
//! prints a line when the compositor has done it. Sees only the first monitor.

use std::error::Error;
use std::time::Instant;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_pointer::ButtonState;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

const LEFT: u32 = 0x110;
/// The size of the first monitor of the tests.
const SIZE: (u32, u32) = (641, 360);

struct App;

fn main() -> Result<(), Box<dyn Error>> {
    let connection = Connection::connect_to_env()?;
    let (globals, mut events) = registry_queue_init::<App>(&connection)?;
    let queue = events.handle();
    let output: WlOutput = globals.bind(&queue, 1..=1, ())?;
    let pointers: ZwlrVirtualPointerManagerV1 = globals.bind(&queue, 2..=2, ())?;
    let pointer = pointers.create_virtual_pointer_with_output(None, Some(&output), &queue, ());
    let start = Instant::now();
    for line in std::io::stdin().lines() {
        let line = line?;
        let time = u32::try_from(start.elapsed().as_millis())?;
        let words: Vec<_> = line.split(' ').collect();
        match words[..] {
            ["move", x, y] => {
                pointer.motion_absolute(time, x.parse()?, y.parse()?, SIZE.0, SIZE.1);
            }
            ["press"] => pointer.button(time, LEFT, ButtonState::Pressed),
            ["release"] => pointer.button(time, LEFT, ButtonState::Released),
            _ => return Err("unknown action".into()),
        }
        pointer.frame();
        events.roundtrip(&mut App)?;
        println!();
    }
    Ok(())
}

impl Dispatch<WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(App: ignore WlOutput);
delegate_noop!(App: ZwlrVirtualPointerV1);
delegate_noop!(App: ZwlrVirtualPointerManagerV1);
