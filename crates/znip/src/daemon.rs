//! The background process: its event loop, and what happens to the cards.

use crate::card_view::CardView;
use crate::client;
use crate::clipboard;
use crate::desktop::Desktop;
use crate::jobs::{Job, Read};
use crate::socket::{self, Client, Session};
use crate::store::{self, Folder};
use crate::wayland::{self, Wayland};
use crate::work::{self, Finished};
use calloop::channel::{self, Channel, Sender};
use calloop::timer::{TimeoutAction, Timer};
use calloop::{EventLoop, LoopHandle, RegistrationToken};
use calloop_wayland_source::WaylandSource;
use jiff::ZonedDateTime;
use rustix::process::{Resource, getrlimit, setrlimit};
use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::IsTerminal;
use std::path::Path;
use std::time::{Duration, Instant};
use wayland_client::{Connection, EventQueue};
use znip_core::bspwm::{Placed, Window};
use znip_core::cards::{self, Action, CardId, Cards, Effect};
use znip_core::config::Config;
use znip_core::geometry::{Rect, Size};
use znip_core::message::{self, Done, Request};
use znip_core::name;
use znip_core::picture::Picture;
use znip_core::waiting::Waiting;

/// How many captures may wait for the one under way.
const MAX_WAITING: usize = 5;

pub struct App {
    pub wayland: Wayland,
    pub config: Config,
    pub desktop: Desktop,
    pub folder: Folder,
    pub workers: Sender<Finished<Output>>,
    pub job: Option<Job>,
    /// Ends the step under way if it takes too long.
    pub limit: Option<RegistrationToken>,
    pub waiting: VecDeque<(Client, message::Capture)>,
    pub cards: Cards,
    pub view: CardView,
    /// What the cards show.
    pub pictures: HashMap<CardId, Picture>,
    pub about: HashMap<CardId, Waiting>,
    /// The commands that wait for a card.
    pub clients: HashMap<CardId, Client>,
    handle: LoopHandle<'static, App>,
    /// Workers that have to finish before the daemon may end.
    tasks: HashMap<u64, Task>,
    /// The last number given to a step, a worker or a card.
    last_id: u64,
    started: Instant,
    /// When a card times out next.
    alarm: Option<(u64, RegistrationToken)>,
    /// Captures in the folder that cannot be shown.
    damaged: Vec<CardId>,
    /// Those that a worker is still reading, unless they are to be closed.
    finding: Vec<CardId>,
    is_ending: bool,
    /// Whoever asked the daemon to end. They are told once it has.
    quitting: Vec<Client>,
    /// Commands that came after that. They get no answer, and so ask the next daemon.
    late: Vec<Client>,
}

/// What a worker does that is not a step of a capture.
#[derive(Clone, Copy, PartialEq)]
pub enum Task {
    Write(CardId),
    Save(CardId),
    /// Read the captures from before a restart.
    Find,
}

/// What workers find out or do.
pub enum Output {
    /// Also the monitor with the focus, if there are several.
    Window(Result<Window, String>, Option<Rect>),
    Monitor(Result<Rect, String>),
    Windows(Result<Vec<Placed>, String>),
    Read(Result<Read, String>),
    Written(Result<(), String>),
    /// The path of the file.
    Saved(Result<String, String>),
    Found(Vec<Found>, Vec<CardId>),
}

/// A capture from before a restart.
pub struct Found {
    id: CardId,
    size: Size,
    thumbnail: Picture,
    about: Waiting,
}

/// More than were ever open at once with millions of pastes.
const MANY_FILES: u64 = 8192;

/// Every program that pastes sends a file, and the Wayland library takes in all that wait
/// before the first one is handled. With the usual 1024 a program that pastes without end
/// would cost the daemon its connection.
///
/// Programs that the daemon starts inherit this. That is only `notify-send`. Another that
/// uses `select`, or closes every file it could have, needs the usual limit again.
fn allow_many_files() {
    let mut limit = getrlimit(Resource::Nofile);
    limit.current = limit.maximum;
    if let Err(error) = setrlimit(Resource::Nofile, limit) {
        eprintln!("znip: cannot open more files: {error}");
    }
    if limit.maximum.is_some_and(|maximum| maximum < MANY_FILES) {
        eprintln!("znip: the system allows few open files, so many pastes at once can end this");
    }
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
    allow_many_files();
    let (connection, events, wayland) = wayland::connect(session)?;
    let mut event_loop: EventLoop<App> = EventLoop::try_new().map_err(|e| e.to_string())?;
    let handle = event_loop.handle();
    let (workers, results) = channel::channel();
    let folder = Folder::open(session.waiting())?;
    let found = folder.ids();
    let mut app = App {
        wayland,
        config: Config::default(),
        desktop: Desktop::new(session),
        folder,
        workers,
        job: None,
        limit: None,
        waiting: VecDeque::new(),
        cards: Cards::default(),
        view: CardView::default(),
        pictures: HashMap::new(),
        about: HashMap::new(),
        clients: HashMap::new(),
        handle: handle.clone(),
        tasks: HashMap::new(),
        last_id: found.last().copied().unwrap_or(0),
        started: Instant::now(),
        alarm: None,
        damaged: Vec::new(),
        finding: Vec::new(),
        is_ending: false,
        quitting: Vec::new(),
        late: Vec::new(),
    };
    // A mistake in it is reported by the next capture.
    if let Ok(config) = store::read_config() {
        app.configure(config);
    }
    let compositor = connect(connection, events, &mut app)?;
    receive(results, &handle)?;
    app.find(found);
    // Last, so that nobody reaches a daemon that cannot start.
    let listener = socket::listen(session, &handle)?;

    let mut result = Ok(());
    while !app.is_ending || app.has_to_write() {
        app.refresh();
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
    connection: Connection,
    mut events: EventQueue<App>,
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
        if let channel::Event::Msg(Finished { id, result }) = event {
            match app.tasks.remove(&id) {
                Some(task) => app.on_task(task, result),
                None => app.on_step(id, result),
            }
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
            Request::Clear => {
                self.clear();
                client.reply(Ok(Done::default()));
            }
            Request::Capture(_) if self.select_view().is_some() => {
                client.fail("something is being selected already");
            }
            Request::Capture(_) if self.waiting.len() >= MAX_WAITING => {
                client.fail("too many captures are waiting");
            }
            Request::Capture(capture) => {
                self.waiting.push_back((client, capture));
                self.next();
            }
        }
    }

    /// Ends all captures that have no card yet. The others are still written.
    fn end(&mut self) {
        self.is_ending = true;
        self.end_jobs();
    }

    pub fn configure(&mut self, config: Config) {
        self.cards.configure(config.cards.clone());
        self.config = config;
    }

    pub fn new_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    /// Milliseconds since the start.
    pub fn now(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Shows the cards as they are now, and wakes up when the next one times out.
    pub fn refresh(&mut self) {
        let is_hidden = self.hides_cards();
        let now = self.now();
        self.view
            .refresh(&self.wayland, &self.cards, &self.pictures, is_hidden, now);
        let next = self.cards.next_expiry();
        if next == self.alarm.map(|(time, _)| time) {
            return;
        }
        if let Some((_, token)) = self.alarm.take() {
            self.handle.remove(token);
        }
        if let Some(time) = next {
            let wait = Duration::from_millis(time.saturating_sub(self.now()));
            let timer = Timer::from_duration(wait);
            let token = self.handle.insert_source(timer, |_, (), app| {
                app.alarm = None;
                let effects = app.cards.expire(app.now());
                app.carry_out(effects);
                TimeoutAction::Drop
            });
            self.alarm = token.ok().map(|token| (time, token));
        }
    }

    /// Runs a worker that has to finish before the daemon may end.
    pub fn begin(&mut self, task: Task, work: impl FnOnce() -> Output + Send + 'static) {
        let id = self.new_id();
        self.tasks.insert(id, task);
        work::start(&self.workers, id, work);
    }

    /// Whether files are still being written. Reading old ones can stop at any time.
    fn has_to_write(&self) -> bool {
        self.tasks.values().any(|task| *task != Task::Find)
    }

    /// How many new pictures are still being written.
    pub fn writing(&self) -> usize {
        let is_write = |task: &&Task| matches!(task, Task::Write(_));
        self.tasks.values().filter(is_write).count()
    }

    fn on_task(&mut self, task: Task, result: Option<Output>) {
        let now = self.now();
        let effects = match (task, result) {
            (Task::Write(card), Some(Output::Written(result))) => {
                self.cards.written(card, result, now)
            }
            (Task::Write(card), _) => {
                let error = Err("keeping the capture crashed".into());
                self.cards.written(card, error, now)
            }
            (Task::Save(card), Some(Output::Saved(result))) => {
                self.cards.finish(card, Action::Save, result.map(Some), now)
            }
            (Task::Save(card), _) => {
                let error = Err("saving crashed".into());
                self.cards.finish(card, Action::Save, error, now)
            }
            (Task::Find, Some(Output::Found(found, damaged))) => {
                let wanted = std::mem::take(&mut self.finding);
                self.damaged = damaged;
                self.damaged.retain(|id| wanted.contains(id));
                self.show_found(found, &wanted);
                Vec::new()
            }
            (Task::Find, _) => Vec::new(),
        };
        self.carry_out(effects);
        // It may have waited for fewer pictures to write.
        self.next();
    }

    /// Does what the cards decided.
    pub fn carry_out(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Copy(card) => {
                    let picture = File::open(self.folder.picture(card))
                        .map_err(|error| format!("cannot copy the capture: {error}"));
                    let copied = if self.is_ending {
                        // It would be gone with the daemon, so better keep the capture.
                        Err("cannot copy, as the background process ends".into())
                    } else {
                        picture.and_then(|file| clipboard::copy(&mut self.wayland, file))
                    };
                    let now = self.now();
                    let copied = copied.map(|()| None);
                    let effects = self.cards.finish(card, Action::Copy, copied, now);
                    self.carry_out(effects);
                }
                Effect::Save(card) => self.save(card),
                Effect::Discard(card) => {
                    self.pictures.remove(&card);
                    self.about.remove(&card);
                    self.folder.remove(card);
                }
                Effect::Reply(card, result) => {
                    if let Some(client) = self.clients.remove(&card) {
                        client.reply(result);
                    }
                }
                Effect::Report(error) => client::notify(&error),
            }
        }
    }

    /// Copies a waiting capture into the user's folder.
    fn save(&mut self, card: CardId) {
        let config = self.config.clone();
        let about = self.about.get(&card).cloned();
        let picture = self.folder.picture(card);
        let save = move || {
            let about = about.ok_or("the capture is gone")?;
            let home = std::env::var("HOME").ok();
            let directory = config.directory(home.as_deref())?;
            let taken = about.taken.parse().unwrap_or_else(|_| ZonedDateTime::now());
            let stem = name::stem(&config.save.filename, &about.subject, &taken)?;
            let path = store::save(Path::new(&directory), &stem, |to| {
                let copy = File::open(&picture).and_then(|mut from| std::io::copy(&mut from, to));
                copy.map(drop)
                    .map_err(|error| format!("cannot save the picture: {error}"))
            })?;
            Ok(path.to_string_lossy().into())
        };
        self.begin(Task::Save(card), move || Output::Saved(save()));
    }

    /// Closes everything, also what a restart has found.
    fn clear(&mut self) {
        for id in self.damaged.drain(..).chain(self.finding.drain(..)) {
            self.folder.remove(id);
        }
        let effects = self.cards.clear(self.now());
        self.carry_out(effects);
    }

    /// Reads the captures from before a restart.
    fn find(&mut self, ids: Vec<CardId>) {
        if ids.is_empty() {
            return;
        }
        self.finding.clone_from(&ids);
        let folder = self.folder.clone();
        let scales = self.wayland.outputs().map(|(_, info)| info.scale_factor);
        let scale = scales.max().unwrap_or(1).clamp(1, 4).unsigned_abs();
        self.begin(Task::Find, move || {
            let (mut found, mut damaged) = (Vec::new(), Vec::new());
            for id in ids {
                match folder.read(id) {
                    Ok((picture, about)) => found.push(Found {
                        id,
                        size: picture.size,
                        thumbnail: picture.shrink(cards::thumbnail(picture.size, scale)),
                        about: about.unwrap_or_else(|| Waiting {
                            subject: "capture".into(),
                            taken: ZonedDateTime::now().to_string(),
                            output: String::new(),
                        }),
                    }),
                    Err(error) => {
                        eprintln!("znip: cannot show waiting capture {id}: {error}");
                        damaged.push(id);
                    }
                }
            }
            Output::Found(found, damaged)
        });
    }

    fn show_found(&mut self, found: Vec<Found>, wanted: &[CardId]) {
        let now = self.now();
        for Found {
            id,
            size,
            thumbnail,
            about,
        } in found
        {
            if !wanted.contains(&id) {
                continue;
            }
            self.cards.restore(id, size, about.output.clone(), now);
            self.pictures.insert(id, thumbnail);
            self.about.insert(id, about);
        }
    }
}
