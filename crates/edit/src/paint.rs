//! Drawing edits. The window and the file are drawn by the same code, so what is shown is
//! what is kept.

use crate::edits::{Edit, Edits, Shape};
use skrifa::instance::{LocationRef, Size as FontSize};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, MetadataProvider};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Point, Rect, Stroke,
    Transform,
};
use znip_core::geometry::{self, Size};
use znip_core::picture::Picture;

/// Also for the buttons. Has Latin, Greek, Cyrillic and Hebrew letters.
pub const FONT: &[u8] = include_bytes!("LiberationSans-Bold.ttf");

/// The picture with all that is finished.
pub fn finish(picture: &Picture, edits: &Edits) -> Option<Picture> {
    let area = edits.area();
    let mut target = pixmap(&picture.crop(area))?;
    for edit in edits.shown() {
        draw(&mut target, edit, view(area, 1.0));
    }
    let size = Size {
        width: target.width(),
        height: target.height(),
    };
    let pixels = target.data().as_chunks::<4>().0;
    let rgb = pixels.iter().flat_map(|&[r, g, b, _]| [r, g, b]);
    Some(Picture {
        size,
        rgb: rgb.collect(),
    })
}

/// Shows a part of the picture with this many pixels for each of its own.
pub fn view(area: geometry::Rect, zoom: f32) -> Transform {
    Transform::from_translate(-area.x as f32, -area.y as f32).post_scale(zoom, zoom)
}

pub fn pixmap(picture: &Picture) -> Option<Pixmap> {
    let Size { width, height } = picture.size;
    let mut target = Pixmap::new(width, height)?;
    let pixels = target.data_mut().as_chunks_mut::<4>().0;
    for (to, &[r, g, b]) in pixels.iter_mut().zip(picture.rgb.as_chunks::<3>().0) {
        *to = [r, g, b, 255];
    }
    Some(target)
}

/// Draws an edit, except for a crop.
pub fn draw(target: &mut Pixmap, edit: &Edit, view: Transform) {
    let paint = solid(edit.colour);
    let [red, green, blue] = edit.colour.map(u32::from);
    let is_light = red * 3 + green * 6 + blue > 255 * 5;
    let other = solid(if is_light { [0; 3] } else { [255; 3] });
    let line = Stroke {
        width: edit.width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    match &edit.shape {
        Shape::Crop(_) => {}
        Shape::Arrow(from, to) => {
            if let Some((shaft, head)) = arrow(*from, *to, edit.width) {
                target.stroke_path(&shaft, &paint, &line, view, None);
                target.fill_path(&head, &paint, FillRule::Winding, view, None);
                target.stroke_path(&head, &paint, &line, view, None);
            }
        }
        Shape::Box(a, b) => {
            let (left, right) = (a.x.min(b.x), a.x.max(b.x));
            let (top, bottom) = (a.y.min(b.y), a.y.max(b.y));
            if let Some(rect) = Rect::from_ltrb(left, top, right, bottom) {
                let path = PathBuilder::from_rect(rect);
                target.stroke_path(&path, &paint, &line, view, None);
            }
        }
        // Always black, because blurred text can sometimes be read again.
        Shape::Hide(rect) => {
            let (x, y) = (rect.x as f32, rect.y as f32);
            if let Some(rect) = Rect::from_xywh(x, y, rect.width as f32, rect.height as f32) {
                target.fill_rect(rect, &solid([0; 3]), view, None);
            }
        }
        Shape::Text(at, text) => {
            if let Some(path) = letters(*at, text, edit.width).0 {
                // So that it can be read on anything.
                target.stroke_path(&path, &other, &line, view, None);
                target.fill_path(&path, &paint, FillRule::Winding, view, None);
            }
        }
        Shape::Number(at, number) => {
            if let Some(circle) = PathBuilder::from_circle(at.x, at.y, edit.radius()) {
                target.fill_path(&circle, &paint, FillRule::Winding, view, None);
                let line = Stroke {
                    width: edit.width / 2.0,
                    ..Stroke::default()
                };
                target.stroke_path(&circle, &other, &line, view, None);
            }
            // More figures have to be smaller to fit.
            let width = edit.width
                * match number {
                    0..=9 => 1.0,
                    10..=99 => 0.85,
                    _ => 0.6,
                };
            let text = number.to_string();
            let half = (letters(*at, &text, width).1 - at.x) / 2.0;
            let start = Point::from_xy(at.x - half, at.y);
            if let Some(path) = letters(start, &text, width).0 {
                target.fill_path(&path, &other, FillRule::Winding, view, None);
            }
        }
    }
}

/// Draws where the next letter comes.
pub fn draw_caret(target: &mut Pixmap, edit: &Edit, view: Transform) {
    let Shape::Text(at, text) = &edit.shape else {
        return;
    };
    let x = letters(*at, text, edit.width).1 + edit.width / 2.0;
    let half = letter_height(edit.width) / 2.0;
    let mut path = PathBuilder::new();
    path.move_to(x, at.y - half);
    path.line_to(x, at.y + half);
    let Some(path) = path.finish() else {
        return;
    };
    for (colour, width) in [([255; 3], edit.width), ([0; 3], edit.width / 2.0)] {
        let line = Stroke {
            width,
            ..Stroke::default()
        };
        target.stroke_path(&path, &solid(colour), &line, view, None);
    }
}

fn solid([red, green, blue]: [u8; 3]) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(red, green, blue, 255));
    paint
}

/// The line of an arrow, and its head, which is no longer than all of it.
fn arrow(from: Point, to: Point, width: f32) -> Option<(Path, Path)> {
    let length = from.distance(to);
    let mut along = to - from;
    if !along.normalize() {
        return None;
    }
    let head = (width * 6.0).min(length);
    let back = |along_it: f32, beside: f32| {
        Point::from_xy(
            to.x - along.x * along_it - along.y * beside,
            to.y - along.y * along_it + along.x * beside,
        )
    };
    let neck = back(head, 0.0);
    let mut shaft = PathBuilder::new();
    shaft.move_to(from.x, from.y);
    shaft.line_to(neck.x, neck.y);
    let mut triangle = PathBuilder::new();
    triangle.move_to(to.x, to.y);
    for corner in [back(head, head / 2.0), back(head, -head / 2.0)] {
        triangle.line_to(corner.x, corner.y);
    }
    triangle.close();
    Some((shaft.finish()?, triangle.finish()?))
}

fn letter_height(width: f32) -> f32 {
    width * 8.0
}

/// The outlines of a line of text, if any, and where it ends.
fn letters(at: Point, text: &str, width: f32) -> (Option<Path>, f32) {
    let Ok(font) = FontRef::new(FONT) else {
        return (None, at.x);
    };
    let height = letter_height(width);
    let size = FontSize::new(height);
    let (letters, outlines) = (font.charmap(), font.outline_glyphs());
    let widths = font.glyph_metrics(size, LocationRef::default());
    let mut pen = Pen {
        path: PathBuilder::new(),
        x: at.x,
        // The middle of a capital letter is where the user clicks.
        y: at.y + height * 0.36,
    };
    for letter in text.chars() {
        // The first one is the box for what the font does not have.
        let glyph = letters.map(letter).unwrap_or_default();
        if let Some(outline) = outlines.get(glyph) {
            // One that is broken is left out.
            let _ = outline.draw(
                DrawSettings::unhinted(size, LocationRef::default()),
                &mut pen,
            );
        }
        pen.x += widths.advance_width(glyph).unwrap_or_default();
    }
    (pen.path.finish(), pen.x)
}

/// Fonts go up, and pictures down.
struct Pen {
    path: PathBuilder,
    x: f32,
    y: f32,
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to(self.x + x, self.y - y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to(self.x + x, self.y - y);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (left, base) = (self.x, self.y);
        self.path.quad_to(left + cx, base - cy, left + x, base - y);
    }

    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let (left, base) = (self.x, self.y);
        self.path.cubic_to(
            left + ax,
            base - ay,
            left + bx,
            base - by,
            left + x,
            base - y,
        );
    }

    fn close(&mut self) {
        self.path.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::Tool;

    const RED: [u8; 3] = [255, 0, 0];
    const GREY: [u8; 3] = [90; 3];
    const SIZE: Size = Size {
        width: 200,
        height: 100,
    };

    fn at(x: f32, y: f32) -> Point {
        Point::from_xy(x, y)
    }

    fn edited(edit: impl FnOnce(&mut Edits)) -> Picture {
        let rgb = GREY.repeat(200 * 100);
        let mut edits = Edits::new(SIZE, RED);
        edit(&mut edits);
        finish(&Picture { size: SIZE, rgb }, &edits).unwrap()
    }

    fn drag(edits: &mut Edits, tool: Tool, from: Point, to: Point) {
        edits.choose(tool);
        edits.press(from);
        edits.drag(to);
        edits.release();
    }

    fn pixel(picture: &Picture, x: usize, y: usize) -> [u8; 3] {
        let start = (y * picture.size.width as usize + x) * 3;
        picture.rgb[start..start + 3].try_into().unwrap()
    }

    #[test]
    fn nothing_changes_without_edits() {
        let picture = edited(|_| {});
        assert_eq!((picture.size, picture.rgb), (SIZE, GREY.repeat(200 * 100)));
    }

    #[test]
    fn hiding_leaves_no_trace_and_a_crop_keeps_places() {
        let hide = |edits: &mut Edits| {
            drag(edits, Tool::Hide, at(50.7, 20.2), at(99.1, 59.9));
        };
        let picture = edited(hide);
        for (x, y) in (0..200).flat_map(|x| (0..100).map(move |y| (x, y))) {
            let is_hidden = (50..100).contains(&x) && (20..60).contains(&y);
            let expected = if is_hidden { [0; 3] } else { GREY };
            assert_eq!(pixel(&picture, x, y), expected, "{x} {y}");
        }
        let picture = edited(|edits| {
            hide(edits);
            drag(edits, Tool::Crop, at(40.0, 10.0), at(139.0, 59.0));
        });
        assert_eq!((picture.size.width, picture.size.height), (100, 50));
        assert_eq!(pixel(&picture, 9, 10), GREY);
        assert_eq!(pixel(&picture, 10, 10), [0; 3]);
        assert_eq!(pixel(&picture, 59, 49), [0; 3]);
        assert_eq!(pixel(&picture, 60, 49), GREY);
    }

    #[test]
    fn arrows_and_boxes_are_where_they_were_drawn() {
        let picture = edited(|edits| {
            drag(edits, Tool::Arrow, at(20.0, 50.0), at(80.0, 50.0));
            drag(edits, Tool::Box, at(180.0, 80.0), at(120.0, 20.0));
        });
        for (x, y) in [
            (20, 50),
            (50, 50),
            (79, 50),
            (120, 50),
            (180, 50),
            (150, 20),
        ] {
            assert_eq!(pixel(&picture, x, y), RED, "{x} {y}");
        }
        // The head is wider than the line, and the box is empty.
        assert_eq!(pixel(&picture, 68, 55), RED);
        for (x, y) in [(40, 55), (150, 50), (90, 50)] {
            assert_eq!(pixel(&picture, x, y), GREY, "{x} {y}");
        }
    }

    #[test]
    fn text_is_drawn_and_can_be_read_on_anything() {
        let write = |text: &'static str| {
            move |edits: &mut Edits| {
                edits.choose(Tool::Text);
                edits.press(at(20.0, 50.0));
                edits.write(text);
                edits.finish();
            }
        };
        let count = |picture: &Picture, colour| {
            let pixels = picture.rgb.as_chunks::<3>().0;
            pixels.iter().filter(|&&pixel| pixel == colour).count()
        };
        let one = edited(write("H"));
        // Around the middle of the letter, with a line around it.
        assert!(count(&one, RED) > 50 && count(&one, [255; 3]) > 20);
        assert_eq!(pixel(&one, 27, 50), RED);
        assert!(count(&edited(write("HHH")), RED) > 2 * count(&one, RED));
        assert!(count(&edited(write("ÅЖ日")), RED) > 100);
    }

    #[test]
    fn numbers_fit_into_their_circle() {
        let number = |steps| {
            edited(|edits| {
                edits.choose(Tool::Number);
                edits.press(at(100.0, 50.0));
                edits.scroll(at(100.0, 50.0), steps);
                edits.finish();
            })
        };
        let radius = 3.0 * 5.5;
        for picture in [number(0), number(87), number(887)] {
            let (mut inside, mut white) = (0, 0);
            for (x, y) in (0..200).flat_map(|x| (0..100).map(move |y| (x, y))) {
                let away = at(x as f32 + 0.5, y as f32 + 0.5).distance(at(100.0, 50.0));
                let pixel = pixel(&picture, x, y);
                if away > radius + 2.0 {
                    assert_eq!(pixel, GREY, "{x} {y}");
                } else if away > radius - 2.0 {
                    // The line around it.
                } else if away > radius - 3.0 {
                    assert_eq!(pixel, RED, "{x} {y}");
                } else {
                    inside += usize::from(pixel == RED);
                    white += usize::from(pixel == [255; 3]);
                }
            }
            assert!(inside > 100 && white > 20, "{inside} {white}");
        }
    }

    #[test]
    fn odd_drags_do_not_crash() {
        for (from, to) in [((0.0, 0.0), (1e30, -1e30)), ((-1e9, 5.0), (1e9, 5.0))] {
            for tool in [Tool::Crop, Tool::Arrow, Tool::Box, Tool::Hide] {
                edited(|edits| drag(edits, tool, at(from.0, from.1), at(to.0, to.1)));
            }
        }
    }
}
