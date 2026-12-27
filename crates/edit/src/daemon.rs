//! The daemon that has started this editor, or the one after it.

use rustix::process::{Resource, getrlimit, setrlimit};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;
use znip_core::cards::CardId;
use znip_core::message::{self, Request};

/// How many files a program may usually open.
const FILES: u64 = 1024;

pub struct Daemon {
    socket: PathBuf,
    card: Option<CardId>,
}

impl Daemon {
    pub fn new(socket: PathBuf, capture: &Path) -> Self {
        // The daemon allows itself more, which not every library can cope with.
        let mut limit = getrlimit(Resource::Nofile);
        limit.current = limit.current.map(|current| current.min(FILES));
        let _ = setrlimit(Resource::Nofile, limit);
        let name = capture.file_stem().and_then(|name| name.to_str());
        Self {
            socket,
            card: name.and_then(|name| name.parse().ok()),
        }
    }

    /// Says that the result is there. If there is no daemon, the next one looks for it.
    pub fn tell(&self) {
        let Some(card) = self.card else {
            return;
        };
        if let Ok(line) = message::encode(&Request::Edited(card))
            && let Ok(mut stream) = UnixStream::connect(&self.socket)
        {
            let _ = stream.write_all(&line);
            // It serves nobody who has gone already.
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let _ = stream.read(&mut [0]);
        }
    }

    /// Waits until the card is closed.
    pub fn wait_for_close(act: impl FnOnce() + Send + 'static) {
        std::thread::spawn(move || {
            // Without a byte it is the daemon that has ended, which is no reason to.
            if std::io::stdin().read_exact(&mut [0]).is_ok() {
                act();
            }
        });
    }
}
