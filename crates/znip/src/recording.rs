//! Recording a part of a monitor, from the frames of the compositor to a card.
//!
//! The compositor only sends a frame when something has changed. A worker writes each of them
//! to `ffmpeg` with its time. If that cannot keep up, there is no memory left for new frames,
//! and so the video has fewer of them, but each at the right time.

use crate::camera::{self, Camera, Device};
use crate::capture::{Capture, Pixels, Progress};
use crate::daemon::{App, Output, Task};
use crate::log::log;
use crate::programs::{self, Helper};
use crate::record_view::RecordView;
use crate::select_view::Place;
use crate::socket::Client;
use crate::sound::{self, Clock};
use crate::store;
use crate::work::Finished;
use calloop::RegistrationToken;
use calloop::timer::{TimeoutAction, Timer};
use jiff::ZonedDateTime;
use smithay_client_toolkit::seat::pointer::PointerEvent;
use smithay_client_toolkit::shell::wlr_layer::LayerSurface;
use std::io::Write;
use std::process::ChildStdin;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use wayland_client::Proxy;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_surface::WlSurface;
use znip_core::cards::{self, Action, CardId};
use znip_core::geometry::{Rect, Size};
use znip_core::matroska::{self, Track};
use znip_core::message::Failure;
use znip_core::picture::Picture;
use znip_core::recording::{self, Button, Choices};
use znip_core::selection;
use znip_core::sound::Mixer;
use znip_core::waiting::{Video, Waiting};

/// How long the first frame may take. A monitor that sleeps never delivers one.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long a recording that starts at once waits for the camera.
const CAMERA: Duration = Duration::from_secs(3);
/// How many frames may be with the worker, each as large as the monitor.
const MAX_HELD: usize = 3;
/// How long a sound may be on its way. What comes later than that is left out.
const DELAY: Duration = Duration::from_millis(200);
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
    camera: Option<Camera>,
    view: RecordView,
    /// Where the user has moved the area, until that can be shown.
    wanted: Option<Rect>,
    /// When the user has started it.
    started: Option<Instant>,
    /// For the camera, before the first frame.
    is_waiting: bool,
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
    /// After a pause it goes on with the first frame.
    clock: Clock,
    /// When the user last went on after a pause.
    went_on: Instant,
    /// What is heard.
    _listeners: Vec<Helper>,
    /// Of the whole monitor, in its own pixels.
    size: Size,
    /// What of that is in the video.
    part: Rect,
    worker: Sender<News>,
    /// How many frames the worker has.
    held: usize,
    spare: Vec<Pixels>,
    /// The next frame waits for the worker to give one back.
    is_late: bool,
}

/// What the worker hears about, with the time in the video.
enum News {
    /// Of the monitor, and the part of it that belongs into the video.
    Frame(Pixels, Rect, Duration),
    /// What one of the sources has sent until that time.
    Sound(usize, Duration, Vec<[i16; 2]>),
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
    /// Shows what will be recorded of a monitor, and lets the user choose the rest.
    pub fn prepare_recording(&mut self, order: Order, place: Place) {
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
            capture: None,
            camera: None,
            output,
            view,
            wanted: None,
            started: None,
            is_waiting: false,
            running: None,
            alarm: None,
            clock: clock.ok(),
            watch,
        });
        self.show_camera(camera::devices());
    }

    /// Whether the user can still choose what to record.
    pub fn is_choosing(&self) -> bool {
        let recording = self.recording.as_ref();
        recording.is_some_and(|recording| recording.started.is_none())
    }

    /// Starts without letting the user choose, once the camera has a picture.
    pub fn start_directly(&mut self) {
        if let Some(recording) = &mut self.recording {
            if recording.camera.is_none() {
                if let Some(name) = &self.choices.camera
                    && recording.view.has_room()
                {
                    programs::notify(&format!("the recording has no camera: {name} is not there"));
                }
                return self.start_recording();
            }
            // Or the first frames would have a dark box in its place.
            recording.started = Some(Instant::now());
            recording.is_waiting = true;
            recording.view.start(&self.wayland);
        }
    }

    /// The camera has a picture, or will never have one.
    fn stop_waiting(&mut self) {
        let recording = self.recording.as_mut();
        if let Some(recording) = recording.filter(|recording| recording.is_waiting) {
            recording.is_waiting = false;
            recording.started = None;
            self.start_recording();
        }
    }

    /// Ends the choosing.
    pub fn start_recording(&mut self) {
        let recording = self.recording.as_mut();
        let Some(recording) = recording.filter(|recording| recording.started.is_none()) else {
            return;
        };
        recording.started = Some(Instant::now());
        recording.order.about.taken = ZonedDateTime::now().to_string();
        // Takes the bar off the screen, before the first frame.
        recording.view.start(&self.wayland);
        let capture = Capture::to_record(&self.wayland, &recording.output, None);
        recording.capture = Some(capture);
    }

    fn change(&mut self, change: impl FnOnce(&mut Choices)) {
        change(&mut self.choices);
        self.show_choices();
        store::write_choices(self.choices_file.as_deref(), &self.choices);
    }

    /// Shows on the bar what will really be recorded. A camera can fail.
    fn show_choices(&mut self) {
        if let Some(recording) = &mut self.recording {
            let camera = self.choices.camera.clone();
            let choices = Choices {
                camera: camera.filter(|_| recording.camera.is_some()),
                ..self.choices.clone()
            };
            recording.view.choose(choices);
        }
    }

    /// Goes on to the next camera, or to none after the last.
    fn change_camera(&mut self) {
        let devices = camera::devices();
        if devices.is_empty() {
            programs::notify("there is no camera");
        }
        let chosen = self.choices.camera.as_ref();
        let chosen = devices.iter().position(|d| Some(&d.name) == chosen);
        let next = devices.get(chosen.map_or(0, |chosen| chosen + 1));
        // After one that has failed it is off already.
        let is_on = self.recording.as_ref().is_some_and(|r| r.camera.is_some());
        let next = next.or(devices.first().filter(|_| !is_on));
        self.choices.camera = next.map(|device| device.name.clone());
        self.show_camera(devices);
        self.change(|_| {});
        let recording = self.recording.as_ref();
        if self.choices.camera.is_some() && recording.is_some_and(|r| !r.view.has_room()) {
            programs::notify("the area is too small for the camera");
        }
    }

    /// Turns the chosen camera on, and all others off.
    fn show_camera(&mut self, devices: Vec<Device>) {
        let id = self.new_id();
        let Some(recording) = &mut self.recording else {
            return;
        };
        recording.camera = None;
        recording.view.hide_camera();
        let mut devices = devices.into_iter();
        let device = devices.find(|device| self.choices.camera.as_ref() == Some(&device.name));
        // Nothing if the area is too small for one.
        if let Some(device) = device
            && let Some(size) = recording.view.show_camera(&self.wayland, &self.choices)
        {
            match Camera::start(id, &device, size, &self.workers) {
                Ok(camera) => recording.camera = Some(camera),
                Err(error) => {
                    recording.view.hide_camera();
                    programs::notify(&format!("cannot show the camera: {error}"));
                }
            }
        }
        self.show_choices();
    }

    /// The camera has a new picture.
    pub fn on_look(&mut self, id: u64) {
        if let Some(recording) = &mut self.recording
            && let Some(camera) = recording.camera.as_ref().filter(|camera| camera.id == id)
            && let Some(picture) = camera.picture()
        {
            recording.view.draw_camera(&picture);
            self.stop_waiting();
        }
    }

    /// The camera has ended by itself. The user knows why already.
    pub fn on_dark(&mut self, id: u64) {
        let recording = self.recording.as_mut();
        let is_it = |camera: &Camera| camera.id == id;
        if recording.is_some_and(|r| r.camera.as_ref().is_some_and(is_it)) {
            self.show_camera(Vec::new());
            self.stop_waiting();
        }
    }

    /// Whether the user can take the picture of the camera there.
    pub fn is_camera(&self, surface: &WlSurface) -> bool {
        let recording = self.recording.as_ref();
        recording.is_some_and(|recording| recording.view.is_camera(surface))
    }

    /// Whether the user can take the frame there, to move the area.
    pub fn is_frame(&self, surface: &WlSurface) -> bool {
        let recording = self.recording.as_ref();
        recording.is_some_and(|recording| recording.view.is_frame(surface))
    }

    fn begin_recording(&mut self, place: &Place) -> Result<(CardId, WlOutput, RecordView), String> {
        self.check_recordings()?;
        let mut outputs = self.wayland.outputs();
        let output = outputs.find(|(_, info)| info.id == place.info.id);
        let (output, _) = output.ok_or("the monitor is gone")?;
        drop(outputs);
        let config = &self.config.recording;
        let view = RecordView::new(&self.wayland, &output, place, self.choices.clone(), config)?;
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
                self.move_area();
            }
            // What there is until now is worth keeping.
            Progress::Failed(error) if recording.running.is_some() => {
                self.stop_recording();
                programs::notify(&format!("the recording ended: {error}"));
            }
            Progress::Failed(error) => self.fail_recording(&error),
        }
    }

    /// Moves the area to where the user wants it. Not while a frame is under way, as nobody
    /// could tell whether it shows the screen before or after that, and so which part of it
    /// is the area. What is around the area would then be in the video.
    fn move_area(&mut self) {
        let Some(recording) = &mut self.recording else {
            return;
        };
        let Some(area) = recording.wanted else {
            return;
        };
        if recording.capture.as_ref().is_some_and(Capture::is_busy) {
            return recording.view.nudge();
        }
        recording.wanted = None;
        if area == recording.place.part {
            return;
        }
        recording.view.move_to(&self.wayland, area);
        recording.place.part = area;
        if let Some(running) = &mut recording.running {
            let surface = recording.place.surface;
            running.part = recording::follow(running.part, area, surface, running.size);
        }
        // Hides cards that would be in it, before the next frame.
        self.refresh();
    }

    fn on_frame(&mut self, pixels: Pixels) -> Result<(), String> {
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
            running.clock.go_on();
            running.held += 1;
            // Fails only if the worker is about to say why it has ended.
            let _ = running
                .worker
                .send(News::Frame(pixels, running.part, running.clock.length()));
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
        // Each time the user goes on after a pause there may be one more.
        if running.held + running.spare.len() < MAX_HELD {
            running.spare.push(pixels);
        }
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
            if !running.clock.is_paused() {
                running.clock.pause();
                let _ = running.worker.send(News::Pause(running.clock.length()));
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
            running.went_on = Instant::now();
        }
        self.move_area();
        self.tell_recording();
        Ok(())
    }

    /// Shows how long it is, and whether it is paused.
    fn tell_recording(&mut self) {
        if let Some(recording) = &mut self.recording
            && let Some(running) = &recording.running
        {
            let seconds = u32::try_from(running.clock.length().as_secs()).unwrap_or(u32::MAX);
            let is_paused = recording.capture.is_none();
            recording.view.tell(seconds, is_paused);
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
        let clock = Clock::start();
        let sources = sound::sources(&self.choices);
        let sounds = sources.len();
        let listeners = sources.into_iter().enumerate();
        let listeners = listeners.filter_map(|(number, source)| {
            let worker = worker.clone();
            let tell = move |time, samples| worker.send(News::Sound(number, time, samples)).is_ok();
            sound::listen(source, clock.clone(), tell)
        });
        let listeners: Vec<_> = listeners.collect();
        let scale = self.wayland.largest_scale();
        let workers = self.workers.clone();
        self.begin_as(id, Task::Record(id), move || {
            let writer = Writer {
                news,
                to,
                rate,
                sounds,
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
            clock,
            went_on: Instant::now(),
            _listeners: listeners,
            size,
            part,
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
        let Some(started) = recording.started else {
            return;
        };
        if recording.is_waiting && started.elapsed() > CAMERA {
            return self.stop_waiting();
        }
        if recording.running.is_none() {
            if started.elapsed() > PATIENCE {
                self.fail_recording("nothing comes from the monitor. Is it on?");
            }
            return;
        }
        // It goes on with a frame, and a monitor that sleeps never sends one.
        let is_stuck = self.recording.as_ref().is_some_and(|recording| {
            let running = recording.running.as_ref();
            recording.capture.is_some()
                && running.is_some_and(|r| r.clock.is_paused() && r.went_on.elapsed() > PATIENCE)
        });
        if is_stuck && self.pause_recording().is_ok() {
            programs::notify("the recording is still paused: nothing comes from the monitor");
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
        let _ = running.worker.send(News::End(running.clock.length()));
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
            self.stop_changed();
        }
        true
    }

    /// The monitor of the recording is gone, which a capture would also say, if there is one.
    pub fn on_record_closed(&mut self, layer: &LayerSurface) {
        if self.recording.as_ref().is_some_and(|r| r.view.is_on(layer)) {
            self.stop_changed();
        }
    }

    fn stop_changed(&mut self) {
        let is_choosing = self.is_choosing();
        self.stop_recording();
        if !is_choosing {
            programs::notify(CHANGED);
        }
    }

    /// Follows the pointer on the bar, the control, the frame and the camera.
    pub fn on_record_pointer(&mut self, event: &PointerEvent) {
        if !event.surface.is_alive() {
            return;
        }
        let Some(recording) = &mut self.recording else {
            return;
        };
        if recording.view.is_camera(&event.surface) {
            if let Some(place) = recording.view.on_camera_pointer(&self.wayland, event) {
                self.change(|choices| choices.place = Some(place));
            }
            return;
        }
        if recording.view.is_frame(&event.surface) {
            let area = recording.wanted.unwrap_or(recording.place.part);
            let moved = recording.view.on_frame_pointer(&self.wayland, event, area);
            if moved.is_some() {
                recording.wanted = moved;
                self.move_area();
            }
            return;
        }
        match recording.view.on_pointer(event) {
            Some(Button::Stop) => self.stop_recording(),
            // Fails before the first frame, when there is nothing to pause.
            Some(Button::Pause) => drop(self.pause_recording()),
            Some(Button::System) => self.change(|choices| choices.system ^= true),
            Some(Button::Microphone) => self.change(|choices| choices.microphone ^= true),
            Some(Button::Camera) => self.change_camera(),
            Some(Button::Start) => self.start_recording(),
            Some(Button::Cancel) => self.stop_recording(),
            None => {}
        }
    }

    /// There is no pointer any more, so nothing can be under it.
    pub fn on_pointer_gone(&mut self) {
        let recording = self.recording.as_mut();
        let place = recording.and_then(|r| r.view.let_go(&self.wayland));
        if let Some(place) = place {
            self.change(|choices| choices.place = Some(place));
        }
    }
}

/// Writes the frames of a recording to `ffmpeg`.
struct Writer {
    news: Receiver<News>,
    to: ChildStdin,
    rate: u32,
    /// How many sources send what they hear.
    sounds: usize,
}

impl Writer {
    /// Returns how many milliseconds there are, and what `keep` has made of the first frame.
    fn write<T>(
        mut self,
        keep: impl FnOnce(&Picture) -> Result<T, String>,
        give_back: impl Fn(Pixels),
    ) -> Result<(u64, T), String> {
        let first = loop {
            match self.news.recv() {
                Ok(News::Frame(pixels, part, _)) => break (pixels, part),
                // It is on its way from the event loop.
                Ok(News::Sound(..)) => {}
                _ => return Err("nothing was recorded".into()),
            }
        };
        let read = |(mut pixels, part): (Pixels, Rect)| {
            let picture = pixels.read_part(part);
            give_back(pixels);
            picture
        };
        let mut picture = read(first)?;
        let kept = keep(&picture)?;
        let mut put = |bytes: &[u8]| {
            let done = self.to.write_all(bytes);
            done.map_err(|error| format!("cannot write to ffmpeg: {error}"))
        };
        let has_sound = self.sounds > 0;
        put(&matroska::start(picture.size, self.rate, has_sound))?;
        let mut mixer = Mixer::new(self.sounds);
        // Writes all that was heard until then.
        let put_sound = |mixer: &mut Mixer, put: &mut dyn FnMut(&[u8]) -> _, until| {
            let Some((start, samples)) = mixer.take(until).filter(|_| has_sound) else {
                return Ok(());
            };
            put(&matroska::before(Track::Sound, start, samples.len()))?;
            put(&samples)
        };
        let delay = milliseconds(DELAY);
        let mut time = 0;
        let mut is_paused = false;
        loop {
            put(&matroska::before(Track::Video, time, picture.rgb.len()))?;
            put(&picture.rgb)?;
            let written = Instant::now();
            let news = loop {
                let news = if is_paused {
                    self.news.recv().map_err(RecvTimeoutError::from)
                } else {
                    let left = REPEAT.saturating_sub(written.elapsed());
                    self.news.recv_timeout(left)
                };
                let Ok(News::Sound(source, at, samples)) = news else {
                    break news;
                };
                mixer.add(source, milliseconds(at), &samples);
                put_sound(&mut mixer, &mut put, milliseconds(at).saturating_sub(delay))?;
            };
            let is_end = matches!(news, Ok(News::End(_)) | Err(RecvTimeoutError::Disconnected));
            is_paused = matches!(news, Ok(News::Pause(_)));
            let at = match news {
                Ok(News::Frame(pixels, part, at)) => {
                    picture = read((pixels, part))?;
                    at
                }
                Ok(News::Pause(at) | News::End(at)) => at,
                _ => Duration::from_millis(time) + REPEAT,
            };
            // Each has to be later than the one before.
            time = milliseconds(at).max(time + 1);
            let is_whole = is_end || is_paused;
            let heard = time.saturating_sub(if is_whole { 0 } else { delay });
            put_sound(&mut mixer, &mut put, heard)?;
            if is_paused {
                mixer.pause();
            }
            if is_end {
                // The last one stays until here.
                put(&matroska::before(Track::Video, time, picture.rgb.len()))?;
                put(&picture.rgb)?;
                return Ok((time, kept));
            }
        }
    }
}

fn milliseconds(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}
