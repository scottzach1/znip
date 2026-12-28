//! Recording a window or a part of the screen.

use crate::picture::{BLUE, GREEN, Picture, RED, WHITE, is_dark, read};
use crate::sway::{FIRST, Finished, Started, Sway, wait_for};
use crate::zbspwm::placements;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Starts to select, with the pointer in a corner.
fn select(sway: &mut Sway, options: &str) -> Started {
    let command = sway.start_znip(&format!("record --now {options}"));
    wait_for("dark screen", || is_dark(sway.look().at(60, 20)));
    command
}

/// Records 200 by 100 pixels in the middle, half of them red and half green.
fn record(sway: &mut Sway, options: &str) -> Started {
    record_with(sway, |sway| select(sway, options))
}

/// The same with a command that has started to select, or is about to.
fn record_with(sway: &mut Sway, select: impl FnOnce(&mut Sway) -> Started) -> Started {
    let count = videos(sway).len();
    let command = select(sway);
    wait_for("dark screen", || is_dark(sway.look().at(60, 20)));
    sway.mouse(&[
        "move 220 50",
        "press",
        "move 300 80",
        "move 419 149",
        "release",
    ]);
    wait_for_start(sway, count);
    sway.mouse(&["move 10 10"]);
    command
}

/// The frame is there first, so until the file is too, nothing is in the recording.
fn wait_for_start(sway: &Sway, before: usize) {
    wait_for("recording", || videos(sway).len() > before);
    // Three frames, after which the pointer or a window can change.
    std::thread::sleep(Duration::from_millis(100));
}

/// The files of recordings that wait.
fn videos(sway: &Sway) -> Vec<PathBuf> {
    let files = std::fs::read_dir(sway.recordings()).into_iter().flatten();
    let paths = files.map(|file| file.unwrap().path());
    let mut videos: Vec<_> = paths
        .filter(|path| path.extension().is_some_and(|ending| ending == "mp4"))
        .collect();
    videos.sort();
    videos
}

fn stop(sway: &Sway, command: Started) -> Finished {
    sway.znip("record").succeeds();
    command.done()
}

/// The frames of a video, which has to be one that everything can play.
fn frames(video: &Path) -> Vec<Picture> {
    let run = |program: &str, options: &[&str]| {
        let mut command = Command::new(program);
        let command = command.args(["-v", "error"]).args(options).arg(video);
        command.args(if program == "ffmpeg" {
            // At a constant rate, though the file only has a frame where something changes.
            &[
                "-fps_mode",
                "cfr",
                "-r",
                "30",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-",
            ][..]
        } else {
            &[]
        });
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        output.stdout
    };
    let about = "stream=codec_name,width,height,pix_fmt,color_space";
    let options = [
        "-select_streams",
        "v",
        "-show_entries",
        about,
        "-of",
        "default=nk=1:nw=1",
    ];
    let about = String::from_utf8(run("ffprobe", &options)).unwrap();
    let about: Vec<_> = about.lines().collect();
    let ["h264", width, height, "yuv420p", "bt709"] = about[..] else {
        panic!("{about:?}");
    };
    let (width, height) = (width.parse().unwrap(), height.parse().unwrap());
    let all = run("ffmpeg", &["-i"]);
    let frames = all.chunks_exact(width * height * 3);
    frames
        .map(|rgb| Picture {
            width,
            height,
            rgb: rgb.to_vec(),
        })
        .collect()
}

/// Compression changes the colours a little.
fn is_near(found: [u8; 3], expected: [u8; 3]) -> bool {
    found.iter().zip(expected).all(|(a, b)| a.abs_diff(b) < 12)
}

fn has(picture: &Picture, places: &[(usize, usize, [u8; 3])]) {
    for &(x, y, expected) in places {
        let found = picture.at(x, y);
        assert!(is_near(found, expected), "{found:?} at {x}, {y}");
    }
}

#[test]
#[ignore = "needs sway"]
fn a_part_of_the_screen_becomes_a_video() {
    let mut sway = Sway::with_window("move 10 10");
    let command = record(&mut sway, "--save");
    let look = sway.look();
    // A frame around it, and the control below. The rest is darker.
    for (x, y) in [(300, 48), (300, 152), (218, 100), (422, 100)] {
        let [red, green, _] = look.at(x, y);
        assert!(
            red == 255 && (60..70).contains(&green),
            "{:?}",
            look.at(x, y)
        );
    }
    assert_eq!(look.at(320, 162), [34; 3]);
    assert!(is_dark(look.at(60, 20)), "{:?}", look.at(60, 20));
    assert_eq!((look.at(220, 50), look.at(230, 60)), (RED, RED));
    std::thread::sleep(Duration::from_millis(1500));
    let output = stop(&sway, command).succeeds();
    assert!(output.contains("/Videos/Recordings/region_20") && output.ends_with(".mp4\n"));
    let path = Path::new(output.trim_end());
    let frames = frames(path);
    // Nothing has changed on the screen, but the time has gone on.
    assert!((45..100).contains(&frames.len()), "{}", frames.len());
    // The pointer was in the corner at first.
    assert!(!is_near(frames[0].at(199, 99), GREEN));
    // The shade of the selection was gone before that.
    has(&frames[0], &[(0, 0, RED)]);
    for frame in &frames[frames.len() / 3..] {
        assert_eq!((frame.width, frame.height), (200, 100));
        // Neither the frame nor the shade of the selection is in it.
        has(
            frame,
            &[
                (0, 0, RED),
                (99, 99, RED),
                (102, 0, GREEN),
                (199, 99, GREEN),
            ],
        );
    }
    wait_for("the screen as before", || {
        let look = sway.look();
        (look.at(60, 20), look.at(300, 48), look.at(320, 162)) == (RED, RED, GREEN)
    });
    assert!(videos(&sway).is_empty());
}

/// Moves the pointer there in steps, faster than the monitor shows them.
fn drag(sway: &mut Sway, from: (i32, i32), to: (i32, i32)) {
    const STEPS: i32 = 60;
    for step in 1..=STEPS {
        let x = from.0 + (to.0 - from.0) * step / STEPS;
        let y = from.1 + (to.1 - from.1) * step / STEPS;
        sway.mouse(&[&format!("move {x} {y}")]);
        std::thread::sleep(Duration::from_millis(7));
    }
}

/// How much of the edge of a frame has a colour that is only around the area.
fn stains(frame: &Picture) -> usize {
    let (right, below) = (frame.width - 1, frame.height - 1);
    let rows = (0..frame.width).flat_map(|x| [(x, 0), (x, below)]);
    let columns = (0..frame.height).flat_map(|y| [(0, y), (right, y)]);
    // The red and the grey line, and the colours of the screen when they are darker.
    let around = [
        [255, 64, 64],
        [170; 3],
        [179, 0, 0],
        [0, 179, 0],
        [0, 0, 179],
        [179; 3],
    ];
    let is_stain = |&(x, y): &(usize, usize)| {
        let found = frame.at(x, y);
        let is_near = |colour: &[u8; 3]| found.iter().zip(colour).all(|(a, b)| a.abs_diff(*b) < 36);
        around.iter().any(is_near)
    };
    rows.chain(columns).filter(is_stain).count()
}

#[test]
#[ignore = "needs sway"]
fn the_area_can_be_moved_by_its_frame() {
    let mut sway = Sway::with_window("move 10 10");
    let command = record(&mut sway, "--save");
    // Nothing changes on the screen, so a frame is under way when it starts to move.
    std::thread::sleep(Duration::from_millis(500));
    sway.mouse(&["move 300 153", "press"]);
    drag(&mut sway, (300, 153), (100, 303));
    drag(&mut sway, (100, 303), (320, 233));
    sway.mouse(&["release", "move 10 10"]);
    // The area is around the middle of the screen now, with all that belongs to it.
    wait_for("frame", || {
        let look = sway.look();
        look.at(300, 128)[1].abs_diff(64) < 4 && look.at(340, 242) == [34; 3]
    });
    let look = sway.look();
    assert!(is_dark(look.at(230, 60)), "{:?}", look.at(230, 60));
    assert_eq!((look.at(241, 131), look.at(438, 131)), (RED, GREEN));
    std::thread::sleep(Duration::from_millis(500));

    // Past the edge of the monitor it stays there. It can also be moved during a pause.
    sway.znip("pause").succeeds();
    sway.mouse(&["move 300 127", "press", "move 100 120", "move 20 127"]);
    sway.mouse(&["release", "move 10 10"]);
    wait_for("frame", || sway.look().at(202, 180) == [170; 3]);
    sway.znip("pause").succeeds();
    std::thread::sleep(Duration::from_millis(500));
    let output = stop(&sway, command).succeeds();

    let frames = frames(Path::new(output.trim_end()));
    let quarters = [(10, 10, RED), (190, 10, GREEN), (10, 90, BLUE)];
    let is_middle = |frame: &&Picture| {
        let is_near = |&(x, y, colour)| is_near(frame.at(x, y), colour);
        quarters.iter().all(is_near)
    };
    assert!(frames.iter().filter(is_middle).count() > 5);
    has(&frames[0], &[(10, 60, RED), (150, 90, GREEN)]);
    has(
        &frames[frames.len() - 1],
        &[(100, 10, RED), (190, 90, BLUE)],
    );
    for (number, frame) in frames.iter().enumerate() {
        assert_eq!((frame.width, frame.height), (200, 100));
        // Where two colours of the screen meet, there may be a few. A line has 100 at least.
        assert!(stains(frame) < 20, "{} in {number}", stains(frame));
    }
    // It went along with the pointer, and not only at the end.
    let green = |frame: &Picture| (0..200).filter(|&x| is_near(frame.at(x, 5), GREEN)).count();
    let mut places: Vec<_> = frames.iter().map(green).collect();
    places.sort_unstable();
    places.dedup();
    assert!(places.len() > 10, "{places:?}");
}

#[test]
#[ignore = "needs sway"]
fn a_click_records_where_the_window_is() {
    let mut sway = Sway::with_two_windows();
    let zbspwm = sway.stand_in(placements(&sway));
    let command = sway.start_znip("record --now --save");
    zbspwm.join().unwrap();
    wait_for("selection", || {
        sway.mouse(&["move 211 110", "move 210 110"]);
        let look = sway.look();
        // The line around the window below the pointer.
        look.at(201, 101)[2] == 255 && is_dark(look.at(60, 20))
    });
    sway.mouse(&["press", "release", "move 10 10"]);
    wait_for_start(&sway, 0);
    // It goes on with the place where the window was.
    sway.tell("[app_id=above] move position 0 0");
    std::thread::sleep(Duration::from_millis(300));
    let output = stop(&sway, command).succeeds();
    assert!(output.contains("/above_20"), "{output}");
    let frames = frames(Path::new(output.trim_end()));
    let (first, last) = (&frames[0], &frames[frames.len() - 1]);
    assert_eq!((first.width, first.height), (200, 100));
    has(first, &[(10, 60, BLUE), (110, 10, GREEN), (150, 90, WHITE)]);
    // Of the window below, which is larger.
    has(last, &[(10, 60, RED), (110, 10, RED), (150, 90, WHITE)]);
}

#[test]
#[ignore = "needs sway"]
fn nothing_from_a_pause_is_in_the_video() {
    let mut sway = Sway::with_two_windows();
    sway.znip("pause").fails(1, "nothing is being recorded");
    let away = "[app_id=above] move position 0 200";
    sway.tell(away);
    // Once with the command, and once with the control.
    for with_control in [false, true] {
        let pause = |sway: &mut Sway| {
            if with_control {
                sway.mouse(&["move 262 176", "press", "release", "move 10 10"]);
            } else {
                sway.znip("pause").succeeds();
            }
        };
        let command = record(&mut sway, "--save");
        std::thread::sleep(Duration::from_millis(500));
        pause(&mut sway);
        // Its frame is grey meanwhile, and nothing is darker.
        wait_for("pause", || {
            sway.look().at(300, 48) == [170; 3] && sway.look().at(60, 20) == RED
        });
        sway.tell("[app_id=above] move position 220 50");
        std::thread::sleep(Duration::from_millis(1500));
        sway.tell(away);
        wait_for("red below", || sway.look().at(230, 60) == RED);
        pause(&mut sway);
        wait_for("recording", || {
            sway.look().at(300, 48)[1] < 70 && is_dark(sway.look().at(60, 20))
        });
        std::thread::sleep(Duration::from_millis(500));
        let output = stop(&sway, command).succeeds();
        let frames = frames(Path::new(output.trim_end()));
        // About a second, without the pause.
        assert!((25..60).contains(&frames.len()), "{}", frames.len());
        for frame in &frames {
            has(frame, &[(10, 60, RED), (150, 90, GREEN)]);
        }
    }
    // It can also end while it is paused.
    let command = record(&mut sway, "--save");
    sway.znip("pause").succeeds();
    std::thread::sleep(Duration::from_millis(1200));
    let output = stop(&sway, command).succeeds();
    let frames = frames(Path::new(output.trim_end()));
    assert!((1..30).contains(&frames.len()), "{}", frames.len());
}

/// Selects the usual area, and waits for the bar.
fn choose(sway: &mut Sway) -> Started {
    let command = sway.start_znip("record --save");
    wait_for("dark screen", || is_dark(sway.look().at(60, 20)));
    sway.mouse(&["move 220 50", "press", "move 300 80", "move 419 149"]);
    sway.mouse(&["release", "move 10 10"]);
    // The bar at the bottom, and a grey frame around the area.
    wait_for("bar", || {
        sway.look().at(330, 262)[0] < 50 && sway.look().at(300, 48) == [170; 3]
    });
    command
}

/// Lets znip hear a tone of a second, again and again, in place of what the computer plays.
fn play_tones(sway: &Sway) {
    sway.replace_program(
        "ffmpeg",
        "PATH=${PATH#*:}
        case \"$*\" in *pulse*)
            echo \"$*\" >>\"$XDG_RUNTIME_DIR/heard\"
            case \"$*\" in *SOURCE*) tone=660;; *) tone=440;; esac
            exec ffmpeg -v error -re -f lavfi -i sine=$tone:sample_rate=48000 \\
                -ac 2 -f s16le -flush_packets 1 pipe:1
        esac
        exec ffmpeg \"$@\"",
    );
}

/// How loud each tenth of a second of a video is. Empty without sound.
fn loudness(video: &Path) -> Vec<u32> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(video)
        .args(["-map", "0:a?", "-ac", "1", "-ar", "48000"])
        .args(["-f", "s16le", "-"])
        .output()
        .unwrap();
    let samples = output.stdout.as_chunks::<2>().0.iter();
    let samples: Vec<_> = samples.map(|bytes| i16::from_le_bytes(*bytes)).collect();
    let loudest = |part: &[i16]| part.iter().map(|s| u32::from(s.unsigned_abs())).max();
    samples.chunks(4800).filter_map(loudest).collect()
}

#[test]
#[ignore = "needs sway"]
fn a_bar_lets_the_user_choose_the_sound() {
    let mut sway = Sway::with_window("move 10 10");
    play_tones(&sway);
    // The cross ends it before there is anything.
    let command = choose(&mut sway);
    assert!(sway.recorded_nothing());
    sway.znip("pause").fails(1, "nothing is being recorded");
    sway.mouse(&["move 422 286", "press", "release"]);
    command.done().fails(3, "");
    wait_for("no bar", || sway.look().at(330, 262) == WHITE);

    // Without a choice there is no sound.
    let command = choose(&mut sway);
    sway.znip("record").succeeds();
    wait_for_start(&sway, 0);
    // Only the rest of the screen is darker there.
    assert!((170..190).contains(&sway.look().at(330, 262)[2]));
    let output = stop(&sway, command).succeeds();
    assert!(loudness(Path::new(output.trim_end())).is_empty());

    let command = choose(&mut sway);
    let button = |sway: &Sway| sway.look().at(205, 286)[0];
    assert!(button(&sway) < 50);
    sway.mouse(&["move 222 286", "press", "release", "move 10 10"]);
    wait_for("choice", || button(&sway) > 200);
    sway.mouse(&["move 376 286", "press", "release", "move 10 10"]);
    wait_for_start(&sway, 0);
    std::thread::sleep(Duration::from_millis(1500));
    sway.znip("pause").succeeds();
    std::thread::sleep(Duration::from_millis(1000));
    sway.znip("pause").succeeds();
    std::thread::sleep(Duration::from_millis(1500));
    let output = stop(&sway, command).succeeds();
    let video = Path::new(output.trim_end());
    let one = loudness(video);
    let length = frames(video).len() / 3;
    assert!(one.len().abs_diff(length) <= 2, "{} {length}", one.len());
    assert!((28..45).contains(&length), "{length}");
    // It takes a moment to begin, and its last pieces may still be on their way.
    let begins = one.iter().position(|&loud| loud > 2000).unwrap();
    assert!(begins < one.len() / 2, "{one:?}");
    let middle = &one[begins..one.len() - 4];
    // Only the first moment after the pause is silent.
    let silent = middle.iter().filter(|&&loud| loud < 2000).count();
    assert!(silent <= 2, "{one:?}");
    // Nothing of it is there twice.
    assert!(middle.iter().all(|&loud| loud < 4000), "{one:?}");

    // The choice stays, also for another daemon, and both together are louder.
    let command = choose(&mut sway);
    sway.mouse(&["move 270 286", "press", "release", "move 10 10"]);
    wait_for("choice", || sway.look().at(253, 286)[0] > 200);
    sway.znip("quit").succeeds();
    command.done().fails(3, "");
    let command = record(&mut sway, "--save");
    std::thread::sleep(Duration::from_millis(1500));
    let output = stop(&sway, command).succeeds();
    let both = loudness(Path::new(output.trim_end()));
    let usual = |mut all: Vec<u32>| {
        all.sort();
        all[all.len() / 2]
    };
    assert!(usual(both) > usual(one) + 300);
    let heard = std::fs::read_to_string(sway.waiting().with_file_name("heard")).unwrap();
    let sources: Vec<_> = heard
        .lines()
        .map(|line| line.contains("@DEFAULT_SOURCE@"))
        .collect();
    assert_eq!(
        sources
            .iter()
            .filter(|&&is_microphone| is_microphone)
            .count(),
        1
    );
    assert_eq!(sources.len(), 3);
}

#[test]
#[ignore = "needs sway"]
fn a_recording_goes_on_without_a_microphone() {
    let mut sway = Sway::with_window("move 10 10");
    sway.replace_program(
        "ffmpeg",
        "case \"$*\" in *pulse*) echo 'Connection refused' >&2; exit 1; esac
        PATH=${PATH#*:} exec ffmpeg \"$@\"",
    );
    let choices = sway.recordings().with_file_name("recording.json");
    sway.start_daemon();
    std::fs::write(choices, "{\"microphone\": true}").unwrap();
    sway.znip("quit").succeeds();
    let command = record(&mut sway, "--save");
    wait_for("notification", || {
        sway.notifications()
            .contains("goes on without the microphone: Connection refused")
    });
    std::thread::sleep(Duration::from_millis(500));
    let output = stop(&sway, command).succeeds();
    let video = Path::new(output.trim_end());
    assert!(!frames(video).is_empty());
    assert!(loudness(video).iter().all(|&loud| loud == 0));
}

/// Lets all cameras but number 10 see something pink on their left. That one is in use.
fn show_colours(sway: &Sway) {
    sway.replace_program(
        "ffmpeg",
        "PATH=${PATH#*:}
        case \"$*\" in *video10*) echo 'Device or resource busy' >&2; exit 1;;
        *v4l2*)
            while [ \"$1\" != -i ]; do shift; done
            shift 2
            exec ffmpeg -v error -re -f lavfi \\
                -i 'color=yellow:s=640x480:r=30,format=rgb24,drawbox=w=320:c=magenta:t=fill' \"$@\"
        esac
        exec ffmpeg \"$@\"",
    );
}

const YELLOW: [u8; 3] = [255, 255, 0];
const PINK: [u8; 3] = [255, 0, 255];
/// The switch of the camera.
const SWITCH: [&str; 4] = ["move 318 286", "press", "release", "move 10 10"];

fn is_on(sway: &Sway) -> bool {
    sway.look().at(301, 286)[0] > 200
}

/// Whether the camera of the usual area is at this place, as in a mirror.
fn is_at(sway: &Sway, x: usize, y: usize) -> bool {
    let look = sway.look();
    is_near(look.at(x + 16, y + 24), YELLOW) && is_near(look.at(x + 48, y + 24), PINK)
}

/// Whether a camera or something that is heard is open.
fn is_open(sway: &Sway) -> bool {
    !sway.helpers().is_empty()
}

#[test]
#[ignore = "needs sway"]
fn the_camera_is_in_the_video_where_the_user_puts_it() {
    let mut sway = Sway::with_window("move 10 10");
    sway.plug_in_camera(0, "Front", 0);
    sway.plug_in_camera(1, "Front", 1);
    sway.plug_in_camera(10, "Side", 0);
    show_colours(&sway);
    let command = choose(&mut sway);
    assert!(!is_on(&sway));
    // On, the other one, and then none.
    sway.mouse(&SWITCH);
    // In the lower right corner, with round corners.
    wait_for("camera", || is_at(&sway, 340, 86));
    assert!(is_on(&sway));
    assert_eq!(sway.look().at(340, 86), GREEN);
    sway.mouse(&SWITCH);
    wait_for("notification", || {
        sway.notifications().contains("resource busy")
    });
    wait_for("no camera", || {
        !is_on(&sway) && sway.look().at(372, 110) == GREEN
    });
    sway.mouse(&SWITCH);
    wait_for("camera", || is_at(&sway, 340, 86));

    // It follows the pointer in several steps, but not out of the area.
    sway.mouse(&["move 350 100", "press", "move 340 98", "move 320 90"]);
    wait_for("camera", || is_at(&sway, 310, 76));
    sway.mouse(&["move 100 20"]);
    wait_for("camera", || is_at(&sway, 220, 50));
    sway.mouse(&["move 330 90", "release", "move 340 91"]);
    wait_for("camera", || is_at(&sway, 320, 76));
    // It can be taken where it is now, also if the pointer has not moved since.
    sway.mouse(&[
        "press",
        "move 330 81",
        "release",
        "press",
        "move 340 91",
        "release",
    ]);
    wait_for("camera", || is_at(&sway, 320, 76));
    std::thread::sleep(Duration::from_millis(100));
    sway.mouse(&["press", "move 341 101", "release", "move 10 10"]);
    wait_for("camera", || is_at(&sway, 321, 86));

    sway.mouse(&["move 376 286", "press", "release", "move 10 10"]);
    wait_for_start(&sway, 0);
    std::thread::sleep(Duration::from_millis(400));
    // Also while it records.
    sway.mouse(&[
        "move 330 96",
        "press",
        "move 130 26",
        "release",
        "move 10 10",
    ]);
    wait_for("camera", || is_at(&sway, 220, 50));
    std::thread::sleep(Duration::from_millis(400));
    let output = stop(&sway, command).succeeds();
    let frames = frames(Path::new(output.trim_end()));
    has(
        &frames[2],
        &[(117, 60, YELLOW), (149, 60, PINK), (10, 20, RED)],
    );
    let last = &frames[frames.len() - 1];
    has(last, &[(16, 24, YELLOW), (48, 24, PINK), (149, 60, GREEN)]);
    wait_for("the screen as before", || sway.look().at(236, 74) == RED);

    // The next one has it at the same place from the start.
    let command = record(&mut sway, "--save");
    wait_for("camera", || is_at(&sway, 220, 50));
    let output = stop(&sway, command).succeeds();
    // Not a dark box until the camera is ready.
    let frames = self::frames(Path::new(output.trim_end()));
    has(&frames[0], &[(16, 24, YELLOW), (48, 24, PINK)]);
    // In a larger area it is larger too.
    let command = select(&mut sway, "");
    sway.mouse(&["move 220 50", "press", "move 300 80", "move 419 187"]);
    sway.mouse(&["release", "move 10 10"]);
    wait_for("larger camera", || {
        let look = sway.look();
        is_near(look.at(230, 110), YELLOW) && is_near(look.at(300, 110), PINK)
    });
    stop(&sway, command).succeeds();
    // Unplugged, there is none.
    std::fs::remove_dir_all(sway.waiting().with_file_name("cameras")).unwrap();
    let command = choose(&mut sway);
    assert!(!is_on(&sway));
    sway.mouse(&SWITCH);
    wait_for("notification", || {
        sway.notifications().contains("there is no camera")
    });
    sway.mouse(&["move 422 286", "press", "release"]);
    command.done().fails(3, "");
}

#[test]
#[ignore = "needs sway"]
fn cameras_can_be_told_apart_and_turned_off() {
    let mut sway = Sway::with_window("move 10 10");
    show_colours(&sway);
    // Two of a kind, and one after a third that is in use.
    sway.plug_in_camera(0, "Front", 0);
    sway.plug_in_camera(2, "Front", 0);
    sway.plug_in_camera(10, "Side", 0);
    sway.plug_in_camera(11, "Top", 0);
    let chosen = |sway: &Sway| {
        let file = sway.recordings().with_file_name("recording.json");
        std::fs::read_to_string(file).unwrap_or_default()
    };
    let command = choose(&mut sway);
    for name in ["Front", "Front 2"] {
        sway.mouse(&SWITCH);
        wait_for("choice", || chosen(&sway).contains(&format!("{name:?}")));
        wait_for("camera", || is_on(&sway) && is_at(&sway, 340, 86));
    }
    sway.mouse(&SWITCH);
    wait_for("failure", || sway.notifications().contains("resource busy"));
    wait_for("no camera", || !is_on(&sway) && !is_open(&sway));
    sway.mouse(&SWITCH);
    wait_for("camera", || is_on(&sway) && is_at(&sway, 340, 86));
    assert!(chosen(&sway).contains("Top"));
    // Nothing else may cover the bar, or have it in its picture.
    sway.znip("screen").fails(1, "about to start");
    // It stays for the next daemon.
    sway.znip("quit").succeeds();
    command.done().fails(3, "");
    wait_for("end of the camera", || !is_open(&sway));
    let command = choose(&mut sway);
    wait_for("camera", || is_on(&sway) && is_at(&sway, 340, 86));
    sway.mouse(&SWITCH);
    wait_for("no camera", || {
        !is_on(&sway) && sway.look().at(372, 110) == GREEN
    });
    wait_for("end of the camera", || !is_open(&sway));
    assert!(chosen(&sway).contains("null"));
    // Ctrl+C ends all of it.
    sway.mouse(&SWITCH);
    wait_for("camera", || is_on(&sway) && is_open(&sway));
    command.kill();
    wait_for("end of the camera", || !is_open(&sway));
    wait_for("the screen as before", || sway.look().at(330, 262) == WHITE);

    // Too small for one.
    let command = sway.start_znip("record");
    wait_for("dark screen", || is_dark(sway.look().at(60, 20)));
    sway.mouse(&["move 220 50", "press", "move 240 60", "move 259 89"]);
    sway.mouse(&["release", "move 10 10"]);
    wait_for("bar", || sway.look().at(330, 262)[0] < 50);
    assert!(!is_on(&sway));
    sway.mouse(&SWITCH);
    wait_for("notification", || {
        sway.notifications().contains("too small")
    });
    assert!(!is_on(&sway) && !is_open(&sway));
    command.kill();
}

#[test]
#[ignore = "needs sway"]
fn a_monitor_that_is_gone_ends_all() {
    let mut sway = Sway::with_window("move 10 10");
    show_colours(&sway);
    sway.plug_in_camera(0, "Front", 0);
    for is_recording in [false, true] {
        let command = choose(&mut sway);
        if !is_recording {
            sway.mouse(&SWITCH);
        }
        wait_for("camera", || is_at(&sway, 340, 86));
        if is_recording {
            sway.znip("record").succeeds();
            wait_for_start(&sway, 0);
            sway.znip("pause").succeeds();
        }
        sway.tell(&format!("output {FIRST} disable"));
        if is_recording {
            let output = command.done().succeeds();
            assert!(!frames(Path::new(output.trim_end())).is_empty());
        } else {
            command.done().fails(3, "");
        }
        wait_for("end of the camera", || !is_open(&sway));
        sway.tell(&format!("output {FIRST} enable"));
        sway.wait_for_size(641, 360);
        sway.mouse(&["move 10 10"]);
    }
}

#[test]
#[ignore = "needs sway"]
fn a_camera_that_ends_leaves_the_recording() {
    let mut sway = Sway::with_window("move 10 10");
    show_colours(&sway);
    sway.plug_in_camera(0, "Front", 0);
    let command = choose(&mut sway);
    sway.mouse(&SWITCH);
    wait_for("camera", || is_at(&sway, 340, 86));
    // It moves along with the area, and back.
    sway.mouse(&["move 300 46", "press", "move 290 40", "move 280 36"]);
    sway.mouse(&["release", "move 10 10"]);
    wait_for("camera", || is_at(&sway, 320, 76));
    sway.mouse(&["move 280 36", "press", "move 290 40", "move 300 46"]);
    sway.mouse(&["release", "move 10 10"]);
    wait_for("camera", || is_at(&sway, 340, 86));
    sway.znip("record").succeeds();
    wait_for_start(&sway, 0);
    for id in sway.helpers() {
        assert!(Command::new("kill").arg(id).status().unwrap().success());
    }
    wait_for("notification", || {
        sway.notifications().contains("cannot show the camera")
    });
    wait_for("no camera", || sway.look().at(356, 110) == GREEN);
    std::thread::sleep(Duration::from_millis(300));
    let output = stop(&sway, command).succeeds();
    let frames = frames(Path::new(output.trim_end()));
    has(&frames[0], &[(136, 60, YELLOW)]);
    has(&frames[frames.len() - 1], &[(136, 60, GREEN)]);
}

#[test]
#[ignore = "needs sway"]
fn nothing_heard_in_a_pause_is_in_the_video() {
    let mut sway = Sway::with_window("move 10 10");
    // A tenth of a second at a time, and much louder while there is a file.
    let make = "exec ffmpeg -v error -f lavfi -i sine=440:sample_rate=48000 -t 0.1 -ac 2 -f s16le";
    sway.replace_program(
        "ffmpeg",
        &format!(
            "PATH=${{PATH#*:}}
            cd \"$XDG_RUNTIME_DIR\"
            case \"$*\" in *pulse*)
                ({make} -af volume=0.5 -y soft)
                ({make} -af volume=6 -y loud)
                while :; do
                    if [ -e secret ]; then cat loud; else cat soft; fi || exit
                    sleep 0.1
                done
            esac
            exec ffmpeg \"$@\""
        ),
    );
    sway.start_daemon();
    sway.znip("quit").succeeds();
    let secret = sway.waiting().with_file_name("secret");
    let choices = sway.recordings().with_file_name("recording.json");
    std::fs::write(choices, "{\"system\": true}").unwrap();
    for has_pause in [false, true] {
        let command = record(&mut sway, "--save");
        std::thread::sleep(Duration::from_millis(1000));
        if has_pause {
            sway.znip("pause").succeeds();
        }
        std::fs::write(&secret, "").unwrap();
        std::thread::sleep(Duration::from_millis(600));
        std::fs::remove_file(&secret).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        if has_pause {
            sway.znip("pause").succeeds();
        }
        std::thread::sleep(Duration::from_millis(600));
        let output = stop(&sway, command).succeeds();
        let loud = loudness(Path::new(output.trim_end()));
        let loudest = loud.iter().max().unwrap();
        // Without the pause it is there, so this would notice.
        assert_eq!(*loudest > 8000, !has_pause, "{loud:?}");
        assert!(*loudest > 500, "{loud:?}");
    }
}

#[test]
#[ignore = "needs sway"]
fn a_recording_waits_as_a_card() {
    let mut sway = Sway::with_window("move 10 10");
    let command = record(&mut sway, "");
    // The control ends it. Its card is away from the area.
    sway.mouse(&["move 320 172", "press", "release", "move 600 10"]);
    command.done().succeeds();
    let [video] = &videos(&sway)[..] else {
        panic!("{:?}", videos(&sway));
    };
    wait_for("card", || sway.look().at(30, 330) != BLUE);
    // It has a picture of the first frame, with the mark of a recording in the middle.
    let look = sway.look();
    assert_eq!((look.at(40, 240), look.at(230, 240)), (RED, GREEN));
    assert_eq!(look.at(134, 284), WHITE);

    // Another program gets the file, also when the card is gone.
    sway.mouse(&["move 108 284", "press", "release"]);
    wait_for("end of the card", || sway.look().at(40, 240) == BLUE);
    let copied = sway.clipboard(&["wl-paste", "--type", "text/uri-list"]);
    let copied = String::from_utf8(copied).unwrap();
    let path = copied.strip_prefix("file://").unwrap().trim_end();
    assert!(
        path.contains("/region_20") && path.ends_with(".mp4"),
        "{path}"
    );
    assert!(!video.exists() && !frames(Path::new(path)).is_empty());
}

#[test]
#[ignore = "needs sway"]
fn a_recording_can_be_dragged_into_a_program() {
    let mut sway = Sway::start();
    sway.open_target("files", "text/uri-list");
    // The first move makes the pointer, which znip has to know before a click.
    sway.mouse(&["move 10 10"]);
    let background = sway.look().at(60, 240);
    let command = record(&mut sway, "");
    stop(&sway, command).succeeds();
    wait_for("card", || sway.look().at(134, 284) == WHITE);
    let before = sway.count("dragged");
    sway.mouse(&["move 60 240", "press"]);
    for step in 1..=5 {
        sway.mouse(&[&format!("move {} {}", 60 + step * 60, 240 - step * 20)]);
    }
    wait_for("drag", || sway.count("dragged") > before);
    sway.mouse(&["move 420 120", "release"]);
    let mut address = None;
    wait_for("drop", || {
        address = address.take().or(sway.dropped());
        address.is_some()
    });
    let address = String::from_utf8(address.unwrap()).unwrap();
    let path = address.strip_prefix("file://").unwrap().trim_end();
    assert!(path.ends_with(".mp4"), "{path}");
    // The card is gone, but the program can still open the file, until all is closed.
    wait_for("no card", || sway.look().at(60, 240) == background);
    wait_for("no file", || videos(&sway).is_empty());
    assert!(!frames(Path::new(path)).is_empty());
    sway.znip("clear").succeeds();
    assert!(!Path::new(path).exists());
}

#[test]
#[ignore = "needs sway"]
fn the_end_of_the_command_or_of_znip_keeps_the_recording() {
    let mut sway = Sway::with_window("move 10 10");
    record(&mut sway, "").kill();
    wait_for("card", || sway.look().at(40, 240) == RED);
    let command = record(&mut sway, "");
    sway.znip("quit").succeeds();
    command.done().succeeds();
    assert_eq!(videos(&sway).len(), 2);
    for video in videos(&sway) {
        assert!(!frames(&video).is_empty());
        assert_eq!(video.metadata().unwrap().mode() & 0o777, 0o600);
    }
    sway.znip("clear").succeeds();
    assert!(sway.recorded_nothing());
    // After a crash, `ffmpeg` still finishes its file, which may take longer than the restart.
    sway.replace_program(
        "ffmpeg",
        "(cat; sleep 1) | PATH=${PATH#*:} exec ffmpeg \"$@\"",
    );
    let command = record(&mut sway, "");
    // Or the command would take it for one that was just about to end, and ask the next.
    std::thread::sleep(Duration::from_millis(600));
    sway.kill_daemon();
    command.done().fails(1, "ended before it was done");
    sway.start_daemon();
    assert_eq!(sway.look().at(40, 240), BLUE);
    wait_for("card", || sway.look().at(40, 240) == RED);
    let [video] = &videos(&sway)[..] else {
        panic!("{:?}", videos(&sway));
    };
    assert!(!frames(video).is_empty());
}

#[test]
#[ignore = "needs sway"]
fn a_hotkey_hit_twice_starts_one_recording() {
    let mut sway = Sway::with_window("move 10 10");
    sway.start_daemon();
    // Both come before there is anything to select.
    let _silent = sway.stand_in_silently();
    let command = record_with(&mut sway, |sway| {
        let command = sway.start_znip("record --now --save");
        std::thread::sleep(Duration::from_millis(50));
        let second = sway.start_znip("record --now --save");
        second.done().fails(1, "being selected already");
        command
    });
    // It would be darker still if anything else covered the screen.
    assert!(is_dark(sway.look().at(60, 20)));
    let output = stop(&sway, command).succeeds();
    assert!(!frames(Path::new(output.trim_end())).is_empty());
}

#[test]
#[ignore = "needs sway"]
fn a_monitor_that_changes_ends_the_recording() {
    let mut sway = Sway::with_window("move 10 10");
    for change in ["scale 2", "mode --custom 800x600"] {
        let command = record(&mut sway, "--save");
        sway.tell(&format!("output {FIRST} {change}"));
        let output = command.done().succeeds();
        let frames = frames(Path::new(output.trim_end()));
        assert_eq!((frames[0].width, frames[0].height), (200, 100));
        wait_for("notification", || {
            sway.notifications().contains("the monitor has changed")
        });
        sway.tell(&format!("output {FIRST} scale 1 mode --custom 641x360"));
        sway.wait_for_size(641, 360);
    }
}

#[test]
#[ignore = "needs sway"]
fn it_says_why_it_cannot_record() {
    let mut sway = Sway::with_window("move 10 10");
    // One that ends at once, as an `ffmpeg` without this encoder does.
    sway.replace_program("ffmpeg", "echo 'Unknown encoder libx264' >&2; exit 1");
    let command = select(&mut sway, "");
    sway.mouse(&[
        "move 220 50",
        "press",
        "move 300 80",
        "move 419 149",
        "release",
    ]);
    command.done().fails(1, "Unknown encoder libx264");
    wait_for("the screen as before", || sway.look().at(300, 48) == RED);
    assert!(sway.recorded_nothing());
    // Nothing is left that would be in the way of the next one.
    let command = select(&mut sway, "");
    sway.mouse(&["escape"]);
    command.done().fails(3, "");
}

#[test]
#[ignore = "needs sway"]
fn a_scaled_or_turned_monitor_gives_the_right_pixels() {
    let mut sway = Sway::with_window("move 10 10");
    // The size of the screen in the pixels of the mouse is always 641 by 360.
    for (scale, transform, width, height) in [
        ("1.25", "normal", 512, 288),
        ("1", "90", 360, 641),
        ("1.5", "flipped-270", 240, 427),
    ] {
        sway.tell(&format!(
            "output {FIRST} scale {scale} transform {transform}"
        ));
        sway.wait_for_size(width, height);
        let whole = read(&sway.znip("screen --save").succeeds());
        let command = select(&mut sway, "--save");
        sway.mouse(&["move 160 90", "press", "move 300 170", "move 480 270"]);
        sway.mouse(&["release"]);
        wait_for_start(&sway, 0);
        sway.mouse(&["move 10 10"]);
        std::thread::sleep(Duration::from_millis(200));
        let output = stop(&sway, command).succeeds();
        let frames = frames(Path::new(output.trim_end()));
        let part = &frames[frames.len() - 1];
        let near = |at: usize, expected: usize| at.abs_diff(expected) <= 4;
        assert!(near(part.width, whole.width / 2), "{scale} {}", part.width);
        assert!(
            near(part.height, whole.height / 2),
            "{scale} {}",
            part.height
        );
        // In each quarter, away from where they meet.
        for (x, y) in [(20, 20), (120, 20), (20, 100), (120, 100)] {
            let (x, y) = (x * part.width / 160, y * part.height / 160);
            let expected = whole.at(whole.width / 4 + x, whole.height / 4 + y);
            has(part, &[(x, y, expected)]);
        }
    }
}

#[test]
#[ignore = "needs sway"]
fn cards_are_not_in_a_recording() {
    let mut sway = Sway::with_window("move 10 10");
    // Where the cards are, what is below them, and an area away from them.
    for (corner, left, below, away) in [
        ("bottom-left", 0, BLUE, 400),
        ("bottom-right", 369, WHITE, 60),
    ] {
        sway.write_config(&format!(
            "[cards]\nposition = '{corner}'\n[recording]\ndirectory = '~/clips'\nfps = 10\ndim = 0\nframe = 8"
        ));
        sway.znip("screen").succeeds();
        // In the red part of the card.
        let card = (left + 76, 230);
        wait_for("card", || sway.look().at(card.0, card.1) == RED);
        for (start, is_visible) in [(away, true), (left + 50, false)] {
            let command = select(&mut sway, "--save");
            sway.mouse(&[&format!("move {start} 200"), "press"]);
            sway.mouse(&[&format!("move {} 240", start + 50)]);
            sway.mouse(&[&format!("move {} 299", start + 149), "release"]);
            wait_for_start(&sway, 0);
            sway.mouse(&["move 10 10"]);
            let expected = if is_visible { RED } else { below };
            assert_eq!(sway.look().at(card.0, card.1), expected, "{corner} {start}");
            // The frame is as thick as it can be, and starts one pixel above the area.
            let look = sway.look();
            let is_red = |y| look.at(start + 60, y)[1].abs_diff(64) < 4;
            assert!((191..=198).all(is_red) && !is_red(190) && !is_red(199));
            let output = stop(&sway, command).succeeds();
            assert!(output.contains("/clips/region_20"), "{output}");
            if !is_visible {
                for frame in frames(Path::new(output.trim_end())) {
                    has(&frame, &[(26, 30, below)]);
                }
            }
            wait_for("card", || sway.look().at(card.0, card.1) == RED);
        }
        sway.znip("clear").succeeds();
    }
}
