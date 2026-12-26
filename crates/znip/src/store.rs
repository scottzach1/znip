//! The files that znip writes.

use crate::log::log;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{BufReader, BufWriter, ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use znip_core::cards::CardId;
use znip_core::config::{self, Config};
use znip_core::geometry::Size;
use znip_core::picture::Picture;
use znip_core::waiting::{self, Waiting};

/// The largest picture to read again, in bytes. Enough for 8K with some room.
const MAX_PICTURE: usize = 256 << 20;

/// Enough for every id to have others after it.
const MAX_ID: CardId = 1 << 60;

/// The folder for captures that wait, each with a PNG and a JSON file. A capture is only
/// there once its PNG is, which gets its name when it is complete.
#[derive(Clone)]
pub struct Folder(PathBuf);

impl Folder {
    /// Makes the folder if needed, and removes what a crash has left unfinished. Only
    /// for the daemon that holds the lock.
    pub fn open(path: PathBuf) -> Result<Self, String> {
        let error = |error: std::io::Error| format!("cannot use the waiting folder: {error}");
        match DirBuilder::new().mode(0o700).create(&path) {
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
            let is_unfinished = match ending {
                Some("part") => true,
                Some("json") => !path.with_extension("png").exists(),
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

    pub fn picture(&self, id: CardId) -> PathBuf {
        self.0.join(format!("{id}.png"))
    }

    fn about(&self, id: CardId) -> PathBuf {
        self.0.join(format!("{id}.json"))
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
            write_png(picture, &mut file)?;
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
        Ok((read_png(BufReader::new(file))?, about()))
    }

    /// Deletes a capture, which may be there or not.
    pub fn remove(&self, id: CardId) {
        // The picture first, as the rest means nothing without it.
        for path in [self.picture(id), self.about(id)] {
            match fs::remove_file(path) {
                Err(error) if error.kind() != ErrorKind::NotFound => {
                    log(&format!("cannot delete a capture: {error}"));
                }
                _ => {}
            }
        }
    }
}

fn read_png(from: BufReader<File>) -> Result<Picture, String> {
    let error = |error: png::DecodingError| error.to_string();
    let limits = png::Limits { bytes: MAX_PICTURE };
    let mut reader = png::Decoder::new_with_limits(from, limits)
        .read_info()
        .map_err(error)?;
    let size = reader.output_buffer_size();
    let size = size.filter(|&size| size <= MAX_PICTURE);
    let mut rgb = vec![0; size.ok_or("it is too large")?];
    let info = reader.next_frame(&mut rgb).map_err(error)?;
    if (info.color_type, info.bit_depth) != (png::ColorType::Rgb, png::BitDepth::Eight) {
        return Err("it is not from znip".into());
    }
    let (width, height) = (info.width, info.height);
    let size = Size { width, height };
    Ok(Picture { size, rgb })
}

/// Reads the config, which does not have to exist.
pub fn read_config() -> Result<Config, String> {
    let variable = |name| std::env::var_os(name).map(PathBuf::from);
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

/// Compresses a picture. Takes a moment, so only for workers.
pub fn write_png(picture: &Picture, to: impl Write) -> Result<(), String> {
    let write = || {
        let mut encoder = png::Encoder::new(to, picture.size.width, picture.size.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&picture.rgb)?;
        writer.finish()
    };
    write().map_err(|error: png::EncodingError| format!("cannot write the picture: {error}"))
}

/// Makes a new file in the user's folder and lets `write` fill it. Removes it again if
/// that fails.
pub fn save(
    directory: &Path,
    stem: &str,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let error = |error: std::io::Error| format!("cannot save in {}: {error}", directory.display());
    fs::create_dir_all(directory).map_err(error)?;
    let (file, path) = create(directory, stem).map_err(error)?;
    let mut file = BufWriter::new(file);
    let written = write(&mut file).and_then(|()| file.flush().map_err(error));
    if let Err(error) = written {
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

/// Makes a file that did not exist, with a number if the name is taken.
fn create(directory: &Path, stem: &str) -> std::io::Result<(File, PathBuf)> {
    let mut options = OpenOptions::new();
    let options = options.write(true).create_new(true).mode(0o600);
    let mut count = 1;
    loop {
        let number = if count > 1 {
            format!("-{count}")
        } else {
            String::new()
        };
        let path = directory.join(format!("{stem}{number}.png"));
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
            super::save(&dir.join("new/folder"), "a", write).unwrap()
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
    fn a_failure_leaves_no_file() {
        let dir = folder("failure");
        let result = save(&dir, "a", |file| {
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
        assert!(write_png(&Picture { size, rgb }, full).is_err());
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
        };
        for id in [12, 9, 101] {
            folder.write(id, &picture, &about).unwrap();
        }
        // Never replaces one.
        assert!(folder.write(12, &picture, &about).is_err());
        fs::write(dir.join("5.part"), "x").unwrap();
        fs::write(dir.join("6.json"), "x").unwrap();
        fs::write(dir.join("7.png"), "x").unwrap();
        fs::write(folder.about(9), "{").unwrap();

        let folder = Folder::open(dir.clone()).unwrap();
        assert_eq!(folder.ids(), [7, 9, 12, 101]);
        assert!(folder.read(7).is_err());
        assert_eq!(folder.read(9), Ok((picture.clone(), None)));
        assert_eq!(folder.read(12), Ok((picture, Some(about))));
        let mode = fs::metadata(folder.picture(12)).unwrap().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(files(), 7);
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
