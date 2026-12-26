//! Captures compared with what is known to be on the screen.

use crate::sway::{FIRST, Sway, wait_for};
use std::fs;
use std::io::Cursor;
use std::os::unix::fs::PermissionsExt;

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255; 3];

pub struct Saved {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

/// Reads the file that a command says it has saved.
pub fn read(output: &str) -> Saved {
    let path = output.trim_end();
    let mode = fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    decode(&fs::read(path).unwrap())
}

pub fn decode(file: &[u8]) -> Saved {
    let mut reader = png::Decoder::new(Cursor::new(file)).read_info().unwrap();
    let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut rgb).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb);
    Saved {
        width: info.width as usize,
        height: info.height as usize,
        rgb,
    }
}

impl Saved {
    /// Checks every pixel for the four quarters of the test's window, which is at `x`
    /// and `y` with this size.
    pub fn has_window(&self, x: usize, y: usize, width: usize, height: usize) {
        assert!(x + width <= self.width && y + height <= self.height);
        for row in 0..height {
            for column in 0..width {
                let place = ((y + row) * self.width + x + column) * 3;
                let expected = match (column >= width / 2, row >= height / 2) {
                    (false, false) => RED,
                    (true, false) => GREEN,
                    (false, true) => BLUE,
                    (true, true) => WHITE,
                };
                assert_eq!(self.rgb[place..place + 3], expected, "at {column}, {row}");
            }
        }
    }
}

/// zbspwm's answer about the focused window of Sway.
fn window_answer(sway: &Sway) -> Vec<u8> {
    let window = sway.focused_window().unwrap();
    let answer = serde_json::json!({ "client": {
        "identifier": window["foreign_toplevel_identifier"],
        "className": window["app_id"],
    }});
    answer.to_string().into_bytes()
}

#[test]
#[ignore = "needs sway"]
fn a_screen_has_every_pixel() {
    let mut sway = Sway::start();
    sway.open("test");
    // The only monitor, so nobody has to be asked.
    let saved = read(&sway.znip("screen --save").succeeds());
    assert_eq!((saved.width, saved.height), (641, 360));
    saved.has_window(0, 0, 641, 360);
    assert!(
        sway.saved()[0]
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("screen_20")
    );
}

#[test]
#[ignore = "needs sway"]
fn a_window_is_captured_without_what_covers_it() {
    let mut sway = Sway::start();
    sway.open("../a/b");
    for (width, height) in [(301, 200), (302, 77), (303, 123)] {
        sway.tell(&format!("floating enable, resize set {width} {height}"));
        sway.wait_for_size(width, height);
        let zbspwm = sway.stand_in(window_answer(&sway));
        let output = sway.znip("window --save").succeeds();
        assert_eq!(zbspwm.join().unwrap(), "query\0-T\0-n\0focused\0");
        let saved = read(&output);
        assert_eq!((saved.width, saved.height), (width, height));
        saved.has_window(0, 0, width, height);
        assert!(output.contains("/Pictures/Screenshots/_a_b_20"), "{output}");
    }
    let hidden = window_answer(&sway);
    sway.open("above");
    sway.tell("fullscreen enable");
    let zbspwm = sway.stand_in(hidden);
    let output = sway.znip("window --save").succeeds();
    zbspwm.join().unwrap();
    assert!(output.contains("/_a_b_20"), "{output}");
    // The one above has the same colours, but another size.
    let saved = read(&output);
    assert_eq!((saved.width, saved.height), (303, 123));
    saved.has_window(0, 0, 303, 123);
}

#[test]
#[ignore = "needs sway"]
fn a_turned_monitor_is_the_right_way_up() {
    let mut sway = Sway::start();
    sway.open("test");
    for transform in [
        "90",
        "180",
        "270",
        "flipped",
        "flipped-90",
        "flipped-180",
        "flipped-270",
    ] {
        sway.tell(&format!("output {FIRST} transform {transform}"));
        let is_turned = transform.contains("90") || transform.contains("270");
        let (width, height) = if is_turned { (360, 641) } else { (641, 360) };
        sway.wait_for_size(width, height);
        let saved = read(&sway.znip("screen --save").succeeds());
        assert_eq!((saved.width, saved.height), (width, height), "{transform}");
        saved.has_window(0, 0, width, height);
    }
}

#[test]
#[ignore = "needs sway"]
fn the_focused_or_the_named_monitor_of_two() {
    let mut sway = Sway::start();
    sway.open("test");
    sway.znip("screen --output HEADLESS-2")
        .fails(1, "no monitor with that name");
    sway.tell("create_output");
    let is_second = |line: &str| {
        let saved = read(&sway.znip(line).succeeds());
        (saved.width, saved.height) == (400, 300)
    };
    let answer = |x: i32| {
        let place = serde_json::json!({ "x": x, "y": 0, "width": 9, "height": 9 });
        let answer = serde_json::json!({ "rectangle": place });
        answer.to_string().into_bytes()
    };
    wait_for("second monitor", || {
        sway.znip("screen --save --output HEADLESS-2").is_ok()
    });
    assert!(is_second("screen --save --output HEADLESS-2"));
    assert!(!is_second("screen --save --output HEADLESS-1"));
    for (x, expected) in [(641, true), (0, false)] {
        let zbspwm = sway.stand_in(answer(x));
        assert_eq!(is_second("screen --save"), expected);
        assert_eq!(zbspwm.join().unwrap(), "query\0-T\0-m\0focused\0");
    }
    let zbspwm = sway.stand_in(answer(5));
    sway.znip("screen")
        .fails(1, "does not know the focused monitor");
    zbspwm.join().unwrap();
}

#[test]
#[ignore = "needs sway"]
fn failures_save_nothing_and_the_next_capture_works() {
    let sway = Sway::start();
    sway.znip("window").fails(1, "cannot ask zbspwm");
    let zbspwm = sway.stand_in(b"\x07".to_vec());
    sway.znip("window").fails(1, "no window has the focus");
    zbspwm.join().unwrap();
    let gone = br#"{"client":{"identifier":"gone","className":"x"}}"#;
    let zbspwm = sway.stand_in(gone.to_vec());
    sway.znip("window")
        .fails(1, "does not know the focused window");
    zbspwm.join().unwrap();

    sway.write_config("[save]\ndirectory = \"/proc/no\"");
    sway.znip("screen --save")
        .fails(1, "cannot save in /proc/no");
    sway.write_config("[cards]\nposition = \"left\"");
    sway.znip("screen").fails(2, "position");
    assert!(sway.saved().is_empty());

    sway.write_config("[save]\nfilename = \"shot\"");
    let commands: Vec<_> = (0..4).map(|_| sway.start_znip("screen --save")).collect();
    for command in commands {
        command.done().succeeds();
    }
    let mut names: Vec<_> = sway.saved();
    names.sort();
    let names: Vec<_> = names.iter().map(|n| n.file_name().unwrap()).collect();
    assert_eq!(
        names,
        ["shot-2.png", "shot-3.png", "shot-4.png", "shot.png"]
    );
}

#[test]
#[ignore = "needs sway"]
fn a_silent_window_manager_and_a_sleeping_monitor_do_not_block() {
    let sway = Sway::start();
    // Accepts, but never answers.
    let socket = sway.socket().with_file_name("zbspwm-wayland-1.sock");
    let _silent = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let commands: Vec<_> = (0..7).map(|_| sway.start_znip("window --save")).collect();
    wait_for("a refused command", || {
        sway.notifications().contains("too many captures")
    });
    wait_for("a late command", || {
        sway.notifications().contains("zbspwm takes too long")
    });
    sway.znip("quit").succeeds();
    for command in commands {
        assert!(!command.done().is_ok());
    }

    sway.znip("clear").succeeds();
    sway.tell(&format!("output {FIRST} power off"));
    sway.znip("screen").fails(1, "Is the monitor on?");
    sway.tell(&format!("output {FIRST} power on"));
    read(&sway.znip("screen --save").succeeds());
    fs::remove_file(socket).unwrap();
}

#[test]
#[ignore = "needs sway"]
fn quit_waits_for_files_and_ends_the_rest() {
    let sway = Sway::start();
    let mut expected = 0;
    for _ in 0..10 {
        let captures: Vec<_> = (0..4).map(|_| sway.start_znip("screen --save")).collect();
        std::thread::sleep(std::time::Duration::from_millis(15));
        let quit = sway.start_znip("quit");
        // One that comes too late asks the next daemon.
        let late = sway.start_znip("clear");
        quit.done().succeeds();
        late.done().succeeds();
        for capture in captures {
            let capture = capture.done();
            if capture.is_ok() {
                read(&capture.succeeds());
                expected += 1;
            } else {
                capture.fails(1, "the background process ended");
            }
        }
        assert_eq!(sway.saved().len(), expected);
        for file in sway.saved() {
            read(file.to_str().unwrap());
        }
    }
}

#[test]
#[ignore = "needs sway"]
fn a_window_can_change_its_size_meanwhile() {
    let mut sway = Sway::start();
    sway.open("test");
    sway.tell("floating enable");
    for round in 0..40 {
        let zbspwm = sway.stand_in(window_answer(&sway));
        let capture = sway.start_znip("window --save");
        // Fewer than it tries.
        for step in 0..2 {
            let width = 200 + (round * 7 + step * 31) % 300;
            sway.tell(&format!("resize set {width} 200"));
        }
        let saved = read(&capture.done().succeeds());
        assert_eq!(saved.rgb.len(), saved.width * saved.height * 3);
        zbspwm.join().unwrap();
    }
}
