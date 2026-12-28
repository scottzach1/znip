//! Where znip's files for this compositor are, and the lock that allows one daemon for it.

use rustix::fs::{FlockOperation, flock};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// The compositor that znip belongs to, and where its files for it are.
pub struct Session {
    dir: PathBuf,
    display: String,
}

impl Session {
    pub fn from_env() -> Result<Self, String> {
        let variable = |name| std::env::var_os(name);
        Self::new(
            variable("XDG_RUNTIME_DIR").as_deref(),
            variable("WAYLAND_DISPLAY").as_deref(),
        )
    }

    /// `display` has to be a plain name, because a path would put the files outside the
    /// private directory.
    fn new(dir: Option<&OsStr>, display: Option<&OsStr>) -> Result<Self, String> {
        let dir = dir.map(Path::new).filter(|dir| dir.is_absolute());
        let dir = dir.ok_or("XDG_RUNTIME_DIR is not set to an absolute path")?;
        let display = display
            .and_then(OsStr::to_str)
            .filter(|name| !matches!(*name, "" | "." | "..") && !name.contains('/'))
            .ok_or("WAYLAND_DISPLAY is not set to a plain name")?;
        let is_private = fs::metadata(dir).is_ok_and(|found| {
            let owner = rustix::process::getuid().as_raw();
            found.is_dir() && found.uid() == owner && found.mode() & 0o077 == 0
        });
        if !is_private {
            return Err("XDG_RUNTIME_DIR is not a directory for you alone".into());
        }
        Ok(Self {
            dir: dir.into(),
            display: display.into(),
        })
    }

    /// The socket of the compositor.
    pub fn compositor(&self) -> PathBuf {
        self.dir.join(&self.display)
    }

    pub fn socket(&self) -> PathBuf {
        self.file("sock")
    }

    /// The folder for captures that wait.
    pub fn waiting(&self) -> PathBuf {
        self.dir.join(format!("znip-{}", self.display))
    }

    /// The folder for recordings that wait. On the disk, as they can be larger than the
    /// memory that the other one is in, and so they also survive a reboot.
    pub fn recordings(&self) -> Result<PathBuf, String> {
        let variable = |name| std::env::var_os(name).map(PathBuf::from);
        let absolute = |path: &PathBuf| path.is_absolute();
        let home = || Some(variable("HOME").filter(absolute)?.join(".local/state"));
        let state = variable("XDG_STATE_HOME").filter(absolute).or_else(home);
        let state = state.ok_or("HOME is not set to an absolute path")?;
        Ok(state.join(format!("znip/recordings-{}", self.display)))
    }

    /// What the user has chosen for the last recording.
    pub fn choices(&self) -> Result<PathBuf, String> {
        Ok(self.recordings()?.with_file_name("recording.json"))
    }

    /// Where a zbspwm that manages this compositor listens.
    pub fn zbspwm(&self) -> PathBuf {
        self.dir.join(format!("zbspwm-{}.sock", self.display))
    }

    /// Where the errors of a daemon go that a command started.
    pub fn log(&self) -> PathBuf {
        self.file("log")
    }

    fn file(&self, ending: &str) -> PathBuf {
        self.dir.join(format!("znip-{}.{ending}", self.display))
    }

    /// Makes this process the only daemon while the file is open, or returns nothing if
    /// there is one already. The file stays, because removing it could let two in.
    pub fn lock(&self) -> Result<Option<File>, String> {
        let error = |error: std::io::Error| format!("cannot lock: {error}");
        let mut options = OpenOptions::new();
        let options = options.write(true).create(true).mode(0o600);
        let file = options.open(self.file("lock")).map_err(error)?;
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Some(file)),
            Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
            Err(errno) => Err(error(errno.into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_session_needs_a_plain_name_and_a_private_directory() {
        let dir = std::env::temp_dir().join(format!("znip-session-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let is_ok = |dir: &Path, display: &str| {
            Session::new(Some(dir.as_os_str()), Some(OsStr::new(display))).is_ok()
        };
        fs::set_permissions(&dir, Permissions::from_mode(0o700)).unwrap();
        assert!(is_ok(&dir, "wayland-1"));
        for display in ["", ".", "..", "/tmp/x", "../x", "a/b"] {
            assert!(!is_ok(&dir, display), "{display}");
        }
        assert!(Session::new(None, Some(OsStr::new("x"))).is_err());
        assert!(Session::new(Some(dir.as_os_str()), None).is_err());
        assert!(!is_ok(Path::new("relative"), "wayland-1"));
        for mode in [0o750, 0o701, 0o777] {
            fs::set_permissions(&dir, Permissions::from_mode(mode)).unwrap();
            assert!(!is_ok(&dir, "wayland-1"), "{mode:o}");
        }
        fs::remove_dir(&dir).unwrap();
    }
}
