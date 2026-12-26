//! A headless Sway with files of its own, and znip in it.

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const DISPLAY: &str = "wayland-1";

pub struct Sway {
    process: Child,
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
        fs::write(dir.join("config"), "").unwrap();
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
        let sway = Self { process, dir };
        wait_for("display of sway", || sway.dir.join(DISPLAY).exists());
        sway
    }

    pub fn stop(&mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.join(format!("znip-{DISPLAY}.sock"))
    }

    pub fn start_znip(&self, line: &str) -> Started {
        let path = std::env::var("PATH").unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_znip"))
            .args(line.split_whitespace())
            .env("PATH", format!("{}:{path}", self.dir.join("bin").display()))
            .env("HOME", &self.dir)
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("WAYLAND_DISPLAY", DISPLAY)
            .env_remove("WAYLAND_SOCKET")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        Started(child.unwrap())
    }

    pub fn znip(&self, line: &str) -> Finished {
        self.start_znip(line).done()
    }

    /// What `notify-send` was called with.
    pub fn notifications(&self) -> String {
        fs::read_to_string(self.dir.join("notified")).unwrap_or_default()
    }

    /// How many daemons belong to this Sway.
    pub fn daemons(&self) -> usize {
        self.daemon_ids().len()
    }

    pub fn kill_daemon(&self) {
        for id in self.daemon_ids() {
            let status = Command::new("kill").args(["-KILL", &id]).status();
            assert!(status.unwrap().success());
        }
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
        let _ = self.process.kill();
        let _ = self.process.wait();
        // Daemons end by themselves then, but after a failure one may hang.
        if std::thread::panicking() {
            for log in ["sway.log", &format!("znip-{DISPLAY}.log")] {
                let text = fs::read_to_string(self.dir.join(log));
                eprintln!("{log}:\n{}", text.unwrap_or_default());
            }
            self.daemon_ids().iter().for_each(|id| {
                let _ = Command::new("kill").args(["-KILL", id]).status();
            });
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Started {
    pub fn done(self) -> Finished {
        Finished(self.0.wait_with_output().unwrap())
    }
}

impl Finished {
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
