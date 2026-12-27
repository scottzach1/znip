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
    Hide,
}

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
            tool: Tool::Crop,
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

    /// Also of what is being typed.
    pub fn set_colour(&mut self, colour: Colour) {
        self.colour = colour;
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
        if self.tool != Tool::Text {
            self.start = Some(at);
        } else if !was_typing {
            // Otherwise the click has only ended the text before it.
            self.active = Some(self.edit(Shape::Text(at, String::new())));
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
            Tool::Text => return,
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
            if edit.is_visible() {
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
