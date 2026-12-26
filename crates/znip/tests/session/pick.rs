//! Picking a window with a mouse. The first one covers the screen, and the second one
//! floats above its middle.

use crate::capture::read;
use crate::sway::{FIRST, SECOND, Started, Sway, wait_for};
use serde_json::{Value, json};

const RED: [u8; 3] = [255, 0, 0];

/// zbspwm's answer about the windows of Sway, from the bottom to the top.
pub fn placements(sway: &Sway) -> Vec<u8> {
    let entries: Vec<Value> = sway
        .windows_on_screen()
        .iter()
        .map(|window| {
            json!({
                "identifier": window["foreign_toplevel_identifier"],
                "className": window["app_id"],
                "rectangle": window["rect"],
                "borderWidth": 0,
            })
        })
        .collect();
    json!(entries).to_string().into_bytes()
}

pub fn open() -> Sway {
    let mut sway = Sway::start();
    sway.open("below");
    sway.open("above");
    sway.tell("floating enable, resize set 200 100, move position 200 100");
    sway.wait_for_size(200, 100);
    // Outside of both, once the lower one is not in the list.
    sway.mouse(&["move 10 10"]);
    sway
}

fn pick(sway: &Sway, options: &str) -> Started {
    let zbspwm = sway.stand_in(placements(sway));
    let command = sway.start_znip(&format!("window --pick {options}"));
    assert_eq!(zbspwm.join().unwrap(), "query\0--placements\0");
    command
}

/// Waits until the lower window is lighter. Sway only tells where the pointer is once it
/// moves.
fn wait_for_highlight(sway: &mut Sway) {
    wait_for("highlight", || {
        sway.mouse(&["move 11 10", "move 10 10"]);
        let [red, green, blue] = sway.look().at(20, 20);
        red < 250 && green > 5 && blue > 20
    });
}

#[test]
#[ignore = "needs sway"]
fn the_window_below_the_pointer_is_captured() {
    let mut sway = open();
    let command = pick(&sway, "--save");
    wait_for_highlight(&mut sway);
    // Not on the one above it.
    let look = sway.look();
    assert_eq!(look.at(210, 110), RED);
    assert_ne!(look.at(150, 110), RED);
    sway.mouse(&["move 210 110"]);
    wait_for("highlight of the other", || {
        let look = sway.look();
        look.at(20, 20) == RED && look.at(210, 110) != RED
    });
    // Up on another one than down is no choice.
    sway.mouse(&["press", "move 10 10", "release", "move 210 110"]);
    sway.mouse(&["press", "release"]);
    let output = command.done().succeeds();
    assert!(output.contains("/above_20"), "{output}");
    let saved = read(&output);
    assert_eq!((saved.width, saved.height), (200, 100));
    saved.has_window(0, 0, 200, 100);
    wait_for("no highlight", || sway.look().at(210, 110) == RED);

    let command = pick(&sway, "--save");
    wait_for_highlight(&mut sway);
    sway.mouse(&["press", "release"]);
    let output = command.done().succeeds();
    assert!(output.contains("/below_20"), "{output}");
    read(&output).has_window(0, 0, 641, 360);
}

#[test]
#[ignore = "needs sway"]
fn picking_without_a_monitor_fails() {
    let sway = open();
    // With znip running already, or it would still be starting.
    sway.znip("screen").succeeds();
    let zbspwm = sway.stand_in(placements(&sway));
    sway.tell(&format!("output {FIRST} disable"));
    sway.znip("window --pick").fails(1, "there is no monitor");
    zbspwm.join().unwrap();
    sway.tell(&format!("output {FIRST} enable"));
    wait_for("monitor", || sway.znip("screen").is_ok());
}

#[test]
#[ignore = "needs sway"]
fn picking_can_fail_or_be_cancelled() {
    let mut sway = open();
    for action in ["escape", "right"] {
        let command = pick(&sway, "");
        wait_for_highlight(&mut sway);
        sway.mouse(&[action]);
        command.done().fails(3, "");
        wait_for("no highlight", || sway.look().at(20, 20) == RED);
    }
    // One that closes meanwhile.
    let command = pick(&sway, "");
    wait_for_highlight(&mut sway);
    sway.close_windows();
    sway.mouse(&["press", "release"]);
    command.done().fails(1, "does not know that window");
    pick(&sway, "").done().fails(1, "no window to pick");

    let old = b"\x07query: Unknown or unsupported option: '--placements'.\n";
    let zbspwm = sway.stand_in(old.to_vec());
    sway.znip("window --pick").fails(1, "too old");
    zbspwm.join().unwrap();
    assert!(sway.kept().is_empty());
}

#[test]
#[ignore = "needs sway"]
fn a_window_on_another_monitor_can_be_picked() {
    let mut sway = open();
    sway.plug_in("resolution 1000x700 scale 2 position 641 0");
    sway.open("other");
    let command = pick(&sway, "--save");
    wait_for("highlight", || {
        sway.mouse(&["over 700 20 1141 360", "over 701 20 1141 360"]);
        sway.look_at(SECOND).at(80, 80) != RED
    });
    // Only there.
    assert_eq!(sway.look().at(20, 20), RED);
    sway.mouse(&["press", "release"]);
    let output = command.done().succeeds();
    assert!(output.contains("/other_20"), "{output}");
    // wlroots captures windows without the scale.
    let saved = read(&output);
    assert_eq!((saved.width, saved.height), (500, 350));
}
