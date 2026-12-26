//! Work that takes too long for the event loop. Each piece has its own thread, and
//! there are only ever a few.

use crate::log::log;
use calloop::channel::Sender;

/// What a worker sends back.
pub struct Finished<T> {
    /// The number that the work was started with.
    pub id: u64,
    /// Nothing if the worker panicked.
    pub result: Option<T>,
}

/// Runs `work` on its own thread and sends its result, whatever happens.
pub fn start<T: Send + 'static>(
    sender: &Sender<Finished<T>>,
    id: u64,
    work: impl FnOnce() -> T + Send + 'static,
) {
    let mut guard = Guard {
        sender: sender.clone(),
        id,
        result: None,
    };
    let thread = std::thread::Builder::new().spawn(move || guard.run(work));
    if let Err(error) = thread {
        // Dropping the guard has told the event loop.
        log(&format!("cannot start a worker: {error}"));
    }
}

/// Sends the result when it is dropped, so also after a panic.
struct Guard<T> {
    sender: Sender<Finished<T>>,
    id: u64,
    result: Option<T>,
}

impl<T> Guard<T> {
    fn run(&mut self, work: impl FnOnce() -> T) {
        self.result = Some(work());
    }
}

impl<T> Drop for Guard<T> {
    fn drop(&mut self) {
        let finished = Finished {
            id: self.id,
            result: self.result.take(),
        };
        // Fails only when the event loop has ended.
        let _ = self.sender.send(finished);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_is_a_result_too() {
        let (sender, channel) = calloop::channel::channel();
        start(&sender, 1, || 5);
        let finished = channel.recv().unwrap();
        assert_eq!((finished.id, finished.result), (1, Some(5)));
        start(&sender, 2, || panic!("on purpose"));
        let finished = channel.recv().unwrap();
        assert_eq!((finished.id, finished.result), (2, None));
    }
}
