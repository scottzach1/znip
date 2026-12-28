//! What is heard while recording: the sound of the computer and the microphone. Each comes
//! from a program of its own, in small pieces that a thread reads.

use crate::log::log;
use crate::programs::{self, Helper};
use std::io::Read;
use std::process::ChildStdout;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use znip_core::recording::Choices;
use znip_core::sound::RATE;

/// How long a piece is.
const PIECE: Duration = Duration::from_millis(20);
/// The bytes of one: two samples of two bytes each time.
const BYTES: usize = 20 * RATE as usize * 4;
/// How long a sound may take from the microphone to here. After a pause, what comes earlier
/// than that could still be from the pause.
const ON_ITS_WAY: Duration = Duration::from_millis(150);

/// Where the sounds come from, as PulseAudio and PipeWire call them, and as the user does.
pub fn sources(choices: &Choices) -> Vec<(&'static str, &'static str)> {
    let system = ("@DEFAULT_MONITOR@", "the system audio");
    let microphone = ("@DEFAULT_SOURCE@", "the microphone");
    let wanted = [(choices.system, system), (choices.microphone, microphone)];
    let wanted = wanted.into_iter().filter(|(is_on, _)| *is_on);
    wanted.map(|(_, source)| source).collect()
}

/// The time in a video, which stands still while it is paused.
#[derive(Clone)]
pub struct Clock(Arc<Mutex<Times>>);

struct Times {
    began: Instant,
    /// Since when it goes on without a pause.
    goes_on: Instant,
    paused: Option<Instant>,
    /// How long all pauses before that were.
    skipped: Duration,
}

impl Clock {
    pub fn start() -> Self {
        let now = Instant::now();
        Self(Arc::new(Mutex::new(Times {
            began: now,
            goes_on: now,
            paused: None,
            skipped: Duration::ZERO,
        })))
    }

    fn with<T>(&self, read: impl FnOnce(&mut Times) -> T) -> T {
        read(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// How long the video is until now.
    pub fn length(&self) -> Duration {
        self.with(|times| times.length())
    }

    pub fn is_paused(&self) -> bool {
        self.with(|times| times.paused.is_some())
    }

    pub fn pause(&self) {
        self.with(|times| times.paused = times.paused.or_else(|| Some(Instant::now())));
    }

    pub fn go_on(&self) {
        self.with(|times| {
            if let Some(paused) = times.paused.take() {
                times.skipped += paused.elapsed();
                times.goes_on = Instant::now() + ON_ITS_WAY;
            }
        });
    }

    /// The time for a piece that has just come, if all of it is after a pause.
    fn heard(&self) -> Option<Duration> {
        self.with(|times| {
            let since = Instant::now().checked_sub(PIECE)?;
            (times.paused.is_none() && since >= times.goes_on).then(|| times.length())
        })
    }
}

impl Times {
    fn length(&self) -> Duration {
        let until = self.paused.unwrap_or_else(Instant::now);
        let since = until.saturating_duration_since(self.began);
        since.saturating_sub(self.skipped)
    }
}

/// Gives every piece to `tell`, with the time in the video when it ended, until the result is
/// dropped or `tell` returns false.
pub fn listen(
    (source, name): (&'static str, &'static str),
    clock: Clock,
    tell: impl Fn(Duration, Vec<[i16; 2]>) -> bool + Send + 'static,
) -> Option<Helper> {
    let fail = move |error: &str| {
        log(&format!("cannot record {name}: {error}"));
        programs::notify(&format!("the recording goes on without {name}: {error}"));
    };
    let read = move |mut from: ChildStdout| {
        let mut bytes = [0; BYTES];
        while from.read_exact(&mut bytes).is_ok() {
            let sample = |low, high| i16::from_le_bytes([low, high]);
            let pairs = bytes.as_chunks::<4>().0.iter();
            let pairs = pairs.map(|&[a, b, c, d]| [sample(a, b), sample(c, d)]);
            if let Some(time) = clock.heard()
                && !tell(time, pairs.collect())
            {
                return true;
            }
        }
        false
    };
    let started =
        programs::listener(source, BYTES).and_then(|child| Helper::new(child, read, fail));
    started.inspect_err(|error| fail(error)).ok()
}
