//! The captures that wait in a corner: what may happen to them, and where they are.
//!
//! Only this decides when a capture is deleted. The daemon does what the effects say.

use crate::config::{self, Corner};
use crate::geometry::{Point, Rect, Size};
use crate::message::{Done, Failure};

pub type CardId = u64;

/// The width of every card, in logical pixels.
pub const WIDTH: i32 = 240;
/// Between the cards and the edges of the monitor.
pub const EDGE: i32 = 16;
const GAP: i32 = 12;
/// The buttons need some height, and a tall window should not fill the screen.
const HEIGHTS: (i32, i32) = (96, 180);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Copy,
    Save,
    Edit,
    Close,
}

/// What goes on with a card for a while.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    /// The editor is open, or its result is being read.
    Edited,
    Dragged,
}

/// What the daemon has to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Has to end in [`Cards::finish`].
    Copy(CardId),
    /// Has to end in [`Cards::finish`].
    Save(CardId),
    /// Open the editor. Has to end in [`Cards::edited`].
    Edit(CardId),
    /// Delete the capture. There is no card for it any more.
    Discard(CardId),
    /// Answer the command that made the capture.
    Reply(CardId, Result<Done, Failure>),
    /// Tell the user about a failure that no command waits for.
    Report(String),
}

#[derive(Clone, Debug)]
struct Card {
    id: CardId,
    picture: Size,
    height: i32,
    /// Of a recording, with how many seconds it has, if that is known.
    video: Option<Option<u32>>,
    /// The monitor of the capture.
    output: String,
    /// Whether the capture is in the waiting folder. Until then nothing can be done
    /// with it.
    is_written: bool,
    /// To do once it is written.
    wanted: Vec<Action>,
    /// Begun and not finished.
    running: Vec<Action>,
    /// The user is done with it. It is out of sight, and ends when nothing is left to do.
    is_leaving: bool,
    /// Until that ends the card can only be closed.
    busy: Option<Busy>,
    /// How often the picture was replaced.
    revision: u32,
    saved: Option<String>,
    owes_reply: bool,
    /// What has failed meanwhile, for that answer.
    failed: Vec<String>,
    /// Since when nothing is left to do, in milliseconds.
    idle_since: Option<u64>,
}

/// Takes what happens and the time, in milliseconds of any clock that never goes back.
#[derive(Debug, Default)]
pub struct Cards {
    /// The oldest first.
    cards: Vec<Card>,
    settings: config::Cards,
}

/// What a monitor shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scene {
    /// The newest first.
    pub cards: Vec<Place>,
    /// Edges of cards that wait out of sight, behind the oldest that is visible.
    pub more: Vec<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub id: CardId,
    /// The size of the whole capture.
    pub picture: Size,
    /// Only compared, so that a card is drawn again when its picture has changed.
    revision: u32,
    /// Of a recording, with how many seconds it has, if that is known.
    pub video: Option<Option<u32>>,
    pub busy: Option<Busy>,
    pub rect: Rect,
}

impl Cards {
    pub fn configure(&mut self, settings: config::Cards) {
        self.settings = settings;
    }

    pub fn corner(&self) -> Corner {
        self.settings.position
    }

    /// Shows a capture that is not in the waiting folder yet. A command waits until it
    /// is, and until `wanted` is done.
    pub fn add(&mut self, id: CardId, size: Size, output: String, wanted: Vec<Action>) {
        self.cards.push(Card {
            is_leaving: self.settings.close_after_use && !wanted.is_empty(),
            wanted,
            owes_reply: true,
            ..Card::new(id, size, output)
        });
    }

    /// Brings back a capture from before a restart. It is older than all others.
    pub fn restore(&mut self, id: CardId, size: Size, output: String, now: u64) {
        let card = Card {
            is_written: true,
            idle_since: Some(now),
            ..Card::new(id, size, output)
        };
        let place = self.cards.partition_point(|other| other.id < id);
        self.cards.insert(place, card);
    }

    /// Says that a card is a recording, and how many seconds that has, if it is known.
    pub fn set_video(&mut self, id: CardId, seconds: Option<u32>) {
        if let Some(card) = self.find(id) {
            card.video = Some(seconds);
        }
    }

    /// The capture is in the waiting folder, or could not be written and is lost. If
    /// there is no card any more, it was closed meanwhile.
    pub fn written(&mut self, id: CardId, result: Result<(), String>, now: u64) -> Vec<Effect> {
        let Some(card) = self.find(id) else {
            return vec![Effect::Discard(id)];
        };
        match result {
            Ok(()) => {
                card.is_written = true;
                self.settle(id, now)
            }
            Err(error) => {
                self.cards.retain(|card| card.id != id);
                let reply = Effect::Reply(id, Err(Failure::Failed(error)));
                vec![Effect::Discard(id), reply]
            }
        }
    }

    /// The user clicked a button.
    pub fn act(&mut self, id: CardId, action: Action, now: u64) -> Vec<Effect> {
        if action == Action::Close {
            return self.close(id, now);
        }
        let hides = self.settings.close_after_use;
        let Some(card) = self.find(id).filter(|card| card.busy.is_none()) else {
            return Vec::new();
        };
        if action == Action::Edit {
            // The editor is only for pictures.
            let begins = card.video.is_none() && card.begin(Busy::Edited);
            return if begins {
                vec![Effect::Edit(id)]
            } else {
                Vec::new()
            };
        }
        // A second click while it happens changes nothing.
        if !card.wanted.contains(&action) && !card.running.contains(&action) {
            card.wanted.push(action);
            card.is_leaving |= hides;
        }
        self.settle(id, now)
    }

    /// The user begins to drag a card. Returns whether that is possible now, and then it
    /// has to end in [`Self::dropped`].
    pub fn drag(&mut self, id: CardId) -> bool {
        self.find(id).is_some_and(|card| card.begin(Busy::Dragged))
    }

    /// The user let go of the card. Another program may have taken the picture.
    pub fn dropped(&mut self, id: CardId, is_taken: bool, now: u64) -> Vec<Effect> {
        let hides = self.settings.close_after_use;
        let is_dragged = |card: &&mut Card| card.busy == Some(Busy::Dragged);
        // An editor from before a restart can have brought another picture meanwhile.
        let Some(card) = self.find(id).filter(is_dragged) else {
            return Vec::new();
        };
        card.busy = None;
        card.idle_since = Some(now);
        if is_taken && hides {
            return self.close(id, now);
        }
        Vec::new()
    }

    /// There is an edited picture, and it is being read. Has to end in [`Self::edited`].
    pub fn hold(&mut self, id: CardId) {
        if let Some(card) = self.find(id) {
            card.busy = Some(Busy::Edited);
            card.idle_since = None;
            // What is being saved or copied is the picture before it, so it has to stay.
            card.is_leaving = false;
        }
    }

    /// The editor is closed. The size is that of a new picture, if there is one.
    pub fn edited(&mut self, id: CardId, size: Option<Size>, now: u64) {
        let Some(card) = self.find(id) else {
            return;
        };
        card.busy = None;
        if card.running.is_empty() {
            card.idle_since = Some(now);
        }
        if let Some(size) = size {
            card.picture = size;
            card.height = height(size);
            card.revision += 1;
        }
    }

    /// Copying or saving is over. The error of a failure brings the card back.
    pub fn finish(
        &mut self,
        id: CardId,
        action: Action,
        result: Result<Option<String>, String>,
        now: u64,
    ) -> Vec<Effect> {
        let Some(card) = self.find(id) else {
            return Vec::new();
        };
        card.running.retain(|&running| running != action);
        let mut effects = Vec::new();
        match result {
            Ok(saved) => card.saved = saved.or(card.saved.take()),
            Err(error) => {
                card.is_leaving = false;
                if card.owes_reply {
                    // The command hears about everything at once.
                    card.failed.push(error);
                } else {
                    effects.push(Effect::Report(error));
                }
            }
        }
        effects.extend(self.settle(id, now));
        effects
    }

    /// Closes every card.
    pub fn clear(&mut self, now: u64) -> Vec<Effect> {
        let ids: Vec<_> = self.cards.iter().map(|card| card.id).collect();
        ids.into_iter().flat_map(|id| self.close(id, now)).collect()
    }

    /// Closes the cards whose time is up.
    pub fn expire(&mut self, now: u64) -> Vec<Effect> {
        let is_over = |card: &&Card| self.expiry(card).is_some_and(|expiry| expiry <= now);
        let late = self.cards.iter().filter(is_over);
        let ids: Vec<_> = late.map(|card| card.id).collect();
        ids.into_iter().flat_map(|id| self.close(id, now)).collect()
    }

    /// When to call [`Self::expire`] next.
    pub fn next_expiry(&self) -> Option<u64> {
        self.cards.iter().filter_map(|c| self.expiry(c)).min()
    }

    fn expiry(&self, card: &Card) -> Option<u64> {
        let timeout = u64::from(self.settings.timeout) * 1000;
        (timeout > 0).then_some(card.idle_since?.saturating_add(timeout))
    }

    fn find(&mut self, id: CardId) -> Option<&mut Card> {
        self.cards.iter_mut().find(|card| card.id == id)
    }

    fn close(&mut self, id: CardId, now: u64) -> Vec<Effect> {
        let Some(card) = self.find(id) else {
            return Vec::new();
        };
        card.is_leaving = true;
        if card.is_written {
            // Goes on with what has begun, and with the card if that fails.
            return self.settle(id, now);
        }
        // Whatever was wanted is dropped with it, which the user asked for.
        let owes_reply = card.owes_reply;
        self.cards.retain(|card| card.id != id);
        let reply = Effect::Reply(id, Ok(Done::default()));
        owes_reply.then_some(reply).into_iter().collect()
    }

    /// Begins what is wanted. When nothing is left to do, answers the command, and ends
    /// the card if the user is done with it.
    fn settle(&mut self, id: CardId, now: u64) -> Vec<Effect> {
        let Some(card) = self.find(id).filter(|card| card.is_written) else {
            return Vec::new();
        };
        let wanted = std::mem::take(&mut card.wanted);
        card.running.extend(&wanted);
        if !card.running.is_empty() {
            card.idle_since = None;
            let begin = |action| match action {
                Action::Copy => Some(Effect::Copy(id)),
                Action::Save => Some(Effect::Save(id)),
                // These never wait.
                Action::Edit | Action::Close => None,
            };
            return wanted.into_iter().filter_map(begin).collect();
        }
        if card.busy.is_none() {
            card.idle_since.get_or_insert(now);
        }
        let mut effects = Vec::new();
        if std::mem::take(&mut card.owes_reply) {
            let saved = card.saved.clone();
            let result = if card.failed.is_empty() {
                Ok(Done { saved })
            } else {
                let mut errors = std::mem::take(&mut card.failed);
                errors.extend(saved.map(|path| format!("saved as {path}")));
                Err(Failure::Failed(errors.join(", ")))
            };
            effects.push(Effect::Reply(id, result));
        }
        if card.is_leaving {
            self.cards.retain(|card| card.id != id);
            effects.push(Effect::Discard(id));
        }
        effects
    }

    /// What a monitor shows in an area as wide as a card with its edges. `outputs` are
    /// all monitors. The first one also has the cards of those that are gone.
    pub fn scene(&self, output: &str, outputs: &[String], height: i32) -> Scene {
        let is_here = |card: &&Card| {
            let is_gone = !outputs.contains(&card.output);
            card.output == output || is_gone && outputs.first().is_some_and(|first| first == output)
        };
        let is_at_top = matches!(self.corner(), Corner::TopLeft | Corner::TopRight);
        let mut scene = Scene::default();
        // From the corner to the nearer edge of the next card.
        let mut distance = EDGE;
        let mut cards = self.cards.iter().rev().filter(|card| !card.is_leaving);
        let mut cards = cards.by_ref().filter(is_here).peekable();
        while let Some(card) = cards.peek() {
            let end = distance + card.height;
            // At least one, even if it is cut.
            let is_full = scene.cards.len() >= self.settings.max_visible;
            if is_full || end + EDGE > height && !scene.cards.is_empty() {
                break;
            }
            let rect = Rect {
                x: EDGE,
                y: if is_at_top { distance } else { height - end },
                width: WIDTH,
                height: card.height,
            };
            scene.cards.push(Place {
                id: card.id,
                picture: card.picture,
                revision: card.revision,
                video: card.video,
                busy: card.busy,
                rect,
            });
            distance = end + GAP;
            cards.next();
        }
        if let Some(oldest) = scene.cards.last() {
            // One edge for each card out of sight, up to two.
            for (_, step) in cards.zip([1, 2]) {
                let (inset, peek) = (step * 8, step * 5);
                scene.more.push(Rect {
                    x: oldest.rect.x + inset,
                    y: oldest.rect.y + if is_at_top { peek } else { -peek },
                    width: oldest.rect.width - 2 * inset,
                    height: oldest.rect.height,
                });
            }
        }
        scene
    }
}

/// How wide a bar at the side of a monitor may be.
const BAR: i32 = 100;

/// The size to scale a picture to, so that it fits into its card. Never larger than it
/// is.
pub fn thumbnail(picture: Size, scale: u32) -> Size {
    let scale = scale.clamp(1, 4);
    let most = |length: i32| u64::from(length.unsigned_abs() * scale);
    let (most_width, most_height) = (most(WIDTH), most(height(picture)));
    let (width, height) = (
        u64::from(picture.width).max(1),
        u64::from(picture.height).max(1),
    );
    // As large as one side allows, or as it is.
    let (width, height) = if width <= most_width && height <= most_height {
        (width, height)
    } else if width * most_height > height * most_width {
        (most_width, height * most_width / width)
    } else {
        (width * most_height / height, most_height)
    };
    let side = |length: u64| u32::try_from(length.max(1)).unwrap_or(1);
    Size {
        width: side(width),
        height: side(height),
    }
}

/// The part of a monitor of that size where cards can be. A bar may keep them away from the
/// edge, but nothing tells how far, so there is room for one.
pub fn strip(corner: Corner, monitor: Size) -> Rect {
    let monitor = monitor.rect();
    let width = WIDTH + 2 * EDGE + BAR;
    let x = match corner {
        Corner::BottomLeft | Corner::TopLeft => 0,
        Corner::BottomRight | Corner::TopRight => monitor.width - width,
    };
    Rect {
        x,
        width,
        ..monitor
    }
}

/// How high the card of a picture is.
fn height(picture: Size) -> i32 {
    let width = i64::from(picture.width).max(1);
    let height = i64::from(WIDTH) * i64::from(picture.height) / width;
    let height = i32::try_from(height).unwrap_or(HEIGHTS.1);
    height.clamp(HEIGHTS.0, HEIGHTS.1)
}

impl Card {
    /// With nothing done yet and nothing to do.
    fn new(id: CardId, size: Size, output: String) -> Self {
        Self {
            id,
            picture: size,
            height: height(size),
            video: None,
            output,
            is_written: false,
            wanted: Vec::new(),
            running: Vec::new(),
            is_leaving: false,
            busy: None,
            revision: 0,
            saved: None,
            owes_reply: false,
            failed: Vec::new(),
            idle_since: None,
        }
    }

    /// Not while its file is still being written or read.
    fn begin(&mut self, what: Busy) -> bool {
        let is_idle = self.is_written && self.wanted.is_empty() && self.running.is_empty();
        if !is_idle || self.is_leaving || self.busy.is_some() {
            return false;
        }
        self.busy = Some(what);
        self.idle_since = None;
        true
    }
}

impl Place {
    /// What can be done with the card.
    pub fn actions(&self) -> &'static [Action] {
        if self.busy.is_some() {
            &[Action::Close]
        } else if self.video.is_some() {
            &[Action::Copy, Action::Save, Action::Close]
        } else {
            &[Action::Copy, Action::Save, Action::Edit, Action::Close]
        }
    }

    /// Where a button is. They show while the pointer is on the card.
    pub fn button(&self, action: Action) -> Rect {
        let Rect {
            x,
            y,
            width,
            height,
        } = self.rect;
        let (x, y, size) = match action {
            Action::Close => (x + 8, y + 8, 24),
            Action::Edit => (x + width - 32, y + 8, 24),
            Action::Copy => (x + width / 2 - 48, y + (height - 40) / 2, 40),
            Action::Save => (x + width / 2 + 8, y + (height - 40) / 2, 40),
        };
        Rect {
            x,
            y,
            width: size,
            height: size,
        }
    }
}

impl Scene {
    /// The card at a point, and the button of it there.
    pub fn hit(&self, point: Point) -> Option<(CardId, Option<Action>)> {
        let card = self.cards.iter().find(|card| card.rect.contains(point))?;
        let is_on = |action: &Action| card.button(*action).contains(point);
        Some((card.id, card.actions().iter().copied().find(is_on)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Size = Size {
        width: 1920,
        height: 1080,
    };

    fn cards(settings: config::Cards, wanted: &[Action]) -> Cards {
        let mut cards = Cards::default();
        cards.configure(settings);
        cards.add(1, SIZE, "A".into(), wanted.to_vec());
        cards
    }

    #[test]
    fn a_recording_cannot_be_edited() {
        let mut cards = cards(keep(), &[]);
        cards.set_video(1, Some(5));
        cards.written(1, Ok(()), 0);
        let scene = cards.scene("A", &["A".into()], 900);
        assert_eq!(scene.cards[0].video, Some(Some(5)));
        assert!(!scene.cards[0].actions().contains(&Action::Edit));
        assert_eq!(cards.act(1, Action::Edit, 1), []);
        assert_eq!(cards.act(1, Action::Copy, 1), [Effect::Copy(1)]);
    }

    #[test]
    fn cards_are_at_their_side() {
        let x = |corner| strip(corner, SIZE).x;
        assert_eq!(
            (x(Corner::TopLeft), x(Corner::BottomRight)),
            (0, 1920 - 372)
        );
    }

    fn keep() -> config::Cards {
        config::Cards {
            close_after_use: false,
            ..Default::default()
        }
    }

    fn ids(cards: &Cards) -> Vec<CardId> {
        let scene = cards.scene("A", &["A".into(), "B".into()], 1000);
        scene.cards.iter().map(|card| card.id).collect()
    }

    fn done(saved: Option<&str>) -> Effect {
        let saved = saved.map(Into::into);
        Effect::Reply(1, Ok(Done { saved }))
    }

    fn failed() -> Failure {
        Failure::Failed("no".into())
    }

    #[test]
    fn a_card_that_is_edited_can_only_be_closed() {
        let settings = config::Cards {
            timeout: 5,
            ..Default::default()
        };
        let mut cards = cards(settings, &[]);
        // Its file is not there yet.
        assert_eq!(cards.act(1, Action::Edit, 0), []);
        cards.written(1, Ok(()), 0);
        assert_eq!(cards.act(1, Action::Edit, 1), [Effect::Edit(1)]);
        for action in [Action::Edit, Action::Copy, Action::Save] {
            assert_eq!(cards.act(1, action, 2), []);
        }
        assert_eq!(cards.next_expiry(), None);
        let place = |cards: &Cards| cards.scene("A", &["A".into()], 900).cards[0];
        let before = place(&cards);
        assert_eq!(before.actions(), [Action::Close]);
        let small = Size {
            width: 1920,
            height: 100,
        };
        cards.edited(1, Some(small), 3);
        let after = place(&cards);
        assert_eq!((after.picture, after.rect.height), (small, HEIGHTS.0));
        assert_ne!(after.revision, before.revision);
        assert_eq!(cards.next_expiry(), Some(5003));
        assert_eq!(cards.act(1, Action::Copy, 4), [Effect::Copy(1)]);
        // Not while it is being copied.
        assert_eq!(cards.act(1, Action::Edit, 4), []);
    }

    #[test]
    fn a_dragged_card_closes_once_it_is_taken() {
        let settings = |close_after_use| config::Cards {
            timeout: 5,
            close_after_use,
            ..Default::default()
        };
        let mut cards = cards(settings(true), &[]);
        // Its file is not there yet.
        assert!(!cards.drag(1));
        cards.written(1, Ok(()), 0);
        assert!(cards.drag(1) && !cards.drag(1));
        assert_eq!(cards.act(1, Action::Save, 1), []);
        assert_eq!(cards.next_expiry(), None);
        assert_eq!(cards.dropped(1, false, 7), []);
        assert_eq!(cards.next_expiry(), Some(5007));
        assert!(cards.drag(1));
        assert_eq!(cards.dropped(1, true, 8), [Effect::Discard(1)]);

        cards.add(2, SIZE, "A".into(), Vec::new());
        cards.configure(settings(false));
        cards.written(2, Ok(()), 9);
        assert!(cards.drag(2));
        assert_eq!(cards.dropped(2, true, 10), []);
        assert_eq!(cards.next_expiry(), Some(5010));
    }

    #[test]
    fn closing_a_card_drops_what_is_edited() {
        let mut cards = cards(keep(), &[]);
        cards.written(1, Ok(()), 0);
        cards.act(1, Action::Edit, 1);
        assert_eq!(cards.act(1, Action::Close, 2), [Effect::Discard(1)]);
        cards.edited(1, Some(SIZE), 3);
        assert!(cards.scene("A", &["A".into()], 900).cards.is_empty());
    }

    #[test]
    fn a_card_shows_before_it_is_written_and_then_waits() {
        let mut cards = cards(Default::default(), &[]);
        assert_eq!(ids(&cards), [1]);
        assert_eq!(cards.written(1, Ok(()), 0), [done(None)]);
        assert_eq!(ids(&cards), [1]);
        assert_eq!(cards.next_expiry(), None);
        assert!(cards.expire(u64::MAX).is_empty());
        assert_eq!(cards.act(1, Action::Close, 0), [Effect::Discard(1)]);
        assert!(ids(&cards).is_empty());
        assert!(cards.act(1, Action::Close, 0).is_empty());
    }

    #[test]
    fn a_capture_that_cannot_be_written_has_no_card() {
        let mut cards = cards(Default::default(), &[]);
        let effects = cards.written(1, Err("no".into()), 0);
        let reply = Effect::Reply(1, Err(failed()));
        assert_eq!(effects, [Effect::Discard(1), reply]);
        assert!(ids(&cards).is_empty());
    }

    #[test]
    fn a_click_before_it_is_written_happens_afterwards() {
        let mut cards = cards(Default::default(), &[]);
        assert!(cards.act(1, Action::Save, 0).is_empty());
        assert!(ids(&cards).is_empty());
        assert!(cards.act(1, Action::Save, 0).is_empty());
        assert_eq!(cards.written(1, Ok(()), 0), [Effect::Save(1)]);
        let effects = cards.finish(1, Action::Save, Ok(Some("a.png".into())), 0);
        assert_eq!(effects, [done(Some("a.png")), Effect::Discard(1)]);
    }

    #[test]
    fn a_command_can_want_both() {
        let mut cards = cards(Default::default(), &[Action::Copy, Action::Save]);
        assert!(ids(&cards).is_empty());
        let effects = cards.written(1, Ok(()), 0);
        assert_eq!(effects, [Effect::Copy(1), Effect::Save(1)]);
        assert!(cards.finish(1, Action::Copy, Ok(None), 0).is_empty());
        let effects = cards.finish(1, Action::Save, Ok(Some("a".into())), 0);
        assert_eq!(effects, [done(Some("a")), Effect::Discard(1)]);
    }

    #[test]
    fn a_command_that_wants_both_takes_the_results_in_any_order() {
        let mut cards = cards(keep(), &[Action::Copy, Action::Save]);
        cards.written(1, Ok(()), 0);
        assert!(
            cards
                .finish(1, Action::Save, Ok(Some("a".into())), 0)
                .is_empty()
        );
        let effects = cards.finish(1, Action::Copy, Ok(None), 0);
        assert_eq!(effects, [done(Some("a"))]);
        assert_eq!(ids(&cards), [1]);
    }

    #[test]
    fn a_command_hears_what_failed_and_what_was_saved() {
        let mut cards = Cards::default();
        let size = Size {
            width: 9,
            height: 9,
        };
        cards.add(1, size, "A".into(), vec![Action::Copy, Action::Save]);
        cards.written(1, Ok(()), 0);
        assert!(
            cards
                .finish(1, Action::Copy, Err("no".into()), 0)
                .is_empty()
        );
        let saved = Ok(Some("/a.png".into()));
        let error = Failure::Failed("no, saved as /a.png".into());
        assert_eq!(
            cards.finish(1, Action::Save, saved, 0),
            [Effect::Reply(1, Err(error))]
        );
        // The capture is still there to copy.
        assert_eq!(cards.act(1, Action::Copy, 0), [Effect::Copy(1)]);
    }

    #[test]
    fn a_failure_brings_the_card_back() {
        let mut cards = cards(Default::default(), &[Action::Save]);
        cards.written(1, Ok(()), 0);
        let effects = cards.finish(1, Action::Save, Err("no".into()), 0);
        assert_eq!(effects, [Effect::Reply(1, Err(failed()))]);
        assert_eq!(ids(&cards), [1]);
        // Now nobody waits, and even closing it meanwhile does not lose it.
        assert_eq!(cards.act(1, Action::Save, 0), [Effect::Save(1)]);
        assert!(cards.act(1, Action::Close, 0).is_empty());
        assert!(ids(&cards).is_empty());
        let effects = cards.finish(1, Action::Save, Err("no".into()), 0);
        assert_eq!(effects, [Effect::Report("no".into())]);
        assert_eq!(ids(&cards), [1]);
    }

    #[test]
    fn closing_it_before_it_is_written_drops_it() {
        let mut cards = cards(Default::default(), &[Action::Save]);
        assert_eq!(cards.clear(0), [done(None)]);
        assert_eq!(cards.written(1, Ok(()), 0), [Effect::Discard(1)]);
    }

    #[test]
    fn cards_time_out_when_nothing_is_left_to_do() {
        let settings = config::Cards {
            timeout: 2,
            ..keep()
        };
        let mut cards = cards(settings, &[]);
        assert_eq!(cards.next_expiry(), None);
        cards.written(1, Ok(()), 1000);
        assert_eq!(cards.next_expiry(), Some(3000));
        assert!(cards.expire(2999).is_empty());
        cards.act(1, Action::Save, 2000);
        assert_eq!(cards.next_expiry(), None);
        assert!(cards.expire(9000).is_empty());
        cards.finish(1, Action::Save, Ok(None), 9000);
        assert!(cards.expire(10_999).is_empty());
        assert_eq!(cards.expire(11_000), [Effect::Discard(1)]);
    }

    /// Tries every order of events and checks what the documents promise.
    #[test]
    fn nothing_is_deleted_unless_it_was_closed_or_used() {
        #[derive(Clone, Copy, Debug)]
        enum Event {
            Written(bool),
            Act(Action),
            Finish(Action, bool),
            Clear,
            Expire,
            Hold,
            Edited(bool),
            Drag,
            Dropped(bool),
        }
        use Event::*;
        let events = [
            Written(true),
            Written(false),
            Act(Action::Copy),
            Act(Action::Save),
            Act(Action::Close),
            Finish(Action::Copy, true),
            Finish(Action::Copy, false),
            Finish(Action::Save, true),
            Finish(Action::Save, false),
            Clear,
            Expire,
            Act(Action::Edit),
            Hold,
            Edited(true),
            Edited(false),
            Drag,
            Dropped(true),
            Dropped(false),
        ];
        let count = events.len();
        for order in 0..count.pow(5) * 2 {
            let mut settings = keep();
            settings.close_after_use = order % 2 == 0;
            settings.timeout = 1;
            let hides = settings.close_after_use;
            let mut cards = cards(settings, &[]);
            let (mut written, mut asked, mut replies, mut discards) = (false, false, 0, 0);
            let mut running = Vec::new();
            // Those of them that are about a picture before the last.
            let mut old = Vec::new();
            let (mut is_editing, mut is_dragged) = (false, false);
            let mut order = order / 2;
            for _ in 0..5 {
                let event = events[order % count];
                order /= count;
                let result = |is_ok: bool| if is_ok { Ok(None) } else { Err("no".into()) };
                let effects = match event {
                    Written(is_ok) if !written => {
                        written = true;
                        asked |= !is_ok;
                        cards.written(1, result(is_ok).map(|_| ()), 0)
                    }
                    Finish(action, is_ok) if running.contains(&action) => {
                        running.retain(|&a| a != action);
                        asked |= is_ok && hides && !old.contains(&action);
                        old.retain(|&a| a != action);
                        cards.finish(1, action, result(is_ok), 0)
                    }
                    Act(action) => {
                        asked |= action == Action::Close;
                        cards.act(1, action, 0)
                    }
                    Clear => {
                        asked = true;
                        cards.clear(0)
                    }
                    Expire => {
                        // Only if nothing is under way.
                        let is_idle = cards.next_expiry().is_some();
                        assert!(!is_idle || (written && running.is_empty()));
                        assert!(!is_idle || !(is_editing || is_dragged));
                        asked |= is_idle;
                        cards.expire(u64::MAX)
                    }
                    // An editor from before a restart does so without being asked.
                    Hold if written => {
                        (old, is_editing, is_dragged) = (running.clone(), true, false);
                        cards.hold(1);
                        Vec::new()
                    }
                    Edited(is_ok) if is_editing => {
                        is_editing = false;
                        cards.edited(1, is_ok.then_some(SIZE), 0);
                        Vec::new()
                    }
                    Drag => {
                        if cards.drag(1) {
                            assert!(written && running.is_empty() && !is_editing && !is_dragged);
                            is_dragged = true;
                        }
                        Vec::new()
                    }
                    Dropped(is_taken) if is_dragged => {
                        is_dragged = false;
                        asked |= is_taken && hides;
                        cards.dropped(1, is_taken, 0)
                    }
                    // Nothing is dragged any more, so it does nothing.
                    Dropped(is_taken) => cards.dropped(1, is_taken, 0),
                    // Cannot happen.
                    Hold | Edited(_) | Written(_) | Finish(..) => continue,
                };
                for effect in effects {
                    match effect {
                        Effect::Copy(1) => running.push(Action::Copy),
                        Effect::Save(1) => running.push(Action::Save),
                        Effect::Edit(1) => {
                            assert!(written && running.is_empty() && !is_editing && !is_dragged);
                            is_editing = true;
                        }
                        Effect::Reply(1, _) => replies += 1,
                        Effect::Discard(1) => {
                            assert!(asked && written && running.is_empty());
                            discards += 1;
                        }
                        Effect::Report(_) => assert_eq!(replies, 1),
                        other => panic!("{other:?}"),
                    }
                }
            }
            assert!(replies <= 1 && discards <= 1);
            // Whatever is left can still be reached.
            assert!(discards == 1 || !cards.cards.is_empty() || !written);
        }
    }

    #[test]
    fn restored_cards_are_older_than_new_ones() {
        let mut cards = Cards::default();
        cards.add(7, SIZE, "A".into(), Vec::new());
        cards.restore(3, SIZE, "A".into(), 0);
        cards.restore(5, SIZE, "gone".into(), 0);
        assert_eq!(ids(&cards), [7, 5, 3]);
        assert_eq!(cards.act(3, Action::Close, 0), [Effect::Discard(3)]);
    }

    #[test]
    fn the_newest_is_nearest_to_the_corner() {
        let mut cards = cards(Default::default(), &[]);
        for id in 2..=9 {
            cards.add(id, SIZE, "A".into(), Vec::new());
        }
        let here = ["A".to_string()];
        let scene = cards.scene("A", &here, 1000);
        let ids: Vec<_> = scene.cards.iter().map(|card| card.id).collect();
        assert_eq!(ids, [9, 8, 7, 6, 5]);
        assert_eq!(scene.cards[0].rect.y + scene.cards[0].rect.height, 984);
        assert!(scene.cards[1].rect.y < scene.cards[0].rect.y);
        assert_eq!(scene.more.len(), 2);
        assert!(scene.more[0].y < scene.cards[4].rect.y);
        // Only as many as there is room for, but always one.
        assert_eq!(cards.scene("A", &here, 400).cards.len(), 2);
        assert_eq!(cards.scene("A", &here, 50).cards.len(), 1);
        for (position, is_top) in [(Corner::TopLeft, true), (Corner::BottomRight, false)] {
            cards.configure(config::Cards {
                position,
                ..Default::default()
            });
            let first = cards.scene("A", &here, 1000).cards[0].rect;
            assert_eq!(first.y == EDGE, is_top);
        }
    }

    #[test]
    fn cards_of_a_monitor_that_is_gone_show_on_another() {
        let cards = cards(Default::default(), &[]);
        let count = |output: &str, outputs: &[&str]| {
            let outputs: Vec<_> = outputs.iter().map(ToString::to_string).collect();
            cards.scene(output, &outputs, 1000).cards.len()
        };
        assert_eq!(count("A", &["B", "A"]), 1);
        assert_eq!(count("B", &["B", "A"]), 0);
        assert_eq!(count("B", &["B", "C"]), 1);
        assert_eq!(count("C", &["B", "C"]), 0);
    }

    #[test]
    fn buttons_are_on_their_card_and_apart() {
        let mut cards = cards(Default::default(), &[]);
        let flat = Size {
            width: 5120,
            height: 100,
        };
        cards.add(2, flat, "A".into(), Vec::new());
        let scene = cards.scene("A", &["A".into()], 1000);
        for card in &scene.cards {
            for &action in card.actions() {
                let button = card.button(action);
                let is_hit =
                    |&&other: &&Action| !card.button(other).intersection(button).is_empty();
                assert_eq!(card.actions().iter().filter(is_hit).count(), 1);
                assert_eq!(button.intersection(card.rect), button);
                let middle = Point {
                    x: button.x + button.width / 2,
                    y: button.y + button.height / 2,
                };
                assert_eq!(scene.hit(middle), Some((card.id, Some(action))));
            }
            let Rect { x, y, .. } = card.rect;
            assert_eq!(scene.hit(Point { x, y }), Some((card.id, None)));
            assert_eq!(scene.hit(Point { x: x - 1, y }), None);
        }
    }

    #[test]
    fn thumbnails_fit_and_keep_their_shape() {
        let size = |width, height| Size { width, height };
        assert_eq!(thumbnail(size(5120, 1440), 1), size(240, 67));
        assert_eq!(thumbnail(size(5120, 1440), 2), size(480, 135));
        assert_eq!(thumbnail(size(1080, 1920), 1), size(101, 180));
        assert_eq!(thumbnail(size(30, 20), 2), size(30, 20));
        assert_eq!(thumbnail(size(100_000, 1), 1), size(240, 1));
        assert_eq!(thumbnail(size(1, 100_000), 1), size(1, 180));
    }
}
