//! What a hand does with the cards. The screen is 641 by 360 pixels, and the window behind
//! them has four colours: blue in the corner with the cards.

use crate::picture::{BLUE, RED, WHITE};
use crate::sway::{Sway, wait_for};
use std::time::Duration;

/// The button of the editor, below its name.
pub const DONE: (usize, usize) = (595, 37);
/// Drags from beside the corner of the picture in the editor to its middle.
pub const CROP: [&str; 6] = [
    // C.
    "key 46",
    "move 5 57",
    "press",
    "move 200 150",
    "move 320 206",
    "release",
];

/// The card of such a screen: 240 wide, 134 high, and 16 from the edges.
pub const LEFT: usize = 16;
pub const TOP: usize = 360 - 16 - 134;

/// A place in the red part of the card at the bottom, over blue.
pub const LOWER: (usize, usize) = (LEFT + 60, TOP + 20);
/// A place in the blue part of the card above it, over red.
pub const UPPER: (usize, usize) = (LEFT + 60, TOP - 146 + 100);

pub fn open() -> Sway {
    // Already plugged in when the cards appear, as clicks are lost until znip has it.
    Sway::with_window("move 500 100")
}

/// Whether there is a card at the bottom.
pub fn has_first(sway: &Sway) -> bool {
    sway.look().at(LOWER.0, LOWER.1) == RED
}

/// Whether there is a card above it.
pub fn has_second(sway: &Sway) -> bool {
    sway.look().at(UPPER.0, UPPER.1) == BLUE
}

/// Waits until a click counts again. After a change of the cards none does for a while,
/// which is `QUIET` in card_view.rs.
pub fn wait_for_clicks() {
    std::thread::sleep(Duration::from_millis(450));
}

/// Moves the mouse away from the cards, and waits until a click counts again.
pub fn rest(sway: &mut Sway) {
    sway.mouse(&["move 500 100"]);
    wait_for_clicks();
}

/// Moves to a place on the screen and clicks.
pub fn click(sway: &mut Sway, x: usize, y: usize) {
    sway.mouse(&[&format!("move {x} {y}")]);
    sway.mouse(&["press", "release"]);
}

pub fn close(sway: &mut Sway) {
    click(sway, LEFT + 20, TOP + 20);
}

pub fn save(sway: &mut Sway) {
    click(sway, LEFT + 120 + 28, TOP + 67);
}

pub fn copy(sway: &mut Sway) {
    click(sway, LEFT + 120 - 28, TOP + 67);
}

/// Opens the editor from the only card. It fills the screen, below the card.
pub fn edit(sway: &mut Sway) {
    wait_for("card", || has_first(sway));
    rest(sway);
    click(sway, LEFT + 240 - 20, TOP + 20);
    wait_for("editor", || has_editor(sway));
    sway.mouse(&["move 500 100"]);
}

pub fn has_editor(sway: &Sway) -> bool {
    let [red, _, blue] = sway.look().at(DONE.0, DONE.1);
    red < 50 && blue > 200
}

/// Leaves the first quarter, which is red, and says that this is all.
pub fn crop(sway: &mut Sway) {
    // Beside the card, which is above the lower left.
    let shown = |sway: &Sway| sway.look().at(340, 280);
    wait_for("picture", || shown(sway) == WHITE);
    sway.mouse(&CROP);
    wait_for("crop", || shown(sway) == RED);
    // Ctrl+Enter.
    sway.mouse(&["control 28"]);
}

/// The last quarter of the card, which is white before.
pub fn is_cropped(sway: &Sway) -> bool {
    sway.look().at(LEFT + 200, TOP + 110) == RED
}

/// The file of the only capture.
pub fn kept_picture(sway: &Sway) -> Vec<u8> {
    let kept = sway.kept();
    let name = kept.iter().find(|name| name.ends_with(".png")).unwrap();
    std::fs::read(sway.waiting().join(name)).unwrap()
}
