//! Capturing one frame of a monitor or a window with `ext-image-copy-capture-v1`.

use crate::daemon::App;
use crate::wayland::Wayland;
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::shm::raw::RawPool;
use wayland_client::protocol::wl_buffer::{self, WlBuffer};
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_shm;
use wayland_client::{Connection, QueueHandle, WEnum};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1;
use wayland_protocols::ext::image_capture_source::v1::client::ext_foreign_toplevel_image_capture_source_manager_v1::{self, ExtForeignToplevelImageCaptureSourceManagerV1};
use wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::{self, ExtImageCaptureSourceV1};
use wayland_protocols::ext::image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::{self, ExtOutputImageCaptureSourceManagerV1};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_frame_v1::{self as frame, ExtImageCopyCaptureFrameV1, FailureReason};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1, Options};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_session_v1::{self as session, ExtImageCopyCaptureSessionV1};
use znip_core::geometry::Size;
use znip_core::picture::{Format, Picture, Transform};

/// How often to try if the source changes its size meanwhile.
const MAX_TRIES: u32 = 3;

/// A capture that is under way. Dropping it ends it.
pub struct Capture {
    session: ExtImageCopyCaptureSessionV1,
    size: Size,
    format: Option<PixelFormat>,
    /// The first format that znip can read of those announced since the last `done`.
    next_format: Option<PixelFormat>,
    /// Whether size and format are newer than those of the frame.
    is_changed: bool,
    frame: Option<Frame>,
    tries: u32,
}

/// A format with its code.
type PixelFormat = (wl_shm::Format, Format);

struct Frame {
    frame: ExtImageCopyCaptureFrameV1,
    buffer: WlBuffer,
    pixels: Pixels,
}

/// What was captured, as the compositor wrote it. For a worker to read.
pub struct Pixels {
    pool: RawPool,
    size: Size,
    format: Format,
    transform: Transform,
}

/// What a capture says after an event.
pub enum Progress {
    Waiting,
    Done(Pixels),
    Failed(String),
}

impl Capture {
    pub fn of_output(wayland: &Wayland, output: &WlOutput) -> Self {
        let queue = &wayland.queue;
        let source = wayland
            .output_sources
            .create_source(output, queue, Captured);
        Self::new(wayland, &source)
    }

    pub fn of_window(
        wayland: &Wayland,
        window: &ExtForeignToplevelHandleV1,
    ) -> Result<Self, String> {
        let sources = wayland.window_sources.as_ref();
        let sources = sources.ok_or("the compositor cannot capture windows")?;
        let source = sources.create_source(window, &wayland.queue, Captured);
        Ok(Self::new(wayland, &source))
    }

    fn new(wayland: &Wayland, source: &ExtImageCaptureSourceV1) -> Self {
        let captures = &wayland.captures;
        let session = captures.create_session(source, Options::empty(), &wayland.queue, Captured);
        source.destroy();
        Self {
            session,
            size: Size::default(),
            format: None,
            next_format: None,
            is_changed: false,
            frame: None,
            tries: 0,
        }
    }

    fn on_session(&mut self, event: session::Event, wayland: &Wayland) -> Progress {
        match event {
            // Size and formats come in any order, and count once they are done.
            session::Event::BufferSize { width, height } => {
                self.size = Size { width, height };
                self.is_changed = false;
            }
            session::Event::ShmFormat {
                format: WEnum::Value(code),
            } => {
                let known = Format::from_code(code.into()).map(|format| (code, format));
                self.next_format = self.next_format.or(known);
                self.is_changed = false;
            }
            session::Event::Done => {
                self.format = self.next_format.take();
                self.is_changed = true;
                if self.frame.is_none() {
                    return self.start(wayland);
                }
            }
            session::Event::Stopped => {
                return Progress::Failed("what should be captured is gone".into());
            }
            _ => {}
        }
        Progress::Waiting
    }

    fn on_frame(&mut self, event: frame::Event, wayland: &Wayland) -> Progress {
        match event {
            frame::Event::Transform { transform } => {
                let transform = Transform::from_code(transform.into());
                let Some((frame, transform)) = self.frame.as_mut().zip(transform) else {
                    return Progress::Failed("the compositor turned the picture oddly".into());
                };
                frame.pixels.transform = transform;
            }
            frame::Event::Ready => {
                if let Some(frame) = self.frame.take() {
                    return Progress::Done(frame.end());
                }
            }
            frame::Event::Failed { reason } => {
                self.frame.take().map(Frame::end);
                return match reason {
                    WEnum::Value(FailureReason::BufferConstraints) if self.tries < MAX_TRIES => {
                        // Otherwise the new size is still to come.
                        if self.is_changed {
                            self.start(wayland)
                        } else {
                            Progress::Waiting
                        }
                    }
                    WEnum::Value(FailureReason::Stopped) => {
                        Progress::Failed("what should be captured is gone".into())
                    }
                    _ => Progress::Failed("the compositor could not capture it".into()),
                };
            }
            _ => {}
        }
        Progress::Waiting
    }

    /// Asks for a frame with the newest size and format.
    fn start(&mut self, wayland: &Wayland) -> Progress {
        match self.frame(wayland) {
            Ok(frame) => {
                self.is_changed = false;
                self.tries += 1;
                self.frame = Some(frame);
                Progress::Waiting
            }
            Err(error) => Progress::Failed(error),
        }
    }

    fn frame(&self, wayland: &Wayland) -> Result<Frame, String> {
        let Size { width, height } = self.size;
        if width == 0 || height == 0 {
            return Err("there is nothing to capture. Is the monitor on?".into());
        }
        let (code, format) = self
            .format
            .ok_or("the compositor offers no pixel format that znip knows")?;
        let len = format.len(self.size);
        let row = format
            .row(self.size)
            .and_then(|row| i32::try_from(row).ok());
        let sides = i32::try_from(width).ok().zip(i32::try_from(height).ok());
        let ((len, row), (width, height)) =
            len.zip(row).zip(sides).ok_or("the picture is too large")?;
        // Its own memory, which goes to a worker with the picture.
        let mut pool = RawPool::new(len, &wayland.shm)
            .map_err(|error| format!("no memory for the picture: {error}"))?;
        let queue = &wayland.queue;
        let buffer = pool.create_buffer(0, width, height, row, code, Captured, queue);
        let frame = self.session.create_frame(queue, Captured);
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, width, height);
        frame.capture();
        Ok(Frame {
            frame,
            buffer,
            pixels: Pixels {
                pool,
                size: self.size,
                format,
                transform: Transform::default(),
            },
        })
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.frame.take().map(Frame::end);
        self.session.destroy();
    }
}

impl Frame {
    fn end(self) -> Pixels {
        self.frame.destroy();
        self.buffer.destroy();
        self.pixels
    }
}

impl Pixels {
    /// Takes a moment, so only for workers.
    pub fn read(mut self) -> Result<Picture, String> {
        Picture::read(self.pool.mmap(), self.size, self.format, self.transform)
    }
}

/// Marks the Wayland objects of this file, so that their events come here.
pub struct Captured;

impl Dispatch2<ExtImageCopyCaptureSessionV1, App> for Captured {
    fn event(
        &self,
        app: &mut App,
        session: &ExtImageCopyCaptureSessionV1,
        event: session::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        app.on_capture(|wayland, capture| {
            (capture.session == *session).then(|| capture.on_session(event, wayland))
        });
    }
}

impl Dispatch2<ExtImageCopyCaptureFrameV1, App> for Captured {
    fn event(
        &self,
        app: &mut App,
        frame: &ExtImageCopyCaptureFrameV1,
        event: frame::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        app.on_capture(|wayland, capture| {
            let own = capture.frame.as_ref().map(|own| &own.frame);
            (own == Some(frame)).then(|| capture.on_frame(event, wayland))
        });
    }
}

/// These have no events that matter.
macro_rules! ignore {
    ($($object:ty: $event:ty),* $(,)?) => {$(
        impl Dispatch2<$object, App> for Captured {
            fn event(
                &self,
                _: &mut App,
                _: &$object,
                _: $event,
                _: &Connection,
                _: &QueueHandle<App>,
            ) {
            }
        }
    )*};
}

ignore! {
    WlBuffer: wl_buffer::Event,
    ExtImageCaptureSourceV1: ext_image_capture_source_v1::Event,
    ExtImageCopyCaptureManagerV1: ext_image_copy_capture_manager_v1::Event,
    ExtOutputImageCaptureSourceManagerV1: ext_output_image_capture_source_manager_v1::Event,
    ExtForeignToplevelImageCaptureSourceManagerV1:
        ext_foreign_toplevel_image_capture_source_manager_v1::Event,
}
