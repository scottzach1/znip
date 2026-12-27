//! Editing a capture in a window, which fills the screen here.

use crate::capture::{decode, read};
use crate::sway::{Sway, wait_for};
use std::path::{Path, PathBuf};

const DONE: (usize, usize) = (595, 37);
const BLACK: [u8; 3] = [0; 3];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];

/// With a window that has a colour in every quarter.
fn open() -> Sway {
    let mut sway = Sway::start();
    sway.open("test");
    sway.mouse(&["move 10 10"]);
    sway
}

fn wait_until_open(sway: &Sway) {
    wait_for("editor", || {
        let [red, _, blue] = sway.look().at(DONE.0, DONE.1);
        red < 50 && blue > 200
    });
}

/// A capture, and where the result goes.
fn capture(sway: &Sway) -> (PathBuf, PathBuf) {
    let from = PathBuf::from(sway.znip("screen --save").succeeds().trim_end());
    sway.znip("clear").succeeds();
    let to = from.with_extension("edit");
    (from, to)
}

#[test]
#[ignore = "needs sway"]
fn done_writes_what_was_edited() {
    let mut sway = open();
    let (from, to) = capture(&sway);
    let editor = sway.edit(&from, &to);
    wait_until_open(&sway);
    // From beside its corner to its middle, once in vain. 46 is C, 44 is Z and 35 is H.
    let crop = [
        "move 5 57",
        "press",
        "move 200 150",
        "move 320 206",
        "release",
    ];
    // The quarter that is left has its own size: 160 to 480, and 114 to 294.
    let shown = |sway: &Sway| sway.look().at(200, 260);
    let before = shown(&sway);
    sway.mouse(&crop);
    wait_for("crop", || shown(&sway) != before);
    sway.mouse(&["control 44"]);
    wait_for("undo", || shown(&sway) == before);
    sway.mouse(&crop);
    wait_for("crop", || shown(&sway) != before);
    // The lower half of what is left.
    sway.mouse(&[
        "key 35",
        "move 5 207",
        "press",
        "move 400 200",
        "move 636 352",
        "release",
    ]);
    wait_for("hidden part", || shown(&sway) == BLACK);
    // What is finished stays in sight at another size.
    sway.tell("[app_id=znip-edit] fullscreen disable, floating enable, resize set 600 250");
    sway.tell("[app_id=znip-edit] move position 0 0");
    wait_for("smaller window", || sway.look().at(620, 26) == GREEN);
    wait_for("hidden part", || sway.look().at(300, 190) == BLACK);
    // Enter.
    sway.mouse(&["control 28"]);
    editor.done().succeeds();

    let (old, new) = (read(from.to_str().unwrap()), read(to.to_str().unwrap()));
    assert!(new.width.abs_diff(320) < 4 && new.height.abs_diff(180) < 4);
    let row = |y: usize| &new.rgb[y * new.width * 3..][..new.width * 3];
    // Its first row is as it was, and the last one is gone.
    assert_eq!(row(0), &old.rgb[..new.width * 3]);
    assert!(row(new.height - 1).iter().all(|&part| part == 0));
    assert!(!has_unfinished(&to));
}

#[test]
#[ignore = "needs sway"]
fn keys_are_for_the_text_while_typing() {
    let mut sway = open();
    let (from, to) = capture(&sway);
    let editor = sway.edit(&from, &to);
    wait_until_open(&sway);
    wait_for("picture", || sway.look().at(100, 280) == BLUE);
    // T, a click, H, Tab, Space, C, and Enter for too long.
    sway.mouse(&["key 20", "move 200 150", "press", "release"]);
    sway.mouse(&["key 35", "key 15", "key 57", "key 46", "down 28"]);
    std::thread::sleep(std::time::Duration::from_millis(1000));
    sway.mouse(&["up 28"]);
    // With another tool this would crop.
    sway.mouse(&["move 5 57", "press", "move 200 150", "move 320 206"]);
    sway.mouse(&["release", "control 28"]);
    // Too late, or in time. Never half.
    sway.tell("[app_id=znip-edit] kill");
    let is_done = editor.done().is_ok();
    assert_eq!(to.exists(), is_done);
    assert!(!has_unfinished(&to));
    if is_done {
        let (old, new) = (read(from.to_str().unwrap()), read(to.to_str().unwrap()));
        assert_eq!((new.width, new.height), (old.width, old.height));
        assert!(new.rgb != old.rgb);
    }
}

fn has_unfinished(to: &Path) -> bool {
    let files = std::fs::read_dir(to.parent().unwrap()).unwrap();
    let mut names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    names.any(|name| name.ends_with(".part"))
}

#[test]
#[ignore = "needs sway"]
fn closing_the_editor_writes_nothing() {
    let mut sway = open();
    let (from, to) = capture(&sway);
    let before = std::fs::read(&from).unwrap();
    let editor = sway.edit(&from, &to);
    wait_until_open(&sway);
    sway.mouse(&["escape"]);
    editor.done().fails(3, "");
    let editor = sway.edit(&from, &to);
    wait_until_open(&sway);
    sway.tell("[app_id=znip-edit] kill");
    editor.done().fails(3, "");
    assert!(!to.exists());
    let after = std::fs::read(&from).unwrap();
    assert_eq!(after, before);
    decode(&after);

    std::fs::write(&to, "damaged").unwrap();
    sway.edit(&to, &from)
        .done()
        .fails(1, "cannot read the capture");
    sway.edit(Path::new("/none"), &from)
        .done()
        .fails(1, "cannot open the capture");
}
