//! The background process: its event loop, and what happens to the cards.

use crate::capture::Pixels;
use crate::card_view::CardView;
use crate::clipboard::{self, Copied, Pastes};
use crate::desktop::Desktop;
use crate::drag::Drag;
use crate::jobs::{Job, Shot};
use crate::log::log;
use crate::programs;
use crate::recording::{Order, Recorded, Recording};
use crate::session::Session;
use crate::socket::{self, Client};
use crate::store::{self, Folder, Version};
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
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ChildStdin;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use wayland_client::{Connection, EventQueue};
use znip_core::cards::{self, Action, CardId, Cards, Effect};
use znip_core::config::Config;
use znip_core::geometry::{Rect, Size};
use znip_core::message::{self, Done, Request};
use znip_core::picture::Picture;
use znip_core::recording::Choices;
use znip_core::waiting::Waiting;
use znip_core::windows::{Placed, Window};

pub struct App {
    pub wayland: Wayland,
    pub config: Config,
    pub desktop: Desktop,
    pub folder: Folder,
    /// For recordings, or why there is none.
    pub recordings: Result<Folder, String>,
    /// Where the editor finds this daemon, or the next one.
    pub socket: PathBuf,
    pub workers: Sender<Finished<Output>>,
    pub job: Option<Job>,
    /// Ends the step under way if it takes too long.
    pub limit: Option<RegistrationToken>,
    pub recording: Option<Recording>,
    /// What to record besides the screen, and where to keep that for the next time.
    pub choices: Choices,
    pub choices_file: Option<PathBuf>,
    /// For recordings that are over, until their files are complete.
    pub orders: HashMap<CardId, Order>,
    pub waiting: VecDeque<(Client, message::Capture)>,
    pub cards: Cards,
    pub view: CardView,
    /// What the cards show.
    pub pictures: HashMap<CardId, Picture>,
    pub about: HashMap<CardId, Waiting>,
    /// The commands that wait for a card.
    pub clients: HashMap<CardId, Client>,
    handle: LoopHandle<'static, App>,
    /// What is under way.
    pub tasks: HashMap<u64, Task>,
    /// The last number given to a step, a worker or a card.
    last_id: u64,
    started: Instant,
    /// When a card times out next.
    alarm: Option<(u64, RegistrationToken)>,
    /// Captures in the folder that cannot be shown.
    damaged: Vec<CardId>,
    /// Those that a worker is still reading, unless they are to be closed.
    pub finding: Vec<CardId>,
    /// The editors that are open, with their number and what tells them to close.
    pub editors: HashMap<CardId, (u64, Option<ChildStdin>)>,
    pub pastes: Pastes,
    /// One is under the pointer, and programs may still read others.
    pub drags: Vec<Drag>,
    pub is_ending: bool,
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
    /// Wait for the editor of a card to end. The number tells it from others for that card.
    Edit(CardId, u64),
    /// Read what the editor made.
    Replace(CardId, Version),
    /// Read the captures from before a restart.
    Find,
    /// Make a video from the frames of a recording.
    Record(CardId),
}

/// What workers find out or do.
pub enum Output {
    /// Also the monitor with the focus, if there are several.
    Window(Result<Window, String>, Option<Rect>),
    Monitor(Result<Rect, String>),
    Windows(Result<Vec<Placed>, String>),
    Read(Result<Shot, String>),
    Written(Result<(), String>),
    /// The path of the file.
    Saved(Result<String, String>),
    Found(Vec<Found>, Vec<CardId>),
    /// The editor, with the reason if it failed.
    Closed(Result<(), String>),
    /// With the size of the whole picture.
    Edited(Result<(Size, Picture), String>),
    /// A frame that the worker of a recording has read.
    Spare(Pixels),
    Recorded(Result<Recorded, String>),
    /// The camera has a new picture.
    Look,
    /// It has ended by itself.
    Dark,
}

/// A capture from before a restart.
pub struct Found {
    id: CardId,
    size: Size,
    thumbnail: Picture,
    about: Waiting,
}

/// The time since 1970.
fn microseconds() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_micros() as u64)
}

/// Many more than wait for znip at once, unless a program does nothing but paste.
const MANY_FILES: u64 = 8192;

/// Every program that pastes sends a file, and the Wayland library takes in all that wait
/// before the first one is handled. With the usual 1024 a program that pastes without end
/// would cost the daemon its connection.
///
/// Programs that the daemon starts inherit this. For `notify-send` it does not matter, and
/// `znip-edit` goes back to the usual limit, as some of its libraries may need that.
fn allow_many_files() {
    let mut limit = getrlimit(Resource::Nofile);
    limit.current = limit.maximum;
    if let Err(error) = setrlimit(Resource::Nofile, limit) {
        log(&format!("cannot open more files: {error}"));
    }
    if limit.maximum.is_some_and(|maximum| maximum < MANY_FILES) {
        log("the system allows few open files, so many pastes at once can end this");
    }
}

/// Runs until `znip quit` or the end of the compositor. Returns at once if there is
/// another daemon.
pub fn run(session: &Session) -> Result<(), String> {
    let Some(lock) = session.lock()? else {
        // Not into the log, which belongs to the other one.
        if std::io::stderr().is_terminal() {
            log("the background process is already there");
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
    // Other programs may still read what they got before a restart, but not before a reboot.
    let is_new = !session.waiting().exists();
    let folder = Folder::open(session.waiting())?;
    let recordings = session.recordings().and_then(Folder::open);
    let found = folder.ids();
    let mut recorded = Vec::new();
    match &recordings {
        Ok(recordings) => {
            if is_new {
                recordings.take_all_back();
            }
            recorded = recordings.ids();
        }
        Err(error) => log(&format!("cannot record: {error}")),
    }
    let choices_file = session.choices().ok();
    let mut app = App {
        wayland,
        config: Config::default(),
        desktop: Desktop::new(session),
        folder,
        recordings,
        socket: session.socket(),
        workers,
        job: None,
        limit: None,
        recording: None,
        choices: store::read_choices(choices_file.as_deref()),
        choices_file,
        orders: HashMap::new(),
        waiting: VecDeque::new(),
        cards: Cards::default(),
        view: CardView::default(),
        pictures: HashMap::new(),
        about: HashMap::new(),
        clients: HashMap::new(),
        handle: handle.clone(),
        tasks: HashMap::new(),
        // Not one that was there before, as an editor could still be open for that.
        last_id: found.last().copied().unwrap_or(0).max(microseconds()),
        started: Instant::now(),
        alarm: None,
        damaged: Vec::new(),
        finding: Vec::new(),
        editors: HashMap::new(),
        pastes: Pastes::default(),
        drags: Vec::new(),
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
    // After a crash, `ffmpeg` may still need some time for the last one.
    for id in recorded {
        app.find(vec![id]);
    }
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
        log(&format!("cannot remove the socket: {error}"));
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
            match result {
                Some(Output::Spare(pixels)) => return app.on_spare(id, pixels),
                Some(Output::Look) => return app.on_look(id),
                Some(Output::Dark) => return app.on_dark(id),
                _ => {}
            }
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
            Request::Pause => match self.pause_recording() {
                Ok(()) => client.reply(Ok(Done::default())),
                Err(error) => client.fail(error),
            },
            Request::Clear => {
                self.clear();
                client.reply(Ok(Done::default()));
            }
            Request::Edited(card) => {
                // The end of its own editor says the same.
                if !self.editors.contains_key(&card) {
                    self.replace(card);
                }
                client.reply(Ok(Done::default()));
            }
            Request::Capture(capture) => self.enqueue(client, capture),
        }
    }

    /// Ends all captures that have no card yet. The others are still written.
    fn end(&mut self) {
        self.is_ending = true;
        self.end_drag();
        self.end_jobs();
        self.stop_recording();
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
        // Or they would be in the recording.
        let recorded = self.recording.as_ref().map(Recording::place);
        let now = self.now();
        self.view.refresh(
            &self.wayland,
            &self.cards,
            &self.pictures,
            is_hidden,
            recorded,
            now,
        );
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

    /// Runs a worker. The daemon does not end before those that write have finished.
    pub fn begin(&mut self, task: Task, work: impl FnOnce() -> Output + Send + 'static) {
        let id = self.new_id();
        self.begin_as(id, task, work);
    }

    /// The same with a number that is known already.
    pub fn begin_as(
        &mut self,
        id: u64,
        task: Task,
        work: impl FnOnce() -> Output + Send + 'static,
    ) {
        self.tasks.insert(id, task);
        work::start(&self.workers, id, work);
    }

    /// Where the files of a card are.
    pub fn folder_of(&self, card: CardId) -> &Folder {
        let about = self.about.get(&card);
        let recordings = self.recordings.as_ref().ok();
        recordings
            .filter(|_| about.is_some_and(|about| about.video.is_some()))
            .unwrap_or(&self.folder)
    }

    /// Whether files are still being written. Reading old ones can stop at any time. The
    /// result of an editor waits for the next daemon.
    fn has_to_write(&self) -> bool {
        let is_write =
            |task: &Task| matches!(task, Task::Write(_) | Task::Save(_) | Task::Record(_));
        self.tasks.values().any(is_write)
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
                let wanted = self.finding.clone();
                let is_done =
                    |id: &CardId| damaged.contains(id) || found.iter().any(|f| f.id == *id);
                self.finding.retain(|id| !is_done(id));
                self.damaged
                    .extend(damaged.into_iter().filter(|id| wanted.contains(id)));
                self.show_found(found, &wanted);
                Vec::new()
            }
            (Task::Find, _) => Vec::new(),
            (Task::Record(card), result) => {
                let result = match result {
                    Some(Output::Recorded(result)) => result,
                    _ => Err("recording crashed".into()),
                };
                self.on_recorded(card, result);
                Vec::new()
            }
            (Task::Edit(card, number), result) => {
                let result = match result {
                    Some(Output::Closed(result)) => result,
                    _ => Err("waiting for it crashed".into()),
                };
                self.on_editor_closed(card, number, result);
                Vec::new()
            }
            (Task::Replace(card, version), result) => {
                let result = match result {
                    Some(Output::Edited(result)) => result,
                    _ => Err("reading the edited capture crashed".into()),
                };
                self.on_edited(card, version, result);
                Vec::new()
            }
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
                    let copied = if self.is_ending {
                        // It would be gone with the daemon, so better keep the capture.
                        Err("cannot copy, as the background process ends".into())
                    } else {
                        self.copy(card)
                    };
                    let now = self.now();
                    let copied = copied.map(|()| None);
                    let effects = self.cards.finish(card, Action::Copy, copied, now);
                    self.carry_out(effects);
                }
                Effect::Save(card) => self.save(card),
                Effect::Edit(card) => self.edit(card),
                Effect::Discard(card) => {
                    self.folder_of(card).remove(card);
                    self.pictures.remove(&card);
                    self.about.remove(&card);
                    // Its window would have nothing to give its result to.
                    if let Some((_, Some(mut editor))) = self.editors.remove(&card) {
                        let _ = editor.write_all(b"q");
                    }
                }
                Effect::Reply(card, result) => {
                    if let Some(client) = self.clients.remove(&card) {
                        client.reply(result);
                    }
                }
                Effect::Report(error) => programs::notify(&error),
            }
        }
    }

    /// Lets programs paste a capture. Of a recording they get the file, which stays when the
    /// card is gone.
    fn copy(&mut self, card: CardId) -> Result<(), String> {
        let error = |error| format!("cannot copy the capture: {error}");
        let about = self.about.get(&card).filter(|about| about.video.is_some());
        if let Some(about) = about {
            let stem = store::stem(&self.config, about)?;
            let number = self.new_id();
            let folder = self.folder_of(card).clone();
            let copied = Copied::video(folder.lend(card, number, &stem)?);
            return clipboard::copy(&mut self.wayland, copied)
                .inspect_err(|_| folder.take_back(number));
        }
        let picture = File::open(self.folder.picture(card)).map_err(error)?;
        clipboard::copy(&mut self.wayland, Copied::picture(picture))
    }

    /// Copies a waiting capture into the user's folder.
    fn save(&mut self, card: CardId) {
        let config = self.config.clone();
        let about = self.about.get(&card).cloned();
        let folder = self.folder_of(card).clone();
        let save = move || {
            let about = about.ok_or("the capture is gone")?;
            let home = std::env::var("HOME").ok();
            let (directory, file, ending) = if about.video.is_some() {
                let directory = config.recordings(home.as_deref())?;
                (directory, folder.video(card), "mp4")
            } else {
                let directory = config.directory(home.as_deref())?;
                (directory, folder.picture(card), "png")
            };
            let stem = store::stem(&config, &about)?;
            let path = store::save(Path::new(&directory), &stem, ending, |to| {
                let copy = File::open(&file).and_then(|mut from| std::io::copy(&mut from, to));
                copy.map(drop)
                    .map_err(|error| format!("cannot save the capture: {error}"))
            })?;
            Ok(path.to_string_lossy().into())
        };
        self.begin(Task::Save(card), move || Output::Saved(save()));
    }

    /// Closes everything, also what a restart has found.
    fn clear(&mut self) {
        for id in self.damaged.drain(..).chain(self.finding.drain(..)) {
            for folder in std::iter::once(&self.folder).chain(&self.recordings) {
                folder.remove(id);
            }
        }
        self.forget_dragged();
        let effects = self.cards.clear(self.now());
        self.carry_out(effects);
    }

    /// Reads the captures from before a restart.
    fn find(&mut self, ids: Vec<CardId>) {
        if ids.is_empty() {
            return;
        }
        self.finding.extend(&ids);
        let (folder, recordings) = (self.folder.clone(), self.recordings.clone());
        let scale = self.wayland.largest_scale();
        self.begin(Task::Find, move || {
            let (mut found, mut damaged) = (Vec::new(), Vec::new());
            for id in ids {
                match read(id, &folder, recordings.as_ref().ok()) {
                    Ok((picture, about)) => found.push(Found {
                        id,
                        size: about.as_ref().and_then(|about| about.video).map_or(
                            picture.size,
                            |video| Size {
                                width: video.width,
                                height: video.height,
                            },
                        ),
                        thumbnail: picture.shrink(cards::thumbnail(picture.size, scale)),
                        about: about.unwrap_or_else(|| Waiting {
                            subject: "capture".into(),
                            taken: ZonedDateTime::now().to_string(),
                            output: String::new(),
                            video: None,
                        }),
                    }),
                    Err(error) => {
                        log(&format!("cannot show waiting capture {id}: {error}"));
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
            if let Some(video) = about.video {
                self.cards.set_video(id, video.seconds);
            }
            self.pictures.insert(id, thumbnail);
            self.about.insert(id, about);
            // From an editor that a daemon before this one had started.
            self.replace(id);
        }
    }
}

/// Reads a capture from before a restart from the folder that it is in.
fn read(
    id: CardId,
    folder: &Folder,
    recordings: Option<&Folder>,
) -> Result<(Picture, Option<Waiting>), String> {
    let Some(recordings) = recordings.filter(|folder| folder.picture(id).exists()) else {
        return folder.read(id);
    };
    match store::is_complete(&recordings.video(id)) {
        Ok(true) => recordings.read(id),
        Ok(false) => Err("the recording is not complete".into()),
        Err(error) => Err(error.to_string()),
    }
}
