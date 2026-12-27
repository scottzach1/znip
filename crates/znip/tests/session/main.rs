//! Runs znip in a headless Sway, which every test starts for itself. They need `sway`,
//! so they only run with `--ignored`.

#![allow(
    clippy::disallowed_methods,
    clippy::panic,
    clippy::unwrap_used,
    reason = "a test may wait, and fails by panicking"
)]

mod capture;
mod cards;
mod copying;
mod dragging;
mod editing;
mod editor;
mod hand;
mod pick;
mod picture;
mod record;
mod region;
mod select;
mod sway;
mod zbspwm;

use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use sway::{Sway, wait_for};

#[test]
#[ignore = "needs sway"]
fn commands_start_one_daemon_and_quit_ends_it() {
    let sway = Sway::start();
    // Ends nothing, and starts nothing for that.
    sway.znip("quit").succeeds();
    assert_eq!(sway.daemons(), 0);

    for _ in 0..10 {
        let commands: Vec<_> = (0..8).map(|_| sway.start_znip("clear")).collect();
        for command in commands {
            command.done().succeeds();
        }
        // Those that lost the race may still be on their way out.
        wait_for("a single daemon", || sway.daemons() == 1);
        let mode = std::fs::metadata(sway.socket())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        sway.znip("quit").succeeds();
        assert!(!sway.socket().exists());
        wait_for("no daemon", || sway.daemons() == 0);
    }
}

#[test]
#[ignore = "needs sway"]
fn a_new_daemon_can_start_right_after_quit() {
    let sway = Sway::start();
    for _ in 0..50 {
        sway.znip("clear").succeeds();
        let quits: Vec<_> = (0..3).map(|_| sway.start_znip("quit")).collect();
        for quit in quits {
            quit.done().succeeds();
        }
        sway.znip("clear").succeeds();
    }
    assert!(sway.socket().exists());
}

#[test]
#[ignore = "needs sway"]
fn commands_during_quit_reach_the_next_daemon() {
    let sway = Sway::start();
    for _ in 0..40 {
        sway.znip("clear").succeeds();
        let commands: Vec<_> = ["clear", "quit", "clear", "clear"]
            .map(|line| sway.start_znip(line))
            .into_iter()
            .collect();
        for command in commands {
            command.done().succeeds();
        }
    }
}

#[test]
#[ignore = "needs sway"]
fn others_get_their_turn_in_a_flood() {
    let sway = Sway::start();
    sway.znip("clear").succeeds();
    // More than may wait, and all of them hang up without a word.
    let idle: Vec<_> = (0..100)
        .map(|_| UnixStream::connect(sway.socket()).unwrap())
        .collect();
    drop(idle);
    let is_over = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !is_over.load(Ordering::Relaxed) {
                let _ = UnixStream::connect(sway.socket());
            }
        });
        let start = Instant::now();
        let clear = sway.znip("clear");
        // First, or a failure would never end.
        is_over.store(true, Ordering::Relaxed);
        clear.succeeds();
        assert!(start.elapsed() < Duration::from_secs(1));
    });
}

#[test]
#[ignore = "needs sway"]
fn a_crash_leaves_nothing_in_the_way() {
    let sway = Sway::start();
    sway.znip("clear").succeeds();
    sway.kill_daemon();
    wait_for("the end of the daemon", || sway.daemons() == 0);
    assert!(sway.socket().exists());
    sway.znip("clear").succeeds();
}

#[test]
#[ignore = "needs sway"]
fn the_daemon_ends_with_the_compositor() {
    let mut sway = Sway::start();
    sway.znip("clear").succeeds();
    sway.stop();
    wait_for("the end of the daemon", || sway.daemons() == 0);
    assert!(!sway.socket().exists());
    assert!(sway.log().contains("lost the compositor"));
    sway.znip("clear").fails(1, "cannot reach the compositor");
    // For the hotkeys, which have no terminal.
    wait_for("notification", || {
        sway.notifications().contains("cannot reach the compositor")
    });
}

#[test]
#[ignore = "needs sway"]
fn the_daemon_does_not_need_its_log() {
    let mut sway = Sway::start();
    sway.fill_log();
    sway.znip("clear").succeeds();
    sway.stop();
    wait_for("the end of the daemon", || sway.daemons() == 0);
    // It would still be there after a crash.
    assert!(!sway.socket().exists());
}

#[test]
#[ignore = "needs sway"]
fn mistakes_have_their_own_exit_code() {
    let sway = Sway::start();
    sway.znip("shot<b>").fails(2, "unknown command 'shot<b>'");
    sway.znip("screen --a&b")
        .fails(2, "unknown argument '--a&b'");
    wait_for("both notifications", || {
        let shown = sway.notifications();
        shown.contains("'shot&lt;b>'") && shown.contains("'--a&amp;b'")
    });
}

#[test]
#[ignore = "needs sway"]
fn bad_clients_are_no_trouble() {
    let sway = Sway::start();
    sway.znip("clear").succeeds();
    let send = |bytes: &[u8]| {
        let mut stream = UnixStream::connect(sway.socket()).unwrap();
        let timeout = Some(Duration::from_secs(5));
        stream.set_read_timeout(timeout).unwrap();
        stream.set_write_timeout(timeout).unwrap();
        // The daemon may hang up before it has read everything.
        let _ = stream.write_all(bytes);
        stream
    };
    let answer = |mut stream: UnixStream| {
        let mut text = String::new();
        match stream.read_to_string(&mut text) {
            // It hung up before it had read everything.
            Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
            result => drop(result.unwrap()),
        }
        text
    };
    let silent = send(b"");
    let unfinished = send(b"\"clear\"");
    assert!(answer(send(b"nonsense\n")).contains("unknown message"));
    assert!(answer(send(&vec![b'x'; 1 << 20])).is_empty());
    let mut padded = vec![b' '; 64 * 1024];
    padded.extend(b"\"clear\"\n");
    assert!(answer(send(&padded)).is_empty());
    drop(send(b"\"clear\"\n"));
    // Served while others are slow, which end up without an answer.
    sway.znip("clear").succeeds();
    assert!(answer(silent).is_empty());
    assert!(answer(unfinished).is_empty());
    assert_eq!(sway.daemons(), 1);
}

#[test]
#[ignore = "needs sway"]
fn a_daemon_without_files_pauses_and_goes_on() {
    let sway = Sway::start();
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
