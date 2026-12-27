//! Offering captures to programs that paste, with `ext-data-control-v1`, which does not
//! need the focus.

use crate::daemon::App;
use crate::log::log;
use crate::wayland::Wayland;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::io::Errno;
use smithay_client_toolkit::dispatch2::Dispatch2;
use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use wayland_client::backend::ObjectData;
use wayland_client::{Connection, QueueHandle};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_device_v1::{
    self as device, ExtDataControlDeviceV1,
};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::{
    self as manager, ExtDataControlManagerV1,
};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_offer_v1::{
    self as offer, ExtDataControlOfferV1,
};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_source_v1::{
    self as source, ExtDataControlSourceV1,
};
use znip_core::name;

pub const PNG: &str = "image/png";
/// How many seconds a program may stop reading before it gets no more.
const PATIENCE: i64 = 5;
/// How long it may take altogether.
const LIMIT: Duration = Duration::from_secs(60);
/// How many programs may paste at once. Any more get nothing, or one that never reads
/// could use up all files and threads.
const MAX_PASTES: usize = 16;
/// How many may begin in a second, or one that hangs up at once could keep znip busy.
const MAX_PER_SECOND: u32 = 100;
/// How many failures are worth a line in the log, which other errors need too.
const MAX_FAILURES: u32 = 50;

/// Marks the Wayland objects of this file, so that their events come here.
pub struct Clipboard;

/// The programs that paste.
#[derive(Default)]
pub struct Pastes {
    /// Each thread has a copy. It has the number of those that failed.
    running: Arc<AtomicU32>,
    /// When the last second began, and how many have begun in it.
    second: Option<Instant>,
    begun: u32,
}

impl Pastes {
    /// Nothing if there are too many. Otherwise it counts until that is dropped.
    fn begin(&mut self, now: Instant) -> Option<Arc<AtomicU32>> {
        let is_over = |second| now.saturating_duration_since(second) >= Duration::from_secs(1);
        if self.second.is_none_or(is_over) {
            (self.second, self.begun) = (Some(now), 0);
        }
        // One is this one.
        if self.begun >= MAX_PER_SECOND || Arc::strong_count(&self.running) > MAX_PASTES {
            return None;
        }
        self.begun += 1;
        Some(self.running.clone())
    }

    /// Writes a picture to a program that pastes, or that a card was dropped on.
    pub fn give(&mut self, picture: Arc<File>, to: OwnedFd) {
        let Some(counted) = self.begin(Instant::now()) else {
            return;
        };
        // Not one of the daemon's tasks, since quitting does not wait for it.
        let thread = std::thread::Builder::new().spawn(move || {
            if let Err(error) = send(&picture, &to, PATIENCE, LIMIT)
                && counted.fetch_add(1, Ordering::Relaxed) < MAX_FAILURES
            {
                log(&format!("cannot give a program the picture: {error}"));
            }
        });
        if let Err(error) = thread {
            log(&format!("cannot start a worker: {error}"));
        }
    }
}

/// How most programs name a file that is copied.
pub const FILES: &str = "text/uri-list";
/// How the file managers of GNOME and others do.
const GNOME_FILES: &str = "x-special/gnome-copied-files";

/// What was copied, until something else is.
pub enum Copied {
    /// The open file keeps it after its card and even its name are gone.
    Picture(Arc<File>),
    /// The address of a file.
    Video(String),
}

impl Copied {
    pub fn picture(file: File) -> Self {
        Self::Picture(Arc::new(file))
    }

    pub fn video(path: PathBuf) -> Self {
        Self::Video(name::uri(path.as_os_str().as_bytes()))
    }
}

/// Puts a capture into the clipboard.
pub fn copy(wayland: &mut Wayland, copied: Copied) -> Result<(), String> {
    let queue = &wayland.queue;
    let seat = wayland.seats.seats().next().ok_or("there is no seat")?;
    let manager = wayland.clipboard.as_ref();
    let manager = manager.ok_or("the compositor does not let znip copy")?;
    // Stays for as long as the daemon. Each copy needs a new source.
    let device = wayland
        .clipboard_device
        .get_or_insert_with(|| manager.get_data_device(&seat, queue, Clipboard));
    let types: &[&str] = match copied {
        Copied::Picture(_) => &[PNG],
        Copied::Video(_) => &[FILES, GNOME_FILES],
    };
    let source = manager.create_data_source(queue, copied);
    for kind in types {
        source.offer((*kind).into());
    }
    device.set_selection(Some(&source));
    Ok(())
}

impl Dispatch2<ExtDataControlSourceV1, App> for Copied {
    fn event(
        &self,
        app: &mut App,
        source: &ExtDataControlSourceV1,
        event: source::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        match event {
            source::Event::Send { mime_type, fd } => {
                let line = match self {
                    Self::Picture(file) if mime_type == PNG => {
                        return app.pastes.give(file.clone(), fd);
                    }
                    Self::Video(address) if mime_type == FILES => format!("{address}\r\n"),
                    Self::Video(address) if mime_type == GNOME_FILES => format!("copy\n{address}"),
                    _ => return,
                };
                if let Err(error) = tell(&fd, &line) {
                    log(&format!("cannot give a program the file: {error}"));
                }
            }
            // Something else was copied.
            source::Event::Cancelled => source.destroy(),
            _ => {}
        }
    }
}

/// Writes a line, which always fits into an empty pipe. Never waits.
pub fn tell(to: &OwnedFd, line: &str) -> rustix::io::Result<()> {
    fcntl_setfl(to, fcntl_getfl(to)? | OFlags::NONBLOCK)?;
    loop {
        match rustix::io::write(to, line.as_bytes()) {
            Ok(length) if length < line.len() => return Err(Errno::AGAIN),
            // It does not want it after all.
            Ok(_) | Err(Errno::PIPE) => return Ok(()),
            Err(Errno::INTR) => {}
            Err(error) => return Err(error),
        }
    }
}

/// Writes a picture to a program that pastes. Gives up if it reads nothing for a while.
fn send(picture: &File, to: &OwnedFd, patience: i64, limit: Duration) -> Result<(), String> {
    let error = |error: Errno| error.to_string();
    fcntl_setfl(to, fcntl_getfl(to).map_err(error)? | OFlags::NONBLOCK).map_err(error)?;
    let pause = Timespec {
        tv_sec: patience,
        tv_nsec: 0,
    };
    let end = Instant::now() + limit;
    let mut buffer = vec![0; 64 * 1024];
    let mut place = 0;
    loop {
        // Several programs can read the same file, so each keeps its own place.
        let count = picture.read_at(&mut buffer, place);
        let count = count.map_err(|error| error.to_string())?;
        if count == 0 {
            return Ok(());
        }
        let mut left = &buffer[..count];
        while !left.is_empty() {
            if Instant::now() >= end {
                return Err("it reads too slowly".into());
            }
            match rustix::io::write(to, left) {
                Ok(written) => left = &left[written..],
                Err(Errno::INTR) => {}
                // It has seen enough, for example only the first bytes.
                Err(Errno::PIPE) => return Ok(()),
                Err(Errno::AGAIN) => {
                    let mut ready = [PollFd::new(to, PollFlags::OUT)];
                    match poll(&mut ready, Some(&pause)) {
                        Ok(0) => return Err("it stopped reading".into()),
                        Ok(_) | Err(Errno::INTR) => {}
                        Err(errno) => return Err(error(errno)),
                    }
                }
                Err(errno) => return Err(error(errno)),
            }
        }
        place += count as u64;
    }
}

impl Dispatch2<ExtDataControlDeviceV1, App> for Clipboard {
    fn event(
        &self,
        app: &mut App,
        device: &ExtDataControlDeviceV1,
        event: device::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        match event {
            // What others copy is not znip's business.
            device::Event::Selection { id: Some(offer) }
            | device::Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
            // The seat is gone. The next copy makes another one.
            device::Event::Finished => {
                device.destroy();
                app.wayland.clipboard_device = None;
            }
            _ => {}
        }
    }

    fn event_created_child(_: u16, queue: &QueueHandle<App>) -> Arc<dyn ObjectData> {
        // The only objects that a device makes.
        queue.make_data::<ExtDataControlOfferV1, _>(Clipboard)
    }
}

impl Dispatch2<ExtDataControlOfferV1, App> for Clipboard {
    fn event(
        &self,
        _: &mut App,
        _: &ExtDataControlOfferV1,
        _: offer::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
    }
}

impl Dispatch2<ExtDataControlManagerV1, App> for Clipboard {
    fn event(
        &self,
        _: &mut App,
        _: &ExtDataControlManagerV1,
        _: manager::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Much more than fits into a pipe.
    fn picture(name: &str) -> (File, Vec<u8>) {
        let name = format!("znip-clipboard-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let bytes: Vec<_> = (0..1_000_000_u32).map(|n| (n % 251) as u8).collect();
        File::create_new(&path).unwrap().write_all(&bytes).unwrap();
        let file = File::open(&path).unwrap();
        // As when its card is closed.
        std::fs::remove_file(path).unwrap();
        (file, bytes)
    }

    #[test]
    fn only_so_many_can_paste() {
        let (mut pastes, start) = (Pastes::default(), Instant::now());
        let running: Vec<_> = (0..20).filter_map(|_| pastes.begin(start)).collect();
        assert_eq!(running.len(), MAX_PASTES);
        drop(running);
        let mut count = |after| {
            let now = start + Duration::from_millis(after);
            (0..1000).filter(|_| pastes.begin(now).is_some()).count()
        };
        assert_eq!(count(999), 84);
        assert_eq!(count(1000), 100);
        assert_eq!(count(1500), 0);
        assert_eq!(count(9000), 100);
    }

    #[test]
    fn several_programs_get_everything() {
        let (file, bytes) = picture("all");
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let (mut from, to) = std::io::pipe().unwrap();
                let bytes = &bytes;
                scope.spawn(move || {
                    let mut read = Vec::new();
                    from.read_to_end(&mut read).unwrap();
                    assert_eq!(&read, bytes);
                });
                let file = &file;
                scope.spawn(move || send(file, &to.into(), 5, LIMIT).unwrap());
            }
        });
    }

    #[test]
    fn a_program_that_stops_reading_is_given_up() {
        let (file, _) = picture("stops");
        let (from, to) = std::io::pipe().unwrap();
        let start = Instant::now();
        let result = send(&file, &to.into(), 1, LIMIT);
        assert_eq!(result, Err("it stopped reading".into()));
        assert!(start.elapsed().as_secs() < 3);
        drop(from);
        // One that hangs up is no failure.
        let (from, to) = std::io::pipe().unwrap();
        drop(from);
        assert_eq!(send(&file, &to.into(), 1, LIMIT), Ok(()));
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "a test has no event loop")]
    fn a_program_that_reads_slowly_is_given_up() {
        let (file, _) = picture("slow");
        let (mut from, to) = std::io::pipe().unwrap();
        let reader = std::thread::spawn(move || {
            // Often enough to never count as one that stopped.
            let mut buffer = [0; 4096];
            while from.read(&mut buffer).unwrap() > 0 {
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let start = Instant::now();
        let result = send(&file, &to.into(), 5, Duration::from_millis(300));
        assert_eq!(result, Err("it reads too slowly".into()));
        assert!(start.elapsed().as_secs() < 3);
        reader.join().unwrap();
    }
}
