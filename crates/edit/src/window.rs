//! The window: a picture with a row of buttons above it, where no card can cover them.

use crate::daemon::Daemon;
use crate::edits::{Colour, Edit, Edits, Shape, Tool};
use crate::paint;
use eframe::egui::{
    self, Align, Button, CentralPanel, Color32, ColorImage, Context, CursorIcon, Event, FontData,
    FontDefinitions, FontFamily, Frame, Key, Layout, Margin, Modifiers, MouseWheelUnit, Panel,
    Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
    ViewportBuilder, ViewportCommand,
};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError, atomic};
use std::thread::JoinHandle;
use tiny_skia::{Pixmap, Point, Transform};
use znip_core::geometry::{self, Size};
use znip_core::picture::Picture;

const TOOLS: [(Tool, &str, Key); 6] = [
    (Tool::Crop, "Crop", Key::C),
    (Tool::Arrow, "Arrow", Key::A),
    (Tool::Box, "Box", Key::B),
    (Tool::Text, "Text", Key::T),
    (Tool::Number, "Number", Key::N),
    (Tool::Hide, "Hide", Key::H),
];
const COLOURS: [(Colour, Key); 4] = [
    ([255, 59, 48], Key::Num1),
    ([255, 204, 0], Key::Num2),
    ([10, 132, 255], Key::Num3),
    ([255, 255, 255], Key::Num4),
];
/// For the tool in use, and Done.
const ACCENT: Color32 = Color32::from_rgb(10, 132, 255);
const BACK: Color32 = Color32::from_rgb(30, 30, 32);
const BAR: f32 = 52.0;
/// Around the picture.
const ROOM: f32 = 16.0;
/// Small captures are shown larger, but not so much that they are a blur.
const MAX_ZOOM: f32 = 3.0;
/// How far a finger goes on a touchpad to count one further.
const POINTS_PER_STEP: f32 = 30.0;

/// Returns whether the user is done, and not only closed it.
pub fn run(from: PathBuf, to: PathBuf, daemon: Option<Daemon>) -> Result<bool, String> {
    let file = File::open(&from).map_err(|error| format!("cannot open the capture: {error}"))?;
    let mut file = BufReader::new(file);
    let size = znip_png::size(&mut file);
    let size = size.map_err(|error| format!("cannot read the capture: {error}"))?;
    let is_done = Arc::new(atomic::AtomicBool::new(false));
    let done = is_done.clone();
    let saver = Saver::default();
    let own_saver = saver.clone();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id("znip-edit")
            .with_inner_size(window_size(size))
            .with_min_inner_size([720.0, 240.0]),
        ..Default::default()
    };
    let start = move |context: &eframe::CreationContext| -> Result<Box<dyn eframe::App>, _> {
        look(&context.egui_ctx);
        if daemon.is_some() {
            let window = context.egui_ctx.clone();
            Daemon::wait_for_close(move || window.send_viewport_cmd(ViewportCommand::Close));
        }
        // The window is there before a large picture is.
        let (loading, _) = work(&context.egui_ctx, move || {
            let file = File::open(&from).map_err(|error| error.to_string())?;
            znip_png::read(BufReader::new(file))
        });
        Ok(Box::new(Editor {
            step: Step::Loading(loading),
            error: None,
            to,
            daemon: daemon.map(Arc::new),
            done,
            saver: own_saver,
        }))
    };
    let result = eframe::run_native("znip", options, Box::new(start));
    result.map_err(|error| format!("cannot open a window: {error}"))?;
    // The window can be closed before the result is complete.
    let saver = saver.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(saver) = saver {
        #[expect(clippy::disallowed_methods, reason = "there is no window any more")]
        let _ = saver.join();
    }
    Ok(is_done.load(atomic::Ordering::Relaxed))
}

/// Enough for the picture, but not for a whole wide monitor.
fn window_size(picture: Size) -> Vec2 {
    let picture = Vec2::new(picture.width as f32, picture.height as f32);
    let room = Vec2::new(1600.0, 900.0);
    let shrunk = picture * (room / picture).min_elem().min(1.0);
    shrunk.max(Vec2::new(720.0, 320.0)) + Vec2::new(2.0 * ROOM, 2.0 * ROOM + BAR)
}

/// The font and colours.
fn look(context: &Context) {
    let mut fonts = FontDefinitions::empty();
    let data = Arc::new(FontData::from_static(paint::FONT));
    fonts.font_data.insert("znip".into(), data);
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts.families.insert(family, vec!["znip".into()]);
    }
    context.set_fonts(fonts);
    context.set_theme(egui::Theme::Dark);
    context.options_mut(|options| options.zoom_with_keyboard = false);
    context.all_styles_mut(|style| {
        style.visuals.panel_fill = BACK;
        style.visuals.selection.bg_fill = ACCENT;
        style.visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        style.spacing.button_padding = Vec2::new(10.0, 6.0);
        style.spacing.item_spacing.x = 6.0;
    });
}

/// The thread that writes the result.
type Saver = Arc<Mutex<Option<JoinHandle<()>>>>;

/// Runs something that takes a moment, and shows the window again after it.
fn work<T: Send + 'static>(
    context: &Context,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> (Receiver<Result<T, String>>, JoinHandle<()>) {
    let (sender, receiver) = channel();
    let context = context.clone();
    let thread = std::thread::spawn(move || {
        // Nobody waits for it if the window is closed.
        let _ = sender.send(work());
        drop(sender);
        context.request_repaint();
    });
    (receiver, thread)
}

/// Nothing while it goes on.
fn result<T>(worker: &Receiver<Result<T, String>>) -> Option<Result<T, String>> {
    match worker.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err("a worker crashed".into())),
    }
}

struct Editor {
    step: Step,
    error: Option<String>,
    to: PathBuf,
    daemon: Option<Arc<Daemon>>,
    done: Arc<atomic::AtomicBool>,
    saver: Saver,
}

enum Step {
    Loading(Receiver<Result<Picture, String>>),
    Editing(Open),
    Saving(Open, Receiver<Result<(), String>>),
    /// The picture cannot be read.
    Failed,
}

/// A picture that is open.
struct Open {
    picture: Arc<Picture>,
    edits: Edits,
    canvas: Option<Canvas>,
    /// Where the pointer can draw: around the picture too, to reach its corners.
    room: Rect,
    /// Part of a step of the wheel, as touchpads have smaller ones.
    scrolled: f32,
}

/// The picture as it is shown. Only what is being drawn is new in every frame.
struct Canvas {
    area: geometry::Rect,
    zoom: f32,
    /// In the window.
    place: Rect,
    /// The picture without edits, at this zoom.
    empty: Pixmap,
    /// With all that are finished and shown, which are `drawn`.
    finished: Pixmap,
    drawn: Vec<Edit>,
    texture: TextureHandle,
}

impl eframe::App for Editor {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.follow(ui.ctx());
        let mut act = None;
        if let Step::Editing(open) = &mut self.step {
            act = open.follow(ui.ctx());
        }
        // The keyboard is for the picture. After Tab, a button would get the letters.
        ui.input_mut(|input| {
            let is_key = |event: &Event| matches!(event, Event::Key { .. } | Event::Text(_));
            input.events.retain(|event| !is_key(event));
        });
        ui.memory_mut(|memory| {
            if let Some(button) = memory.focused() {
                memory.surrender_focus(button);
            }
        });
        let error = self.error.as_deref();
        let bar = Frame::new()
            .fill(Color32::from_rgb(44, 44, 46))
            .inner_margin(Margin::symmetric(12, 0));
        let bar = Panel::top("bar").exact_size(BAR).frame(bar);
        bar.show(ui, |ui| {
            let (edits, is_saving) = match &mut self.step {
                Step::Editing(open) => (Some(&mut open.edits), false),
                Step::Saving(..) => (None, true),
                _ => (None, false),
            };
            if let Some(clicked) = buttons(ui, edits, is_saving, error) {
                act = Some(clicked);
            }
        });
        let back = Frame::new().fill(BACK).inner_margin(ROOM);
        CentralPanel::default()
            .frame(back)
            .show(ui, |ui| match &mut self.step {
                Step::Editing(open) => open.show(ui),
                Step::Saving(open, _) => open.show(ui),
                Step::Loading(_) | Step::Failed => {}
            });
        match act {
            Some(Act::Close) => ui.ctx().send_viewport_cmd(ViewportCommand::Close),
            Some(Act::Done) => self.save(ui.ctx()),
            None => {}
        }
    }
}

#[derive(Debug, PartialEq)]
enum Act {
    Close,
    Done,
}

impl Editor {
    /// Goes on when a worker has finished.
    fn follow(&mut self, context: &Context) {
        match &self.step {
            Step::Loading(loading) => match result(loading) {
                Some(Ok(picture)) => {
                    let edits = Edits::new(picture.size, COLOURS[0].0);
                    let picture = Arc::new(picture);
                    self.step = Step::Editing(Open {
                        picture,
                        edits,
                        canvas: None,
                        room: Rect::NOTHING,
                        scrolled: 0.0,
                    });
                }
                Some(Err(error)) => {
                    self.error = Some(format!("cannot read the capture: {error}"));
                    self.step = Step::Failed;
                }
                None => {}
            },
            Step::Saving(_, saving) => match result(saving) {
                Some(Ok(())) => {
                    context.send_viewport_cmd(ViewportCommand::Close);
                }
                Some(Err(error)) => {
                    self.error = Some(error);
                    if let Step::Saving(open, _) = std::mem::replace(&mut self.step, Step::Failed) {
                        self.step = Step::Editing(open);
                    }
                }
                None => {}
            },
            Step::Editing(_) | Step::Failed => {}
        }
    }

    fn save(&mut self, context: &Context) {
        let step = std::mem::replace(&mut self.step, Step::Failed);
        let Step::Editing(mut open) = step else {
            self.step = step;
            return;
        };
        open.edits.finish();
        self.error = None;
        let (picture, edits, to) = (open.picture.clone(), open.edits.clone(), self.to.clone());
        let (done, daemon) = (self.done.clone(), self.daemon.clone());
        let (saving, saver) = work(context, move || {
            let edited = paint::finish(&picture, &edits).ok_or("there is no memory for it")?;
            write(&edited, &to)?;
            done.store(true, atomic::Ordering::Relaxed);
            if let Some(daemon) = daemon {
                daemon.tell();
            }
            Ok(())
        });
        *self.saver.lock().unwrap_or_else(PoisonError::into_inner) = Some(saver);
        self.step = Step::Saving(open, saving);
    }
}

/// Writes the result, which only gets its name once it is complete.
fn write(picture: &Picture, to: &Path) -> Result<(), String> {
    let error = |error: std::io::Error| format!("cannot keep the picture: {error}");
    let mut unfinished = OsString::from(to);
    // After a restart of the daemon there can be two editors for a card.
    unfinished.push(format!(".{}.part", std::process::id()));
    let mut options = OpenOptions::new();
    let options = options.write(true).create_new(true).mode(0o600);
    let mut file = BufWriter::new(options.open(&unfinished).map_err(error)?);
    let written = znip_png::write(picture, &mut file)
        .and_then(|()| file.flush().map_err(error))
        .and_then(|()| fs::rename(&unfinished, to).map_err(error));
    if written.is_err() {
        let _ = fs::remove_file(unfinished);
    }
    written
}

/// What a key does. While typing, letters are only that.
fn press(edits: &mut Edits, key: Key, repeat: bool, modifiers: Modifiers) -> Option<Act> {
    match key {
        // Holding these would end the text, and then everything.
        Key::Enter | Key::Escape if repeat => {}
        Key::Z if modifiers.command => drop(edits.undo()),
        Key::Enter if modifiers.command => return Some(Act::Done),
        Key::Enter if edits.is_typing() => edits.finish(),
        Key::Backspace => edits.delete_letter(),
        Key::Escape if edits.has_active_number() => edits.finish(),
        // Only closes the window if nothing is lost.
        Key::Escape if !edits.cancel() && edits.finished().is_empty() => {
            return Some(Act::Close);
        }
        _ if modifiers.any() || edits.is_typing() => {}
        _ => {
            if let Some((tool, ..)) = TOOLS.iter().find(|(.., own)| *own == key) {
                edits.choose(*tool);
            }
            if let Some((colour, _)) = COLOURS.iter().find(|(_, own)| *own == key) {
                edits.set_colour(*colour);
            }
        }
    }
    None
}

/// The row at the top. Without edits only closing works.
fn buttons(
    ui: &mut Ui,
    edits: Option<&mut Edits>,
    is_saving: bool,
    error: Option<&str>,
) -> Option<Act> {
    let mut act = None;
    ui.horizontal_centered(|ui| {
        let is_ready = edits.is_some();
        if let Some(edits) = edits {
            for (tool, name, key) in TOOLS {
                let button = Button::new(name).selected(edits.tool() == tool);
                let mut hint = format!("Key: {}", key.name());
                if tool == Tool::Number {
                    hint += ". Click a number again, or scroll, to change it";
                }
                if ui.add(button).on_hover_text(hint).clicked() {
                    edits.choose(tool);
                }
            }
            ui.add_space(10.0);
            for (colour, _) in COLOURS {
                if swatch(ui, colour, edits.colour() == colour) {
                    edits.set_colour(colour);
                }
            }
            ui.add_space(10.0);
            let can_undo = edits.active().is_some() || !edits.finished().is_empty();
            let undo = ui.add_enabled(can_undo, Button::new("Undo"));
            if undo.on_hover_text("Ctrl+Z").clicked() {
                edits.undo();
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let done = RichText::new("Done").color(Color32::WHITE);
            let done = ui.add_enabled(is_ready, Button::new(done).fill(ACCENT));
            if done.on_hover_text("Ctrl+Enter").clicked() {
                act = Some(Act::Done);
            }
            if ui.add_enabled(!is_saving, Button::new("Cancel")).clicked() {
                act = Some(Act::Close);
            }
            if let Some(error) = error {
                let error = RichText::new(error).color(Color32::from_rgb(255, 105, 97));
                ui.add(egui::Label::new(error).truncate());
            }
        });
    });
    act
}

/// A round button with a colour. Returns whether it was clicked.
fn swatch(ui: &mut Ui, [red, green, blue]: Colour, is_chosen: bool) -> bool {
    let (place, response) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    let colour = Color32::from_rgb(red, green, blue);
    ui.painter().circle_filled(place.center(), 8.0, colour);
    if is_chosen {
        let line = Stroke::new(2.0, Color32::WHITE);
        ui.painter().circle_stroke(place.center(), 11.0, line);
    }
    response.clicked()
}

impl Open {
    /// Passes on what the user did, in that order: a key can choose what a click does.
    /// The clicks were on the picture as it was shown last.
    fn follow(&mut self, context: &Context) -> Option<Act> {
        let scale = context.pixels_per_point();
        let shown = self.canvas.as_ref();
        let shown = shown.map(|canvas| (canvas.place.min, canvas.zoom / scale, canvas.area));
        let at = |pos: Pos2| {
            let (corner, zoom, area) = shown?;
            let from = (pos - corner) / zoom;
            Some(Point::from_xy(
                area.x as f32 + from.x,
                area.y as f32 + from.y,
            ))
        };
        for event in context.input(|input| input.events.clone()) {
            match event {
                Event::Text(text) => self.edits.write(&text),
                Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } => {
                    let act = press(&mut self.edits, key, repeat, modifiers);
                    if act.is_some() {
                        return act;
                    }
                }
                Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    ..
                } => match at(pos) {
                    Some(at) if pressed && self.room.contains(pos) => self.edits.press(at),
                    _ if !pressed => self.edits.release(),
                    _ => {}
                },
                Event::PointerMoved(pos) => {
                    if let Some(at) = at(pos) {
                        self.edits.drag(at);
                    }
                }
                Event::MouseWheel { unit, delta, .. } => {
                    let steps = whole_steps(&mut self.scrolled, unit, delta.y);
                    let pointer = context.input(|input| input.pointer.latest_pos());
                    let pointer = pointer.filter(|pos| self.room.contains(*pos));
                    if let Some(at) = pointer.and_then(at) {
                        self.edits.scroll(at, steps);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn show(&mut self, ui: &mut Ui) {
        let room = ui.available_rect_before_wrap();
        self.room = room.expand(ROOM);
        let cursor = match self.edits.tool() {
            Tool::Text => CursorIcon::Text,
            _ => CursorIcon::Crosshair,
        };
        let response = ui.interact(self.room, ui.scope_id().with("picture"), Sense::hover());
        response.on_hover_cursor(cursor);
        if room.width() < 1.0 || room.height() < 1.0 {
            return;
        }
        self.update(ui.ctx(), room.size());
        let Some(canvas) = &mut self.canvas else {
            return;
        };
        let place = canvas.place_in(room, ui.ctx().pixels_per_point());
        canvas.place = place;
        let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        let painter = ui.painter();
        painter.image(canvas.texture.id(), place, whole, Color32::WHITE);
        if let Some(Shape::Crop(rect)) = self.edits.active().map(|edit| &edit.shape) {
            let zoom = canvas.zoom / ui.ctx().pixels_per_point();
            let corner = Vec2::new(
                (rect.x - canvas.area.x) as f32,
                (rect.y - canvas.area.y) as f32,
            );
            let size = Vec2::new(rect.width as f32, rect.height as f32);
            let kept = Rect::from_min_size(place.min + corner * zoom, size * zoom);
            let dark = Color32::from_black_alpha(140);
            for part in [
                Rect::from_min_max(place.min, Pos2::new(place.max.x, kept.min.y)),
                Rect::from_min_max(Pos2::new(place.min.x, kept.max.y), place.max),
                Rect::from_min_max(
                    Pos2::new(place.min.x, kept.min.y),
                    Pos2::new(kept.min.x, kept.max.y),
                ),
                Rect::from_min_max(
                    Pos2::new(kept.max.x, kept.min.y),
                    Pos2::new(place.max.x, kept.max.y),
                ),
            ] {
                painter.rect_filled(part, 0.0, dark);
            }
            let line = Stroke::new(1.0, Color32::WHITE);
            painter.rect_stroke(kept, 0.0, line, StrokeKind::Outside);
        }
    }

    /// Draws what has changed.
    fn update(&mut self, context: &Context, room: Vec2) {
        let area = self.edits.area();
        let room = room * context.pixels_per_point();
        let fit = room / Vec2::new(area.width as f32, area.height as f32);
        let zoom = fit.min_elem().min(MAX_ZOOM);
        // All pixels have the same size then.
        let zoom = if zoom > 1.0 { zoom.floor() } else { zoom };
        let mut is_new = false;
        let is_same = |canvas: &&mut Canvas| canvas.area == area && canvas.zoom == zoom;
        if self.canvas.as_mut().filter(is_same).is_none() {
            let Some(empty) = zoomed(&self.picture, area, zoom) else {
                return;
            };
            is_new = true;
            let options = TextureOptions::NEAREST;
            let texture = context.load_texture("picture", image(&empty), options);
            self.canvas = Some(Canvas {
                area,
                zoom,
                place: Rect::NOTHING,
                finished: empty.clone(),
                empty,
                drawn: Vec::new(),
                texture,
            });
        }
        let Some(canvas) = &mut self.canvas else {
            return;
        };
        let view = canvas.view();
        let shown: Vec<_> = self.edits.shown().collect();
        let old = shown.iter().copied().take(canvas.drawn.len());
        if !old.eq(&canvas.drawn) {
            canvas.finished = canvas.empty.clone();
            canvas.drawn.clear();
        }
        for edit in shown.into_iter().skip(canvas.drawn.len()) {
            paint::draw(&mut canvas.finished, edit, view);
            canvas.drawn.push(edit.clone());
        }
        if !self.edits.take_change() && !is_new {
            return;
        }
        let image = match self.edits.active() {
            Some(edit) => {
                let mut shown = canvas.finished.clone();
                paint::draw(&mut shown, edit, view);
                paint::draw_caret(&mut shown, edit, view);
                image(&shown)
            }
            None => image(&canvas.finished),
        };
        canvas.texture.set(image, TextureOptions::NEAREST);
    }
}

/// Adds to what was scrolled before, and takes the whole steps from it.
fn whole_steps(scrolled: &mut f32, unit: MouseWheelUnit, delta: f32) -> i32 {
    *scrolled += match unit {
        MouseWheelUnit::Point => delta / POINTS_PER_STEP,
        _ => delta,
    };
    let steps = scrolled.trunc();
    *scrolled -= steps;
    steps as i32
}

impl Canvas {
    /// The middle of the room, on whole pixels, or it would be a blur.
    fn place_in(&self, room: Rect, scale: f32) -> Rect {
        let size = Vec2::new(self.empty.width() as f32, self.empty.height() as f32) / scale;
        let corner = room.min + (room.size() - size) / 2.0;
        let whole = |number: f32| (number * scale).round() / scale;
        Rect::from_min_size(Pos2::new(whole(corner.x), whole(corner.y)), size)
    }

    fn view(&self) -> Transform {
        paint::view(self.area, self.zoom)
    }
}

/// A part of the picture at another size.
fn zoomed(picture: &Picture, area: geometry::Rect, zoom: f32) -> Option<Pixmap> {
    let part = picture.crop(area);
    let side = |length: u32| ((length as f32 * zoom).round() as u32).max(1);
    let size = Size {
        width: side(part.size.width),
        height: side(part.size.height),
    };
    if zoom <= 1.0 {
        return paint::pixmap(&part.shrink(size));
    }
    let part = paint::pixmap(&part)?;
    let mut target = Pixmap::new(size.width, size.height)?;
    let paint = tiny_skia::PixmapPaint::default();
    let zoom = Transform::from_scale(zoom, zoom);
    target.draw_pixmap(0, 0, part.as_ref(), &paint, zoom, None);
    Some(target)
}

fn image(pixmap: &Pixmap) -> ColorImage {
    let size = [pixmap.width() as usize, pixmap.height() as usize];
    ColorImage::from_rgba_premultiplied(size, pixmap.data())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edits() -> Edits {
        let size = Size {
            width: 400,
            height: 300,
        };
        Edits::new(size, COLOURS[0].0)
    }

    fn at(x: f32, y: f32) -> Point {
        Point::from_xy(x, y)
    }

    #[test]
    fn keys_choose_tools_and_colours() {
        let mut edits = edits();
        assert!(edits.tool() == Tool::Arrow);
        for (tool, _, key) in TOOLS {
            assert_eq!(press(&mut edits, key, false, Modifiers::NONE), None);
            assert!(edits.tool() == tool);
        }
        for (colour, key) in COLOURS {
            press(&mut edits, key, false, Modifiers::NONE);
            assert_eq!(edits.colour(), colour);
        }
        // Ctrl+C is not for the crop.
        press(&mut edits, Key::C, false, Modifiers::COMMAND);
        assert!(edits.tool() == Tool::Hide);
        // While typing, letters are only that.
        edits.choose(Tool::Text);
        edits.press(at(10.0, 10.0));
        press(&mut edits, Key::C, false, Modifiers::NONE);
        press(&mut edits, Key::Num1, false, Modifiers::NONE);
        assert!(edits.is_typing() && edits.tool() == Tool::Text);
        assert_eq!(edits.colour(), COLOURS[3].0);
    }

    #[test]
    fn escape_never_loses_what_is_finished() {
        let mut edits = edits();
        let escape = |edits: &mut Edits, repeat| press(edits, Key::Escape, repeat, Modifiers::NONE);
        // Only ends the text, also if the key is held.
        edits.choose(Tool::Text);
        edits.press(at(10.0, 10.0));
        edits.write("a");
        assert_eq!(escape(&mut edits, false), None);
        assert!(!edits.is_typing());
        assert_eq!(escape(&mut edits, true), None);
        assert_eq!(escape(&mut edits, false), Some(Act::Close));
        edits.press(at(10.0, 10.0));
        edits.write("a");
        press(&mut edits, Key::Enter, false, Modifiers::NONE);
        assert_eq!(edits.finished().len(), 1);
        assert_eq!(escape(&mut edits, false), None);
        press(&mut edits, Key::Z, false, Modifiers::COMMAND);
        assert_eq!(escape(&mut edits, false), Some(Act::Close));
    }

    #[test]
    fn small_scrolls_add_up() {
        let mut scrolled = 0.0;
        let mut points = |delta| whole_steps(&mut scrolled, MouseWheelUnit::Point, delta);
        assert_eq!([20.0, 20.0, 25.0, -70.0].map(&mut points), [0, 1, 1, -2]);
        assert_eq!(whole_steps(&mut 0.0, MouseWheelUnit::Line, 1.0), 1);
    }

    #[test]
    fn escape_keeps_a_number() {
        let mut edits = edits();
        edits.choose(Tool::Number);
        edits.press(at(10.0, 10.0));
        for _ in 0..2 {
            let act = press(&mut edits, Key::Escape, false, Modifiers::NONE);
            assert_eq!(act, None);
            assert_eq!(edits.finished().len(), 1);
        }
    }

    #[test]
    fn enter_ends_the_text_and_with_control_everything() {
        let mut edits = edits();
        edits.choose(Tool::Text);
        edits.press(at(10.0, 10.0));
        edits.write("ab");
        press(&mut edits, Key::Backspace, false, Modifiers::NONE);
        assert_eq!(press(&mut edits, Key::Enter, true, Modifiers::NONE), None);
        assert!(edits.is_typing());
        assert_eq!(press(&mut edits, Key::Enter, false, Modifiers::NONE), None);
        assert!(!edits.is_typing());
        assert_eq!(press(&mut edits, Key::Enter, false, Modifiers::NONE), None);
        let done = |edits: &mut Edits, repeat| press(edits, Key::Enter, repeat, Modifiers::COMMAND);
        assert_eq!(done(&mut edits, true), None);
        assert_eq!(done(&mut edits, false), Some(Act::Done));
    }
}
