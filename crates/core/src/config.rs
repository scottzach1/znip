//! The settings in `~/.config/znip/config.toml`. All of them are optional.

use crate::name;
use serde::Deserialize;

/// A longer file is a mistake.
pub const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub save: Save,
    pub after_capture: AfterCapture,
    pub cards: Cards,
    pub recording: Recording,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Save {
    /// An absolute path, or one that starts with `~/`.
    pub directory: String,
    pub filename: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AfterCapture {
    pub copy: bool,
    pub save: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cards {
    pub position: Corner,
    pub max_visible: usize,
    /// In seconds, where 0 is never.
    pub timeout: u32,
    pub close_after_use: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recording {
    /// As in [`Save`].
    pub directory: String,
    /// Frames in a second.
    pub fps: u32,
    /// How much darker the rest of the monitor is, in percent.
    pub dim: u32,
    /// How thick the frame is, in logical pixels.
    pub frame: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    BottomLeft,
    BottomRight,
    TopLeft,
    TopRight,
}

impl Default for Save {
    fn default() -> Self {
        Self {
            directory: "~/Pictures/Screenshots".into(),
            filename: "{app}_%Y-%m-%d_%H-%M-%S".into(),
        }
    }
}

impl Default for Cards {
    fn default() -> Self {
        Self {
            position: Corner::BottomLeft,
            max_visible: 5,
            timeout: 0,
            close_after_use: true,
        }
    }
}

impl Default for Recording {
    fn default() -> Self {
        Self {
            directory: "~/Videos/Recordings".into(),
            fps: 30,
            dim: 30,
            frame: 3,
        }
    }
}

impl Config {
    /// Reads the text of the file. The error is for the user.
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        // First, as a file cut off at the limit can end within a character.
        if bytes.len() > MAX_BYTES {
            return Err(format!("has more than {MAX_BYTES} bytes"));
        }
        let text = str::from_utf8(bytes).map_err(|error| error.to_string())?;
        let config: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        for (name, directory) in [
            ("save.directory", &config.save.directory),
            ("recording.directory", &config.recording.directory),
        ] {
            if !directory.starts_with('/') && !directory.starts_with("~/") && directory != "~" {
                return Err(format!(
                    "{name} has to start with / or ~/, not '{directory}'"
                ));
            }
            if directory.contains('\0') {
                return Err(format!("{name} cannot contain a NUL"));
            }
        }
        if !(1..=60).contains(&config.recording.fps) {
            return Err("recording.fps has to be from 1 to 60".into());
        }
        if config.recording.dim > 90 {
            return Err("recording.dim has to be from 0 to 90".into());
        }
        if !(1..=8).contains(&config.recording.frame) {
            return Err("recording.frame has to be from 1 to 8".into());
        }
        name::check(&config.save.filename).map_err(|error| format!("save.filename {error}"))?;
        if !(1..=20).contains(&config.cards.max_visible) {
            return Err("cards.max_visible has to be from 1 to 20".into());
        }
        Ok(config)
    }

    /// The folder for saved captures, with the home folder in place of `~`.
    pub fn directory(&self, home: Option<&str>) -> Result<String, String> {
        at_home("save", &self.save.directory, home)
    }

    /// The same for recordings.
    pub fn recordings(&self, home: Option<&str>) -> Result<String, String> {
        at_home("recording", &self.recording.directory, home)
    }
}

fn at_home(section: &str, directory: &str, home: Option<&str>) -> Result<String, String> {
    if !directory.starts_with('~') {
        return Ok(directory.into());
    }
    let home = home.filter(|home| home.starts_with('/'));
    let home =
        home.ok_or_else(|| format!("{section}.directory starts with ~, but HOME is not set"))?;
    Ok(match directory.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", home.trim_end_matches('/')),
        None => home.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_optional() {
        assert_eq!(Config::read("".as_bytes()), Ok(Config::default()));
        let config = Config::read("[cards]\ntimeout = 9".as_bytes()).unwrap();
        assert_eq!(config.cards.timeout, 9);
        assert_eq!(config.cards.max_visible, 5);
        assert!(config.cards.close_after_use);
    }

    #[test]
    fn the_example_in_the_docs_is_the_default() {
        for docs in [
            include_str!("../../../docs/scope.md"),
            include_str!("../../../README.md"),
        ] {
            let example = docs.split("```toml\n").nth(1).unwrap();
            let example = example.split("```").next().unwrap();
            assert_eq!(Config::read(example.as_bytes()), Ok(Config::default()));
        }
    }

    #[test]
    fn mistakes_are_errors() {
        for (text, part) in [
            ("[save]\nfolder = 'x'", "folder"),
            ("[sav]", "sav"),
            ("[save]\ndirectory = 'Pictures'", "save.directory"),
            ("[save]\ndirectory = '~zac/Pictures'", "save.directory"),
            ("[save]\ndirectory = \"/a\\u0000\"", "save.directory"),
            ("[save]\nfilename = 'a/b'", "save.filename"),
            ("[save]\nfilename = '%!'", "save.filename"),
            ("[recording]\ndirectory = 'x'", "recording.directory"),
            ("[recording]\nfps = 0", "recording.fps"),
            ("[recording]\nfps = 61", "recording.fps"),
            ("[recording]\ndim = 91", "recording.dim"),
            ("[recording]\nframe = 0", "recording.frame"),
            ("[recording]\nframe = 9", "recording.frame"),
            ("[cards]\nposition = 'left'", "bottom-left"),
            ("[cards]\nmax_visible = 0", "max_visible"),
            ("[cards]\ntimeout = -1", "timeout"),
            ("[cards", "cards"),
        ] {
            let error = Config::read(text.as_bytes()).unwrap_err();
            assert!(error.contains(part), "{text}: {error}");
        }
        assert!(
            Config::read("é".repeat(MAX_BYTES / 2 + 1).as_bytes())
                .is_err_and(|error| error.contains("more than"))
        );
        assert!(Config::read(b"\xff").is_err());
    }

    #[test]
    fn home_replaces_the_tilde() {
        let mut config = Config::default();
        assert_eq!(
            config.directory(Some("/home/z")).unwrap(),
            "/home/z/Pictures/Screenshots"
        );
        assert_eq!(
            config.directory(Some("/")).unwrap(),
            "/Pictures/Screenshots"
        );
        assert_eq!(
            config.recordings(Some("/home/z")).unwrap(),
            "/home/z/Videos/Recordings"
        );
        config.save.directory = "~".into();
        assert_eq!(config.directory(Some("/home/z")).unwrap(), "/home/z");
        assert_eq!(config.directory(Some("/")).unwrap(), "/");
        config.save.directory = "/data/~x".into();
        assert_eq!(config.directory(Some("/home/z")).unwrap(), "/data/~x");
    }
}
