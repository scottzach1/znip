//! Drawing the cards.

use std::collections::HashMap;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Rect,
    Stroke, Transform,
};
use znip_core::cards::{Action, CardId, Place, Scene};
use znip_core::geometry::{self, Size};
use znip_core::picture::Picture;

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
    let mut target = Pixmap::new(size.width * scale, size.height * scale)?;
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
        if let Some((id, button)) = hover
            && id == place.id
        {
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

/// Puts the picture in the middle of its card, pixel by pixel.
fn draw_picture(
    target: &mut Pixmap,
    picture: &Picture,
    place: &Place,
    scale: u32,
    mask: &Mask,
) -> Option<()> {
    let mut pixels = Pixmap::new(picture.size.width, picture.size.height)?;
    let rgba = pixels.data_mut().as_chunks_mut::<4>().0;
    for (to, from) in rgba.iter_mut().zip(picture.rgb.as_chunks::<3>().0) {
        to[..3].copy_from_slice(from);
        to[3] = 255;
    }
    let scale = i32::try_from(scale).ok()?;
    let middle = |start: i32, length: i32, picture: u32| {
        let picture = i32::try_from(picture).ok()?;
        Some(start * scale + (length * scale - picture) / 2)
    };
    let x = middle(place.rect.x, place.rect.width, pixels.width())?;
    let y = middle(place.rect.y, place.rect.height, pixels.height())?;
    let paint = PixmapPaint::default();
    let place = Transform::identity();
    target.draw_pixmap(x, y, pixels.as_ref(), &paint, place, Some(mask));
    Some(())
}

fn buttons(
    target: &mut Pixmap,
    place: &Place,
    hovered: Option<Action>,
    zoom: Transform,
) -> Option<()> {
    let shade = rounded(rect(place.rect)?, RADIUS)?;
    target.fill_path(&shade, &paint(0, 120), FillRule::Winding, zoom, None);
    for action in [Action::Copy, Action::Save, Action::Close] {
        let button = rect(place.button(action))?;
        let radius = button.width() / 2.0;
        let (x, y) = (button.x() + radius, button.y() + radius);
        let circle = PathBuilder::from_circle(x, y, radius)?;
        let is_hovered = hovered == Some(action);
        let light = if is_hovered { 255 } else { 215 };
        target.fill_path(&circle, &paint(light, 255), FillRule::Winding, zoom, None);
        let stroke = Stroke {
            width: 1.8,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        // Drawn around the middle of the button.
        let zoom = zoom.pre_translate(x, y);
        target.stroke_path(&icon(action)?, &paint(30, 255), &stroke, zoom, None);
    }
    Some(())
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

/// A grey, from 0 for black to 255 for white.
fn paint(grey: u8, alpha: u8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(grey, grey, grey, alpha));
    paint.anti_alias = true;
    paint
}
