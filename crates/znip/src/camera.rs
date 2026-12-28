//! The picture of a camera while recording. It is only shown on the screen, inside of the
//! area, and so it is in the recording like everything else there.

use crate::daemon::Output;
use crate::log::log;
use crate::programs::{self, Helper};
use crate::work::Finished;
use calloop::channel::Sender;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ChildStdout;
use std::sync::{Arc, Mutex, PoisonError};
use znip_core::geometry::Size;

/// Where Linux lists them.
const CAMERAS: &str = "/sys/class/video4linux";

/// A camera of the computer.
pub struct Device {
    pub name: String,
    path: PathBuf,
}

/// All that there are, in the order in which they were plugged in.
pub fn devices() -> Vec<Device> {
    // Another folder, for the tests.
    let folder = std::env::var_os("ZNIP_CAMERAS").map_or(CAMERAS.into(), PathBuf::from);
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut found: Vec<_> = entries.filter_map(|entry| device(&entry.path())).collect();
    found.sort_by_key(|(number, _)| *number);
    let mut devices: Vec<Device> = Vec::new();
    for (_, mut device) in found {
        // Some have the same name, such as two of a kind.
        let name = device.name.clone();
        let mut count = 1;
        while devices.iter().any(|other| other.name == device.name) {
            count += 1;
            device.name = format!("{name} {count}");
        }
        devices.push(device);
    }
    devices
}

fn device(folder: &Path) -> Option<(u32, Device)> {
    let file = folder.file_name()?.to_str()?;
    let number = file.strip_prefix("video")?.parse().ok()?;
    let read = |name| std::fs::read_to_string(folder.join(name)).ok();
    // The others of a camera are not for pictures.
    if read("index")?.trim() != "0" {
        return None;
    }
    let device = Device {
        name: read("name")?.trim().into(),
        path: Path::new("/dev").join(file),
    };
    Some((number, device))
}

/// A camera that is on. Dropping it turns it off.
pub struct Camera {
    pub id: u64,
    latest: Arc<Mutex<Option<Vec<u8>>>>,
    _program: Helper,
}

impl Camera {
    /// Its pictures have this size, in pixels. The event loop hears about new ones, and
    /// about the end if something goes wrong.
    pub fn start(
        id: u64,
        device: &Device,
        size: Size,
        events: &Sender<Finished<Output>>,
    ) -> Result<Self, String> {
        let latest = Arc::new(Mutex::new(None));
        let slot = latest.clone();
        let tell = {
            let events = events.clone();
            move |output| {
                let result = Some(output);
                events.send(Finished { id, result }).is_ok()
            }
        };
        let tell_end = tell.clone();
        let read = move |mut from: ChildStdout| {
            let mut picture = vec![0; size.width as usize * size.height as usize * 4];
            while from.read_exact(&mut picture).is_ok() {
                let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
                // It hears about the next one only after it has taken the last.
                let is_new = slot.replace(picture.clone()).is_none();
                drop(slot);
                if is_new && !tell(Output::Look) {
                    return true;
                }
            }
            false
        };
        let fail = move |error: &str| {
            log(&format!("cannot show the camera: {error}"));
            programs::notify(&format!("cannot show the camera: {error}"));
            tell_end(Output::Dark);
        };
        let program = Helper::new(programs::camera(&device.path, size)?, read, fail)?;
        Ok(Self {
            id,
            latest,
            _program: program,
        })
    }

    /// The newest picture, if it was not taken before: blue, green, red and nothing.
    pub fn picture(&self) -> Option<Vec<u8>> {
        let mut slot = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        slot.take()
    }
}
