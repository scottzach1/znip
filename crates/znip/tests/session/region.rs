//! Selecting a part of the screen with a mouse.

use crate::capture::{Saved, read};
use crate::sway::{FIRST, SECOND, Started, Sway, wait_for};
use std::time::{Duration, Instant};

const RED: [u8; 3] = [255, 0, 0];

fn open() -> Sway {
    let mut sway = Sway::start();
    sway.open("test");
    sway.mouse(&["move 10 10"]);
    sway
}

/// Starts a selection, and waits until the screen is darker.
fn select(sway: &Sway, options: &str) -> Started {
    let command = sway.start_znip(&format!("region {options}"));
    wait_for("selection", || {
        let [red, green, blue] = sway.look().at(20, 20);
        (120..200).contains(&red) && green == 0 && blue == 0
    });
    command
}

fn drag(sway: &mut Sway, from: (usize, usize), to: (usize, usize)) {
    sway.mouse(&[&format!("move {} {}", from.0, from.1), "press"]);
    sway.mouse(&["move 300 170", &format!("move {} {}", to.0, to.1)]);
}

/// Whether `part` is what `whole` has at a place.
fn is_part(whole: &Saved, part: &Saved, x: usize, y: usize) -> bool {
    let len = part.width * 3;
    (0..part.height).all(|row| {
        let from = ((y + row) * whole.width + x) * 3;
        whole.rgb[from..from + len] == part.rgb[row * len..(row + 1) * len]
    })
}

#[test]
#[ignore = "needs sway"]
fn a_region_is_what_was_selected() {
    let mut sway = open();
    let whole = read(&sway.znip("screen --save").succeeds());
    for (from, to) in [((100, 50), (399, 249)), ((399, 249), (100, 50))] {
        let command = select(&sway, "--save");
        drag(&mut sway, from, to);
        // Bright inside, and a line around it.
        wait_for("bright part", || sway.look().at(100, 50) == RED);
        assert_eq!(sway.look().at(99, 49), [255; 3]);
        assert_ne!(sway.look().at(98, 48), RED);
        sway.mouse(&["release"]);
        let output = command.done().succeeds();
        assert!(output.contains("/region_20"), "{output}");
        let part = read(&output);
        assert_eq!((part.width, part.height), (300, 200));
        assert!(is_part(&whole, &part, 100, 50));
        wait_for("end of selection", || sway.look().at(20, 20) == RED);
    }
}

#[test]
#[ignore = "needs sway"]
fn it_shows_what_was_there_before_and_hides_cards() {
    let mut sway = open();
    sway.znip("screen").succeeds();
    // In the red part of the card, over blue.
    let has_card = |sway: &Sway| sway.look().at(76, 230) == RED;
    wait_for("card", || has_card(&sway));
    let command = select(&sway, "--save");
    assert!(!has_card(&sway));
    sway.close_windows();
    drag(&mut sway, (0, 0), (640, 359));
    sway.mouse(&["release"]);
    let part = read(&command.done().succeeds());
    assert_eq!((part.width, part.height), (641, 360));
    part.has_window(0, 0, 641, 360);
    wait_for("card", || has_card(&sway));
}

#[test]
#[ignore = "needs sway"]
fn it_can_be_cancelled() {
    let mut sway = open();
    for action in ["escape", "right"] {
        let command = select(&sway, "");
        // No other capture can start meanwhile, nor does a click end it.
        sway.znip("region").fails(1, "is being selected already");
        sway.mouse(&["press", "release"]);
        sway.mouse(&[action]);
        command.done().fails(3, "");
        wait_for("end of selection", || sway.look().at(20, 20) == RED);
        assert!(sway.kept().is_empty());
    }
    let command = select(&sway, "");
    sway.znip("quit").succeeds();
    command.done().fails(1, "ended");
    assert!(
        sway.notifications()
            .lines()
            .all(|line| { line.contains("is being selected already") || line.contains("ended") })
    );
}

#[test]
#[ignore = "needs sway"]
fn nothing_leaves_a_selection_behind() {
    let mut sway = open();
    // Nobody waits for it any more.
    select(&sway, "").kill();
    wait_for("end of selection", || sway.look().at(20, 20) == RED);
    // Without its daemon it does not start again in another one.
    let command = select(&sway, "");
    std::thread::sleep(Duration::from_millis(600));
    sway.kill_daemon();
    command.done().fails(1, "ended before it was done");
    wait_for("end of selection", || sway.look().at(20, 20) == RED);
    assert_eq!(sway.daemons(), 0);
    // There is no keyboard yet.
    sway = Sway::start();
    sway.open("test");
    let command = select(&sway, "");
    wait_for("end of selection", || {
        sway.mouse(&["escape"]);
        sway.look().at(20, 20) == RED
    });
    command.done().fails(3, "");
}

#[test]
#[ignore = "needs sway"]
fn a_monitor_that_sleeps_holds_nothing_up() {
    let sway = open();
    sway.tell("create_output");
    wait_for("second monitor", || {
        sway.znip("screen --output HEADLESS-2").is_ok()
    });
    sway.tell("output HEADLESS-2 power off");
    let start = Instant::now();
    let command = select(&sway, "");
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    command.kill();
}

#[test]
#[ignore = "needs sway"]
fn a_scaled_or_turned_monitor_gives_the_right_pixels() {
    let mut sway = open();
    // The size of the screen in the pixels of the mouse is always 641 by 360.
    for (scale, transform, width, height) in [
        ("1.25", "normal", 512, 288),
        ("2", "normal", 320, 180),
        ("1", "90", 360, 641),
        ("1.5", "flipped-270", 240, 427),
    ] {
        sway.tell(&format!(
            "output {FIRST} scale {scale} transform {transform}"
        ));
        sway.wait_for_size(width, height);
        let whole = read(&sway.znip("screen --save").succeeds());
        let command = select(&sway, "--save");
        drag(&mut sway, (160, 90), (480, 270));
        sway.mouse(&["release"]);
        let part = read(&command.done().succeeds());
        let near = |at: usize, expected: usize| at.abs_diff(expected) <= 4;
        assert!(near(part.width, whole.width / 2), "{scale} {}", part.width);
        assert!(
            near(part.height, whole.height / 2),
            "{scale} {}",
            part.height
        );
        let mut places = (0..81).map(|n| (whole.width / 4 + n % 9, whole.height / 4 + n / 9));
        assert!(
            places.any(|(x, y)| x >= 4 && y >= 4 && is_part(&whole, &part, x - 4, y - 4)),
            "{scale} {transform}"
        );
    }
}

#[test]
#[ignore = "needs sway"]
fn a_monitor_can_come_and_go() {
    let mut sway = open();
    sway.tell("create_output");
    wait_for("second monitor", || {
        sway.znip("screen --output HEADLESS-2").is_ok()
    });
    sway.znip("clear").succeeds();
    let command = select(&sway, "--save");
    sway.tell("output HEADLESS-2 disable");
    drag(&mut sway, (10, 10), (59, 49));
    sway.mouse(&["release"]);
    let part = read(&command.done().succeeds());
    assert_eq!((part.width, part.height), (50, 40));

    let command = select(&sway, "--save");
    sway.tell(&format!("output {FIRST} disable"));
    command.done().fails(1, "the monitor is gone");
    sway.tell(&format!("output {FIRST} enable"));
    wait_for("monitor", || sway.znip("screen").is_ok());
}

#[test]
#[ignore = "needs sway"]
fn another_monitor_gives_exactly_the_right_pixels() {
    let mut sway = open();
    sway.plug_in("resolution 1000x700 position 641 0");
    sway.open("other");
    // The place of 100 to 299 and 40 to 119 on it.
    for (scale, transform, (width, height), pixels) in [
        ("1", "normal", (1000, 700), (100, 40, 200, 80)),
        ("1.25", "normal", (800, 560), (125, 50, 250, 100)),
        ("2", "normal", (500, 350), (200, 80, 400, 160)),
        ("1.25", "90", (560, 800), (125, 50, 250, 100)),
    ] {
        sway.tell(&format!(
            "output {SECOND} scale {scale} transform {transform}"
        ));
        sway.wait_for_size(width, height);
        let screen = format!("screen --save --output {SECOND}");
        let whole = read(&sway.znip(&screen).succeeds());
        let command = select(&sway, "--save");
        let (width, height) = (641 + width, height.max(360));
        let place = |x: i32, y: i32| format!("over {} {y} {width} {height}", 641 + x);
        sway.mouse(&[&place(99, 39), &place(100, 40), "press"]);
        sway.mouse(&[&place(200, 100), &place(299, 119), "release"]);
        let part = read(&command.done().succeeds());
        let (x, y, width, height) = pixels;
        let name = format!("{scale} {transform}");
        assert_eq!((part.width, part.height), (width, height), "{name}");
        assert!(is_part(&whole, &part, x, y), "{name}");
    }
}
