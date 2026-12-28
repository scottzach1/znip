//! Drawing the cards, and the bar, control and camera of a recording.

use std::collections::HashMap;
use tiny_skia::{
    Color, FillRule, FilterQuality, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, Pixmap,
    PixmapPaint, Rect, Stroke, Transform,
};
use znip_core::cards::{Action, Busy, CardId, Place, Scene, thumbnail};
use znip_core::geometry::{self, Size};
use znip_core::picture::Picture;
use znip_core::recording::{self, Button, Choices, clock};

const RADIUS: f32 = 10.0;

/// What the pointer is on.
pub type Hover = Option<(CardId, Option<Action>)>;

/// Draws what a monitor shows, or nothing if there is no memory for it. `size` is in
/// logical pixels, and the picture `scale` times as large.
pub fn cards(
    scene: &Scene,
    pictures: &HashMap<CardId, Picture>,
    hover: Hover,
    size: Size,
    scale: u32,
) -> Option<Pixmap> {
    let side = |length: u32| length.checked_mul(scale);
    let mut target = Pixmap::new(side(size.width)?, side(size.height)?)?;
    let zoom = Transform::from_scale(scale as f32, scale as f32);
    // The one that is furthest behind comes first.
    for edge in scene.more.iter().rev() {
        card(&mut target, *edge, zoom)?;
    }
    for place in scene.cards.iter().rev() {
        card(&mut target, place.rect, zoom)?;
        let outline = rounded(rect(place.rect)?, RADIUS)?;
        let mut mask = Mask::new(target.width(), target.height())?;
        mask.fill_path(&outline, FillRule::Winding, true, zoom);
        if let Some(picture) = pictures.get(&place.id) {
            draw_picture(&mut target, picture, place, scale, &mask)?;
        }
        let hovered = hover.filter(|(id, _)| *id == place.id);
        if hovered.is_some() || place.busy.is_some() {
            let shade = rounded(rect(place.rect)?, RADIUS)?;
            target.fill_path(&shade, &paint(0, 120), FillRule::Winding, zoom, None);
        }
        if place.busy == Some(Busy::Edited) {
            // Says where the picture is.
            let middle = zoom
                .pre_translate(
                    place.rect.x as f32 + place.rect.width as f32 / 2.0,
                    place.rect.y as f32 + place.rect.height as f32 / 2.0,
                )
                .pre_scale(1.8, 1.8);
            let stroke = icon_stroke();
            target.stroke_path(
                &icon(Action::Edit)?,
                &paint(255, 255),
                &stroke,
                middle,
                None,
            );
        }
        if let Some(seconds) = place.video {
            let (right, bottom) = (
                (place.rect.x + place.rect.width) as f32,
                (place.rect.y + place.rect.height) as f32,
            );
            if hovered.is_none() && place.busy.is_none() {
                play(&mut target, place.rect, zoom)?;
            }
            if let Some(seconds) = seconds {
                let text = clock(seconds);
                let back = Rect::from_ltrb(
                    right - 18.0 - width(&text),
                    bottom - 26.0,
                    right - 6.0,
                    bottom - 6.0,
                )?;
                let back = rounded(back, 6.0)?;
                target.fill_path(&back, &paint(0, 180), FillRule::Winding, zoom, None);
                time(&mut target, &text, right - 12.0, bottom - 16.0, zoom)?;
            }
        }
        if let Some((_, button)) = hovered {
            buttons(&mut target, place, button, zoom)?;
        }
        let edge = Stroke {
            width: 1.0,
            ..Default::default()
        };
        target.stroke_path(&outline, &paint(255, 60), &edge, zoom, None);
    }
    Some(target)
}

/// Marks a recording in the middle of its card.
fn play(target: &mut Pixmap, card: geometry::Rect, zoom: Transform) -> Option<()> {
    let x = card.x as f32 + card.width as f32 / 2.0;
    let y = card.y as f32 + card.height as f32 / 2.0;
    let circle = PathBuilder::from_circle(x, y, 20.0)?;
    target.fill_path(&circle, &paint(0, 150), FillRule::Winding, zoom, None);
    let mut path = PathBuilder::new();
    path.move_to(x - 5.0, y - 8.0);
    path.line_to(x + 9.0, y);
    path.line_to(x - 5.0, y + 8.0);
    path.close();
    target.fill_path(
        &path.finish()?,
        &paint(255, 255),
        FillRule::Winding,
        zoom,
        None,
    );
    Some(())
}

/// The bar where the user chooses what to record: a button for each sound and the camera, which is
/// bright if that is on and crossed out if not, a red one to start, and a cross.
pub fn bar(choices: &Choices, hovered: Option<Button>, scale: u32) -> Option<Pixmap> {
    let Size { width, height } = recording::BAR;
    let side = |length: u32| length.checked_mul(scale);
    let mut target = Pixmap::new(side(width)?, side(height)?)?;
    let zoom = Transform::from_scale(scale as f32, scale as f32);
    let (width, height) = (width as f32, height as f32);
    let back = rounded(Rect::from_xywh(0.5, 0.5, width - 1.0, height - 1.0)?, 14.0)?;
    target.fill_path(&back, &paint(34, 255), FillRule::Winding, zoom, None);
    target.stroke_path(&back, &paint(255, 60), &Stroke::default(), zoom, None);
    let middle = height / 2.0;
    let red = red();
    for (button, from, to) in recording::BUTTONS {
        let (from, to) = (from as f32, to as f32);
        let place = Rect::from_ltrb(from + 2.0, 6.0, to - 2.0, height - 6.0)?;
        let is_on = match button {
            Button::System => choices.system,
            Button::Microphone => choices.microphone,
            Button::Camera => choices.camera.is_some(),
            _ => false,
        };
        let grey = match (is_on, hovered == Some(button)) {
            (true, true) => 255,
            (true, false) => 230,
            (false, true) => 70,
            (false, false) => 34,
        };
        if grey != 34 {
            let back = rounded(place, 9.0)?;
            target.fill_path(&back, &paint(grey, 255), FillRule::Winding, zoom, None);
        }
        let zoom = zoom.pre_translate(f32::midpoint(from, to), middle);
        if button == Button::Start {
            let ring = PathBuilder::from_circle(0.0, 0.0, 12.0)?;
            target.stroke_path(&ring, &paint(255, 255), &icon_stroke(), zoom, None);
            let dot = PathBuilder::from_circle(0.0, 0.0, 8.5)?;
            target.fill_path(&dot, &red, FillRule::Winding, zoom, None);
            continue;
        }
        let ink = paint(if is_on { 30 } else { 190 }, 255);
        let (lines, filled) = sign(button)?;
        target.stroke_path(&lines, &ink, &icon_stroke(), zoom, None);
        if let Some(filled) = filled {
            target.fill_path(&filled, &ink, FillRule::Winding, zoom, None);
        }
        if !is_on && button != Button::Cancel {
            let mut path = PathBuilder::new();
            path.move_to(-9.0, -9.0);
            path.line_to(9.0, 9.0);
            let path = path.finish()?;
            // With a gap to what it crosses out.
            let gap = Stroke {
                width: 5.0,
                ..icon_stroke()
            };
            target.stroke_path(&path, &paint(grey, 255), &gap, zoom, None);
            target.stroke_path(&path, &ink, &icon_stroke(), zoom, None);
        }
    }
    Some(target)
}

/// The icon of a button on the bar, around the middle of it: its lines, and what is filled.
fn sign(button: Button) -> Option<(Path, Option<Path>)> {
    let mut lines = PathBuilder::new();
    let mut filled = PathBuilder::new();
    match button {
        // A loudspeaker with two waves.
        Button::System => {
            filled.move_to(-9.0, -3.0);
            filled.line_to(-5.5, -3.0);
            filled.line_to(-1.0, -7.0);
            filled.line_to(-1.0, 7.0);
            filled.line_to(-5.5, 3.0);
            filled.line_to(-9.0, 3.0);
            filled.close();
            lines.move_to(3.0, -3.0);
            lines.quad_to(5.0, 0.0, 3.0, 3.0);
            lines.move_to(6.0, -6.0);
            lines.quad_to(10.0, 0.0, 6.0, 6.0);
        }
        Button::Microphone => {
            filled.push_path(&rounded(Rect::from_xywh(-3.0, -9.0, 6.0, 11.0)?, 3.0)?);
            lines.move_to(-6.0, -1.0);
            lines.quad_to(-6.0, 5.0, 0.0, 5.0);
            lines.quad_to(6.0, 5.0, 6.0, -1.0);
            lines.move_to(0.0, 5.0);
            lines.line_to(0.0, 9.0);
            lines.move_to(-3.5, 9.0);
            lines.line_to(3.5, 9.0);
        }
        // A box, with the lens on its right.
        Button::Camera => {
            filled.push_path(&rounded(Rect::from_xywh(-10.0, -6.0, 13.0, 12.0)?, 3.0)?);
            lines.move_to(5.5, 0.0);
            lines.line_to(9.0, -3.5);
            lines.line_to(9.0, 3.5);
            lines.close();
        }
        _ => {
            lines.move_to(-5.0, -5.0);
            lines.line_to(5.0, 5.0);
            lines.move_to(5.0, -5.0);
            lines.line_to(-5.0, 5.0);
        }
    }
    Some((lines.finish()?, filled.finish()))
}

/// A pixel of the camera's picture that the round corners or the border change.
pub struct Edge {
    /// Its number, row by row.
    pub at: usize,
    /// How much of the pixel is in the box.
    cover: u8,
    /// How much of the border is on it.
    light: u8,
}

impl Edge {
    /// Blue, green, red and opacity, which the colours are multiplied with.
    pub fn apply(&self, pixel: [u8; 4]) -> [u8; 4] {
        let share = |value: u16, of: u8| value * u16::from(of) / 255;
        let mut pixel = pixel.map(|color| {
            let color = share(color.into(), 255 - self.light) + u16::from(self.light);
            share(color, self.cover) as u8
        });
        pixel[3] = self.cover;
        pixel
    }
}

/// All those of a picture that is `scale` times as large as `size`.
pub fn edges(size: Size, scale: u32) -> Option<Vec<Edge>> {
    let side = |length: u32| length.checked_mul(scale);
    let (width, height) = (side(size.width)?, side(size.height)?);
    let zoom = Transform::from_scale(scale as f32, scale as f32);
    let whole = Rect::from_xywh(0.0, 0.0, size.width as f32, size.height as f32)?;
    let shape = rounded(whole, (whole.height() / 8.0).min(16.0))?;
    let mut cover = Mask::new(width, height)?;
    cover.fill_path(&shape, FillRule::Winding, true, zoom);
    let mut border = Pixmap::new(width, height)?;
    let line = Stroke {
        // Half of it is outside.
        width: 4.0,
        ..Default::default()
    };
    border.stroke_path(&shape, &paint(255, 130), &line, zoom, None);
    let pixels = cover.data().iter().zip(border.pixels()).enumerate();
    let edges = pixels.map(|(at, (&cover, border))| Edge {
        at,
        cover,
        light: border.alpha(),
    });
    Some(edges.filter(|e| e.cover < 255 || e.light > 0).collect())
}

/// The control of a recording: a button to pause it or go on, and one with a dot, the time
/// and a square to stop it.
pub fn control(
    seconds: u32,
    is_paused: bool,
    hovered: Option<Button>,
    scale: u32,
) -> Option<Pixmap> {
    let Size { width, height } = recording::CONTROL;
    let side = |length: u32| length.checked_mul(scale);
    let mut target = Pixmap::new(side(width)?, side(height)?)?;
    let zoom = Transform::from_scale(scale as f32, scale as f32);
    let (width, height) = (width as f32, height as f32);
    let middle = height / 2.0;
    let back = rounded(
        Rect::from_xywh(0.5, 0.5, width - 1.0, height - 1.0)?,
        middle - 1.0,
    )?;
    target.fill_path(&back, &paint(34, 255), FillRule::Winding, zoom, None);
    let border = recording::PAUSE as f32;
    if let Some(hovered) = hovered {
        let (from, to) = match hovered {
            Button::Pause => (0.0, border),
            _ => (border, width),
        };
        let mut mask = Mask::new(target.width(), target.height())?;
        mask.fill_path(&back, FillRule::Winding, true, zoom);
        let part = Rect::from_ltrb(from, 0.0, to, height)?;
        target.fill_rect(part, &paint(70, 255), zoom, Some(&mask));
    }
    target.stroke_path(&back, &paint(255, 60), &Stroke::default(), zoom, None);
    let line = Rect::from_xywh(border - 0.5, 7.0, 1.0, height - 14.0)?;
    target.fill_rect(line, &paint(255, 60), zoom, None);

    let white = paint(255, 255);
    let red = red();
    let mut icon = PathBuilder::new();
    let x = border / 2.0 + 1.0;
    if is_paused {
        icon.move_to(x - 4.0, middle - 6.0);
        icon.line_to(x + 6.0, middle);
        icon.line_to(x - 4.0, middle + 6.0);
        icon.close();
    } else {
        icon.push_rect(Rect::from_xywh(x - 5.0, middle - 5.5, 3.5, 11.0)?);
        icon.push_rect(Rect::from_xywh(x + 1.5, middle - 5.5, 3.5, 11.0)?);
    }
    target.fill_path(&icon.finish()?, &white, FillRule::Winding, zoom, None);

    let dot = PathBuilder::from_circle(border + 14.0, middle, 4.5)?;
    let color = if is_paused { paint(130, 255) } else { red };
    target.fill_path(&dot, &color, FillRule::Winding, zoom, None);
    // In the middle between the two others, with room for ten hours.
    let x = border + (width - border - 9.0) / 2.0;
    time(&mut target, &clock(seconds), x, middle, zoom)?;
    let stop = rounded(
        Rect::from_xywh(width - 23.0, middle - 5.0, 10.0, 10.0)?,
        2.0,
    )?;
    target.fill_path(&stop, &white, FillRule::Winding, zoom, None);
    Some(target)
}

/// How wide a time is, in logical pixels.
fn width(time: &str) -> f32 {
    let widths = time.chars().map(|c| if c == ':' { 5.0 } else { 9.0 });
    widths.sum::<f32>() - 3.0
}

/// Writes a time in white, around the point `x`, `middle`. Its few signs are drawn like
/// those of a digital clock, so that this needs no font.
fn time(target: &mut Pixmap, time: &str, x: f32, middle: f32, zoom: Transform) -> Option<()> {
    const HALF: f32 = 5.0;
    const WIDE: f32 = 6.0;
    let mut path = PathBuilder::new();
    let mut x = x - width(time) / 2.0;
    for sign in time.chars() {
        let Some(digit) = sign.to_digit(10) else {
            for y in [middle - 2.5, middle + 2.5] {
                path.push_circle(x + 1.0, y, 0.4);
            }
            x += 5.0;
            continue;
        };
        // From above to below: the three lines that lie, and then those that stand.
        let (lying, left, standing) = match digit {
            0 => ([true, false, true], [true, true], [true, true]),
            1 => ([false; 3], [false, false], [true, true]),
            2 => ([true; 3], [false, true], [true, false]),
            3 => ([true; 3], [false, false], [true, true]),
            4 => ([false, true, false], [true, false], [true, true]),
            5 => ([true; 3], [true, false], [false, true]),
            6 => ([true; 3], [true, true], [false, true]),
            7 => ([true, false, false], [false, false], [true, true]),
            8 => ([true; 3], [true, true], [true, true]),
            _ => ([true; 3], [true, false], [true, true]),
        };
        let heights = [middle - HALF, middle, middle + HALF];
        for (y, _) in heights.into_iter().zip(lying).filter(|(_, is_on)| *is_on) {
            path.move_to(x, y);
            path.line_to(x + WIDE, y);
        }
        for (x, parts) in [(x, left), (x + WIDE, standing)] {
            for (y, _) in heights.into_iter().zip(parts).filter(|(_, is_on)| *is_on) {
                path.move_to(x, y);
                path.line_to(x, y + HALF);
            }
        }
        x += 9.0;
    }
    let stroke = Stroke {
        width: 1.4,
        ..icon_stroke()
    };
    target.stroke_path(&path.finish()?, &paint(255, 255), &stroke, zoom, None);
    Some(())
}

/// What follows the pointer while a card is dragged: a smaller picture, below and to the
/// right of the pointer, so that the user sees where it goes.
pub fn dragged(picture: &Picture, scale: u32) -> Option<Pixmap> {
    const GAP: u32 = 14;
    let half = |length: u32| (length / 2).max(1);
    let size = Size {
        width: half(picture.size.width),
        height: half(picture.size.height),
    };
    let small = opaque(&picture.shrink(size))?;
    let gap = GAP * scale;
    // With two edges around it, in whole logical pixels, which the protocol asks for.
    let side = |length: u32| (length + gap + 2 * scale).next_multiple_of(scale);
    let mut target = Pixmap::new(side(size.width), side(size.height))?;
    let whole = Transform::identity();
    let (width, height) = (size.width as f32, size.height as f32);
    let frame = Rect::from_xywh(gap as f32, gap as f32, width, height)?;
    // Or it could not be seen above what it shows.
    for (steps, grey, alpha) in [(2, 0, 110), (1, 240, 255)] {
        let edge = (steps * scale) as f32;
        target.fill_rect(frame.outset(edge, edge)?, &paint(grey, alpha), whole, None);
    }
    let gap = i32::try_from(gap).ok()?;
    let copy = PixmapPaint::default();
    target.draw_pixmap(gap, gap, small.as_ref(), &copy, whole, None);
    Some(target)
}

/// The empty card with its shadow.
fn card(target: &mut Pixmap, place: geometry::Rect, zoom: Transform) -> Option<()> {
    let place = rect(place)?;
    for step in 1..=4 {
        let grow = step as f32 * 2.0;
        let shadow = place.outset(grow, grow)?;
        let shadow = rounded(shadow, RADIUS + grow)?;
        target.fill_path(&shadow, &paint(0, 22), FillRule::Winding, zoom, None);
    }
    let card = rounded(place, RADIUS)?;
    target.fill_path(&card, &paint(34, 255), FillRule::Winding, zoom, None);
    target.stroke_path(&card, &paint(255, 40), &Stroke::default(), zoom, None);
    Some(())
}

/// Puts the picture in the middle of its card. Pixel by pixel, unless it was made for a
/// monitor with another scale.
fn draw_picture(
    target: &mut Pixmap,
    picture: &Picture,
    place: &Place,
    scale: u32,
    mask: &Mask,
) -> Option<()> {
    let size = thumbnail(place.picture, scale);
    let smaller;
    let picture = if picture.size.width > size.width {
        smaller = picture.shrink(size);
        &smaller
    } else {
        picture
    };
    let pixels = opaque(picture)?;
    let scale = i32::try_from(scale).ok()?;
    let middle = |start: i32, length: i32, picture: u32| {
        let picture = i32::try_from(picture).ok()?;
        Some((start * scale + (length * scale - picture) / 2) as f32)
    };
    let x = middle(place.rect.x, place.rect.width, size.width)?;
    let y = middle(place.rect.y, place.rect.height, size.height)?;
    let paint = PixmapPaint {
        // Has no effect on whole pixels.
        quality: FilterQuality::Bilinear,
        ..Default::default()
    };
    let (width, height) = (pixels.width() as f32, pixels.height() as f32);
    let zoom = Transform::from_scale(size.width as f32 / width, size.height as f32 / height);
    let zoom = zoom.post_translate(x, y);
    target.draw_pixmap(0, 0, pixels.as_ref(), &paint, zoom, Some(mask));
    Some(())
}

fn opaque(picture: &Picture) -> Option<Pixmap> {
    let mut pixels = Pixmap::new(picture.size.width, picture.size.height)?;
    let rgba = pixels.data_mut().as_chunks_mut::<4>().0;
    for (to, from) in rgba.iter_mut().zip(picture.rgb.as_chunks::<3>().0) {
        to[..3].copy_from_slice(from);
        to[3] = 255;
    }
    Some(pixels)
}

fn buttons(
    target: &mut Pixmap,
    place: &Place,
    hovered: Option<Action>,
    zoom: Transform,
) -> Option<()> {
    for &action in place.actions() {
        let button = rect(place.button(action))?;
        let radius = button.width() / 2.0;
        let (x, y) = (button.x() + radius, button.y() + radius);
        let circle = PathBuilder::from_circle(x, y, radius)?;
        let is_hovered = hovered == Some(action);
        let light = if is_hovered { 255 } else { 215 };
        target.fill_path(&circle, &paint(light, 255), FillRule::Winding, zoom, None);
        let stroke = icon_stroke();
        // Drawn around the middle of the button.
        let zoom = zoom.pre_translate(x, y);
        target.stroke_path(&icon(action)?, &paint(30, 255), &stroke, zoom, None);
    }
    Some(())
}

fn icon_stroke() -> Stroke {
    Stroke {
        width: 1.8,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }
}

fn icon(action: Action) -> Option<Path> {
    let mut path = PathBuilder::new();
    let mut line = |points: &[(f32, f32)]| {
        for (count, &(x, y)) in points.iter().enumerate() {
            if count == 0 {
                path.move_to(x, y);
            } else {
                path.line_to(x, y);
            }
        }
    };
    match action {
        // A cross.
        Action::Close => {
            line(&[(-4.0, -4.0), (4.0, 4.0)]);
            line(&[(4.0, -4.0), (-4.0, 4.0)]);
        }
        // A pencil, with its tip at the bottom left.
        Action::Edit => {
            line(&[
                (-5.5, 5.5),
                (-4.8, 2.2),
                (2.6, -5.2),
                (5.2, -2.6),
                (-2.2, 4.8),
                (-5.5, 5.5),
            ]);
            line(&[(0.8, -3.4), (3.4, -0.8)]);
        }
        // An arrow down into a tray.
        Action::Save => {
            line(&[(0.0, -8.0), (0.0, 3.0)]);
            line(&[(-4.0, -1.0), (0.0, 3.0), (4.0, -1.0)]);
            line(&[(-8.0, 3.0), (-8.0, 8.0), (8.0, 8.0), (8.0, 3.0)]);
        }
        // A sheet, and the corner of one behind it.
        Action::Copy => {
            line(&[
                (3.0, -4.0),
                (3.0, -8.0),
                (-8.0, -8.0),
                (-8.0, 3.0),
                (-4.0, 3.0),
            ]);
            path.push_path(&rounded(Rect::from_xywh(-4.0, -4.0, 12.0, 12.0)?, 2.0)?);
        }
    }
    path.finish()
}

fn rect(rect: geometry::Rect) -> Option<Rect> {
    Rect::from_xywh(
        rect.x as f32,
        rect.y as f32,
        rect.width as f32,
        rect.height as f32,
    )
}

fn rounded(rect: Rect, radius: f32) -> Option<Path> {
    let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let mut path = PathBuilder::new();
    path.move_to(left + radius, top);
    path.line_to(right - radius, top);
    path.quad_to(right, top, right, top + radius);
    path.line_to(right, bottom - radius);
    path.quad_to(right, bottom, right - radius, bottom);
    path.line_to(left + radius, bottom);
    path.quad_to(left, bottom, left, bottom - radius);
    path.line_to(left, top + radius);
    path.quad_to(left, top, left + radius, top);
    path.close();
    path.finish()
}

fn red() -> Paint<'static> {
    let mut paint = paint(0, 255);
    paint.set_color(Color::from_rgba8(255, 64, 64, 255));
    paint
}

/// A grey, from 0 for black to 255 for white.
fn paint(grey: u8, alpha: u8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(grey, grey, grey, alpha));
    paint.anti_alias = true;
    paint
}

#[cfg(test)]
mod tests {
    use super::*;
    use znip_core::cards::Cards;

    /// A picture made for one scale and shown at another has the size and place of one
    /// that was made for that.
    #[test]
    fn a_picture_fits_at_any_scale() {
        let area = Size {
            width: 272,
            height: 300,
        };
        for (width, height) in [(1000, 700), (5120, 1440), (300, 200), (30, 20), (90, 4000)] {
            let whole = Size { width, height };
            for (made, shown) in [(1, 1), (2, 1), (1, 2), (4, 1), (3, 2), (1, 4)] {
                let mut cards = Cards::default();
                cards.add(1, whole, "A".into(), Vec::new());
                let scene = cards.scene("A", &["A".into()], 300);
                let size = thumbnail(whole, made);
                let red = [255, 0, 0].repeat((size.width * size.height) as usize);
                let pictures = HashMap::from([(1, Picture { size, rgb: red })]);
                let drawn = super::cards(&scene, &pictures, None, area, shown).unwrap();
                let is_red = |x: u32, y: u32| {
                    let color = drawn.pixel(x, y).unwrap();
                    color.red() > 200 && color.green() < 90
                };
                let rect = scene.cards[0].rect;
                let (x, y) = (rect.x + rect.width / 2, rect.y + rect.height / 2);
                let (x, y) = (x.unsigned_abs() * shown, y.unsigned_abs() * shown);
                let across = (0..drawn.width()).filter(|&x| is_red(x, y));
                let across: Vec<_> = across.collect();
                let down = (0..drawn.height()).filter(|&y| is_red(x, y)).count();
                let wanted = thumbnail(whole, shown);
                let name = format!("{width}x{height} made for {made} at {shown}");
                // The edges can be cut by the round corners or half covered.
                let is_near = |a: u32, b: usize| a.abs_diff(b as u32) <= 2;
                assert!(is_near(wanted.width, across.len()), "{name}: {across:?}");
                assert!(is_near(wanted.height, down), "{name}: {down}");
                let middle = (across[0] + across[across.len() - 1]) / 2;
                assert!(is_near(x, middle as usize), "{name}: {middle}");
            }
        }
    }
}
