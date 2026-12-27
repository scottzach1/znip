//! What zbspwm would answer about the windows of Sway.

use crate::sway::Sway;
use serde_json::{Value, json};

/// About the window with the focus.
pub fn focused_window(sway: &Sway) -> Vec<u8> {
    let window = sway.focused_window().unwrap();
    let answer = json!({ "client": {
        "identifier": window["foreign_toplevel_identifier"],
        "className": window["app_id"],
    }});
    answer.to_string().into_bytes()
}

/// About all of them, from the bottom to the top.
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
