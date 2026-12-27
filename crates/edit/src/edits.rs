//! What the user does to a picture, without a window. Everything is in pixels of the
//! picture before it was cropped, so cropping moves nothing.

use tiny_skia::Point;
use znip_core::geometry::{self, Rect, Size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Crop,
    Arrow,
    Box,
    Text,
    Number,
    Hide,
}

/// What fits into the circle.
const MAX_NUMBER: u32 = 999;

/// Red, green and blue.
pub type Colour = [u8; 3];

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Crop(Rect),
    /// From its end to its tip.
    Arrow(Point, Point),
    /// Between two corners.
    Box(Point, Point),
    /// From the middle of its left edge.
    Text(Point, String),
    /// In a circle around this place.
    Number(Point, u32),
    Hide(Rect),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub shape: Shape,
    pub colour: Colour,
    /// How thick lines are. Text goes by it too.
    pub width: f32,
}

#[derive(Clone)]
pub struct Edits {
    size: Size,
    finished: Vec<Edit>,
    /// What is being drawn or typed.
    active: Option<Edit>,
    start: Option<Point>,
    tool: Tool,
    colour: Colour,
    /// Something has to be drawn again.
    has_changed: bool,
}

impl Edits {
    pub fn new(size: Size, colour: Colour) -> Self {
        Self {
            size,
            finished: Vec::new(),
            active: None,
            start: None,
            tool: Tool::Arrow,
            colour,
            has_changed: true,
        }
    }

    pub fn finished(&self) -> &[Edit] {
        &self.finished
    }

    pub fn active(&self) -> Option<&Edit> {
        self.active.as_ref()
    }

    pub fn tool(&self) -> Tool {
        self.tool
    }

    pub fn is_typing(&self) -> bool {
        let shape = self.active.as_ref().map(|edit| &edit.shape);
        matches!(shape, Some(Shape::Text(..)))
    }

    /// The part of the picture that is left.
    pub fn area(&self) -> Rect {
        let crop = self
            .finished
            .iter()
            .rev()
            .find_map(|edit| match edit.shape {
                Shape::Crop(rect) => Some(rect),
                _ => None,
            });
        crop.unwrap_or(self.size.rect())
    }

    pub fn colour(&self) -> Colour {
        self.colour
    }

    /// Also of what is being drawn or typed, but not of a number that is already there.
    pub fn set_colour(&mut self, colour: Colour) {
        self.colour = colour;
        if self.has_active_number() {
            self.finish();
        }
        if let Some(edit) = &mut self.active {
            edit.colour = colour;
            self.has_changed = true;
        }
    }

    /// Whether something changed since this was last asked.
    pub fn take_change(&mut self) -> bool {
        std::mem::take(&mut self.has_changed)
    }

    /// Ends what is being typed too.
    pub fn choose(&mut self, tool: Tool) {
        self.finish();
        self.tool = tool;
    }

    /// A drag that leaves the picture ends at its edge.
    fn inside(&self, at: Point) -> Point {
        let Rect {
            x,
            y,
            width,
            height,
        } = self.area();
        let (x, y) = (x as f32, y as f32);
        Point::from_xy(
            at.x.clamp(x, x + width as f32),
            at.y.clamp(y, y + height as f32),
        )
    }

    pub fn press(&mut self, at: Point) {
        let at = self.inside(at);
        let was_typing = self.is_typing();
        self.finish();
        match self.tool {
            // The click has only ended the text before it.
            Tool::Text if was_typing => return,
            Tool::Text => self.active = Some(self.edit(Shape::Text(at, String::new()))),
            Tool::Number => {
                let last = self.last_number().and_then(Edit::number);
                let new = self.new_number(at, last.unwrap_or(0));
                // Another one there would have the same place.
                let near = new.place().unwrap_or(at);
                let old = self.number_at(at).or_else(|| self.number_at(near));
                self.active = Some(old.unwrap_or(new));
                self.count(1);
            }
            _ => {
                self.start = Some(at);
                return;
            }
        }
        self.has_changed = true;
    }

    /// Changes the number at this place, or else the one that was placed last.
    pub fn scroll(&mut self, at: Point, steps: i32) {
        if self.tool != Tool::Number || steps == 0 {
            return;
        }
        let active = self.active.as_ref();
        if !active.is_some_and(|edit| edit.is_number_at(at)) {
            let there = self.number_at(at);
            if there.is_some() || self.active.is_none() {
                self.finish();
                self.active = there.or_else(|| self.last_number().cloned());
            }
        }
        self.count(steps);
    }

    /// It is there already, unlike what is being drawn or typed, but may still be changed.
    pub fn has_active_number(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|edit| edit.number().is_some())
    }

    fn last_number(&self) -> Option<&Edit> {
        let mut numbers = self.finished.iter().rev();
        numbers.find(|edit| edit.number().is_some())
    }

    /// A copy of the number that is seen there. It covers the old one, which undo shows again.
    fn number_at(&self, at: Point) -> Option<Edit> {
        let mut numbers = self.finished.iter().rev();
        numbers.find(|edit| edit.is_number_at(at)).cloned()
    }

    /// Not so near to the edge that a part of the circle is missing, if there is room.
    fn new_number(&self, at: Point, number: u32) -> Edit {
        let mut edit = self.edit(Shape::Number(at, number));
        let area = self.area();
        let inside = |at: f32, start: i32, length: i32| {
            let (start, length) = (start as f32, length as f32);
            let room = (edit.radius() + edit.width).min(length / 2.0);
            at.clamp(start + room, start + length - room)
        };
        let x = inside(at.x, area.x, area.width);
        let y = inside(at.y, area.y, area.height);
        edit.shape = Shape::Number(Point::from_xy(x, y), number);
        edit
    }

    /// All that can be seen. A number that was changed is there once more, on top of the old.
    pub fn shown(&self) -> impl Iterator<Item = &Edit> {
        self.finished
            .iter()
            .enumerate()
            .filter_map(|(index, edit)| {
                let mut later = self.finished[index + 1..].iter().chain(&self.active);
                (!later.any(|later| later.covers(edit))).then_some(edit)
            })
    }

    fn count(&mut self, steps: i32) {
        if let Some(Shape::Number(_, number)) = self.active.as_mut().map(|edit| &mut edit.shape) {
            *number = number.saturating_add_signed(steps).min(MAX_NUMBER);
            self.has_changed = true;
        }
    }

    pub fn drag(&mut self, to: Point) {
        let Some(from) = self.start else {
            return;
        };
        let to = self.inside(to);
        let shape = match self.tool {
            Tool::Crop => Shape::Crop(self.pixels(from, to)),
            Tool::Hide => Shape::Hide(self.pixels(from, to)),
            Tool::Arrow => Shape::Arrow(from, to),
            Tool::Box => Shape::Box(from, to),
            Tool::Text | Tool::Number => return,
        };
        self.active = Some(self.edit(shape));
        self.has_changed = true;
    }

    pub fn release(&mut self) {
        if self.start.is_some() {
            self.finish();
        }
    }

    /// Adds what was typed.
    pub fn write(&mut self, more: &str) {
        if let Some(text) = self.text() {
            text.extend(more.chars().filter(|letter| !letter.is_control()));
        }
    }

    pub fn delete_letter(&mut self) {
        if let Some(text) = self.text() {
            text.pop();
        }
    }

    /// To change it.
    fn text(&mut self) -> Option<&mut String> {
        match &mut self.active.as_mut()?.shape {
            Shape::Text(_, text) => {
                self.has_changed = true;
                Some(text)
            }
            _ => None,
        }
    }

    /// Keeps what is being drawn or typed, unless there is nothing to see of it.
    pub fn finish(&mut self) {
        self.start = None;
        if let Some(edit) = self.active.take() {
            self.has_changed = true;
            // Counting up and down again has changed nothing.
            let is_same = match edit.shape {
                Shape::Number(at, _) => self.number_at(at).as_ref() == Some(&edit),
                _ => false,
            };
            if edit.is_visible() && !is_same {
                self.finished.push(edit);
            }
        }
    }

    /// Drops what is being drawn or typed. Returns whether there was anything.
    pub fn cancel(&mut self) -> bool {
        self.start = None;
        let was_active = self.active.take().is_some();
        self.has_changed |= was_active;
        was_active
    }

    /// Takes back the last step. Returns whether there was any.
    pub fn undo(&mut self) -> bool {
        if self.has_active_number() {
            // It is no step if nothing about it has changed.
            self.finish();
        }
        let has_undone = self.cancel() || self.finished.pop().is_some();
        self.has_changed |= has_undone;
        has_undone
    }

    fn edit(&self, shape: Shape) -> Edit {
        let Rect { width, height, .. } = self.area();
        Edit {
            shape,
            colour: self.colour,
            // Else it would be too thin where a large picture is made to fit a window.
            width: (width.min(height) as f32 / 170.0).clamp(3.0, 10.0),
        }
    }

    /// Every pixel that a drag touches, of those that are left.
    fn pixels(&self, from: Point, to: Point) -> Rect {
        let pixel = |at: Point| geometry::Point {
            x: at.x.floor() as i32,
            y: at.y.floor() as i32,
        };
        Rect::between(pixel(from), pixel(to)).intersection(self.area())
    }
}

impl Edit {
    pub fn number(&self) -> Option<u32> {
        match self.shape {
            Shape::Number(_, number) => Some(number),
            _ => None,
        }
    }

    /// The middle of a number.
    fn place(&self) -> Option<Point> {
        match self.shape {
            Shape::Number(at, _) => Some(at),
            _ => None,
        }
    }

    /// Of the circle around a number.
    pub fn radius(&self) -> f32 {
        self.width * 5.5
    }

    /// Whether it is the same number after a change.
    fn covers(&self, old: &Self) -> bool {
        match (&self.shape, &old.shape) {
            (Shape::Number(at, _), Shape::Number(old_at, _)) => {
                at == old_at && self.width == old.width
            }
            _ => false,
        }
    }

    fn is_number_at(&self, place: Point) -> bool {
        matches!(self.shape, Shape::Number(at, _) if at.distance(place) <= self.radius())
    }

    /// Whether it is more than a click.
    fn is_visible(&self) -> bool {
        let is_long = |length: f32| length > self.width;
        match &self.shape {
            Shape::Crop(rect) => is_long(rect.width as f32) && is_long(rect.height as f32),
            Shape::Hide(rect) => {
                !rect.is_empty() && (is_long(rect.width as f32) || is_long(rect.height as f32))
            }
            Shape::Arrow(from, to) | Shape::Box(from, to) => is_long(from.distance(*to)),
            Shape::Text(_, text) => !text.trim().is_empty(),
            Shape::Number(..) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Colour = [255, 0, 0];

    fn at(x: f32, y: f32) -> Point {
        Point::from_xy(x, y)
    }

    fn edits() -> Edits {
        let size = Size {
            width: 400,
            height: 300,
        };
        Edits::new(size, RED)
    }

    fn drag(edits: &mut Edits, tool: Tool, from: Point, to: Point) {
        edits.choose(tool);
        edits.press(from);
        edits.drag(to);
        edits.release();
    }

    #[test]
    fn a_crop_can_be_cropped_and_undone() {
        let mut edits = edits();
        let whole = edits.area();
        drag(&mut edits, Tool::Crop, at(100.5, 50.0), at(299.9, 149.0));
        let first = edits.area();
        assert_eq!(
            (first.x, first.y, first.width, first.height),
            (100, 50, 200, 100)
        );
        // It ends where the picture does now.
        drag(&mut edits, Tool::Crop, at(150.0, 0.0), at(1e9, 99.0));
        let second = edits.area();
        assert_eq!(
            (second.x, second.y, second.width, second.height),
            (150, 50, 150, 50)
        );
        // Clicks and lines are none, nor is what is outside.
        drag(&mut edits, Tool::Crop, at(160.0, 60.0), at(161.0, 61.0));
        drag(&mut edits, Tool::Crop, at(160.0, 60.0), at(260.0, 60.0));
        drag(&mut edits, Tool::Crop, at(0.0, 0.0), at(40.0, 40.0));
        assert_eq!(edits.area(), second);
        assert!(edits.undo());
        assert_eq!(edits.area(), first);
        assert!(edits.undo());
        assert_eq!(edits.area(), whole);
        assert!(!edits.undo());
    }

    #[test]
    fn text_is_typed_until_it_is_finished() {
        let mut edits = edits();
        edits.write("no");
        edits.choose(Tool::Text);
        edits.press(at(10.0, 10.0));
        edits.release();
        edits.write("a\nbé");
        edits.delete_letter();
        assert!(edits.is_typing());
        // The click ends it, and only the next one begins another.
        edits.press(at(50.0, 50.0));
        assert!(!edits.is_typing());
        let shape = Shape::Text(at(10.0, 10.0), "ab".into());
        assert_eq!(edits.finished()[0].shape, shape);
        edits.press(at(50.0, 50.0));
        edits.write("x");
        // Taking a step back while typing only drops that.
        assert!(edits.undo());
        assert_eq!(edits.finished().len(), 1);
        edits.press(at(50.0, 50.0));
        edits.write("  ");
        edits.choose(Tool::Arrow);
        assert_eq!(edits.finished().len(), 1);
    }

    #[test]
    fn numbers_go_on_from_the_last_one() {
        let mut edits = edits();
        let seen = |edits: &Edits| {
            let active = edits.active().and_then(Edit::number);
            let finished = edits.finished().iter().filter_map(Edit::number);
            finished.chain(active).collect::<Vec<_>>()
        };
        edits.choose(Tool::Number);
        edits.scroll(at(50.0, 50.0), 3);
        assert!(seen(&edits).is_empty());
        for x in [50.0, 150.0] {
            edits.press(at(x, 50.0));
            edits.release();
        }
        assert_eq!(seen(&edits), [1, 2]);
        // Beside every number, it is for the last one.
        edits.scroll(at(150.0, 200.0), 11);
        assert_eq!(seen(&edits), [1, 13]);
        edits.press(at(250.0, 50.0));
        assert_eq!(seen(&edits), [1, 13, 14]);
        // Clicking near the middle of one counts on, in the same place.
        edits.press(at(55.0, 48.0));
        edits.press(at(50.0, 50.0));
        assert_eq!(seen(&edits), [1, 13, 14, 2, 3]);
        let same = &edits.finished()[0].shape;
        assert_eq!(*same, Shape::Number(at(50.0, 50.0), 1));
        let last = edits.active().map(|edit| &edit.shape);
        assert_eq!(last, Some(&Shape::Number(at(50.0, 50.0), 3)));
        edits.undo();
        assert_eq!(seen(&edits), [1, 13, 14, 2]);
        edits.scroll(at(150.0, 50.0), -20);
        assert_eq!(seen(&edits), [1, 13, 14, 2, 0]);
        edits.scroll(at(150.0, 50.0), i32::MAX);
        assert_eq!(seen(&edits).last(), Some(&MAX_NUMBER));
        // Other tools leave them alone.
        edits.choose(Tool::Arrow);
        let before = seen(&edits);
        edits.scroll(at(150.0, 50.0), 1);
        edits.press(at(50.0, 50.0));
        edits.release();
        assert_eq!(seen(&edits), before);
    }

    #[test]
    fn a_number_is_changed_without_a_trace() {
        let mut edits = edits();
        edits.choose(Tool::Number);
        for x in [50.0, 150.0] {
            edits.press(at(x, 50.0));
        }
        let first = at(50.0, 50.0);
        // Up and down again is no step to take back.
        edits.scroll(first, 1);
        edits.scroll(first, -1);
        edits.finish();
        assert_eq!(edits.finished().len(), 2);
        edits.scroll(first, 1);
        edits.scroll(first, -1);
        assert!(edits.undo());
        assert_eq!(edits.finished().len(), 1);
        edits.press(at(150.0, 50.0));
        // Only the last of them is drawn, and the others are for undo.
        edits.press(first);
        assert_eq!(edits.shown().count(), 1);
        edits.press(first);
        edits.finish();
        let shown = |edits: &Edits| edits.shown().filter_map(Edit::number).collect::<Vec<_>>();
        assert_eq!(shown(&edits), [2, 3]);
        edits.undo();
        edits.undo();
        assert_eq!(shown(&edits), [1, 2]);
        // It cannot count further than this.
        edits.scroll(first, 2000);
        edits.press(first);
        edits.press(first);
        edits.finish();
        assert_eq!(edits.finished().len(), 3);
    }

    #[test]
    fn a_number_keeps_its_colour_and_all_of_its_circle() {
        let mut edits = edits();
        edits.choose(Tool::Number);
        edits.press(at(-50.0, 299.0));
        edits.set_colour([0, 255, 0]);
        edits.press(at(200.0, 150.0));
        edits.finish();
        let colours: Vec<_> = edits.finished().iter().map(|edit| edit.colour).collect();
        assert_eq!(colours, [RED, [0, 255, 0]]);
        let corner = &edits.finished()[0];
        let Shape::Number(place, _) = corner.shape else {
            panic!("no number");
        };
        assert!(place.x > corner.radius() && place.y < 300.0 - corner.radius());
        // The same click again is for the same number, and scrolling beside all for the last.
        edits.press(at(-50.0, 299.0));
        edits.finish();
        edits.scroll(at(300.0, 20.0), 5);
        edits.finish();
        let shown: Vec<_> = edits.shown().filter_map(Edit::number).collect();
        assert_eq!(shown, [2, 7]);
        // Where there is no room for it, it is in the middle.
        drag(&mut edits, Tool::Crop, at(100.0, 100.0), at(109.0, 109.0));
        edits.choose(Tool::Number);
        edits.press(at(100.0, 100.0));
        let last = edits.active().map(|edit| &edit.shape);
        assert_eq!(last, Some(&Shape::Number(at(105.0, 105.0), 8)));
    }

    #[test]
    fn only_what_can_be_seen_is_a_change() {
        let mut edits = edits();
        assert!(edits.take_change());
        edits.choose(Tool::Arrow);
        edits.write("no");
        edits.delete_letter();
        edits.finish();
        assert!(!edits.cancel() && !edits.undo());
        edits.press(at(10.0, 10.0));
        edits.release();
        assert!(!edits.take_change());
        edits.press(at(10.0, 10.0));
        edits.drag(at(90.0, 90.0));
        assert!(edits.take_change());
        edits.release();
        assert!(edits.take_change());
        edits.undo();
        assert!(edits.take_change());
        // One that is too short was in sight until now.
        edits.press(at(10.0, 10.0));
        edits.drag(at(11.0, 10.0));
        assert!(edits.take_change());
        edits.release();
        assert!(edits.take_change());
        assert!(edits.finished().is_empty());
        edits.choose(Tool::Text);
        edits.press(at(10.0, 10.0));
        assert!(edits.take_change());
        edits.write("a");
        assert!(edits.take_change());
        edits.delete_letter();
        assert!(edits.take_change());
        edits.cancel();
        assert!(edits.take_change());
    }

    #[test]
    fn a_drag_can_be_cancelled() {
        let mut edits = edits();
        edits.choose(Tool::Box);
        edits.press(at(10.0, 10.0));
        edits.drag(at(90.0, 90.0));
        assert!(edits.active().is_some());
        assert!(edits.cancel());
        edits.drag(at(95.0, 95.0));
        edits.release();
        assert!(edits.active().is_none() && edits.finished().is_empty());
        assert!(!edits.cancel());
    }
}
