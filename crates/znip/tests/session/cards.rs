//! Cards on a real screen, which is 641 by 360 pixels. The window behind them has four
//! colours: blue in the corner with the cards.

use crate::capture::{decode, read};
use crate::sway::{FIRST as MONITOR, SECOND as OTHER, Sway, wait_for};
use std::time::{Duration, Instant};

const BLUE: [u8; 3] = [0, 0, 255];
const RED: [u8; 3] = [255, 0, 0];

/// The button of the editor, below its name.
const DONE: (usize, usize) = (595, 37);
/// The card of such a screen: 240 wide, 134 high, and 16 from the edges.
const LEFT: usize = 16;
const TOP: usize = 360 - 16 - 134;

/// A place in the red part of the card at the bottom, over blue.
const FIRST: (usize, usize) = (LEFT + 60, TOP + 20);
/// A place in the blue part of the card above it, over red.
const SECOND: (usize, usize) = (LEFT + 60, TOP - 146 + 100);

fn open() -> Sway {
    let mut sway = Sway::start();
    sway.open("test");
    // Already plugged in when the cards appear, as clicks are lost until znip has it.
    sway.mouse(&["move 500 100"]);
    sway
}

/// Whether there is a card at the bottom.
fn has_first(sway: &Sway) -> bool {
    sway.look().at(FIRST.0, FIRST.1) == RED
}

/// Whether there is a card above it.
fn has_second(sway: &Sway) -> bool {
    sway.look().at(SECOND.0, SECOND.1) == BLUE
}

/// Moves the mouse away from the cards, and waits until a click counts again.
fn rest(sway: &mut Sway) {
    sway.mouse(&["move 500 100"]);
    std::thread::sleep(Duration::from_millis(450));
}

/// Moves to a place on the screen and clicks.
fn click(sway: &mut Sway, x: usize, y: usize) {
    sway.mouse(&[&format!("move {x} {y}")]);
    sway.mouse(&["press", "release"]);
}

fn close(sway: &mut Sway) {
    click(sway, LEFT + 20, TOP + 20);
}

fn save(sway: &mut Sway) {
    click(sway, LEFT + 120 + 28, TOP + 67);
}

/// Opens the editor from the only card. It fills the screen, below the card.
fn edit(sway: &mut Sway) {
    wait_for("card", || has_first(sway));
    rest(sway);
    click(sway, LEFT + 240 - 20, TOP + 20);
    wait_for("editor", || has_editor(sway));
    sway.mouse(&["move 500 100"]);
}

fn has_editor(sway: &Sway) -> bool {
    let [red, _, blue] = sway.look().at(DONE.0, DONE.1);
    red < 50 && blue > 200
}

/// Leaves the first quarter, which is red, and says that this is all.
fn crop(sway: &mut Sway) {
    // Beside the card, which is above the lower left.
    let shown = |sway: &Sway| sway.look().at(340, 280);
    wait_for("picture", || shown(sway) == [255; 3]);
    sway.mouse(&[
        "move 5 57",
        "press",
        "move 200 150",
        "move 320 206",
        "release",
    ]);
    wait_for("crop", || shown(sway) == RED);
    // Ctrl+Enter.
    sway.mouse(&["control 28"]);
}

/// The last quarter of the card, which is white before.
fn is_cropped(sway: &Sway) -> bool {
    sway.look().at(LEFT + 200, TOP + 110) == RED
}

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
    let hidden = |sway: &Sway| sway.look().at(FIRST.0, FIRST.1) == [0; 3];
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

/// The file of the only capture.
fn kept_picture(sway: &Sway) -> Vec<u8> {
    let kept = sway.kept();
    let name = kept.iter().find(|name| name.ends_with(".png")).unwrap();
    std::fs::read(sway.waiting().join(name)).unwrap()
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
    sway.znip("screen --output none").fails(1, "no monitor");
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
    sway.mouse(&["release"]);
    wait_for("the end of the second drag", || copies(&sway) == 1);
    // The compositor has cancelled the first one, so its card can be used again.
    wait_for("first card", || has_second(&sway));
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

#[test]
#[ignore = "needs sway"]
fn an_editor_outlives_the_daemon() {
    let mut sway = open();
    sway.znip("screen").succeeds();
    edit(&mut sway);
    sway.znip("quit").succeeds();
    // Any command starts another one, which knows nothing of the editor.
    sway.znip("screen --output none").fails(1, "no monitor");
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
    let picture = |sway: &Sway| {
        let kept = sway.kept();
        let name = kept.iter().find(|name| name.ends_with(".png")).unwrap();
        std::fs::read(sway.waiting().join(name)).unwrap()
    };
    let before = picture(&sway);
    crop(&mut sway);
    wait_for("end of the editor", || !has_editor(&sway));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(sway.kept().len(), 2);
    assert!(picture(&sway) == before);

    // Without a daemon the next one finds it.
    sway.znip("clear").succeeds();
    sway.znip("screen").succeeds();
    edit(&mut sway);
    sway.znip("quit").succeeds();
    wait_for("the end of the daemon", || sway.daemons() == 0);
    crop(&mut sway);
    wait_for("end of the editor", || !has_editor(&sway));
    sway.znip("screen --output none").fails(1, "no monitor");
    wait_for("edited card", || is_cropped(&sway));
    assert_eq!(sway.kept().len(), 2);
    assert!(!sway.notifications().contains("edit"));
}

#[test]
#[ignore = "needs sway"]
fn a_card_waits_until_it_is_closed() {
    let mut sway = open();
    assert_eq!(sway.znip("screen").succeeds(), "");
    wait_for("card", || has_first(&sway));
    assert_eq!(sway.kept().len(), 2);
    close(&mut sway);
    wait_for("closed card", || sway.look().at(FIRST.0, FIRST.1) == BLUE);
    assert!(sway.kept().is_empty());
    assert!(sway.saved().is_empty());
}

#[test]
#[ignore = "needs sway"]
fn cards_are_never_in_a_capture() {
    let sway = open();
    for _ in 0..30 {
        let output = sway.znip("screen --save").succeeds();
        read(&output).has_window(0, 0, 641, 360);
        // This one leaves a card.
        sway.znip("screen").succeeds();
    }
    wait_for("cards", || has_first(&sway));
    sway.znip("clear").succeeds();
    wait_for("no cards", || !has_first(&sway));
    assert!(sway.kept().is_empty());
}

#[test]
#[ignore = "needs sway"]
fn save_keeps_the_picture_and_ends_the_card() {
    let mut sway = open();
    sway.znip("screen").succeeds();
    wait_for("card", || has_first(&sway));
    save(&mut sway);
    wait_for("saved file", || {
        sway.kept().is_empty() && sway.saved().len() == 1
    });
    read(sway.saved()[0].to_str().unwrap()).has_window(0, 0, 641, 360);
    wait_for("no card", || !has_first(&sway));

    // With another setting the card stays.
    rest(&mut sway);
    sway.write_config("[cards]\nclose_after_use = false");
    sway.znip("screen").succeeds();
    wait_for("card", || has_first(&sway));
    save(&mut sway);
    wait_for("second file", || sway.saved().len() == 2);
    assert_eq!(sway.kept().len(), 2);

    // A failure is shown, and the card stays too.
    sway.write_config("[save]\ndirectory = \"/proc/no\"");
    sway.znip("screen").succeeds();
    rest(&mut sway);
    save(&mut sway);
    wait_for("notification", || {
        sway.notifications().contains("cannot save in /proc/no")
    });
    assert_eq!(sway.kept().len(), 4);
    rest(&mut sway);
    wait_for("the card again", || has_first(&sway));
}

fn copy(sway: &mut Sway) {
    click(sway, LEFT + 120 - 28, TOP + 67);
}

const PASTE: &[&str] = &["wl-paste", "--type", "image/png"];

#[test]
#[ignore = "needs sway"]
fn a_copied_capture_can_be_pasted_after_its_card_is_gone() {
    let mut sway = open();
    sway.znip("screen").succeeds();
    wait_for("card", || has_first(&sway));
    copy(&mut sway);
    wait_for("no card", || sway.kept().is_empty());
    for _ in 0..3 {
        decode(&sway.clipboard(PASTE)).has_window(0, 0, 641, 360);
    }
    assert_eq!(
        sway.clipboard(&["wl-paste", "--list-types"]),
        b"image/png\n"
    );
    // Another program copies, and then znip again, without a card.
    sway.clipboard(&["wl-copy", "text"]);
    assert_eq!(sway.clipboard(&["wl-paste", "-n"]), b"text");
    for _ in 0..3 {
        sway.znip("screen --copy").succeeds();
        assert!(sway.kept().is_empty());
        decode(&sway.clipboard(PASTE)).has_window(0, 0, 641, 360);
    }
    assert!(sway.saved().is_empty());
}

#[test]
#[ignore = "needs sway"]
fn a_capture_can_be_copied_and_saved_at_once() {
    let sway = open();
    let text = "[after_capture]\ncopy = true\nsave = true\n[cards]\nclose_after_use = false";
    sway.write_config(text);
    let output = sway.znip("screen").succeeds();
    read(&output).has_window(0, 0, 641, 360);
    let saved = std::fs::read(output.trim_end()).unwrap();
    assert_eq!(sway.clipboard(PASTE), saved);
    wait_for("card", || has_first(&sway));
}

#[test]
#[ignore = "needs sway"]
fn the_other_card_moves_up_and_a_double_click_closes_only_one() {
    let mut sway = open();
    sway.znip("screen").succeeds();
    sway.znip("screen").succeeds();
    wait_for("two cards", || has_first(&sway) && has_second(&sway));
    close(&mut sway);
    sway.mouse(&["press", "release"]);
    wait_for("one card", || !has_second(&sway));
    assert_eq!(sway.kept().len(), 2);
    std::thread::sleep(Duration::from_millis(450));
    // Let go somewhere else, so it does not count.
    sway.mouse(&["press", "move 300 100", "release"]);
    assert_eq!(sway.kept().len(), 2);
    close(&mut sway);
    wait_for("no card", || sway.kept().is_empty());
}

#[test]
#[ignore = "needs sway"]
fn a_card_closes_after_its_timeout() {
    let sway = open();
    sway.write_config("[cards]\ntimeout = 1\nposition = \"top-right\"");
    let start = Instant::now();
    sway.znip("screen").succeeds();
    // Now on the other side, over green.
    wait_for("card", || {
        sway.look().at(641 - 16 - 240 + 60, 16 + 20) == RED
    });
    wait_for("no card", || sway.kept().is_empty());
    assert!(start.elapsed() >= Duration::from_secs(1));
}

#[test]
#[ignore = "needs sway"]
fn cards_come_back_after_a_crash() {
    let mut sway = open();
    sway.znip("screen").succeeds();
    sway.znip("screen").succeeds();
    sway.kill_daemon();
    wait_for("the end of the daemon", || sway.daemons() == 0);
    sway.write_kept("1000.png", "damaged");
    sway.write_kept("1001.part", "unfinished");
    sway.write_kept("1002.json", "alone");
    // Does not replace its capture, which is whole.
    let kept = sway.kept();
    let last = kept.iter().rfind(|name| name.ends_with(".png")).unwrap();
    sway.write_kept(&last.replace("png", "edit"), "damaged");
    assert!(!has_first(&sway));
    // Any command starts a new one.
    sway.znip("screen --output none").fails(1, "no monitor");
    wait_for("both cards", || has_first(&sway) && has_second(&sway));
    wait_for("the end of the result", || sway.kept().len() == 5);
    assert!(
        sway.notifications()
            .contains("cannot use the edited capture")
    );
    save(&mut sway);
    // The file is only complete once the capture no longer waits.
    wait_for("saved file", || sway.kept().len() == 3);
    read(sway.saved()[0].to_str().unwrap()).has_window(0, 0, 641, 360);
    wait_for("one card", || !has_second(&sway));
    // The user asked for it, so this also ends the damaged one.
    sway.znip("clear").succeeds();
    assert!(sway.kept().is_empty());

    // Also if it comes before the others were read.
    sway.znip("screen").succeeds();
    sway.znip("quit").succeeds();
    assert_eq!(sway.kept().len(), 2);
    sway.znip("clear").succeeds();
    wait_for("nothing", || sway.kept().is_empty());
}

#[test]
#[ignore = "needs sway"]
fn a_new_capture_outlives_clearing_the_old_ones() {
    let sway = open();
    sway.znip("screen").succeeds();
    sway.znip("quit").succeeds();
    // Enough to be busy with for a while.
    let kept = sway.kept();
    let first = kept.iter().find(|name| name.ends_with(".png")).unwrap();
    let first = sway.waiting().join(first);
    for id in 1000..1200 {
        std::fs::copy(&first, sway.waiting().join(format!("{id}.png"))).unwrap();
    }
    sway.znip("clear").succeeds();
    assert!(sway.kept().is_empty());
    sway.znip("screen").succeeds();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(sway.kept().len(), 2);
    assert!(has_first(&sway));
    // Nor do captures that are written while others are closed leave anything.
    for _ in 0..20 {
        let captures: Vec<_> = (0..3).map(|_| sway.start_znip("screen")).collect();
        sway.znip("clear").succeeds();
        for capture in captures {
            capture.done().succeeds();
        }
    }
    sway.znip("clear").succeeds();
    wait_for("nothing", || sway.kept().is_empty());
}

#[test]
#[ignore = "needs sway"]
fn clicks_beside_a_card_reach_the_window() {
    let mut sway = open();
    // The first use brings the mouse, and the window needs a moment to listen to it.
    sway.mouse(&["move 500 100"]);
    wait_for("mouse", || sway.count("enter") == 1);
    sway.znip("screen").succeeds();
    wait_for("card", || has_first(&sway));
    // Above it, within the surface of the cards, and just beside it.
    for (x, y) in [(100, 100), (LEFT - 4, TOP + 60), (LEFT + 244, TOP + 60)] {
        let before = sway.count("click");
        click(&mut sway, x, y);
        wait_for(&format!("click at {x}, {y}"), || {
            sway.count("click") == before + 1
        });
    }
    let before = sway.count("click");
    click(&mut sway, FIRST.0, FIRST.1);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(sway.count("click"), before);
    assert_eq!(sway.kept().len(), 2);
}

#[test]
#[ignore = "needs sway"]
fn cards_survive_their_monitor() {
    let sway = open();
    sway.znip("screen").succeeds();
    wait_for("card", || has_first(&sway));
    sway.tell(&format!("output {MONITOR} disable"));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(sway.kept().len(), 2);
    sway.tell(&format!("output {MONITOR} enable"));
    wait_for("card", || has_first(&sway));
    // On another one meanwhile, where this only checks that znip goes on.
    sway.tell("create_output");
    sway.tell(&format!("output {MONITOR} disable"));
    sway.znip("screen --output HEADLESS-2").succeeds();
    sway.tell(&format!("output {MONITOR} enable"));
    wait_for("both cards", || has_first(&sway));
    assert_eq!(sway.kept().len(), 4);
}

#[test]
#[ignore = "needs sway"]
fn a_greedy_program_does_not_stop_others() {
    let mut sway = open();
    sway.znip("screen --copy").succeeds();
    sway.start_greedy("3000");
    // Every place for a program that pastes is taken for five seconds, and there are no
    // more of them.
    wait_for("full places", || sway.threads() > 16);
    std::thread::sleep(Duration::from_millis(300));
    let threads = sway.threads();
    assert!(threads < 30, "{threads} threads");
    wait_for("paste", || {
        let file = sway.clipboard(PASTE);
        !file.is_empty() && {
            decode(&file).has_window(0, 0, 641, 360);
            true
        }
    });
    assert_eq!(sway.daemons(), 1);
    // A new daemon would have lost what was copied, so it was the same all the time.
    sway.znip("clear").succeeds();
}

#[test]
#[ignore = "needs sway"]
fn a_program_that_breaks_every_paste_cannot_fill_the_log() {
    let mut sway = open();
    sway.znip("screen --copy").succeeds();
    sway.start_greedy("3000 broken");
    wait_for("paste", || !sway.clipboard(PASTE).is_empty());
    let log = sway.log();
    assert_eq!(log.matches("cannot give a program").count(), 1, "{log}");
}

#[test]
#[ignore = "needs sway"]
fn a_daemon_without_files_pauses_and_goes_on() {
    let sway = open();
    sway.znip("screen").succeeds();
    // Fewer than it has open, so it cannot take any command.
    sway.limit_files(3);
    let command = sway.start_znip("clear");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(sway.log().contains("cannot accept a command"));
    assert_eq!(sway.daemons(), 1);
    let work = sway.work();
    assert!(work < 50, "{work}");
    sway.limit_files(1024);
    command.done().succeeds();
    assert!(sway.kept().is_empty());
}

#[test]
#[ignore = "needs sway"]
fn quitting_while_copying_loses_nothing() {
    let sway = open();
    // Until one was too late to copy. That is between those that are done and those that
    // had not begun, so this goes to and fro there, however slow the computer is.
    let mut is_late = false;
    let mut pause = Duration::from_millis(20);
    for _ in 0..240 {
        sway.znip("clear").succeeds();
        let command = sway.start_znip("screen --copy --save");
        std::thread::sleep(pause);
        sway.znip("quit").succeeds();
        let output = command.done();
        let errors = output.errors();
        // The daemon is gone, so these stay as they are.
        let kept = sway.kept().len();
        if output.is_ok() {
            assert_eq!(kept, 0);
            read(&output.succeeds());
            pause = pause.mul_f32(0.9);
        } else if errors.contains("cannot copy") {
            is_late = true;
            assert_eq!(kept, 2, "{errors}");
            let (_, path) = errors.trim().split_once("saved as ").unwrap();
            assert!(std::path::Path::new(path).exists(), "{errors}");
        } else {
            assert!(errors.contains("ended"), "{errors}");
            assert_eq!(kept, 0);
            pause = pause.mul_f32(1.15);
        }
        if is_late {
            return;
        }
    }
    panic!("none was too late");
}

#[test]
#[ignore = "needs sway"]
fn a_card_fits_the_scale_of_its_monitor() {
    let mut sway = open();
    // A window in the middle of an empty screen of 500 by 350.
    sway.plug_in("resolution 1000x700 scale 2 position 641 0");
    sway.open("middle");
    sway.tell("floating enable, resize set 250 174, move position 125 88");
    sway.wait_for_size(250, 174);
    // The card is 240 by 168, and the window half as large as that.
    let shows = |sway: &Sway, monitor: &str, left: usize, top: usize, scale: usize| {
        let look = sway.look_at(monitor);
        let at = |x: usize, y: usize| look.at((left + x) * scale, (top + y) * scale);
        at(64, 60) == RED
            && at(176, 60) == [0, 255, 0]
            && at(64, 108) == BLUE
            && at(176, 108) == [255; 3]
            && [(55, 84), (185, 84), (120, 36), (120, 132)]
                .iter()
                .all(|&(x, y)| at(x, y).iter().all(|&colour| colour < 60))
    };
    let on_other = |sway: &Sway| shows(sway, OTHER, 16, 350 - 16 - 168, 2);
    let on_first = |sway: &Sway| shows(sway, MONITOR, 16, 360 - 16 - 168, 1);
    sway.znip(&format!("screen --output {OTHER}")).succeeds();
    wait_for("card", || on_other(&sway));
    assert!(!on_first(&sway));
    // It moves to the other monitor and back.
    sway.tell(&format!("output {OTHER} disable"));
    wait_for("card on the first monitor", || on_first(&sway));
    sway.tell(&format!("output {OTHER} enable"));
    wait_for("card back", || on_other(&sway));
    // So does one from before a crash.
    sway.kill_daemon();
    sway.znip(&format!("screen --output {MONITOR}")).succeeds();
    wait_for("card from before", || on_other(&sway));
    // Its button for closing, among both monitors.
    let (x, y) = (641 + 16 + 20, 350 - 16 - 168 + 20);
    sway.mouse(&[&format!("over {x} {y} 1141 360")]);
    std::thread::sleep(Duration::from_millis(450));
    sway.mouse(&["press", "release"]);
    wait_for("end of the card", || !on_other(&sway));
    assert_eq!(sway.kept().len(), 2);
}
