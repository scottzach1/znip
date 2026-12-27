//! Cards on a real screen.

use crate::hand::{
    LEFT, LOWER, TOP, click, close, has_first, has_second, open, rest, save, wait_for_clicks,
};
use crate::picture::{BLUE, RED, read};
use crate::sway::{FIRST, SECOND, Sway, wait_for};
use std::time::{Duration, Instant};

#[test]
#[ignore = "needs sway"]
fn a_card_waits_until_it_is_closed() {
    let mut sway = open();
    assert_eq!(sway.znip("screen").succeeds(), "");
    wait_for("card", || has_first(&sway));
    assert_eq!(sway.kept().len(), 2);
    close(&mut sway);
    wait_for("closed card", || sway.look().at(LOWER.0, LOWER.1) == BLUE);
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
    wait_for_clicks();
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
    sway.start_daemon();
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
    click(&mut sway, LOWER.0, LOWER.1);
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
    sway.tell(&format!("output {FIRST} disable"));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(sway.kept().len(), 2);
    sway.tell(&format!("output {FIRST} enable"));
    wait_for("card", || has_first(&sway));
    // On another one meanwhile, where this only checks that znip goes on.
    sway.tell("create_output");
    sway.tell(&format!("output {FIRST} disable"));
    sway.znip(&format!("screen --output {SECOND}")).succeeds();
    sway.tell(&format!("output {FIRST} enable"));
    wait_for("both cards", || has_first(&sway));
    assert_eq!(sway.kept().len(), 4);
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
    let on_other = |sway: &Sway| shows(sway, SECOND, 16, 350 - 16 - 168, 2);
    let on_first = |sway: &Sway| shows(sway, FIRST, 16, 360 - 16 - 168, 1);
    sway.znip(&format!("screen --output {SECOND}")).succeeds();
    wait_for("card", || on_other(&sway));
    assert!(!on_first(&sway));
    // It moves to the other monitor and back.
    sway.tell(&format!("output {SECOND} disable"));
    wait_for("card on the first monitor", || on_first(&sway));
    sway.tell(&format!("output {SECOND} enable"));
    wait_for("card back", || on_other(&sway));
    // So does one from before a crash.
    sway.kill_daemon();
    sway.znip(&format!("screen --output {FIRST}")).succeeds();
    wait_for("card from before", || on_other(&sway));
    // Its button for closing, among both monitors.
    let (x, y) = (641 + 16 + 20, 350 - 16 - 168 + 20);
    sway.mouse(&[&format!("over {x} {y} 1141 360")]);
    wait_for_clicks();
    sway.mouse(&["press", "release"]);
    wait_for("end of the card", || !on_other(&sway));
    assert_eq!(sway.kept().len(), 2);
}
