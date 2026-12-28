//! A headless Sway with files of its own, and znip in it.

use std::fmt::Display;
use std::fs::{self, Permissions};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::picture::Picture;

const DISPLAY: &str = "wayland-1";

/// What the tests call the first monitor.
pub const FIRST: &str = "HEADLESS-1";
pub const SECOND: &str = "HEADLESS-2";

const CONFIG: &str = "\
default_border none
output HEADLESS-1 resolution 641x360 position 0 0
output HEADLESS-2 resolution 400x300 position 641 0
for_window [app_id=\"znip-edit\"] fullscreen enable
";

pub struct Sway {
    process: Child,
    windows: Vec<Child>,
    pointer: Option<Child>,
    dir: PathBuf,
}

/// A command that runs.
pub struct Started(Child);

/// A command that is done.
pub struct Finished(Output);

/// Waits until something is true, or fails after some seconds.
pub fn wait_for(what: &str, mut is_true: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_true() {
        assert!(start.elapsed() < Duration::from_secs(10), "no {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl Sway {
    pub fn start() -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("znip-test-{}-{count}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(dir.join("bin")).unwrap();
        fs::write(dir.join("config"), CONFIG).unwrap();
        // Instead of showing notifications to whoever runs the tests.
        let notify = dir.join("bin/notify-send");
        fs::write(
            &notify,
            "#!/bin/sh\necho \"$*\" >>\"$XDG_RUNTIME_DIR/notified\"\n",
        )
        .unwrap();
        fs::set_permissions(&notify, Permissions::from_mode(0o755)).unwrap();

        let log = fs::File::create(dir.join("sway.log")).unwrap();
        let mut command = Command::new("sway");
        command.arg("-c").arg(dir.join("config"));
        // Not the compositor that the tests run in.
        for name in ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY", "SWAYSOCK"] {
            command.env_remove(name);
        }
        let process = command
            .env("XDG_RUNTIME_DIR", &dir)
            .env("WLR_BACKENDS", "headless")
            .env("WLR_RENDERER", "pixman")
            .env("WLR_LIBINPUT_NO_DEVICES", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .expect("cannot start sway");
        let sway = Self {
            process,
            windows: Vec::new(),
            pointer: None,
            dir,
        };
        // Either can come first.
        wait_for("display of sway", || {
            sway.dir.join(DISPLAY).exists() && sway.control().is_some()
        });
        sway
    }

    /// With a window that fills the screen, and the mouse at a place.
    pub fn with_window(mouse: &str) -> Self {
        let mut sway = Self::start();
        sway.open("test");
        sway.mouse(&[mouse]);
        sway
    }

    /// With a window that fills the screen, called below, and a small one over it.
    pub fn with_two_windows() -> Self {
        let mut sway = Self::start();
        sway.open("below");
        sway.open("above");
        sway.tell("floating enable, resize set 200 100, move position 200 100");
        sway.wait_for_size(200, 100);
        // Outside of both, once the lower one is not in the list.
        sway.mouse(&["move 10 10"]);
        sway
    }

    pub fn stop(&mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
    }

    /// Runs a command of Sway.
    pub fn tell(&self, line: &str) {
        self.message(&[line]);
    }

    /// The socket that takes commands of Sway.
    fn control(&self) -> Option<PathBuf> {
        let files = fs::read_dir(&self.dir).unwrap();
        files.map(|file| file.unwrap().path()).find(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with("sway-ipc.")
        })
    }

    fn message(&self, arguments: &[&str]) -> Value {
        let output = Command::new("swaymsg")
            .args(["--raw", "--socket"])
            .arg(self.control().expect("no socket of sway"))
            .args(arguments)
            .output()
            .unwrap();
        assert!(output.status.success(), "{arguments:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn helper(&self, name: &str) -> Command {
        self.program(&format!("examples/{name}"))
    }

    /// One of those that Cargo has built.
    fn program(&self, path: &str) -> Command {
        // Not next to the tests, which newer versions of Cargo keep elsewhere.
        let build = Path::new(env!("CARGO_BIN_EXE_znip")).parent().unwrap();
        let mut command = Command::new(build.join(path));
        command
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("WAYLAND_DISPLAY", DISPLAY)
            .env_remove("WAYLAND_SOCKET");
        command
    }

    /// Does something with a mouse or a keyboard. `move X Y` is a place on the first
    /// monitor, and `over X Y WIDTH HEIGHT` one among all, which are that large together.
    /// `press`, `release` and `right` are for the buttons, and `key N`, `control N`, `down N`,
    /// `up N` and `escape` for keys, by their number.
    pub fn mouse(&mut self, actions: &[&str]) {
        if self.pointer.is_none() {
            let mut helper = self.helper("pointer");
            let helper = helper.stdin(Stdio::piped()).stdout(Stdio::piped());
            self.pointer = Some(helper.spawn().expect("no pointer"));
        }
        let pointer = self.pointer.as_mut().unwrap();
        for action in actions {
            let to = pointer.stdin.as_mut().unwrap();
            writeln!(to, "{action}").unwrap();
            // It answers when the compositor has it.
            let mut answer = [0; 1];
            let from = pointer.stdout.as_mut().unwrap();
            from.read_exact(&mut answer).unwrap();
        }
    }

    /// Adds a monitor with these settings to the right of the first one.
    pub fn plug_in(&self, settings: &str) {
        self.tell("create_output");
        self.tell(&format!("output {SECOND} {settings}"));
        self.tell(&format!("focus output {SECOND}"));
        wait_for("second monitor", || {
            self.znip(&format!("screen --output {SECOND}")).is_ok()
        });
        self.znip("clear").succeeds();
    }

    /// Runs `wl-copy` or `wl-paste` and returns what it prints.
    pub fn clipboard(&self, line: &[&str]) -> Vec<u8> {
        let output = Command::new("timeout")
            .arg("9")
            .args(line)
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("WAYLAND_DISPLAY", DISPLAY)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        output.unwrap().stdout
    }

    /// Asks for what was copied so many times, without ever reading it.
    pub fn start_greedy(&mut self, options: &str) {
        let mut helper = self.helper("greedy");
        let helper = helper.args(options.split(' ')).stdin(Stdio::piped());
        let mut greedy = helper.stdout(Stdio::piped()).spawn().unwrap();
        let mut done = [0; 5];
        greedy
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut done)
            .unwrap();
        self.windows.push(greedy);
    }

    /// What is on the first monitor, seen by another program.
    pub fn look(&self) -> Picture {
        self.look_at(FIRST)
    }

    pub fn look_at(&self, monitor: &str) -> Picture {
        let output = Command::new("grim")
            .args(["-t", "ppm", "-o", monitor, "-"])
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("WAYLAND_DISPLAY", DISPLAY)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        // Three lines: P6, the size and 255.
        let mut parts = output.stdout.splitn(4, |&byte| byte == b'\n');
        let size = parts.nth(1).unwrap().to_vec();
        let size = String::from_utf8(size).unwrap();
        let (width, height) = size.split_once(' ').unwrap();
        Picture {
            width: width.parse().unwrap(),
            height: height.parse().unwrap(),
            rgb: parts.nth(1).unwrap().to_vec(),
        }
    }

    /// The files of captures that wait.
    pub fn kept(&self) -> Vec<String> {
        let folder = fs::read_dir(self.waiting());
        let name = |file: std::io::Result<fs::DirEntry>| {
            let name = file.unwrap().file_name().into_string();
            name.unwrap()
        };
        let mut names: Vec<_> = folder.unwrap().map(name).collect();
        names.sort();
        names
    }

    /// The folder for them.
    pub fn waiting(&self) -> PathBuf {
        self.dir.join(format!("znip-{DISPLAY}"))
    }

    /// The folder for recordings.
    pub fn recordings(&self) -> PathBuf {
        self.dir
            .join(format!(".local/state/znip/recordings-{DISPLAY}"))
    }

    pub fn recorded_nothing(&self) -> bool {
        let files = fs::read_dir(self.recordings());
        files.is_ok_and(|mut files| files.next().is_none())
    }

    /// Lets znip find a script in place of a program.
    pub fn replace_program(&self, name: &str, script: &str) {
        let path = self.dir.join("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
    }

    /// Lets znip find something that looks like a camera, or like another part of one.
    pub fn plug_in_camera(&self, number: u32, name: &str, index: u32) {
        let folder = self.dir.join(format!("cameras/video{number}"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("name"), format!("{name}\n")).unwrap();
        fs::write(folder.join("index"), format!("{index}\n")).unwrap();
    }

    pub fn write_kept(&self, name: &str, text: &str) {
        fs::write(self.waiting().join(name), text).unwrap();
    }

    /// Opens a window with four colours and waits until it is there.
    pub fn open(&mut self, app_id: &str) {
        self.open_for(app_id, None);
    }

    /// Opens a window that takes what is dropped on it as this type.
    pub fn open_target(&mut self, app_id: &str, kind: &str) {
        self.open_for(app_id, Some(kind));
    }

    /// What was dropped on the newest window that takes something.
    pub fn dropped(&self) -> Option<Vec<u8>> {
        let bytes = fs::read(self.dir.join("dropped")).ok()?;
        fs::remove_file(self.dir.join("dropped")).unwrap();
        Some(bytes)
    }

    fn open_for(&mut self, app_id: &str, kind: Option<&str>) {
        // A new file, as earlier windows still write into theirs.
        let size = self.dir.join("size");
        let _ = fs::remove_file(&size);
        let window = self
            .helper("window")
            .arg(app_id)
            .arg(self.dir.join("dropped"))
            .args(kind)
            .stdout(fs::File::create(size).unwrap())
            .stderr(fs::File::create(self.dir.join("clicks")).unwrap())
            .spawn();
        self.windows.push(window.expect("cannot open a window"));
        wait_for("window", || {
            let window = self.focused_window();
            window.is_some_and(|window| window["app_id"] == app_id)
        });
        let rect = &self.focused_window().unwrap()["rect"];
        self.wait_for_size(&rect["width"], &rect["height"]);
    }

    /// How often the mouse did this to the newest window: `enter`, `click` or `dragged`.
    pub fn count(&self, what: &str) -> usize {
        let events = fs::read_to_string(self.dir.join("clicks")).unwrap();
        events.lines().filter(|line| *line == what).count()
    }

    /// Lets the newest window hang, or go on.
    pub fn signal_window(&self, signal: &str) {
        let id = self.windows.last().unwrap().id().to_string();
        let done = Command::new("kill").args([signal, &id]).status();
        assert!(done.unwrap().success());
    }

    pub fn close_windows(&mut self) {
        for mut window in self.windows.drain(..) {
            window.kill().unwrap();
            window.wait().unwrap();
        }
        wait_for("empty screen", || self.focused_window().is_none());
    }

    /// Waits until the newest window has drawn itself with this size.
    pub fn wait_for_size(&self, width: impl Display, height: impl Display) {
        let expected = format!("{width} {height}");
        wait_for(&format!("window of {expected}"), || {
            let sizes = fs::read_to_string(self.dir.join("size")).unwrap();
            sizes.lines().last() == Some(&expected)
        });
    }

    pub fn focused_window(&self) -> Option<Value> {
        fn find(node: &Value) -> Option<Value> {
            if node["focused"] == true && node["app_id"].is_string() {
                return Some(node.clone());
            }
            let children = ["nodes", "floating_nodes"].map(|name| node[name].as_array());
            children.into_iter().flatten().flatten().find_map(find)
        }
        find(&self.message(&["-t", "get_tree"]))
    }

    /// Every window, from the bottom to the top.
    pub fn windows_on_screen(&self) -> Vec<Value> {
        fn collect(node: &Value, key: &str, found: &mut Vec<Value>) {
            for child in node[key].as_array().into_iter().flatten() {
                if child["app_id"].is_string() {
                    found.push(child.clone());
                }
                collect(child, key, found);
                collect(child, "floating_nodes", found);
            }
        }
        let mut found = Vec::new();
        collect(&self.message(&["-t", "get_tree"]), "nodes", &mut found);
        found
    }

    /// Takes questions in place of zbspwm, but never answers. Dropping it ends that.
    pub fn stand_in_silently(&self) -> UnixListener {
        let path = self.dir.join(format!("zbspwm-{DISPLAY}.sock"));
        let _ = fs::remove_file(&path);
        UnixListener::bind(path).unwrap()
    }

    /// Answers one question in place of zbspwm, and returns what it was.
    pub fn stand_in(&self, answer: Vec<u8>) -> std::thread::JoinHandle<String> {
        let listener = self.stand_in_silently();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut question = [0; 1024];
            let count = stream.read(&mut question).unwrap();
            stream.write_all(&answer).unwrap();
            String::from_utf8(question[..count].to_vec()).unwrap()
        })
    }

    pub fn write_config(&self, text: &str) {
        fs::create_dir_all(self.dir.join(".config/znip")).unwrap();
        fs::write(self.dir.join(".config/znip/config.toml"), text).unwrap();
    }

    /// Where captures are saved without a config.
    pub fn saved(&self) -> Vec<PathBuf> {
        let folder = fs::read_dir(self.dir.join("Pictures/Screenshots"));
        folder.map_or(Vec::new(), |files| {
            files.map(|file| file.unwrap().path()).collect()
        })
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.join(format!("znip-{DISPLAY}.sock"))
    }

    pub fn start_znip(&self, line: &str) -> Started {
        let path = std::env::var("PATH").unwrap();
        // As many files as in most sessions, whatever the limit is for the tests.
        let child = Command::new("prlimit")
            .args(["--nofile=1024:", env!("CARGO_BIN_EXE_znip")])
            .args(line.split_whitespace())
            .env("PATH", format!("{}:{path}", self.dir.join("bin").display()))
            .env("HOME", &self.dir)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_STATE_HOME")
            .env_remove("BSPWM_SOCKET")
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("WAYLAND_DISPLAY", DISPLAY)
            .env_remove("WAYLAND_SOCKET")
            // Never one of this computer.
            .env("ZNIP_CAMERAS", self.dir.join("cameras"))
            // For the editor.
            .env("LIBGL_ALWAYS_SOFTWARE", "1")
            .env_remove("DISPLAY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        Started(child.unwrap())
    }

    /// Starts the editor.
    pub fn edit(&self, from: &Path, to: &Path) -> Started {
        let child = self
            .program("znip-edit")
            .args([from, to])
            // There may be no GPU, and it is only one window.
            .env("LIBGL_ALWAYS_SOFTWARE", "1")
            .env_remove("DISPLAY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        Started(child.expect("no znip-edit. Run: cargo build --bins"))
    }

    pub fn znip(&self, line: &str) -> Finished {
        self.start_znip(line).done()
    }

    /// Starts a daemon with a command that does nothing else.
    pub fn start_daemon(&self) {
        self.znip("screen --output none").fails(1, "no monitor");
    }

    /// What `notify-send` was called with.
    pub fn notifications(&self) -> String {
        fs::read_to_string(self.dir.join("notified")).unwrap_or_default()
    }

    /// How many daemons belong to this Sway.
    pub fn daemons(&self) -> usize {
        self.daemon_ids().len()
    }

    /// How many threads the daemon has.
    pub fn threads(&self) -> usize {
        let ids = self.daemon_ids();
        let tasks = ids
            .iter()
            .map(|id| fs::read_dir(format!("/proc/{id}/task")));
        tasks.map(|tasks| tasks.unwrap().count()).sum()
    }

    /// How long the daemon has kept a processor busy, in hundredths of a second.
    pub fn work(&self) -> u32 {
        let ids = self.daemon_ids();
        let work = ids.iter().map(|id| {
            let line = fs::read_to_string(format!("/proc/{id}/stat")).unwrap();
            // The name before them could have spaces.
            let (_, numbers) = line.rsplit_once(')').unwrap();
            let numbers = numbers.split_whitespace().skip(11).take(2);
            numbers.map(|n| n.parse::<u32>().unwrap()).sum::<u32>()
        });
        work.sum()
    }

    /// Lets no daemon that starts from now on write to its log.
    pub fn fill_log(&self) {
        let log = self.dir.join(format!("znip-{DISPLAY}.log"));
        let _ = fs::remove_file(&log);
        std::os::unix::fs::symlink("/dev/full", log).unwrap();
    }

    /// How many files the daemon may open, until it is changed again.
    pub fn limit_files(&self, count: usize) {
        for id in self.daemon_ids() {
            let arguments = [&format!("--nofile={count}:"), "--pid", &id];
            let status = Command::new("prlimit").args(arguments).status();
            assert!(status.unwrap().success());
        }
    }

    pub fn log(&self) -> String {
        fs::read_to_string(self.dir.join(format!("znip-{DISPLAY}.log"))).unwrap()
    }

    pub fn kill_daemon(&self) {
        for id in self.daemon_ids() {
            let status = Command::new("kill").args(["-KILL", &id]).status();
            assert!(status.unwrap().success());
        }
    }

    /// The programs that have a camera or a microphone open for the daemon.
    pub fn helpers(&self) -> Vec<String> {
        let ours = format!("XDG_RUNTIME_DIR={}", self.dir.display());
        let is_ours = |process: &Path| {
            let arguments = fs::read(process.join("cmdline")).unwrap_or_default();
            let variables = fs::read(process.join("environ")).unwrap_or_default();
            let arguments = String::from_utf8_lossy(&arguments);
            (arguments.contains("lavfi") || arguments.contains("v4l2"))
                && variables.split(|&b| b == 0).any(|v| v == ours.as_bytes())
        };
        let processes = fs::read_dir("/proc").unwrap().flatten();
        let ours = processes.filter(|entry| is_ours(&entry.path()));
        ours.map(|entry| entry.file_name().into_string().unwrap())
            .collect()
    }

    fn daemon_ids(&self) -> Vec<String> {
        let ours = format!("XDG_RUNTIME_DIR={}", self.dir.display());
        let is_ours = |process: &Path| {
            // Empty for one that has ended but was not waited for.
            let arguments = fs::read(process.join("cmdline")).unwrap_or_default();
            let variables = fs::read(process.join("environ")).unwrap_or_default();
            arguments.ends_with(b"znip\0daemon\0")
                && variables.split(|&b| b == 0).any(|v| v == ours.as_bytes())
        };
        let processes = fs::read_dir("/proc").unwrap().flatten();
        let ours = processes.filter(|entry| is_ours(&entry.path()));
        ours.map(|entry| entry.file_name().into_string().unwrap())
            .collect()
    }
}

impl Drop for Sway {
    fn drop(&mut self) {
        for window in self.windows.iter_mut().chain(&mut self.pointer) {
            let _ = window.kill();
            let _ = window.wait();
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
        // Daemons end by themselves then, but after a failure one may hang.
        if std::thread::panicking() {
            for log in ["sway.log", &format!("znip-{DISPLAY}.log"), "notified"] {
                let log = self.dir.join(log);
                // One of `fill_log` has no end.
                if log.metadata().is_ok_and(|found| found.is_file()) {
                    let text = fs::read_to_string(&log).unwrap_or_default();
                    eprintln!("{}:\n{text}", log.display());
                }
            }
            self.daemon_ids().iter().for_each(|id| {
                let _ = Command::new("kill").args(["-KILL", id]).status();
            });
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Started {
    /// Ends it, as Ctrl+C or `pkill` would.
    pub fn kill(mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }

    pub fn done(mut self) -> Finished {
        wait_for("end of a command", || self.0.try_wait().unwrap().is_some());
        Finished(self.0.wait_with_output().unwrap())
    }
}

impl Finished {
    pub fn errors(&self) -> String {
        String::from_utf8_lossy(&self.0.stderr).into()
    }

    pub fn is_ok(&self) -> bool {
        self.0.status.success()
    }

    pub fn succeeds(self) -> String {
        let errors = String::from_utf8_lossy(&self.0.stderr);
        assert!(self.0.status.success(), "failed: {errors}");
        String::from_utf8(self.0.stdout).unwrap()
    }

    pub fn fails(self, code: i32, reason: &str) {
        let errors = String::from_utf8_lossy(&self.0.stderr);
        assert_eq!(self.0.status.code(), Some(code), "{errors}");
        assert!(errors.contains(reason), "{errors}");
    }
}
