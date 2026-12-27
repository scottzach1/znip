//! Copying a card, and programs that paste.

use crate::hand::{copy, has_first, open};
use crate::picture::{decode, read};
use crate::sway::wait_for;
use std::time::Duration;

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
