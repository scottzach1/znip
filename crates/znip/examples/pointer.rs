//! A mouse for the tests. Reads `move X Y`, `press`, `release`, `right` for a click and
//! `wheel` with steps upwards from its input, and prints a line when the compositor has
//! done it. Sees only the first monitor, except with `over X Y WIDTH HEIGHT`, a place on
//! all of them together, which have that size. It has a keyboard too: `escape`, or `key`,
//! `control`, `down` and `up` with a number.

use std::error::Error;
use std::fs::File;
use std::os::fd::AsFd;
use std::time::Instant;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_keyboard::{KeyState, KeymapFormat};
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_pointer::{Axis, AxisSource, ButtonState};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;
const ESCAPE: u32 = 1;
/// Its bit among the modifiers.
const CONTROL: u32 = 4;
/// The smallest layout that Sway accepts.
const KEYS: &str = "xkb_keymap {
    xkb_keycodes { include \"evdev\" };
    xkb_types { include \"complete\" };
    xkb_compat { include \"complete\" };
    xkb_symbols { include \"pc+us\" };
};
\0";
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
    let everywhere = pointers.create_virtual_pointer(None, &queue, ());
    let keyboards: ZwpVirtualKeyboardManagerV1 = globals.bind(&queue, 1..=1, ())?;
    let seat: WlSeat = globals.bind(&queue, 1..=1, ())?;
    let keyboard = keyboards.create_virtual_keyboard(&seat, &queue, ());
    let keys = std::env::temp_dir().join(format!("znip-keys-{}", std::process::id()));
    std::fs::write(&keys, KEYS)?;
    let file = File::open(&keys)?;
    std::fs::remove_file(keys)?;
    let len = u32::try_from(KEYS.len())?;
    keyboard.keymap(KeymapFormat::XkbV1.into(), file.as_fd(), len);
    events.roundtrip(&mut App)?;
    let start = Instant::now();
    for line in std::io::stdin().lines() {
        let line = line?;
        let time = u32::try_from(start.elapsed().as_millis())?;
        let words: Vec<_> = line.split(' ').collect();
        match words[..] {
            ["move", x, y] => {
                pointer.motion_absolute(time, x.parse()?, y.parse()?, SIZE.0, SIZE.1);
            }
            ["over", x, y, width, height] => {
                let (width, height) = (width.parse()?, height.parse()?);
                everywhere.motion_absolute(time, x.parse()?, y.parse()?, width, height);
                everywhere.frame();
            }
            ["press"] => pointer.button(time, LEFT, ButtonState::Pressed),
            ["release"] => pointer.button(time, LEFT, ButtonState::Released),
            ["right"] => {
                pointer.button(time, RIGHT, ButtonState::Pressed);
                pointer.frame();
                pointer.button(time, RIGHT, ButtonState::Released);
            }
            // Steps of its wheel, upwards.
            ["wheel", steps] => {
                let steps: i32 = steps.parse()?;
                pointer.axis_source(AxisSource::Wheel);
                pointer.axis_discrete(time, Axis::VerticalScroll, f64::from(-15 * steps), -steps);
            }
            ["escape"] => press(&keyboard, time, ESCAPE),
            // By the number of the key.
            ["key", key] => press(&keyboard, time, key.parse()?),
            ["down", key] => keyboard.key(time, key.parse()?, KeyState::Pressed.into()),
            ["up", key] => keyboard.key(time, key.parse()?, KeyState::Released.into()),
            ["control", key] => {
                keyboard.modifiers(CONTROL, 0, 0, 0);
                press(&keyboard, time, key.parse()?);
                keyboard.modifiers(0, 0, 0, 0);
            }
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

fn press(keyboard: &ZwpVirtualKeyboardV1, time: u32, key: u32) {
    for state in [KeyState::Pressed, KeyState::Released] {
        keyboard.key(time, key, state.into());
    }
}

delegate_noop!(App: ignore WlOutput);
delegate_noop!(App: ZwlrVirtualPointerV1);
delegate_noop!(App: ZwlrVirtualPointerManagerV1);
delegate_noop!(App: ignore WlSeat);
delegate_noop!(App: ZwpVirtualKeyboardV1);
delegate_noop!(App: ZwpVirtualKeyboardManagerV1);
