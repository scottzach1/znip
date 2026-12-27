//! Editing a card with its pencil.

use crate::hand::{
    LEFT, LOWER, TOP, click, close, crop, edit, has_editor, has_first, is_cropped, kept_picture,
    open, rest, save,
};
use crate::picture::{RED, WHITE, read};
use crate::sway::{Sway, wait_for};
use std::time::Duration;

#[test]
#[ignore = "needs sway"]
fn an_edited_capture_takes_the_place_of_the_first() {
    let mut sway = open();
    sway.znip("screen").succeeds();
    edit(&mut sway);
    // Meanwhile it can neither be saved nor edited twice.
    rest(&mut sway);
    save(&mut sway);
    rest(&mut sway);
    click(&mut sway, LEFT + 240 - 20, TOP + 20);
    sway.mouse(&["move 500 100"]);
    crop(&mut sway);
    wait_for("edited card", || !has_editor(&sway) && is_cropped(&sway));
    assert!(sway.saved().is_empty());
    assert_eq!(sway.kept().len(), 2);
    // Hides all of it, which keeps its size.
    edit(&mut sway);
    wait_for("picture", || sway.look().at(340, 280) == RED);
    sway.mouse(&["key 35", "move 5 57", "press", "move 400 200"]);
    sway.mouse(&["move 636 352", "release", "control 28"]);
    let hidden = |sway: &Sway| sway.look().at(LOWER.0, LOWER.1) == [0; 3];
    wait_for("hidden card", || !has_editor(&sway) && hidden(&sway));
    sway.znip("clear").succeeds();
    // Once more, but the second time without Done.
    sway.znip("screen").succeeds();
    edit(&mut sway);
    crop(&mut sway);
    wait_for("edited card", || !has_editor(&sway) && is_cropped(&sway));
    edit(&mut sway);
    sway.mouse(&["escape"]);
    wait_for("end of the editor", || !has_editor(&sway));
    rest(&mut sway);
    save(&mut sway);
    wait_for("saved file", || sway.kept().is_empty());
    let saved = read(sway.saved()[0].to_str().unwrap());
    assert!(saved.width.abs_diff(320) < 4 && saved.height.abs_diff(180) < 4);
    assert_eq!(sway.notifications(), "");
}

#[test]
#[ignore = "needs sway"]
fn a_number_counts_with_clicks_and_the_wheel() {
    let mut sway = open();
    sway.znip("screen").succeeds();
    edit(&mut sway);
    wait_for("picture", || sway.look().at(340, 280) == WHITE);
    // N, and blue.
    sway.mouse(&["key 49", "key 4", "move 400 250", "press", "release"]);
    let around = |sway: &Sway| {
        let screen = sway.look();
        let places = (225..275).flat_map(|y| (375..425).map(move |x| (x, y)));
        places.map(|(x, y)| screen.at(x, y)).collect::<Vec<_>>()
    };
    wait_for("number", || around(&sway).contains(&[10, 132, 255]));
    let one = around(&sway);
    sway.mouse(&["wheel 1"]);
    wait_for("another number", || around(&sway) != one);
    let two = around(&sway);
    sway.mouse(&["wheel -1"]);
    wait_for("the first number", || around(&sway) == one);
    sway.mouse(&["press", "release"]);
    wait_for("the second number", || around(&sway) == two);
    assert_eq!(sway.notifications(), "");
}

#[test]
#[ignore = "needs sway"]
fn closing_a_card_closes_its_editor() {
    let mut sway = open();
    sway.znip("screen").succeeds();
    edit(&mut sway);
    sway.znip("clear").succeeds();
    wait_for("end of the editor", || !has_editor(&sway));
    assert!(sway.kept().is_empty());
    sway.znip("screen").succeeds();
    edit(&mut sway);
    rest(&mut sway);
    close(&mut sway);
    wait_for("end of the editor", || !has_editor(&sway));
    assert!(sway.kept().is_empty());
    assert_eq!(sway.notifications(), "");
}

#[test]
#[ignore = "needs sway"]
fn an_editor_outlives_the_daemon() {
    let mut sway = open();
    sway.znip("screen").succeeds();
    edit(&mut sway);
    sway.znip("quit").succeeds();
    // Any command starts another one, which knows nothing of the editor.
    sway.start_daemon();
    wait_for("card", || has_first(&sway));
    crop(&mut sway);
    wait_for("edited card", || !has_editor(&sway) && is_cropped(&sway));

    // Its capture is gone, and it leaves the next one alone. Both are the first of a daemon.
    sway.znip("clear").succeeds();
    sway.znip("quit").succeeds();
    sway.znip("screen").succeeds();
    edit(&mut sway);
    sway.znip("quit").succeeds();
    sway.znip("clear").succeeds();
    wait_for("nothing", || sway.kept().is_empty());
    sway.znip("quit").succeeds();
    sway.znip("screen").succeeds();
    let before = kept_picture(&sway);
    crop(&mut sway);
    wait_for("end of the editor", || !has_editor(&sway));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(sway.kept().len(), 2);
    assert!(kept_picture(&sway) == before);

    // Without a daemon the next one finds it.
    sway.znip("clear").succeeds();
    sway.znip("screen").succeeds();
    edit(&mut sway);
    sway.znip("quit").succeeds();
    wait_for("the end of the daemon", || sway.daemons() == 0);
    crop(&mut sway);
    wait_for("end of the editor", || !has_editor(&sway));
    sway.start_daemon();
    wait_for("edited card", || is_cropped(&sway));
    assert_eq!(sway.kept().len(), 2);
    assert!(!sway.notifications().contains("edit"));
}
