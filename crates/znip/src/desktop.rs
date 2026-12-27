//! What the window manager knows and Wayland does not tell: which window or monitor has
//! the focus, and where the windows are. The only place that knows which window manager runs.

use crate::session::Session;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;
use znip_core::bspwm;
use znip_core::geometry::Rect;
use znip_core::windows::{Placed, Window};

/// For a single read or write. The daemon gives up earlier, and this ends the worker.
const PATIENCE: Duration = Duration::from_secs(10);

/// Where zbspwm listens. Can be used on a worker.
#[derive(Clone)]
pub struct Desktop {
    /// The one that belongs to the compositor.
    own: PathBuf,
    /// The one in `$BSPWM_SOCKET`. In a nested session that can still be the outer one,
    /// so it only counts if the other does not answer.
    named: Option<PathBuf>,
}

impl Desktop {
    pub fn new(session: &Session) -> Self {
        let named = std::env::var_os("BSPWM_SOCKET");
        Self {
            own: session.zbspwm(),
            named: named.filter(|path| !path.is_empty()).map(PathBuf::from),
        }
    }

    pub fn focused_window(&self) -> Result<Window, String> {
        bspwm::window(&self.ask(bspwm::FOCUSED_WINDOW)?)
    }

    pub fn focused_monitor(&self) -> Result<Rect, String> {
        bspwm::monitor(&self.ask(bspwm::FOCUSED_MONITOR)?)
    }

    /// The windows on screen, from the bottom to the top.
    pub fn windows(&self) -> Result<Vec<Placed>, String> {
        bspwm::placements(&self.ask(bspwm::PLACEMENTS)?)
    }

    fn ask(&self, arguments: &[&str]) -> Result<Vec<u8>, String> {
        let ask = || {
            let mut stream = match (UnixStream::connect(&self.own), &self.named) {
                (Err(error), Some(named)) if is_absent(&error) => UnixStream::connect(named)?,
                (own, _) => own?,
            };
            stream.set_read_timeout(Some(PATIENCE))?;
            stream.set_write_timeout(Some(PATIENCE))?;
            stream.write_all(&bspwm::question(arguments))?;
            let mut answer = Vec::new();
            let limit = bspwm::MAX_BYTES as u64;
            stream.take(limit).read_to_end(&mut answer)?;
            Ok(answer)
        };
        ask().map_err(|error: std::io::Error| format!("cannot ask zbspwm: {error}"))
    }
}

/// Whether nobody listens, unlike when somebody is too busy.
fn is_absent(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::NotFound | ErrorKind::ConnectionRefused
    )
}
