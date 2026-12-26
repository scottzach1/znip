//! The files that znip writes.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use znip_core::picture::Picture;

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
}
