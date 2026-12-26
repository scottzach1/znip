//! Offering captures to programs that paste, with `ext-data-control-v1`, which does not
//! need the focus.

use crate::daemon::App;
use crate::wayland::Wayland;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::io::Errno;
use smithay_client_toolkit::dispatch2::Dispatch2;
use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::sync::Arc;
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

const PNG: &str = "image/png";
/// How many seconds a program may stop reading before it gets no more.
const PATIENCE: i64 = 5;
/// How long it may take altogether.
const LIMIT: Duration = Duration::from_secs(60);
/// How many programs may paste at once. Any more get nothing, or one that never reads
/// could use up all files and threads.
const MAX_PASTES: usize = 16;

/// Marks the Wayland objects of this file, so that their events come here.
pub struct Clipboard;

/// A picture that was copied. The open file keeps it after its card and even its name
/// are gone, until something else is copied.
struct Copied(Arc<File>);

/// Puts a picture into the clipboard.
pub fn copy(wayland: &mut Wayland, picture: File) -> Result<(), String> {
    let queue = &wayland.queue;
    let seat = wayland.seats.seats().next().ok_or("there is no seat")?;
    let manager = wayland.clipboard.as_ref();
    let manager = manager.ok_or("the compositor does not let znip copy")?;
    // Stays for as long as the daemon. Each copy needs a new source.
    let device = wayland
        .clipboard_device
        .get_or_insert_with(|| manager.get_data_device(&seat, queue, Clipboard));
    let source = manager.create_data_source(queue, Copied(Arc::new(picture)));
    source.offer(PNG.into());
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
            source::Event::Send { mime_type, fd } if mime_type == PNG => {
                // One is the daemon's own.
                if Arc::strong_count(&app.wayland.pastes) > MAX_PASTES {
                    return;
                }
                let counted = app.wayland.pastes.clone();
                let picture = self.0.clone();
                // Not one of the daemon's tasks, since quitting does not wait for it.
                let thread = std::thread::Builder::new().spawn(move || {
                    let _counted = counted;
                    if let Err(error) = send(&picture, &fd, PATIENCE, LIMIT) {
                        eprintln!("znip: cannot paste into a program: {error}");
                    }
                });
                if let Err(error) = thread {
                    eprintln!("znip: cannot start a worker: {error}");
                }
            }
            // Something else was copied.
            source::Event::Cancelled => source.destroy(),
            _ => {}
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
