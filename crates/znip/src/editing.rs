//! A card while its editor is open, and what comes back from it.

use crate::daemon::{App, Output, Task};
use crate::log::log;
use crate::programs;
use crate::store::Version;
use znip_core::cards::{self, CardId};
use znip_core::geometry::Size;
use znip_core::picture::Picture;

impl App {
    /// Opens the editor for a card.
    pub fn edit(&mut self, card: CardId) {
        let started = self.folder.check_room().and_then(|()| {
            let (capture, result) = (self.folder.picture(card), self.folder.result(card));
            programs::editor(&capture, &result, &self.socket)
        });
        let mut editor = match started {
            Ok(editor) => editor,
            Err(error) => {
                programs::notify(&error);
                self.cards.edited(card, None, self.now());
                return;
            }
        };
        let number = self.new_id();
        self.editors.insert(card, (number, editor.stdin.take()));
        self.begin(Task::Edit(card, number), move || {
            Output::Closed(programs::wait_for_editor(editor))
        });
    }

    pub fn on_editor_closed(&mut self, card: CardId, number: u64, result: Result<(), String>) {
        let own = self.editors.get(&card).map(|(own, _)| *own);
        if own.is_some_and(|own| own != number) {
            return;
        }
        self.editors.remove(&card);
        // Also takes away the result of a card that was closed meanwhile.
        let is_new = self.replace(card);
        if own.is_none() || is_new {
            return;
        }
        if let Err(error) = result {
            let error = format!("the editor failed, and the capture is as it was: {error}");
            log(&error);
            programs::notify(&error);
        }
        self.cards.edited(card, None, self.now());
    }

    /// Takes what an editor made for a card. Returns whether there is something.
    pub fn replace(&mut self, card: CardId) -> bool {
        // One that is not read yet is looked at again after that.
        let Some(version) = self.folder.result_version(card) else {
            return false;
        };
        if self.finding.contains(&card) {
            return false;
        }
        if !self.about.contains_key(&card) {
            let _ = std::fs::remove_file(self.folder.result(card));
            return false;
        }
        // When it ends, it sees that there is another.
        if self.is_replacing(card) {
            return true;
        }
        self.cards.hold(card);
        let folder = self.folder.clone();
        let scale = self.wayland.largest_scale();
        self.begin(Task::Replace(card, version), move || {
            Output::Edited(folder.read_result(card, version).map(|picture| {
                let small = picture.shrink(cards::thumbnail(picture.size, scale));
                (picture.size, small)
            }))
        });
        true
    }

    fn is_replacing(&self, card: CardId) -> bool {
        let is_own = |task: &Task| matches!(task, Task::Replace(own, _) if *own == card);
        self.tasks.values().any(is_own)
    }

    pub fn on_edited(
        &mut self,
        card: CardId,
        version: Version,
        result: Result<(Size, Picture), String>,
    ) {
        // Another editor may have finished meanwhile, or the card was closed.
        if !self.about.contains_key(&card) || self.folder.result_version(card) != Some(version) {
            if !self.replace(card) {
                self.cards.edited(card, None, self.now());
            }
            return;
        }
        let kept = result.and_then(|edited| self.folder.replace(card).map(|()| edited));
        let size = match kept {
            Ok((size, thumbnail)) => {
                self.pictures.insert(card, thumbnail);
                Some(size)
            }
            Err(error) => {
                let _ = std::fs::remove_file(self.folder.result(card));
                programs::notify(&error);
                None
            }
        };
        self.cards.edited(card, size, self.now());
    }
}
