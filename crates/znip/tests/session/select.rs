//! Clicking a window or dragging over a part of the screen, with one command. The first
//! window covers the screen, and the second one floats above its middle.

use crate::picture::{RED, WHITE, is_dark, read};
use crate::sway::{FIRST, Started, Sway, wait_for};
use crate::zbspwm::placements;
use std::time::{Duration, Instant};

/// The line around a window.
fn is_blue([red, green, blue]: [u8; 3]) -> bool {
    red < 100 && (100..160).contains(&green) && blue > 250
}

/// Starts it with the pointer on the lower window.
fn select(sway: &mut Sway) -> Started {
    let zbspwm = sway.stand_in(placements(sway));
    let command = sway.start_znip("select --save");
    assert_eq!(zbspwm.join().unwrap(), "query\0--placements\0");
    // Sway only tells where the pointer is once it moves.
    wait_for("window below the pointer", || {
        sway.mouse(&["move 11 10", "move 10 10"]);
        let look = sway.look();
        is_blue(look.at(1, 1)) && look.at(20, 20) == RED
    });
    command
}

#[test]
#[ignore = "needs sway"]
fn a_click_captures_the_window() {
    let mut sway = Sway::with_two_windows();
    let command = select(&mut sway);
    sway.mouse(&["move 210 110"]);
    wait_for("window above", || {
        let look = sway.look();
        is_blue(look.at(201, 101)) && look.at(210, 110) == RED && is_dark(look.at(20, 20))
    });
    // A hand is never quite still.
    sway.mouse(&["press", "move 216 113", "release"]);
    let output = command.done().succeeds();
    assert!(output.contains("/above_20"), "{output}");
    let saved = read(&output);
    assert_eq!((saved.width, saved.height), (200, 100));
    saved.has_window(0, 0, 200, 100);
    wait_for("end", || sway.look().at(20, 20) == RED);
    let command = select(&mut sway);
    sway.mouse(&["press", "release"]);
    let output = command.done().succeeds();
    assert!(output.contains("/below_20"), "{output}");
    // By itself, so without the one above it.
    read(&output).has_window(0, 0, 641, 360);
}

#[test]
#[ignore = "needs sway"]
fn a_drag_captures_a_region_or_snaps_to_a_window() {
    let mut sway = Sway::with_two_windows();
    let command = select(&mut sway);
    sway.mouse(&["move 100 50", "press", "move 199 99"]);
    wait_for("region", || {
        let look = sway.look();
        look.at(99, 49) == WHITE && look.at(110, 60) == RED && is_dark(look.at(20, 20))
    });
    sway.mouse(&["release"]);
    let output = command.done().succeeds();
    assert!(output.contains("/region_20"), "{output}");
    let saved = read(&output);
    assert_eq!((saved.width, saved.height), (100, 50));

    // Nearly around the one above, and there and back again.
    let command = select(&mut sway);
    sway.mouse(&["move 193 95", "press", "move 405 203"]);
    let is_window = |sway: &Sway| {
        let look = sway.look();
        is_blue(look.at(201, 101)) && is_dark(look.at(196, 97)) && look.at(210, 110) == RED
    };
    wait_for("window", || is_window(&sway));
    sway.mouse(&["move 450 203"]);
    wait_for("region again", || {
        let look = sway.look();
        look.at(192, 94) == WHITE && look.at(196, 97) == RED
    });
    sway.mouse(&["move 396 206"]);
    wait_for("window", || is_window(&sway));
    sway.mouse(&["release"]);
    let output = command.done().succeeds();
    assert!(output.contains("/above_20"), "{output}");
    let saved = read(&output);
    assert_eq!((saved.width, saved.height), (200, 100));

    // A thin line is neither.
    let command = select(&mut sway);
    sway.mouse(&["move 100 50", "press", "move 180 51", "release"]);
    sway.mouse(&["escape"]);
    command.done().fails(3, "");
}

#[test]
#[ignore = "needs sway"]
fn without_zbspwm_it_still_drags() {
    let mut sway = Sway::with_two_windows();
    // With znip running already, or it would still be starting.
    sway.znip("screen").succeeds();
    drags(&mut sway);
    // One that accepts and never answers must not hold up the picture for long.
    let _zbspwm = sway.stand_in_silently();
    let start = Instant::now();
    drags(&mut sway);
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[test]
#[ignore = "needs sway"]
fn it_fails_at_once_if_the_last_monitor_goes() {
    let sway = Sway::with_two_windows();
    let zbspwm = sway.stand_in_silently();
    let command = sway.start_znip("select");
    // It asks for the windows, and has seen the monitor before that.
    let _question = zbspwm.accept().unwrap();
    let start = Instant::now();
    sway.tell(&format!("output {FIRST} disable"));
    command.done().fails(1, "there is no monitor");
    assert!(start.elapsed() < Duration::from_secs(3));
}

fn drags(sway: &mut Sway) {
    let command = sway.start_znip("select --save");
    wait_for("dark screen", || is_dark(sway.look().at(20, 20)));
    sway.mouse(&["move 210 110", "press", "release"]);
    sway.mouse(&["move 100 50", "press", "move 199 99", "release"]);
    let output = command.done().succeeds();
    assert!(output.contains("/region_20"), "{output}");
}
