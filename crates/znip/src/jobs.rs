//! The steps from a command to a card. Only one capture is under way at a time.

use crate::capture::{Capture, Pixels, Progress};
use crate::daemon::{App, Output, Task};
use crate::log::log;
use crate::recording::Order;
use crate::select_view::{Choice, Place, SelectView};
use crate::socket::Client;
use crate::store;
use crate::wayland::{Monitor, Wayland};
use crate::work;
use calloop::timer::{TimeoutAction, Timer};
use jiff::ZonedDateTime;
use smithay_client_toolkit::output::OutputInfo;
use smithay_client_toolkit::shell::wlr_layer::LayerSurface;
use std::time::Duration;
use znip_core::cards::{self, Action};
use znip_core::geometry::{Rect, Size};
use znip_core::message::{self, Done, Failure, Target};
use znip_core::picture::Picture;
use znip_core::selection;
use znip_core::waiting::Waiting;
use znip_core::windows::{Placed, Window};

/// How long a step may take. A monitor that sleeps never delivers a frame.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long a region waits for another monitor once it has one. One that sleeps sends
/// nothing, and what is on the others gets older meanwhile.
const OTHERS: Duration = Duration::from_millis(300);
/// How long a selection waits for the windows, as the screen is only frozen after that.
const WINDOWS: Duration = Duration::from_millis(300);
const TOO_LONG: &str = "the capture takes too long. Is the monitor on?";
/// How many captures may wait for the one under way.
const MAX_WAITING: usize = 5;
/// How many pictures may be compressed at once, as they need a lot of memory: 22 MB for a
/// monitor of 5120×1440, and more for a larger one.
const MAX_WRITING: usize = 3;

/// The capture under way.
pub struct Job {
    client: Client,
    /// What to do once it waits.
    wanted: Vec<Action>,
    about: Waiting,
    /// The windows that can be clicked on the frozen monitors, if any can.
    windows: Option<Vec<Placed>>,
    /// What is selected becomes a recording.
    is_video: bool,
    /// Without asking for more.
    is_direct: bool,
    /// A new one for every step, so that nothing late counts for the next.
    id: u64,
    step: Step,
}

/// The first step of a capture.
enum Begin {
    Ask(Question),
    Capture(Box<Monitor>),
    Freeze,
}

/// What only the window manager knows.
enum Question {
    /// The one with the focus.
    Window,
    /// The one with the focus.
    Monitor,
    /// All that are on screen.
    Windows,
}

enum Step {
    /// A worker asks the window manager.
    Asking,
    Capturing {
        capture: Capture,
        /// Or a window, which has no cards in it.
        is_monitor: bool,
    },
    /// Every monitor, before the user selects a part of one.
    Freezing(Vec<Freeze>),
    /// The user may take as long as they like.
    Selecting(SelectView),
    /// A worker reads the pixels.
    Reading,
}

/// A monitor that is being captured to select a part of it.
struct Freeze {
    monitor: Monitor,
    /// Until it is done or has failed.
    capture: Option<Capture>,
    pixels: Option<Pixels>,
}

const SELECTING: &str = "something is being selected already";

/// A picture, and what its card shows of it.
pub struct Shot {
    pub picture: Picture,
    pub thumbnail: Picture,
}

impl App {
    /// Whether the cards would be in the picture that is being captured.
    pub fn hides_cards(&self) -> bool {
        let step = self.job.as_ref().map(|job| &job.step);
        matches!(
            step,
            Some(
                Step::Capturing {
                    is_monitor: true,
                    ..
                } | Step::Freezing(_)
                    | Step::Selecting(_)
            )
        )
    }

    /// Takes a capture that a command asks for.
    pub fn enqueue(&mut self, client: Client, capture: message::Capture) {
        let is_video = matches!(capture.target, Target::Record { .. });
        if self.select_view().is_some() {
            client.fail(SELECTING);
        } else if is_video && self.recording.is_some() {
            if self.is_choosing() {
                self.start_recording();
            } else {
                self.stop_recording();
            }
            client.reply(Ok(Done::default()));
        } else if is_video && self.will_record() {
            // Such as from a hotkey that was hit twice. There can only be one.
            client.fail(SELECTING);
        } else if self.is_choosing() {
            // The bar would be in the picture, or above what is to be selected.
            client.fail("a recording is about to start");
        } else if self.waiting.len() >= MAX_WAITING {
            client.fail("too many captures are waiting");
        } else {
            self.waiting.push_back((client, capture));
            self.next();
        }
    }

    /// Whether a recording is about to be selected.
    fn will_record(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.is_video)
            || (self.waiting.iter())
                .any(|(_, capture)| matches!(capture.target, Target::Record { .. }))
    }

    /// Starts captures until one is under way or none are left. With too many pictures
    /// still to write, the end of the next one calls this again.
    pub fn next(&mut self) {
        if self.job.is_none() {
            self.stop_limit();
        }
        while self.job.is_none()
            && self.writing() < MAX_WRITING
            && let Some((client, capture)) = self.waiting.pop_front()
        {
            if let Err((client, failure)) = self.start(client, &capture) {
                client.reply(Err(failure));
            }
        }
    }

    fn start(
        &mut self,
        client: Client,
        capture: &message::Capture,
    ) -> Result<(), (Client, Failure)> {
        match store::read_config() {
            Ok(config) => self.configure(config),
            Err(error) => return Err((client, Failure::Config(error))),
        }
        let begin = self.how_to_begin(&capture.target).and_then(|begin| {
            if matches!(capture.target, Target::Record { .. }) {
                self.check_recordings()?;
            } else {
                self.folder.check_room()?;
            }
            Ok(begin)
        });
        let begin = match begin {
            Ok(begin) => begin,
            Err(error) => return Err((client, Failure::Failed(error))),
        };
        let mut wanted = Vec::new();
        if capture.copy || self.config.after_capture.copy {
            wanted.push(Action::Copy);
        }
        if capture.save || self.config.after_capture.save {
            wanted.push(Action::Save);
        }
        let is_video = matches!(capture.target, Target::Record { .. });
        let has_windows = is_video || capture.target == Target::Select;
        let is_region = has_windows || capture.target == Target::Region;
        self.job = Some(Job {
            client,
            wanted,
            about: Waiting {
                subject: if is_region { "region" } else { "screen" }.into(),
                taken: String::new(),
                output: String::new(),
                video: None,
            },
            windows: has_windows.then(Vec::new),
            is_video,
            is_direct: capture.target == (Target::Record { now: true }),
            id: 0,
            step: Step::Asking,
        });
        match begin {
            Begin::Ask(question) => self.ask(question),
            Begin::Capture(monitor) => self.capture_output(&monitor),
            Begin::Freeze => self.freeze(),
        }
        Ok(())
    }

    /// The window manager is only asked for what Wayland does not tell.
    fn how_to_begin(&self, target: &Target) -> Result<Begin, String> {
        let mut outputs = self.wayland.outputs();
        let mut next = || outputs.next().ok_or("there is no monitor");
        Ok(match target {
            Target::Window => Begin::Ask(Question::Window),
            Target::Pick => Begin::Ask(Question::Windows),
            Target::Select | Target::Record { .. } => {
                next()?;
                Begin::Ask(Question::Windows)
            }
            Target::Region => {
                next()?;
                Begin::Freeze
            }
            Target::Screen { output: Some(name) } => {
                let named = outputs.find(|(_, info)| info.name.as_ref() == Some(name));
                let named = named.ok_or("there is no monitor with that name")?;
                Begin::Capture(Box::new(named))
            }
            Target::Screen { output: None } => {
                let first = next()?;
                if next().is_ok() {
                    Begin::Ask(Question::Monitor)
                } else {
                    Begin::Capture(Box::new(first))
                }
            }
        })
    }

    /// Lets a worker ask the window manager.
    fn ask(&mut self, question: Question) {
        let id = self.enter(Step::Asking);
        if self.job.as_ref().is_some_and(|job| job.windows.is_some()) {
            self.limit_to(WINDOWS);
        }
        let desktop = self.desktop.clone();
        let is_alone = self.wayland.outputs().count() < 2;
        work::start(&self.workers, id, move || match question {
            Question::Window => {
                // The monitor is only for the card.
                let monitor = (!is_alone).then(|| desktop.focused_monitor().ok());
                Output::Window(desktop.focused_window(), monitor.flatten())
            }
            Question::Monitor => Output::Monitor(desktop.focused_monitor()),
            Question::Windows => Output::Windows(desktop.windows()),
        });
    }

    /// Goes on with a step, and ends the capture if it takes too long. Returns the
    /// number of the step.
    fn enter(&mut self, step: Step) -> u64 {
        let id = self.new_id();
        if let Some(job) = &mut self.job {
            job.id = id;
            job.step = step;
        }
        // Before the compositor hears about the capture.
        self.refresh();
        self.stop_limit();
        if self.select_view().is_some() {
            // The user may take as long as they like, but only while somebody waits for it.
            // Otherwise nothing but a key would end what covers the whole screen.
            let handle = self.handle();
            let client = self.job.as_ref().map(|job| &job.client);
            self.limit = client.and_then(|client| {
                client.when_gone(handle, |app| {
                    // This one ends by itself.
                    app.limit = None;
                    app.choose(Choice::Cancel);
                })
            });
        } else {
            self.limit_to(PATIENCE);
        }
        id
    }

    /// Gives the step that is under way this much time from now.
    fn limit_to(&mut self, patience: Duration) {
        self.stop_limit();
        let Some(id) = self.job.as_ref().map(|job| job.id) else {
            return;
        };
        let timer = Timer::from_duration(patience);
        let token = self.handle().insert_source(timer, move |_, (), app| {
            // This one ends by itself.
            app.limit = None;
            match &app.job {
                Some(job) if job.id == id => match job.step {
                    Step::Asking if job.windows.is_some() => {
                        log("no windows to click: zbspwm takes too long to answer");
                        app.let_select();
                    }
                    Step::Asking => app.fail("zbspwm takes too long to answer"),
                    Step::Capturing { .. } => app.fail(TOO_LONG),
                    // Another monitor may be there to select from.
                    Step::Freezing(_) => app.select(TOO_LONG),
                    Step::Selecting(_) => {}
                    Step::Reading => app.fail("reading the picture takes too long"),
                },
                _ => {}
            }
            TimeoutAction::Drop
        });
        match token {
            Ok(token) => self.limit = Some(token),
            Err(error) => log(&format!("cannot limit the time for a capture: {error}")),
        }
    }

    fn stop_limit(&mut self) {
        if let Some(limit) = self.limit.take() {
            self.handle().remove(limit);
        }
    }

    /// Ends the capture under way, from whichever step.
    fn fail(&mut self, error: &str) {
        self.stop(Failure::Failed(error.into()));
    }

    fn stop(&mut self, failure: Failure) {
        if let Some(job) = self.job.take() {
            job.client.reply(Err(failure));
        }
        self.next();
    }

    /// Answers every command that waits for a capture.
    pub fn end_jobs(&mut self) {
        let waiting = self.waiting.drain(..).map(|(client, _)| client);
        for client in waiting.chain(self.job.take().map(|job| job.client)) {
            client.fail("the background process ended");
        }
    }

    /// Goes on with what a worker found out for a step.
    pub fn on_step(&mut self, id: u64, result: Option<Output>) {
        if self.job.as_ref().is_none_or(|job| job.id != id) {
            return;
        }
        if let Some(job) = &mut self.job
            && let (Step::Asking, Some(windows)) = (&job.step, &mut job.windows)
        {
            // Without them it is still good for dragging.
            match result {
                Some(Output::Windows(Ok(placed))) => *windows = placed,
                Some(Output::Windows(Err(error))) => log(&format!("no windows to click: {error}")),
                _ => log("a worker crashed"),
            }
            return self.let_select();
        }
        let result = match result {
            Some(Output::Window(window, monitor)) => {
                let monitor = monitor.and_then(|place| self.output_at(place));
                let monitor = monitor.or_else(|| self.wayland.outputs().next());
                let info = monitor.map(|(_, info)| info);
                window.and_then(|window| self.capture_window(window, info))
            }
            Some(Output::Windows(windows)) => windows.and_then(|windows| {
                let view = SelectView::windows(&self.wayland, windows)?;
                self.enter(Step::Selecting(view));
                Ok(())
            }),
            Some(Output::Monitor(place)) => place.and_then(|place| {
                let output = self.output_at(place);
                let output = output.ok_or("the compositor does not know the focused monitor")?;
                self.capture_output(&output);
                Ok(())
            }),
            Some(Output::Read(shot)) => shot.map(|shot| self.show(shot)),
            _ => Err("a worker crashed".into()),
        };
        if let Err(error) = result {
            self.fail(&error);
        }
    }

    fn output_at(&self, place: Rect) -> Option<Monitor> {
        let place = Some((place.x, place.y));
        let mut outputs = self.wayland.outputs();
        outputs.find(|(_, info)| info.logical_position == place)
    }

    fn capture_output(&mut self, output: &Monitor) {
        self.show_on(&output.1);
        let capture = Capture::of_output(&self.wayland, &output.0);
        self.enter(Step::Capturing {
            capture,
            is_monitor: true,
        });
    }

    fn capture_window(
        &mut self,
        window: Window,
        monitor: Option<OutputInfo>,
    ) -> Result<(), String> {
        let found = self.wayland.window(&window.identifier);
        let found = found.ok_or("the compositor does not know that window")?;
        let capture = Capture::of_window(&self.wayland, found)?;
        if let Some(info) = monitor {
            self.show_on(&info);
        }
        if let Some(job) = &mut self.job {
            job.about.subject = window.app_id;
        }
        self.enter(Step::Capturing {
            capture,
            is_monitor: false,
        });
        Ok(())
    }

    /// Sets the monitor for the card.
    fn show_on(&mut self, info: &OutputInfo) {
        if let Some(job) = &mut self.job {
            job.about.output = info.name.clone().unwrap_or_default();
        }
    }

    /// Passes an event on to the capture that it is for.
    pub fn on_capture(
        &mut self,
        is_it: impl Fn(&Capture) -> bool,
        event: impl FnOnce(&Wayland, &mut Capture) -> Progress,
    ) {
        if self.is_recorded_by(&is_it) {
            return self.on_recording(event);
        }
        match self.job.as_mut().map(|job| &mut job.step) {
            Some(Step::Capturing { capture, .. }) if is_it(capture) => {
                match event(&self.wayland, capture) {
                    Progress::Waiting => {}
                    Progress::Failed(error) => self.fail(&error),
                    Progress::Done(pixels) => self.read(pixels, None),
                }
            }
            Some(Step::Freezing(monitors)) => {
                let mut captures = monitors.iter_mut();
                let Some((capture, pixels)) = captures.find_map(|monitor| {
                    let capture = &mut monitor.capture;
                    let is_it = capture.as_ref().is_some_and(&is_it);
                    is_it.then_some((capture, &mut monitor.pixels))
                }) else {
                    return;
                };
                let Some(progress) = capture.as_mut().map(|c| event(&self.wayland, c)) else {
                    return;
                };
                let mut error = String::new();
                match progress {
                    Progress::Waiting => return,
                    Progress::Failed(message) => error = message,
                    Progress::Done(done) => *pixels = Some(done),
                }
                *capture = None;
                if monitors.iter().all(|monitor| monitor.capture.is_none()) {
                    self.select(&error);
                } else if monitors.iter().any(|monitor| monitor.pixels.is_some()) {
                    self.limit_to(OTHERS);
                }
            }
            _ => {}
        }
    }

    /// The windows are known, or nobody knows them.
    fn let_select(&mut self) {
        let Some(job) = &mut self.job else {
            return;
        };
        if !job.is_video {
            return self.freeze();
        }
        let windows = job.windows.take().unwrap_or_default();
        match SelectView::live(&self.wayland, windows) {
            Ok(view) => drop(self.enter(Step::Selecting(view))),
            Err(error) => self.fail(&error),
        }
    }

    /// Captures every monitor, before anything is shown on them.
    fn freeze(&mut self) {
        let monitors = self.wayland.outputs().map(|monitor| Freeze {
            capture: Some(Capture::of_output(&self.wayland, &monitor.0)),
            pixels: None,
            monitor,
        });
        let monitors: Vec<_> = monitors.collect();
        // The last one can go while the window manager is asked.
        if monitors.is_empty() {
            return self.fail("there is no monitor");
        }
        self.enter(Step::Freezing(monitors));
    }

    /// Lets the user select on the monitors that could be captured. `error` is why there
    /// are none, if so.
    fn select(&mut self, error: &str) {
        let Some(Job {
            step: Step::Freezing(monitors),
            windows,
            ..
        }) = &mut self.job
        else {
            return;
        };
        let frozen: Vec<_> = std::mem::take(monitors)
            .into_iter()
            .filter_map(|freeze| Some((freeze.monitor, freeze.pixels?)))
            .collect();
        let windows = windows.take();
        if frozen.is_empty() {
            return self.fail(error);
        }
        match SelectView::frozen(&self.wayland, frozen, windows) {
            Ok(view) => drop(self.enter(Step::Selecting(view))),
            Err(error) => self.fail(&error),
        }
    }

    pub fn select_view(&mut self) -> Option<&mut SelectView> {
        match &mut self.job.as_mut()?.step {
            Step::Selecting(view) => Some(view),
            _ => None,
        }
    }

    /// The seat has a new keyboard, or its first.
    pub fn on_keyboard(&mut self) {
        if let Some(Job {
            step: Step::Selecting(view),
            ..
        }) = &mut self.job
        {
            view.listen(&self.wayland);
        }
    }

    /// Returns whether the surface is for selecting.
    pub fn on_select_configured(&mut self, layer: &LayerSurface, size: Size) -> bool {
        let view = self.select_view();
        view.is_some_and(|view| view.configured(layer, size))
    }

    pub fn on_select_closed(&mut self, layer: &LayerSurface) {
        let view = self.select_view();
        if view.is_some_and(|view| !view.closed(layer)) {
            self.fail("the monitor is gone");
        }
    }

    /// Ends the selection.
    pub fn choose(&mut self, choice: Choice) {
        if self.select_view().is_none() {
            return;
        }
        match choice {
            Choice::Cancel => self.stop(Failure::Cancelled),
            Choice::Region(place, None) => self.record_place(place),
            Choice::Window(window, place) if self.job.as_ref().is_some_and(|job| job.is_video) => {
                if let Some(job) = &mut self.job {
                    job.about.subject = window.app_id;
                }
                self.record_place(place);
            }
            Choice::Region(place, Some(pixels)) => {
                self.show_on(&place.info);
                self.read(pixels, Some((place.part, place.surface)));
            }
            Choice::Window(window, Place { info, .. }) => {
                if let Err(error) = self.capture_window(window, Some(*info)) {
                    self.fail(&error);
                }
            }
        }
    }

    /// The user has selected what to record.
    fn record_place(&mut self, place: Place) {
        self.show_on(&place.info);
        // Also takes the selection off the screen, before the first frame.
        let Some(job) = self.job.take() else {
            return;
        };
        let about = job.about;
        let order = Order {
            client: job.client,
            wanted: job.wanted,
            about,
            is_alone: false,
        };
        self.prepare_recording(order, place);
        if job.is_direct {
            self.start_directly();
        }
        self.next();
    }

    /// Lets a worker make a picture, or one of a part that was selected on a surface of
    /// that size.
    fn read(&mut self, pixels: Pixels, part: Option<(Rect, Size)>) {
        let id = self.enter(Step::Reading);
        let Some(job) = &mut self.job else {
            return;
        };
        job.about.taken = ZonedDateTime::now().to_string();
        let scale = self.wayland.largest_scale();
        work::start(&self.workers, id, move || {
            Output::Read(pixels.read().and_then(|mut picture| {
                if let Some((part, surface)) = part {
                    picture = picture.crop(selection::to_pixels(part, surface, picture.size));
                }
                if picture.rgb.is_empty() {
                    return Err("there is nothing in the picture".into());
                }
                Ok(Shot {
                    thumbnail: picture.shrink(cards::thumbnail(picture.size, scale)),
                    picture,
                })
            }))
        });
    }

    /// Shows the card, which owns the rest: a worker writes the picture, and the command
    /// is answered after that.
    fn show(&mut self, shot: Shot) {
        let Some(job) = self.job.take() else {
            return;
        };
        let card = self.new_id();
        let Shot { picture, thumbnail } = shot;
        let output = job.about.output.clone();
        self.cards.add(card, picture.size, output, job.wanted);
        self.clients.insert(card, job.client);
        self.pictures.insert(card, thumbnail);
        self.about.insert(card, job.about.clone());
        let folder = self.folder.clone();
        self.begin(Task::Write(card), move || {
            Output::Written(folder.write(card, &picture, &job.about))
        });
        self.next();
    }
}
