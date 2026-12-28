//! The files that znip writes.

use crate::log::log;
use jiff::ZonedDateTime;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{BufReader, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use znip_core::cards::CardId;
use znip_core::config::{self, Config};
use znip_core::name;
use znip_core::picture::Picture;
use znip_core::recording::Choices;
use znip_core::waiting::{self, Waiting};

/// The device and number of a file.
pub type Version = (u64, u64);

/// How many dragged captures stay for the programs that got them.
const MAX_DRAGGED: usize = 10;
/// How many bytes they may have together, except for the newest.
const MAX_DRAGGED_BYTES: u64 = 100_000_000;
/// Enough for every id to have others after it.
const MAX_ID: CardId = 1 << 60;

/// The folder for captures that wait, each with a PNG and a JSON file. A capture is only
/// there once its PNG is, which gets its name when it is complete. Another folder has the
/// recordings, each with an MP4 file too. Their PNG is a small picture for the card.
#[derive(Clone)]
pub struct Folder(PathBuf);

impl Folder {
    /// Makes the folder if needed, and removes what a crash has left unfinished. Only
    /// for the daemon that holds the lock.
    pub fn open(path: PathBuf) -> Result<Self, String> {
        let error = |error: std::io::Error| format!("cannot use the waiting folder: {error}");
        match DirBuilder::new().recursive(true).mode(0o700).create(&path) {
            Err(failed) if failed.kind() != ErrorKind::AlreadyExists => return Err(error(failed)),
            _ => {}
        }
        let found = fs::symlink_metadata(&path).map_err(error)?;
        let owner = rustix::process::getuid().as_raw();
        if !found.is_dir() || found.uid() != owner || found.mode() & 0o077 != 0 {
            return Err("the waiting folder is not a folder for you alone".into());
        }
        let folder = Self(path);
        // Nothing in it is worth refusing all commands.
        for entry in fs::read_dir(&folder.0).map_err(error)?.flatten() {
            let path = entry.path();
            let ending = path.extension().and_then(|ending| ending.to_str());
            // An editor may still be writing the result for a capture that is there.
            let is_unfinished = match ending {
                Some("part" | "json" | "edit" | "mp4") => {
                    let name = path.file_name().and_then(|name| name.to_str());
                    let (id, kind) = name.and_then(|name| name.split_once('.')).unzip();
                    let picture = id.map(|id| path.with_file_name(format!("{id}.png")));
                    kind == Some("part") || picture.is_none_or(|picture| !picture.exists())
                }
                _ => false,
            };
            if is_unfinished && let Err(error) = fs::remove_file(path) {
                log(&format!("cannot clean up the waiting folder: {error}"));
            }
        }
        Ok(folder)
    }

    /// The captures in it, the oldest first.
    pub fn ids(&self) -> Vec<CardId> {
        let entries = fs::read_dir(&self.0).into_iter().flatten().flatten();
        let id = |entry: fs::DirEntry| {
            let name = entry.file_name();
            let id: CardId = name.to_str()?.strip_suffix(".png")?.parse().ok()?;
            // Other names, such as 07.png, are not from znip, and there is no end of ids.
            (id < MAX_ID && *name == *format!("{id}.png")).then_some(id)
        };
        let mut ids: Vec<_> = entries.filter_map(id).collect();
        ids.sort_unstable();
        ids
    }

    /// Fails if the captures take up too much already.
    pub fn check_room(&self) -> Result<(), String> {
        let entries = fs::read_dir(&self.0).into_iter().flatten().flatten();
        let sizes = entries.filter_map(|entry| entry.metadata().ok());
        waiting::check_room(sizes.map(|found| found.len()).sum())
    }

    /// Where the editor puts its result.
    pub fn result(&self, id: CardId) -> PathBuf {
        self.0.join(format!("{id}.edit"))
    }

    /// Lets the result of the editor take the place of the capture.
    pub fn replace(&self, id: CardId) -> Result<(), String> {
        fs::rename(self.result(id), self.picture(id))
            .map_err(|error| format!("cannot keep the edited capture: {error}"))
    }

    pub fn picture(&self, id: CardId) -> PathBuf {
        self.0.join(format!("{id}.png"))
    }

    /// The file of a recording.
    pub fn video(&self, id: CardId) -> PathBuf {
        self.0.join(format!("{id}.mp4"))
    }

    /// Makes the file for a recording, for you alone, and locks it.
    pub fn begin_video(&self, id: CardId) -> Result<File, String> {
        let mut options = OpenOptions::new();
        let options = options.write(true).create_new(true).mode(0o600);
        let file = options.open(self.video(id)).and_then(|file| {
            file.lock()?;
            Ok(file)
        });
        file.map_err(|error| format!("cannot make a file for the recording: {error}"))
    }

    /// Fails if the disk with this folder is nearly full.
    pub fn check_disk(&self) -> Result<(), String> {
        let found = rustix::fs::statvfs(&self.0);
        let found = found.map_err(|error| format!("cannot use the folder: {error}"))?;
        waiting::check_disk(found.f_bavail.saturating_mul(found.f_frsize))
    }

    fn about(&self, id: CardId) -> PathBuf {
        self.0.join(format!("{id}.json"))
    }

    /// Where the files are that other programs get. Each has a folder of its own, with a
    /// number, so that its name can be the usual one.
    fn dragged(&self) -> PathBuf {
        self.0.join("dragged")
    }

    /// Makes a file that another program can keep using after the card is gone. A copy,
    /// as the program may change it, except for a recording.
    pub fn lend(&self, id: CardId, number: u64, stem: &str) -> Result<PathBuf, String> {
        let error = |error: std::io::Error| format!("cannot give away the capture: {error}");
        let video = self.video(id);
        let is_video = video.exists();
        let from = if is_video { video } else { self.picture(id) };
        let entries = fs::read_dir(self.dragged()).into_iter().flatten().flatten();
        let number_of = |entry: fs::DirEntry| entry.file_name().to_str()?.parse().ok();
        let mut numbers: Vec<u64> = entries.filter_map(number_of).collect();
        numbers.sort_unstable();
        let mut total = fs::metadata(&from).map_err(error)?.len();
        // The newest first, and with this one.
        for (count, &old) in (2..).zip(numbers.iter().rev()) {
            let files = fs::read_dir(self.dragged().join(old.to_string()));
            let sizes = files.into_iter().flatten().flatten();
            let sizes = sizes.filter_map(|file| file.metadata().ok());
            total += sizes.map(|found| found.len()).sum::<u64>();
            if count > MAX_DRAGGED || total > MAX_DRAGGED_BYTES {
                self.take_back(old);
            }
        }
        let folder = self.dragged().join(number.to_string());
        let mut options = DirBuilder::new();
        options.recursive(true).mode(0o700);
        options.create(&folder).map_err(error)?;
        let copied = if is_video {
            // It can be large, and this is no moment to wait. So it is the same file.
            let path = folder.join(format!("{stem}.mp4"));
            fs::hard_link(from, &path).map(|()| path)
        } else {
            let path = folder.join(format!("{stem}.png"));
            let mut options = OpenOptions::new();
            let options = options.write(true).create_new(true).mode(0o600);
            let copy = || {
                std::io::copy(&mut File::open(from)?, &mut options.open(&path)?)?;
                Ok(path)
            };
            copy()
        };
        let path = copied.map_err(|failed| {
            self.take_back(number);
            error(failed)
        })?;
        Ok(path)
    }

    /// Deletes a file that no program got.
    pub fn take_back(&self, number: u64) {
        match fs::remove_dir_all(self.dragged().join(number.to_string())) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                log(&format!("cannot delete a dragged capture: {error}"));
            }
            _ => {}
        }
        // Only if that was the last one.
        let _ = fs::remove_dir(self.dragged());
    }

    /// Deletes all files that other programs got.
    pub fn take_all_back(&self) {
        match fs::remove_dir_all(self.dragged()) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                log(&format!("cannot delete the dragged captures: {error}"));
            }
            _ => {}
        }
    }

    /// Adds a capture. Takes a moment, so only for workers.
    pub fn write(&self, id: CardId, picture: &Picture, about: &Waiting) -> Result<(), String> {
        let error = |error: std::io::Error| format!("cannot keep the capture: {error}");
        let unfinished = self.0.join(format!("{id}.part"));
        let mut options = OpenOptions::new();
        let options = options.write(true).create_new(true).mode(0o600);
        let mut file = options.open(self.about(id)).map_err(error)?;
        let mut write = || {
            let about = serde_json::to_vec(about).map_err(|error| error.to_string())?;
            file.write_all(&about).map_err(error)?;
            let mut file = BufWriter::new(options.open(&unfinished).map_err(error)?);
            znip_png::write(picture, &mut file)?;
            file.flush().map_err(error)?;
            fs::rename(&unfinished, self.picture(id)).map_err(error)
        };
        let result = write();
        if result.is_err() {
            let _ = fs::remove_file(unfinished);
            let _ = fs::remove_file(self.about(id));
        }
        result
    }

    /// Keeps what is known about a recording once it is over.
    pub fn update(&self, id: CardId, about: &Waiting) -> Result<(), String> {
        let unfinished = self.0.join(format!("{id}.part"));
        replace(&unfinished, &self.about(id), serde_json::to_vec(about))
    }

    /// Reads a capture from before a restart. What is known about it may be missing,
    /// as only the picture cannot be replaced.
    pub fn read(&self, id: CardId) -> Result<(Picture, Option<Waiting>), String> {
        let about = || {
            let mut text = Vec::new();
            let file = File::open(self.about(id)).ok()?;
            file.take(64 * 1024).read_to_end(&mut text).ok()?;
            serde_json::from_slice(&text).ok()
        };
        let file = File::open(self.picture(id)).map_err(|error| error.to_string())?;
        Ok((znip_png::read(BufReader::new(file))?, about()))
    }

    /// Which result of the editor is there, as another can take its place at any time.
    pub fn result_version(&self, id: CardId) -> Option<Version> {
        let found = fs::symlink_metadata(self.result(id)).ok()?;
        Some((found.dev(), found.ino()))
    }

    /// Reads one result of the editor.
    pub fn read_result(&self, id: CardId, version: Version) -> Result<Picture, String> {
        let path = self.result(id);
        // Opening a pipe would wait without end.
        let is_file = fs::symlink_metadata(&path).is_ok_and(|found| found.is_file());
        let read = || {
            if !is_file {
                return Err("it is not a file".into());
            }
            let file = File::open(path).map_err(|error| error.to_string())?;
            let found = file.metadata().map_err(|error| error.to_string())?;
            if (found.dev(), found.ino()) != version {
                return Err("there is a newer one".into());
            }
            znip_png::read(BufReader::new(file))
        };
        read().map_err(|error| format!("cannot use the edited capture: {error}"))
    }

    /// Deletes a capture, which may be there or not.
    pub fn remove(&self, id: CardId) {
        // The picture first, as the rest means nothing without it.
        for path in [
            self.picture(id),
            self.video(id),
            self.about(id),
            self.result(id),
        ] {
            match fs::remove_file(path) {
                Err(error) if error.kind() != ErrorKind::NotFound => {
                    log(&format!("cannot delete a capture: {error}"));
                }
                _ => {}
            }
        }
    }
}

/// Waits until `ffmpeg` has ended, and tells whether an MP4 file has its index. That is only written at the end, and nothing can
/// play the file without it.
pub fn is_complete(video: &Path) -> std::io::Result<bool> {
    let mut file = File::open(video)?;
    file.lock_shared()?;
    loop {
        // A box has its size and kind at the start, and a large one another size after it.
        let mut start = [0; 16];
        match file.read_exact(&mut start[..8]) {
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Ok(false),
            result => result?,
        }
        let [a, b, c, d, kind @ ..] = start.first_chunk::<8>().copied().unwrap_or_default();
        if kind == *b"moov" {
            return Ok(true);
        }
        let (size, read) = match u32::from_be_bytes([a, b, c, d]) {
            1 => {
                file.read_exact(&mut start[8..])?;
                let size = start.last_chunk::<8>().copied().unwrap_or_default();
                (u64::from_be_bytes(size), 16)
            }
            size => (size.into(), 8),
        };
        // One that goes on to the end is not from ffmpeg.
        let rest = size
            .checked_sub(read)
            .and_then(|rest| i64::try_from(rest).ok());
        let Some(rest) = rest else {
            return Ok(false);
        };
        file.seek(SeekFrom::Current(rest))?;
    }
}

/// Writes a file as JSON, which has either the old text or all of the new one.
fn replace(
    unfinished: &Path,
    path: &Path,
    text: serde_json::Result<Vec<u8>>,
) -> Result<(), String> {
    let text = text.map_err(|error| error.to_string())?;
    let mut options = OpenOptions::new();
    let options = options.write(true).create(true).truncate(true).mode(0o600);
    let mut file = options.open(unfinished).map_err(|e| e.to_string())?;
    file.write_all(&text).map_err(|error| error.to_string())?;
    fs::rename(unfinished, path).map_err(|error| error.to_string())
}

/// Reads what the user has chosen to record. Without a file that makes sense it is nothing.
pub fn read_choices(from: Option<&Path>) -> Choices {
    let read = |path: &Path| {
        let file = path.metadata().ok()?.is_file().then(|| File::open(path));
        let mut text = Vec::new();
        file?.ok()?.take(4096).read_to_end(&mut text).ok()?;
        serde_json::from_slice(&text).ok()
    };
    from.and_then(read).unwrap_or_default()
}

/// Keeps that for the next recording. Losing it is no reason not to record.
pub fn write_choices(to: Option<&Path>, choices: &Choices) {
    let Some(to) = to else {
        return;
    };
    let text = serde_json::to_vec(choices);
    if let Err(error) = replace(&to.with_extension("part"), to, text) {
        log(&format!("cannot keep what to record: {error}"));
    }
}

/// Reads the config, which does not have to exist.
pub fn read_config() -> Result<Config, String> {
    read_config_of(|name| std::env::var_os(name).map(PathBuf::from))
}

fn read_config_of(variable: impl Fn(&str) -> Option<PathBuf>) -> Result<Config, String> {
    let absolute = |path: &PathBuf| path.is_absolute();
    let home = || Some(variable("HOME").filter(absolute)?.join(".config"));
    let folder = variable("XDG_CONFIG_HOME").filter(absolute).or_else(home);
    let Some(folder) = folder else {
        return Ok(Config::default());
    };
    let error = |error: std::io::Error| format!("cannot read config.toml: {error}");
    let path = folder.join("znip/config.toml");
    let found = match fs::metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Config::default()),
        found => found.map_err(error)?,
    };
    // A pipe could be endless, and make the daemon wait.
    if !found.is_file() {
        return Err("config.toml is not a file".into());
    }
    let mut text = Vec::new();
    let file = File::open(&path).map_err(error)?;
    file.take(config::MAX_BYTES as u64 + 1)
        .read_to_end(&mut text)
        .map_err(error)?;
    Config::read(&text).map_err(|error| format!("config.toml: {error}"))
}

/// The name of a saved capture, without its ending.
pub fn stem(config: &Config, about: &Waiting) -> Result<String, String> {
    let taken = about.taken.parse();
    let taken = taken.unwrap_or_else(|_| ZonedDateTime::now());
    name::stem(&config.save.filename, &about.subject, &taken)
}

/// Makes a new file in the user's folder and lets `write` fill it. Removes it again if
/// that fails.
pub fn save(
    directory: &Path,
    stem: &str,
    ending: &str,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let error = |error: std::io::Error| format!("cannot save in {}: {error}", directory.display());
    fs::create_dir_all(directory).map_err(error)?;
    let (file, path) = create(directory, stem, ending).map_err(error)?;
    let mut file = BufWriter::new(file);
    let written = write(&mut file).and_then(|()| file.flush().map_err(error));
    if let Err(error) = written {
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

/// Makes a file that did not exist, with a number if the name is taken.
fn create(directory: &Path, stem: &str, ending: &str) -> std::io::Result<(File, PathBuf)> {
    let mut options = OpenOptions::new();
    let options = options.write(true).create_new(true).mode(0o600);
    let mut count = 1;
    loop {
        let number = if count > 1 {
            format!("-{count}")
        } else {
            String::new()
        };
        let path = directory.join(format!("{stem}{number}.{ending}"));
        match options.open(&path) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists && count < 10_000 => count += 1,
            result => return result.map(|file| (file, path)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use znip_core::geometry::Size;

    fn folder(name: &str) -> PathBuf {
        let name = format!("znip-store-{name}-{}", std::process::id());
        std::env::temp_dir().join(name)
    }

    #[test]
    fn never_overwrites_and_keeps_others_out() {
        let dir = folder("names");
        let save = |text: &str| {
            let write = |file: &mut BufWriter<File>| {
                file.write_all(text.as_bytes()).map_err(|e| e.to_string())
            };
            super::save(&dir.join("new/folder"), "a", "png", write).unwrap()
        };
        let first = save("1");
        // Nor through a link to a file that is not there.
        symlink("elsewhere", first.with_file_name("a-2.png")).unwrap();
        let second = save("2");
        assert_eq!(first.file_name().unwrap(), "a.png");
        assert_eq!(second.file_name().unwrap(), "a-3.png");
        assert_eq!(fs::read_to_string(&first).unwrap(), "1");
        assert_eq!(fs::read_to_string(&second).unwrap(), "2");
        let mode = fs::metadata(&second).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dragged_captures_outlive_their_card() {
        let dir = folder("dragged");
        let folder = Folder::open(dir.clone()).unwrap();
        fs::write(folder.picture(1), "picture").unwrap();
        let path = folder.lend(1, 7, "a b").unwrap();
        assert_eq!(path, dir.join("dragged/7/a b.png"));
        // The program may do with it what it wants.
        fs::write(&path, "changed").unwrap();
        assert_eq!(fs::read(folder.picture(1)).unwrap(), b"picture");
        for number in 100..120 {
            folder.lend(1, number, "a").unwrap();
        }
        folder.remove(1);
        let folder = Folder::open(dir.clone()).unwrap();
        assert!(folder.ids().is_empty());
        assert!(!path.exists() && !dir.join("dragged/109").exists());
        let kept = |number| fs::read(dir.join(format!("dragged/{number}/a.png")));
        assert!((110..120).all(|number| kept(number).unwrap() == b"picture"));
        // A large one pushes out all before it, but not itself.
        let large = File::create(folder.picture(2)).unwrap();
        large.set_len(MAX_DRAGGED_BYTES).unwrap();
        folder.lend(2, 130, "a").unwrap();
        assert_eq!(fs::read_dir(dir.join("dragged")).unwrap().count(), 1);
        folder.remove(2);
        // There is nothing to drag.
        assert!(folder.lend(1, 200, "a").is_err());
        folder.take_back(130);
        folder.take_back(130);
        assert!(!dir.join("dragged").exists());
        fs::write(folder.picture(3), "picture").unwrap();
        folder.lend(3, 140, "a").unwrap();
        folder.take_all_back();
        folder.take_all_back();
        assert!(!dir.join("dragged").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_with_odd_things_in_it_works() {
        let dir = folder("odd");
        DirBuilder::new().mode(0o700).create(&dir).unwrap();
        for name in ["x.part", "9.json", "4.png"] {
            fs::create_dir(dir.join(name)).unwrap();
        }
        let names = [
            "7.part", "8.json", "+5.png", "007.png", "x.png", "11.png", "3.png",
        ];
        for name in names {
            fs::write(dir.join(name), "").unwrap();
        }
        fs::write(dir.join(format!("{}.png", u64::MAX)), "").unwrap();
        let waiting = Folder::open(dir.clone()).unwrap();
        assert_eq!(waiting.ids(), [3, 4, 11]);
        assert!(!dir.join("7.part").exists() && !dir.join("8.json").exists());
        assert!(waiting.check_room().is_ok());
        File::create(dir.join("large"))
            .unwrap()
            .set_len(waiting::MAX_TOTAL)
            .unwrap();
        assert!(waiting.check_room().is_err());
        waiting.remove(11);
        assert_eq!(waiting.ids(), [3, 4]);
        fs::remove_dir_all(&dir).unwrap();
        // Others could look into this one.
        DirBuilder::new().mode(0o755).create(&dir).unwrap();
        assert!(Folder::open(dir.clone()).is_err());
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn the_config_is_where_the_variables_say() {
        let dir = folder("config");
        let write = |folder: &str, text: &str| {
            fs::create_dir_all(dir.join(folder)).unwrap();
            fs::write(dir.join(folder).join("config.toml"), text).unwrap();
        };
        let timeout = |home: &str, other: Option<&Path>| {
            let read = read_config_of(|name| match name {
                "HOME" => Some(dir.join(home)),
                _ => other.map(PathBuf::from),
            });
            read.map(|config| config.cards.timeout)
        };
        assert_eq!(timeout("home", None), Ok(0));
        write("home/.config/znip", "[cards]\ntimeout = 1");
        write("other/znip", "[cards]\ntimeout = 2");
        assert_eq!(timeout("home", None), Ok(1));
        assert_eq!(timeout("home", Some(&dir.join("other"))), Ok(2));
        // Only absolute ones count.
        assert_eq!(timeout("home", Some(Path::new("other"))), Ok(1));
        assert_eq!(
            read_config_of(|_| None).map(|config| config.cards.timeout),
            Ok(0)
        );
        fs::create_dir_all(dir.join("folder/znip/config.toml")).unwrap();
        let error = timeout("home", Some(&dir.join("folder"))).unwrap_err();
        assert!(error.contains("not a file"), "{error}");
        write("home/.config/znip", &"#".repeat(config::MAX_BYTES + 1));
        assert!(timeout("home", None).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failure_leaves_no_file() {
        let dir = folder("failure");
        let result = save(&dir, "a", "png", |file| {
            file.write_all(b"half").map_err(|e| e.to_string())?;
            Err("no".into())
        });
        assert_eq!(result, Err("no".into()));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir(&dir).unwrap();
        // The device is always full.
        let full = OpenOptions::new().write(true).open("/dev/full").unwrap();
        let size = Size {
            width: 1,
            height: 1,
        };
        let rgb = vec![1, 2, 3];
        assert!(znip_png::write(&Picture { size, rgb }, full).is_err());
    }

    #[test]
    fn waiting_captures_survive_and_unfinished_ones_do_not() {
        let dir = folder("waiting");
        let files = || fs::read_dir(&dir).unwrap().count();
        let folder = Folder::open(dir.clone()).unwrap();
        let size = Size {
            width: 3,
            height: 1,
        };
        let rgb = (1..=9).collect();
        let picture = Picture { size, rgb };
        let about = Waiting {
            subject: "app".into(),
            taken: "now".into(),
            output: "DP-1".into(),
            video: None,
        };
        for id in [12, 9, 101] {
            folder.write(id, &picture, &about).unwrap();
        }
        // Never replaces one.
        assert!(folder.write(12, &picture, &about).is_err());
        fs::write(dir.join("5.part"), "x").unwrap();
        fs::write(dir.join("6.json"), "x").unwrap();
        fs::write(dir.join("7.png"), "x").unwrap();
        // Results of the editor: done, damaged, unfinished, and for a capture that is gone.
        fs::copy(folder.picture(12), folder.result(9)).unwrap();
        fs::write(folder.result(12), "x").unwrap();
        fs::write(dir.join("101.edit.7.part"), "x").unwrap();
        fs::write(folder.result(8), "x").unwrap();
        fs::write(dir.join("8.edit.7.part"), "x").unwrap();
        fs::write(folder.about(9), "{").unwrap();

        let folder = Folder::open(dir.clone()).unwrap();
        assert_eq!(folder.ids(), [7, 9, 12, 101]);
        assert!(folder.read(7).is_err());
        assert_eq!(folder.read(9), Ok((picture.clone(), None)));
        assert_eq!(folder.read(12), Ok((picture, Some(about))));
        let mode = fs::metadata(folder.picture(12)).unwrap().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(files(), 10);
        // Whether they can be used is seen before they replace anything.
        let read = |id| folder.read_result(id, folder.result_version(id).unwrap_or_default());
        assert_eq!(read(9), Ok(folder.read(9).unwrap().0));
        assert!(read(12).is_err() && read(101).is_err());
        symlink(folder.picture(9), folder.result(101)).unwrap();
        assert!(read(101).is_err());
        // Another result that has come meanwhile.
        let version = folder.result_version(9).unwrap();
        fs::copy(folder.picture(9), dir.join("new")).unwrap();
        fs::rename(dir.join("new"), folder.result(9)).unwrap();
        assert!(folder.read_result(9, version).is_err() && read(9).is_ok());
        fs::remove_file(dir.join("101.edit.7.part")).unwrap();
        for id in [7, 9, 12, 101, 500] {
            folder.remove(id);
        }
        assert_eq!(files(), 0);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o750)).unwrap();
        assert!(Folder::open(dir.clone()).is_err());
        fs::remove_dir(&dir).unwrap();
        symlink("/tmp", &dir).unwrap();
        assert!(Folder::open(dir.clone()).is_err());
        fs::remove_file(&dir).unwrap();
    }
}
