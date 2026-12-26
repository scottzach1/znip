//! The steps from a command to a card. Only one capture is under way at a time.

use crate::capture::{Capture, Pixels, Progress};
use crate::daemon::{App, Output, Task};
use crate::socket::Client;
use crate::store;
use crate::wayland::Wayland;
use crate::work;
use calloop::timer::{TimeoutAction, Timer};
use jiff::ZonedDateTime;
use smithay_client_toolkit::output::OutputInfo;
use std::time::Duration;
use wayland_client::protocol::wl_output::WlOutput;
use znip_core::bspwm::Window;
use znip_core::cards::{self, Action};
use znip_core::geometry::Rect;
use znip_core::message::{self, Failure, Target};
use znip_core::picture::Picture;
use znip_core::waiting::Waiting;

/// How long a step may take. A monitor that sleeps never delivers a frame.
const PATIENCE: Duration = Duration::from_secs(5);
/// How many pictures may be compressed at once, as each takes up to 500 MB.
const MAX_WRITING: usize = 3;

/// The capture under way.
pub struct Job {
    client: Client,
    /// What to do once it waits.
    wanted: Vec<Action>,
    about: Waiting,
    /// The scale of the monitor that shows the card.
    scale: u32,
    /// A new one for every step, so that nothing late counts for the next.
    id: u64,
    step: Step,
}

#[expect(clippy::large_enum_variant, reason = "there is only ever one")]
enum Step {
    /// A worker asks the window manager.
    Asking,
    /// `true` for a monitor, which shows the cards too.
    Capturing(Capture, bool),
    /// A worker reads the pixels.
    Reading,
}

/// A monitor, with what is known about it.
type Monitor = (WlOutput, OutputInfo);

/// A picture, and what its card shows of it.
pub struct Read {
    pub picture: Picture,
    pub thumbnail: Picture,
}

impl App {
    /// Whether the cards would be in the picture that is being captured.
    pub fn hides_cards(&self) -> bool {
        let step = self.job.as_ref().map(|job| &job.step);
        matches!(step, Some(Step::Capturing(_, true)))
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
        let first = self.first(capture).and_then(|first| {
            self.folder.check_room()?;
            Ok(first)
        });
        let output = match first {
            Ok(output) => output,
            Err(error) => return Err((client, Failure::Failed(error))),
        };
        let mut wanted = Vec::new();
        if capture.copy || self.config.after_capture.copy {
            wanted.push(Action::Copy);
        }
        if capture.save || self.config.after_capture.save {
            wanted.push(Action::Save);
        }
        self.job = Some(Job {
            client,
            wanted,
            about: Waiting {
                subject: "screen".into(),
                taken: String::new(),
                output: String::new(),
            },
            scale: 1,
            id: 0,
            step: Step::Asking,
        });
        if let Some(output) = output {
            self.capture_output(&output);
            return Ok(());
        }
        let id = self.enter(Step::Asking);
        let desktop = self.desktop.clone();
        let is_window = capture.target == Target::Window;
        let is_alone = self.wayland.outputs().count() < 2;
        work::start(&self.workers, id, move || {
            if is_window {
                // The monitor is only for the card.
                let monitor = (!is_alone).then(|| desktop.focused_monitor().ok());
                Output::Window(desktop.focused_window(), monitor.flatten())
            } else {
                Output::Monitor(desktop.focused_monitor())
            }
        });
        Ok(())
    }

    /// The monitor to capture, or nothing if the window manager has to be asked.
    fn first(&self, capture: &message::Capture) -> Result<Option<Monitor>, String> {
        let mut outputs = self.wayland.outputs();
        match &capture.target {
            Target::Pick | Target::Region => Err("znip cannot do that yet".into()),
            Target::Window => Ok(None),
            Target::Screen { output: Some(name) } => {
                let named = outputs.find(|(_, info)| info.name.as_ref() == Some(name));
                Ok(Some(named.ok_or("there is no monitor with that name")?))
            }
            Target::Screen { output: None } => {
                let first = outputs.next().ok_or("there is no monitor")?;
                Ok(outputs.next().is_none().then_some(first))
            }
        }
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
        let timer = Timer::from_duration(PATIENCE);
        let token = self.handle().insert_source(timer, move |_, (), app| {
            // This one ends by itself.
            app.limit = None;
            match &app.job {
                Some(job) if job.id == id => app.fail(match job.step {
                    Step::Asking => "zbspwm takes too long to answer",
                    Step::Capturing(..) => "the capture takes too long. Is the monitor on?",
                    Step::Reading => "reading the picture takes too long",
                }),
                _ => {}
            }
            TimeoutAction::Drop
        });
        match token {
            Ok(token) => self.limit = Some(token),
            Err(error) => eprintln!("znip: cannot limit the time for a capture: {error}"),
        }
        id
    }

    fn stop_limit(&mut self) {
        if let Some(limit) = self.limit.take() {
            self.handle().remove(limit);
        }
    }

    /// Ends the capture under way, from whichever step.
    fn fail(&mut self, error: &str) {
        if let Some(job) = self.job.take() {
            job.client.fail(error);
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
        let result = match result {
            Some(Output::Window(window, monitor)) => {
                window.and_then(|window| self.capture_window(window, monitor))
            }
            Some(Output::Monitor(place)) => place.and_then(|place| {
                let output = self.output_at(place);
                let output = output.ok_or("the compositor does not know the focused monitor")?;
                self.capture_output(&output);
                Ok(())
            }),
            Some(Output::Read(read)) => read.map(|read| self.show(read)),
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
        self.enter(Step::Capturing(capture, true));
    }

    fn capture_window(&mut self, window: Window, monitor: Option<Rect>) -> Result<(), String> {
        let found = self.wayland.window(&window.identifier);
        let found = found.ok_or("the compositor does not know the focused window")?;
        let capture = Capture::of_window(&self.wayland, found)?;
        let monitor = monitor.and_then(|place| self.output_at(place));
        let monitor = monitor.or_else(|| self.wayland.outputs().next());
        if let Some((_, info)) = monitor {
            self.show_on(&info);
        }
        if let Some(job) = &mut self.job {
            job.about.subject = window.app_id;
        }
        self.enter(Step::Capturing(capture, false));
        Ok(())
    }

    /// Sets the monitor for the card.
    fn show_on(&mut self, info: &OutputInfo) {
        if let Some(job) = &mut self.job {
            job.about.output = info.name.clone().unwrap_or_default();
            job.scale = info.scale_factor.clamp(1, 4).unsigned_abs();
        }
    }

    /// Passes an event on to the capture that it is for.
    pub fn on_capture(&mut self, event: impl FnOnce(&Wayland, &mut Capture) -> Option<Progress>) {
        let Some(Job {
            step: Step::Capturing(capture, _),
            ..
        }) = &mut self.job
        else {
            return;
        };
        match event(&self.wayland, capture) {
            None | Some(Progress::Waiting) => {}
            Some(Progress::Failed(error)) => self.fail(&error),
            Some(Progress::Done(pixels)) => self.read(pixels),
        }
    }

    fn read(&mut self, pixels: Pixels) {
        let id = self.enter(Step::Reading);
        let Some(job) = &mut self.job else {
            return;
        };
        job.about.taken = ZonedDateTime::now().to_string();
        let scale = job.scale;
        work::start(&self.workers, id, move || {
            Output::Read(pixels.read().map(|picture| Read {
                thumbnail: picture.shrink(cards::thumbnail(picture.size, scale)),
                picture,
            }))
        });
    }

    /// Shows the card, which owns the rest: a worker writes the picture, and the command
    /// is answered after that.
    fn show(&mut self, read: Read) {
        let Some(job) = self.job.take() else {
            return;
        };
        let card = self.new_id();
        let Read { picture, thumbnail } = read;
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
