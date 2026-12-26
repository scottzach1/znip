//! The background process: its event loop, and the steps of a capture.

use crate::capture::{Capture, Pixels, Progress};
use crate::desktop::Desktop;
use crate::socket::{self, Client, Session};
use crate::store;
use crate::wayland::{self, Wayland};
use crate::work::{self, Finished};
use calloop::channel::{self, Channel, Sender};
use calloop::timer::{TimeoutAction, Timer};
use calloop::{EventLoop, LoopHandle, RegistrationToken};
use calloop_wayland_source::WaylandSource;
use jiff::ZonedDateTime;
use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;
use znip_core::bspwm::Window;
use znip_core::config::{self, Config};
use znip_core::geometry::Rect;
use znip_core::message::{self, Done, Failure, Request, Target};
use znip_core::name;

/// How many captures may wait for the one under way.
const MAX_WAITING: usize = 5;
/// How many pictures may be compressed at once, as each takes up to 500 MB.
const MAX_SAVING: usize = 3;
/// How long the window manager or the compositor may take for a step. A monitor that
/// sleeps never delivers a frame.
const PATIENCE: Duration = Duration::from_secs(5);

pub struct App {
    pub wayland: Wayland,
    handle: LoopHandle<'static, App>,
    desktop: Desktop,
    workers: Sender<Finished<Output>>,
    /// The last number given to a step or a worker.
    last_id: u64,
    job: Option<Job>,
    /// Ends the step under way if it takes too long.
    limit: Option<RegistrationToken>,
    waiting: VecDeque<(Client, message::Capture)>,
    /// Who waits for which worker that saves.
    saving: HashMap<u64, Client>,
    is_ending: bool,
    /// Whoever asked the daemon to end. They are told once it has.
    quitting: Vec<Client>,
    /// Commands that came after that. They get no answer, and so ask the next daemon.
    late: Vec<Client>,
}

/// The capture under way.
struct Job {
    client: Client,
    config: Config,
    /// For the file name: an app id, or `screen`.
    subject: String,
    /// A new one for every step, so that nothing late counts for the next.
    id: u64,
    step: Step,
}

#[expect(clippy::large_enum_variant, reason = "there is only ever one")]
enum Step {
    /// A worker asks the window manager.
    Asking,
    Capturing(Capture),
}

/// What workers find out or do.
enum Output {
    Window(Result<Window, String>),
    Monitor(Result<Rect, String>),
    Saved(Result<PathBuf, String>),
}

/// Runs until `znip quit` or the end of the compositor. Returns at once if there is
/// another daemon.
pub fn run(session: &Session) -> Result<(), String> {
    let Some(lock) = session.lock()? else {
        // Not into the log, which belongs to the other one.
        if std::io::stderr().is_terminal() {
            eprintln!("znip: the background process is already there");
        }
        return Ok(());
    };
    // Only what this daemon says matters from now on.
    let _ = OpenOptions::new()
        .write(true)
        .open(session.log())
        .and_then(|log| log.set_len(0));
    let (connection, events, wayland) = wayland::connect(session)?;
    let mut event_loop: EventLoop<App> = EventLoop::try_new().map_err(|e| e.to_string())?;
    let handle = event_loop.handle();
    let (workers, results) = channel::channel();
    let mut app = App {
        wayland,
        handle: handle.clone(),
        desktop: Desktop::new(session),
        workers,
        last_id: 0,
        job: None,
        limit: None,
        waiting: VecDeque::new(),
        saving: HashMap::new(),
        is_ending: false,
        quitting: Vec::new(),
        late: Vec::new(),
    };
    let compositor = connect(connection, events, &mut app)?;
    receive(results, &handle)?;
    // Last, so that nobody reaches a daemon that cannot start.
    let listener = socket::listen(session, &handle)?;

    let mut result = Ok(());
    while !app.is_ending || !app.saving.is_empty() {
        let Err(error) = event_loop.dispatch(None, &mut app) else {
            continue;
        };
        if result.is_err() {
            break;
        }
        // Goes on without the compositor until everything is saved.
        result = Err(format!("lost the compositor: {error}"));
        handle.remove(compositor);
        app.end();
    }
    if let Err(error) = std::fs::remove_file(session.socket()) {
        eprintln!("znip: cannot remove the socket: {error}");
    }
    drop(lock);
    // Only now, as this also tells commands that are still in line that it has ended.
    handle.remove(listener);
    drop(app.late);
    for client in app.quitting {
        client.reply(Ok(Done::default()));
    }
    result
}

/// Learns about the monitors and windows, and lets the event loop follow them.
fn connect(
    connection: wayland_client::Connection,
    mut events: wayland_client::EventQueue<App>,
    app: &mut App,
) -> Result<RegistrationToken, String> {
    // The first brings the objects, and the second what they say about themselves.
    for _ in 0..2 {
        let done = events.roundtrip(app);
        done.map_err(|error| format!("lost the compositor: {error}"))?;
    }
    let source = WaylandSource::new(connection, events);
    let token = source.insert(app.handle.clone());
    token.map_err(|error| error.to_string())
}

fn receive(
    results: Channel<Finished<Output>>,
    handle: &LoopHandle<'static, App>,
) -> Result<(), String> {
    let token = handle.insert_source(results, |event, (), app| {
        if let channel::Event::Msg(finished) = event {
            app.on_worker(finished);
        }
    });
    token.map(drop).map_err(|error| error.to_string())
}

impl App {
    pub fn handle(&self) -> &LoopHandle<'static, App> {
        &self.handle
    }

    /// Does what a command asks for, and answers when it is done.
    pub fn serve(&mut self, client: Client, request: Request) {
        match request {
            Request::Quit => {
                self.quitting.push(client);
                self.end();
            }
            _ if self.is_ending => self.late.push(client),
            Request::Clear => client.reply(Ok(Done::default())),
            Request::Capture(_) if self.waiting.len() >= MAX_WAITING => {
                client.fail("too many captures are waiting");
            }
            Request::Capture(capture) => {
                self.waiting.push_back((client, capture));
                self.next();
            }
        }
    }

    /// Ends all captures. What was captured already is still saved.
    fn end(&mut self) {
        self.is_ending = true;
        let waiting = self.waiting.drain(..).map(|(client, _)| client);
        for client in waiting.chain(self.job.take().map(|job| job.client)) {
            client.fail("the background process ended");
        }
    }

    /// Starts captures until one is under way or none are left. With too many pictures
    /// still to save, the end of the next one calls this again.
    fn next(&mut self) {
        if self.job.is_none() {
            self.stop_limit();
        }
        while self.job.is_none()
            && self.saving.len() < MAX_SAVING
            && let Some((client, capture)) = self.waiting.pop_front()
        {
            let config = match read_config() {
                Ok(config) => config,
                Err(error) => {
                    client.reply(Err(Failure::Config(error)));
                    continue;
                }
            };
            match self.start(&capture) {
                Ok(step) => {
                    let id = self.follow_step();
                    self.job = Some(Job {
                        client,
                        config,
                        subject: "screen".into(),
                        id,
                        step,
                    });
                    self.ask(id, &capture.target);
                }
                Err(error) => client.fail(&error),
            }
        }
    }

    /// The first step of a capture.
    fn start(&self, capture: &message::Capture) -> Result<Step, String> {
        if capture.copy {
            return Err("znip cannot copy yet".into());
        }
        let output = match &capture.target {
            Target::Pick | Target::Region => return Err("znip cannot do that yet".into()),
            Target::Window => return Ok(Step::Asking),
            Target::Screen { output: Some(name) } => {
                let mut outputs = self.wayland.outputs();
                let named = outputs.find(|(_, info)| info.name.as_ref() == Some(name));
                named.ok_or("there is no monitor with that name")?.0
            }
            Target::Screen { output: None } => {
                let mut outputs = self.wayland.outputs();
                let first = outputs.next().ok_or("there is no monitor")?.0;
                if outputs.next().is_some() {
                    return Ok(Step::Asking);
                }
                first
            }
        };
        Ok(Step::Capturing(Capture::of_output(&self.wayland, &output)))
    }

    /// Asks the window manager if the capture has to know.
    fn ask(&self, id: u64, target: &Target) {
        if !matches!(
            self.job,
            Some(Job {
                step: Step::Asking,
                ..
            })
        ) {
            return;
        }
        let desktop = self.desktop.clone();
        let is_window = *target == Target::Window;
        work::start(&self.workers, id, move || {
            if is_window {
                Output::Window(desktop.focused_window())
            } else {
                Output::Monitor(desktop.focused_monitor())
            }
        });
    }

    fn new_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    /// Gives a step its number, and ends the capture if it takes too long.
    fn follow_step(&mut self) -> u64 {
        let id = self.new_id();
        self.stop_limit();
        let timer = Timer::from_duration(PATIENCE);
        let token = self.handle.insert_source(timer, move |_, (), app| {
            // This one ends by itself.
            app.limit = None;
            match &app.job {
                Some(job) if job.id == id => app.fail(match job.step {
                    Step::Asking => "zbspwm takes too long to answer",
                    Step::Capturing(_) => "the capture takes too long. Is the monitor on?",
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
            self.handle.remove(limit);
        }
    }

    /// Ends the capture under way, from whichever step.
    fn fail(&mut self, error: &str) {
        if let Some(job) = self.job.take() {
            job.client.fail(error);
        }
        self.next();
    }

    fn on_worker(&mut self, finished: Finished<Output>) {
        let Finished { id, result } = finished;
        if let Some(client) = self.saving.remove(&id) {
            match result {
                Some(Output::Saved(Ok(path))) => client.reply(Ok(Done {
                    saved: Some(path.to_string_lossy().into()),
                })),
                Some(Output::Saved(Err(error))) => client.fail(&error),
                _ => client.fail("saving crashed"),
            }
            self.next();
        } else if self.job.as_ref().is_some_and(|job| job.id == id) {
            let capture = match result {
                Some(Output::Window(answer)) => answer.and_then(|window| self.window(window)),
                Some(Output::Monitor(answer)) => answer.and_then(|place| self.monitor(place)),
                _ => Err("asking the window manager crashed".into()),
            };
            match capture {
                Ok((capture, subject)) => {
                    let id = self.follow_step();
                    if let Some(job) = &mut self.job {
                        job.id = id;
                        job.step = Step::Capturing(capture);
                        job.subject = subject.unwrap_or(std::mem::take(&mut job.subject));
                    }
                }
                Err(error) => self.fail(&error),
            }
        }
    }

    fn window(&self, window: Window) -> Result<(Capture, Option<String>), String> {
        let found = self.wayland.window(&window.identifier);
        let found = found.ok_or("the compositor does not know the focused window")?;
        let capture = Capture::of_window(&self.wayland, found)?;
        Ok((capture, Some(window.app_id)))
    }

    fn monitor(&self, place: Rect) -> Result<(Capture, Option<String>), String> {
        let mut outputs = self.wayland.outputs();
        let at = |(_, info): &(_, smithay_client_toolkit::output::OutputInfo)| {
            info.logical_position == Some((place.x, place.y))
        };
        let (output, _) = outputs
            .find(at)
            .ok_or("the compositor does not know the focused monitor")?;
        Ok((Capture::of_output(&self.wayland, &output), None))
    }

    /// Passes an event on to the capture that it is for.
    pub fn on_capture(&mut self, event: impl FnOnce(&Wayland, &mut Capture) -> Option<Progress>) {
        let Some(Job {
            step: Step::Capturing(capture),
            ..
        }) = &mut self.job
        else {
            return;
        };
        match event(&self.wayland, capture) {
            None | Some(Progress::Waiting) => {}
            Some(Progress::Failed(error)) => self.fail(&error),
            Some(Progress::Done(pixels)) => {
                if let Some(job) = self.job.take() {
                    self.save(job, pixels);
                }
                self.next();
            }
        }
    }

    fn save(&mut self, job: Job, pixels: Pixels) {
        let now = ZonedDateTime::now();
        let id = self.new_id();
        self.saving.insert(id, job.client);
        let (config, subject) = (job.config, job.subject);
        work::start(&self.workers, id, move || {
            let save = || {
                let home = std::env::var("HOME").ok();
                let directory = config.directory(home.as_deref())?;
                let stem = name::stem(&config.save.filename, &subject, &now)?;
                let picture = pixels.read()?;
                store::save(Path::new(&directory), &stem, |file| {
                    store::write_png(&picture, file)
                })
            };
            Output::Saved(save())
        });
    }
}

/// Reads the config, which does not have to exist.
fn read_config() -> Result<Config, String> {
    let variable = |name| std::env::var_os(name).map(PathBuf::from);
    let absolute = |path: &PathBuf| path.is_absolute();
    let home = || Some(variable("HOME").filter(absolute)?.join(".config"));
    let folder = variable("XDG_CONFIG_HOME").filter(absolute).or_else(home);
    let Some(folder) = folder else {
        return Ok(Config::default());
    };
    let error = |error: std::io::Error| format!("cannot read config.toml: {error}");
    let path = folder.join("znip/config.toml");
    let found = match std::fs::metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        found => found.map_err(error)?,
    };
    // A pipe could be endless, and make the daemon wait.
    if !found.is_file() {
        return Err("config.toml is not a file".into());
    }
    let mut text = Vec::new();
    let file = std::fs::File::open(&path).map_err(error)?;
    file.take(config::MAX_BYTES as u64 + 1)
        .read_to_end(&mut text)
        .map_err(error)?;
    Config::read(&text).map_err(|error| format!("config.toml: {error}"))
}
