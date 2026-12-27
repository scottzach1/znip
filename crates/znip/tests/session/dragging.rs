//! Dragging a card into a program.

use crate::hand::{LEFT, TOP, has_first, has_second, kept_picture, open, rest};
use crate::sway::{Sway, wait_for};
use std::time::Duration;

/// Drags the only card over the window and lets it go there.
fn drag(sway: &mut Sway) {
    wait_for("card", || has_first(sway));
    rest(sway);
    pick_up(sway);
    sway.mouse(&["move 420 120", "release"]);
}

/// With the button down, moves the only card over the window.
fn pick_up(sway: &mut Sway) {
    let before = sway.count("dragged");
    sway.mouse(&[&format!("move {} {}", LEFT + 60, TOP + 100), "press"]);
    // In steps, as a hand does.
    for step in 1..=5 {
        sway.mouse(&[&format!(
            "move {} {}",
            LEFT + 60 + step * 60,
            TOP + 100 - step * 20
        )]);
    }
    wait_for("drag", || sway.count("dragged") > before);
}

#[test]
#[ignore = "needs sway"]
fn a_card_can_be_dragged_into_a_program() {
    let mut sway = Sway::start();
    sway.open_target("files", "text/uri-list");
    sway.mouse(&["move 500 100"]);
    sway.znip("screen").succeeds();
    let picture = kept_picture(&sway);
    drag(&mut sway);
    let mut address = None;
    wait_for("drop", || {
        address = address.take().or(sway.dropped());
        address.is_some()
    });
    let address = String::from_utf8(address.unwrap()).unwrap();
    let path = address.strip_prefix("file://").unwrap();
    let path = std::path::Path::new(path.strip_suffix("\r\n").unwrap());
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("screen_") && name.ends_with(".png"));
    // The card is gone, but the program can still open the file.
    wait_for("no card", || sway.kept() == ["dragged"]);
    wait_for("no card", || !has_first(&sway));
    assert!(std::fs::read(path).unwrap() == picture);
    // Also after a restart, until everything is closed.
    sway.znip("quit").succeeds();
    sway.start_daemon();
    assert!(path.exists());
    sway.znip("clear").succeeds();
    assert!(sway.kept().is_empty());
    assert!(sway.saved().is_empty());

    sway.close_windows();
    sway.open_target("pictures", "image/png");
    sway.mouse(&["move 500 100"]);
    sway.znip("screen").succeeds();
    let picture = kept_picture(&sway);
    drag(&mut sway);
    wait_for("drop", || {
        sway.dropped().is_some_and(|dropped| dropped == picture)
    });
    wait_for("no card", || sway.kept() == ["dragged"]);
    assert!(!sway.notifications().contains("drag"));
}

#[test]
#[ignore = "needs sway"]
fn a_program_that_hangs_does_not_block_other_drags() {
    let mut sway = Sway::start();
    sway.open_target("files", "text/uri-list");
    sway.mouse(&["move 500 100"]);
    sway.znip("screen").succeeds();
    wait_for("card", || has_first(&sway));
    rest(&mut sway);
    pick_up(&mut sway);
    // It has said that it takes the card.
    std::thread::sleep(Duration::from_millis(100));
    sway.signal_window("-STOP");
    sway.mouse(&["release"]);
    sway.znip("screen").succeeds();
    // The first is above it now, and dark.
    wait_for("second card", || has_first(&sway));
    rest(&mut sway);
    // The new one, which nobody takes.
    sway.mouse(&[&format!("move {} {}", LEFT + 60, TOP + 100), "press"]);
    sway.mouse(&["move 200 200", "move 420 120"]);
    let copies = |sway: &Sway| {
        let folder = std::fs::read_dir(sway.waiting().join("dragged"));
        folder.unwrap().count()
    };
    wait_for("second drag", || copies(&sway) == 2);
    // Once it is over the window, the compositor cancels the first one, so its card can be
    // used again. The file is there a moment before the drag begins, so one move could be
    // too early.
    let mut x = 420;
    wait_for("first card", || {
        x = 850 - x;
        sway.mouse(&[&format!("move {x} 120")]);
        has_second(&sway)
    });
    sway.mouse(&["release"]);
    wait_for("the end of the second drag", || copies(&sway) == 1);
    assert_eq!(sway.kept().len(), 5);
    sway.signal_window("-CONT");
    wait_for("end of the first drop", || sway.dropped().is_some());
    drag(&mut sway);
    wait_for("one card", || sway.kept().len() == 3);
    wait_for("drop", || {
        sway.dropped().is_some_and(|bytes| !bytes.is_empty())
    });
}

#[test]
#[ignore = "needs sway"]
fn a_card_that_nobody_takes_stays() {
    // Takes nothing.
    let mut sway = open();
    sway.znip("screen").succeeds();
    drag(&mut sway);
    wait_for("the end of the drag", || sway.kept().len() == 2);
    wait_for("card", || has_first(&sway));
    // Back on the card itself.
    pick_up(&mut sway);
    assert_eq!(sway.kept().len(), 3);
    sway.mouse(&[&format!("move {} {}", LEFT + 60, TOP + 100), "release"]);
    wait_for("the end of the drag", || sway.kept().len() == 2);
    // Closed meanwhile.
    pick_up(&mut sway);
    sway.znip("clear").succeeds();
    assert!(sway.kept().is_empty());
    sway.mouse(&["release"]);
    // Everything works as before. A hand that shakes on a button still clicks.
    sway.znip("screen").succeeds();
    wait_for("card", || has_first(&sway));
    rest(&mut sway);
    let (x, y) = (LEFT + 120 + 28, TOP + 67);
    sway.mouse(&[&format!("move {} {y}", x - 6), "press"]);
    sway.mouse(&[&format!("move {} {y}", x + 6), "release"]);
    wait_for("saved file", || sway.kept().is_empty());
    assert_eq!(sway.saved().len(), 1);
    assert_eq!(sway.notifications(), "");
}
