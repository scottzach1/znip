//! Recording a part of a monitor, from the frames of the compositor to a card.
//!
//! The compositor only sends a frame when something has changed. A worker writes each of them
//! to `ffmpeg` with its time. If that cannot keep up, there is no memory left for new frames,
//! and so the video has fewer of them, but each at the right time.

use crate::capture::{Capture, Pixels, Progress};
use crate::daemon::{App, Output, Task};
use crate::log::log;
use crate::programs;
use crate::record_view::RecordView;
use crate::select_view::Place;
use crate::socket::Client;
use crate::work::Finished;
use calloop::RegistrationToken;
use calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::seat::pointer::PointerEvent;
use smithay_client_toolkit::shell::wlr_layer::LayerSurface;
use std::io::Write;
use std::process::ChildStdin;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use wayland_client::Proxy;
use wayland_client::protocol::wl_output::WlOutput;
use znip_core::cards::{self, Action, CardId};
use znip_core::geometry::{Rect, Size};
use znip_core::matroska;
use znip_core::message::Failure;
use znip_core::picture::Picture;
use znip_core::recording::{self, Button};
use znip_core::selection;
use znip_core::waiting::{Video, Waiting};

/// How long the first frame may take. A monitor that sleeps never delivers one.
const PATIENCE: Duration = Duration::from_secs(5);
/// How many frames may be with the worker, each as large as the monitor.
const MAX_HELD: usize = 3;
/// How much earlier than needed to ask for a frame, as it comes with the next one that the
/// monitor shows. Half of the time between two of them, for most monitors.
const EARLY: Duration = Duration::from_millis(8);
/// After how long a frame is written again when nothing changes. What a crash could cut off.
const REPEAT: Duration = Duration::from_secs(1);

const CHANGED: &str = "the recording ended: the monitor has changed";

/// What a command wants from a recording.
pub struct Order {
    pub client: Client,
    /// What to do once it waits.
    pub wanted: Vec<Action>,
    pub about: Waiting,
    /// The command has ended, so it cannot tell the user anything.
    pub is_alone: bool,
}

/// The recording under way.
pub struct Recording {
    /// Also of the card that it gets.
    id: CardId,
    order: Order,
    place: Place,
    rate: u32,
    output: WlOutput,
    /// Not there while it is paused.
    capture: Option<Capture>,
    view: RecordView,
    created: Instant,
    /// Since its first frame.
    running: Option<Running>,
    /// Asks for the next frame.
    alarm: Option<RegistrationToken>,
    /// Comes every second.
    clock: Option<RegistrationToken>,
    /// Notices that the command has ended.
    watch: Option<RegistrationToken>,
}

impl Recording {
    /// The name of the monitor, and what is recorded of it.
    pub fn place(&self) -> (&str, Rect) {
        (&self.order.about.output, self.place.part)
    }
}

struct Running {
    began: Instant,
    /// Since when nothing is recorded. After the user goes on, until the first frame.
    paused: Option<Instant>,
    /// How long all pauses before that were.
    skipped: Duration,
    /// Of the whole monitor, in its own pixels.
    size: Size,
    worker: Sender<News>,
    /// How many frames the worker has.
    held: usize,
    spare: Vec<Pixels>,
    /// The next frame waits for the worker to give one back.
    is_late: bool,
}

impl Running {
    /// How long the video is until now.
    fn length(&self) -> Duration {
        let until = self.paused.unwrap_or_else(Instant::now);
        let since = until.saturating_duration_since(self.began);
        since.saturating_sub(self.skipped)
    }
}

/// What the worker hears about, with the time in the video.
enum News {
    Frame(Pixels, Duration),
    /// Nothing comes until the next frame.
    Pause(Duration),
    End(Duration),
}

/// What a worker has made.
pub struct Recorded {
    size: Size,
    seconds: u32,
    thumbnail: Picture,
}

impl App {
    /// Records a part of a monitor.
    pub fn record(&mut self, order: Order, place: Place) {
        let begun = self.begin_recording(&place);
        let (id, output, view) = match begun {
            Ok(begun) => begun,
            Err(error) => return order.client.fail(&error),
        };
        let timer = Timer::from_duration(Duration::from_secs(1));
        let clock = self.handle().insert_source(timer, |_, (), app| {
            app.on_second();
            TimeoutAction::ToDuration(Duration::from_secs(1))
        });
        let watch = order.client.when_gone(self.handle(), |app| {
            // This one ends by itself.
            if let Some(recording) = &mut app.recording {
                recording.watch = None;
                recording.order.is_alone = true;
            }
            app.stop_recording();
        });
        self.recording = Some(Recording {
            id,
            order,
            place,
            rate: self.config.recording.fps,
            capture: Some(Capture::to_record(&self.wayland, &output, None)),
            output,
            view,
            created: Instant::now(),
            running: None,
            alarm: None,
            clock: clock.ok(),
            watch,
        });
    }

    fn begin_recording(&mut self, place: &Place) -> Result<(CardId, WlOutput, RecordView), String> {
        self.check_recordings()?;
        let mut outputs = self.wayland.outputs();
        let output = outputs.find(|(_, info)| info.id == place.info.id);
        let (output, _) = output.ok_or("the monitor is gone")?;
        drop(outputs);
        let view = RecordView::new(&self.wayland, &output, place.part)?;
        Ok((self.new_id(), output, view))
    }

    /// Fails if nothing can be recorded, whatever the user selects.
    pub fn check_recordings(&self) -> Result<(), String> {
        if !programs::has_encoder() {
            return Err("recording needs ffmpeg, which is not installed".into());
        }
        self.recordings.as_ref().map_err(Clone::clone)?.check_disk()
    }

    /// Whether the event is for the recording.
    pub fn is_recorded_by(&self, is_it: impl Fn(&Capture) -> bool) -> bool {
        let recording = self.recording.as_ref();
        recording.is_some_and(|r| r.capture.as_ref().is_some_and(is_it))
    }

    /// Goes on with a frame, or whatever its capture says.
    pub fn on_recording(
        &mut self,
        event: impl FnOnce(&crate::wayland::Wayland, &mut Capture) -> Progress,
    ) {
        let Some(recording) = &mut self.recording else {
            return;
        };
        let Some(capture) = &mut recording.capture else {
            return;
        };
        match event(&self.wayland, capture) {
            Progress::Waiting => {}
            Progress::Done(pixels) => {
                if let Err(error) = self.on_frame(pixels) {
                    self.fail_recording(&error);
                }
            }
            // What there is until now is worth keeping.
            Progress::Failed(error) if recording.running.is_some() => {
                self.stop_recording();
                programs::notify(&format!("the recording ended: {error}"));
            }
            Progress::Failed(error) => self.fail_recording(&error),
        }
    }

    fn on_frame(&mut self, pixels: Pixels) -> Result<(), String> {
        let now = Instant::now();
        let Some(recording) = &self.recording else {
            return Ok(());
        };
        let size = pixels.upright();
        match &recording.running {
            None => {
                let running = self.start_encoder(size)?;
                if let Some(recording) = &mut self.recording {
                    recording.running = Some(running);
                }
            }
            Some(running) if running.size != size => {
                // The area is somewhere else now, and a video has only one size.
                self.stop_recording();
                programs::notify(CHANGED);
                return Ok(());
            }
            Some(_) => {}
        }
        let Some(recording) = &mut self.recording else {
            return Ok(());
        };
        if let Some(running) = &mut recording.running {
            if let Some(paused) = running.paused.take() {
                running.skipped += now.saturating_duration_since(paused);
            }
            running.held += 1;
            // Fails only if the worker is about to say why it has ended.
            let _ = running.worker.send(News::Frame(pixels, running.length()));
        }
        let pause = Duration::from_secs(1) / recording.rate;
        let timer = Timer::from_duration(pause.saturating_sub(EARLY));
        let alarm = self.handle().insert_source(timer, |_, (), app| {
            if let Some(recording) = &mut app.recording {
                recording.alarm = None;
            }
            app.next_frame();
            TimeoutAction::Drop
        });
        let alarm = alarm.map_err(|error| error.to_string())?;
        let recording = self.recording.as_mut();
        // One is left if the frame came without being asked for.
        if let Some(old) = recording.and_then(|r| r.alarm.replace(alarm)) {
            self.handle().remove(old);
        }
        Ok(())
    }

    fn next_frame(&mut self) {
        let Some(running) = self.recording.as_mut().and_then(|r| r.running.as_mut()) else {
            return;
        };
        let spare = running.spare.pop();
        running.is_late = spare.is_none() && running.held >= MAX_HELD;
        if !running.is_late {
            self.on_recording(|wayland, capture| capture.again(wayland, spare));
        }
    }

    /// The worker does not need a frame any more.
    pub fn on_spare(&mut self, id: CardId, pixels: Pixels) {
        let recording = self.recording.as_mut().filter(|r| r.id == id);
        let Some(running) = recording.and_then(|r| r.running.as_mut()) else {
            return;
        };
        running.held -= 1;
        running.spare.push(pixels);
        if running.is_late {
            self.next_frame();
        }
    }

    /// Pauses the recording, or goes on with it. Nothing from the time between is in the
    /// video, not even a frame that was already under way.
    pub fn pause_recording(&mut self) -> Result<(), &'static str> {
        const NOTHING: &str = "nothing is being recorded";
        let recording = self.recording.as_mut().ok_or(NOTHING)?;
        let running = recording.running.as_mut().ok_or(NOTHING)?;
        if recording.capture.take().is_some() {
            if running.paused.is_none() {
                let _ = running.worker.send(News::Pause(running.length()));
                running.paused = Some(Instant::now());
            }
            running.is_late = false;
            if let Some(alarm) = recording.alarm.take() {
                self.handle().remove(alarm);
            }
        } else {
            // A new one begins with a whole frame, also if nothing has changed.
            let spare = running.spare.pop();
            let capture = Capture::to_record(&self.wayland, &recording.output, spare);
            recording.capture = Some(capture);
        }
        self.tell_recording();
        Ok(())
    }

    /// Shows how long it is, and whether it is paused.
    fn tell_recording(&mut self) {
        if let Some(recording) = &mut self.recording
            && let Some(running) = &recording.running
        {
            let seconds = u32::try_from(running.length().as_secs()).unwrap_or(u32::MAX);
            let is_paused = recording.capture.is_none();
            recording.view.tell(&self.wayland, seconds, is_paused);
        }
    }

    fn start_encoder(&mut self, size: Size) -> Result<Running, String> {
        let recording = self.recording.as_ref().ok_or("there is no recording")?;
        let id = recording.id;
        let rate = recording.rate;
        let Place { part, surface, .. } = recording.place;
        let part = recording::even(selection::to_pixels(part, surface, size));
        let part = part.ok_or("there is too little to record")?;
        let folder = self.recordings.clone()?;
        let video = Video {
            width: part.width.unsigned_abs(),
            height: part.height.unsigned_abs(),
            seconds: None,
        };
        let size_of_video = Size {
            width: video.width,
            height: video.height,
        };
        let mut about = recording.order.about.clone();
        about.video = Some(video);
        let file = folder.begin_video(id)?;
        let encoder = programs::encoder(&folder.video(id), file);
        let mut encoder = encoder.inspect_err(|_| folder.remove(id))?;
        let to = encoder.stdin.take().ok_or("ffmpeg has no input")?;
        let (worker, news) = mpsc::channel();
        let scale = self.wayland.largest_scale();
        let workers = self.workers.clone();
        self.begin_as(id, Task::Record(id), move || {
            let writer = Writer {
                news,
                to,
                part,
                rate,
            };
            let give_back = |pixels| {
                // Fails only when the event loop has ended.
                let _ = workers.send(Finished {
                    id,
                    result: Some(Output::Spare(pixels)),
                });
            };
            // At the start, so that a crash of znip does not lose the recording.
            let keep = |picture: &Picture| {
                let small = picture.shrink(cards::thumbnail(picture.size, scale));
                folder.write(id, &small, &about).map(|()| small)
            };
            let (written, ended) = std::thread::scope(|scope| {
                let writing = scope.spawn(|| writer.write(keep, give_back));
                let ended = programs::wait_for_encoder(encoder);
                (writing.join(), ended)
            });
            let finish = || {
                // It knows better than the one that could not write to it any more.
                ended.map_err(|error| format!("ffmpeg failed: {error}"))?;
                let (milliseconds, thumbnail) =
                    written.map_err(|_| "writing the recording crashed")??;
                let seconds = milliseconds.div_ceil(1000);
                let seconds = u32::try_from(seconds).unwrap_or(u32::MAX);
                about.video = Some(Video {
                    seconds: Some(seconds),
                    ..video
                });
                if let Err(error) = folder.update(id, &about) {
                    log(&format!("cannot keep how long a recording is: {error}"));
                }
                Ok(Recorded {
                    size: size_of_video,
                    seconds,
                    thumbnail,
                })
            };
            Output::Recorded(finish())
        });
        Ok(Running {
            began: Instant::now(),
            paused: None,
            skipped: Duration::ZERO,
            size,
            worker,
            held: 0,
            spare: Vec::new(),
            is_late: false,
        })
    }

    fn on_second(&mut self) {
        let Some(recording) = &self.recording else {
            return;
        };
        if recording.running.is_none() {
            if recording.created.elapsed() > PATIENCE {
                self.fail_recording("nothing comes from the monitor. Is it on?");
            }
            return;
        }
        self.tell_recording();
        let room = self.recordings.as_ref().map_or(Ok(()), |f| f.check_disk());
        if let Err(error) = room {
            self.stop_recording();
            programs::notify(&format!("the recording ended: {error}"));
        }
    }

    /// Ends the recording and keeps it.
    pub fn stop_recording(&mut self) {
        let Some(recording) = self.take_recording() else {
            return;
        };
        let Some(running) = recording.running else {
            // There is nothing in it yet.
            return recording.order.client.reply(Err(Failure::Cancelled));
        };
        let _ = running.worker.send(News::End(running.length()));
        self.orders.insert(recording.id, recording.order);
    }

    fn fail_recording(&mut self, error: &str) {
        if let Some(recording) = self.take_recording() {
            // Without its worker, `ffmpeg` ends too. What it leaves goes with that.
            recording.order.client.fail(error);
        }
    }

    /// Nothing asks for frames any more, and nothing is on the screen.
    fn take_recording(&mut self) -> Option<Recording> {
        let mut recording = self.recording.take()?;
        let tokens = [
            recording.alarm.take(),
            recording.clock.take(),
            recording.watch.take(),
        ];
        for token in tokens.into_iter().flatten() {
            self.handle().remove(token);
        }
        Some(recording)
    }

    /// The file is complete, or there is none. Shows the card.
    pub fn on_recorded(&mut self, id: CardId, result: Result<Recorded, String>) {
        let mut order = self.orders.remove(&id);
        if self.recording.as_ref().is_some_and(|r| r.id == id) {
            // It has ended by itself, so something went wrong.
            order = self.take_recording().map(|recording| recording.order);
        }
        let result = result.and_then(|recorded| Ok((recorded, order.take().ok_or("failed")?)));
        let (recorded, order) = match result {
            Ok(result) => result,
            Err(error) => {
                if let Ok(folder) = &self.recordings {
                    folder.remove(id);
                }
                if let Some(order) = order {
                    if order.is_alone {
                        programs::notify(&error);
                    }
                    order.client.fail(&error);
                }
                return;
            }
        };
        let Recorded {
            size,
            seconds,
            thumbnail,
        } = recorded;
        let mut about = order.about;
        about.video = Some(Video {
            width: size.width,
            height: size.height,
            seconds: Some(seconds),
        });
        let output = about.output.clone();
        self.cards.add(id, size, output, order.wanted);
        self.cards.set_video(id, Some(seconds));
        self.clients.insert(id, order.client);
        self.pictures.insert(id, thumbnail);
        self.about.insert(id, about);
        let effects = self.cards.written(id, Ok(()), self.now());
        self.carry_out(effects);
    }

    /// Whether the surface is around the recording.
    pub fn on_record_configured(&mut self, layer: &LayerSurface, size: Size) -> bool {
        let Some(recording) = &mut self.recording else {
            return false;
        };
        if !recording.view.is_on(layer) {
            return false;
        }
        if size == recording.place.surface {
            recording.view.configured(&self.wayland, size);
        } else {
            // With another scale, the frame would now be somewhere else, maybe in the area.
            self.stop_recording();
            programs::notify(CHANGED);
        }
        true
    }

    /// Follows the pointer on the control.
    pub fn on_record_pointer(&mut self, event: &PointerEvent) {
        if !event.surface.is_alive() {
            return;
        }
        let view = self.recording.as_mut().map(|r| &mut r.view);
        match view.and_then(|view| view.on_pointer(&self.wayland, event)) {
            Some(Button::Stop) => self.stop_recording(),
            // Fails before the first frame, when there is nothing to pause.
            Some(Button::Pause) => drop(self.pause_recording()),
            None => {}
        }
    }
}

/// Writes the frames of a recording to `ffmpeg`.
struct Writer {
    news: Receiver<News>,
    to: ChildStdin,
    part: Rect,
    rate: u32,
}

impl Writer {
    /// Returns how many milliseconds there are, and what `keep` has made of the first frame.
    fn write<T>(
        mut self,
        keep: impl FnOnce(&Picture) -> Result<T, String>,
        give_back: impl Fn(Pixels),
    ) -> Result<(u64, T), String> {
        let first = match self.news.recv() {
            Ok(News::Frame(pixels, _)) => pixels,
            _ => return Err("nothing was recorded".into()),
        };
        let read = |mut pixels: Pixels| {
            let picture = pixels.read_part(self.part);
            give_back(pixels);
            picture
        };
        let mut picture = read(first)?;
        let kept = keep(&picture)?;
        let mut put = |bytes: &[u8]| {
            let done = self.to.write_all(bytes);
            done.map_err(|error| format!("cannot write to ffmpeg: {error}"))
        };
        put(&matroska::start(picture.size, self.rate))?;
        let mut time = 0;
        let mut is_paused = false;
        loop {
            put(&matroska::before_frame(time, picture.rgb.len()))?;
            put(&picture.rgb)?;
            let news = if is_paused {
                self.news.recv().map_err(RecvTimeoutError::from)
            } else {
                self.news.recv_timeout(REPEAT)
            };
            let is_end = matches!(news, Ok(News::End(_)) | Err(RecvTimeoutError::Disconnected));
            is_paused = matches!(news, Ok(News::Pause(_)));
            let at = match news {
                Ok(News::Frame(pixels, at)) => {
                    picture = read(pixels)?;
                    at
                }
                Ok(News::Pause(at) | News::End(at)) => at,
                Err(_) => Duration::from_millis(time) + REPEAT,
            };
            // Each has to be later than the one before.
            time = u64::try_from(at.as_millis())
                .unwrap_or(u64::MAX)
                .max(time + 1);
            if is_end {
                // The last one stays until here.
                put(&matroska::before_frame(time, picture.rgb.len()))?;
                put(&picture.rgb)?;
                return Ok((time, kept));
            }
        }
    }
}
