//! What shows that something is recorded: a frame around the area, and a control with the
//! time that ends it. Both are outside of the area, and so not in the recording. Before it
//! starts, there is a bar in place of the control, which may be anywhere. The picture of the
//! camera is inside, and so in the recording.

use crate::draw::{self, Edge};
use crate::log::log;
use crate::select_view::{Patch, Place, pixel};
use crate::wayland::{Silent, Wayland, show};
use smithay_client_toolkit::compositor::Region;
use smithay_client_toolkit::seat::pointer::{BTN_LEFT, PointerEvent, PointerEventKind};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerSurface,
};
use smithay_client_toolkit::shm::slot::SlotPool;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_shm;
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use znip_core::config;
use znip_core::geometry::{Point, Rect, Size};
use znip_core::recording::{self, Button, Choices};

/// Red, green, blue and opacity.
const RED: [u32; 4] = [u32::MAX, u32::MAX / 4, u32::MAX / 4, u32::MAX];
/// While it is paused.
const GREY: [u32; 4] = [
    u32::MAX / 3 * 2,
    u32::MAX / 3 * 2,
    u32::MAX / 3 * 2,
    u32::MAX,
];

/// Dropping it takes everything off the screen.
pub struct RecordView {
    area: Rect,
    /// Of the monitor.
    scale: u32,
    /// The monitor, once its size is known.
    whole: Option<Size>,
    /// As large as the monitor, and transparent.
    layer: LayerSurface,
    viewport: WpViewport,
    nothing: WlBuffer,
    line: WlBuffer,
    paused_line: WlBuffer,
    lines: Vec<Patch>,
    /// How thick they are.
    thickness: i32,
    /// Makes the rest of the monitor darker, unless the user does not want that.
    shade: Option<WlBuffer>,
    shades: Vec<Patch>,
    /// The bar until it starts, and then the control. Not there if the area leaves no room
    /// for that.
    control: Option<Control>,
    /// What the bar shows, until it starts.
    choices: Option<Choices>,
    camera: Option<CameraBox>,
    /// Where the pointer has taken the frame, and where the area was then.
    taken: Option<((f64, f64), Rect)>,
    seconds: u32,
    is_paused: bool,
}

/// The picture of the camera, which the user can move.
struct CameraBox {
    size: Size,
    at: Point,
    surface: WlSurface,
    subsurface: WlSubsurface,
    pool: SlotPool,
    scale: u32,
    /// What its corners and border do to a picture.
    edges: Vec<Edge>,
    /// Transparent, above it, and as large as the area. It gets the pointer where the picture
    /// is. As it never moves, places on it always mean the same.
    handle: Patch,
    /// Where the pointer has taken it, and where the picture was then.
    taken: Option<((f64, f64), Point)>,
}

struct Control {
    surface: WlSurface,
    subsurface: WlSubsurface,
    pool: SlotPool,
    hovered: Option<Button>,
    pressed: Option<Button>,
}

impl RecordView {
    pub fn new(
        wayland: &Wayland,
        output: &WlOutput,
        place: &Place,
        choices: Choices,
        config: &config::Recording,
    ) -> Result<Self, String> {
        let viewports = wayland.viewports.as_ref();
        let viewports = viewports.ok_or("the compositor lacks wp_viewporter")?;
        let nothing = pixel(wayland, [0; 4])?;
        let line = pixel(wayland, RED)?;
        let paused_line = pixel(wayland, GREY)?;
        let queue = &wayland.queue;
        let surface = wayland.compositor.create_surface(queue);
        let viewport = viewports.get_viewport(&surface, queue, Silent);
        let layer = wayland.layers.create_layer_surface(
            queue,
            surface,
            Layer::Overlay,
            Some("znip-record"),
            Some(output),
        );
        layer.set_anchor(Anchor::all());
        // Over bars too.
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        let region = Region::new(&wayland.compositor).map_err(|error| error.to_string())?;
        layer
            .wl_surface()
            .set_input_region(Some(region.wl_region()));
        let dim = config.dim;
        let shade = (dim > 0).then(|| pixel(wayland, [0, 0, 0, u32::MAX / 100 * dim]));
        let shade = shade.transpose()?;
        // First, as the later ones are above them.
        let patches = || (0..4).map(|_| Patch::new(wayland, layer.wl_surface()));
        let shades = patches().collect::<Result<_, _>>()?;
        let lines = patches().collect::<Result<_, _>>()?;
        // The compositor answers with the size.
        layer.commit();
        Ok(Self {
            area: place.part,
            scale: place.info.scale_factor.clamp(1, 4).unsigned_abs(),
            whole: None,
            layer,
            viewport,
            nothing,
            line,
            paused_line,
            lines,
            thickness: config.frame.cast_signed(),
            shade,
            shades,
            control: None,
            choices: Some(choices),
            camera: None,
            taken: None,
            seconds: 0,
            is_paused: false,
        })
    }

    pub fn is_on(&self, layer: &LayerSurface) -> bool {
        self.layer == *layer
    }

    /// Shows everything on a monitor of that size.
    pub fn configured(&mut self, wayland: &Wayland, size: Size) {
        // It can say so again. With new surfaces, a click on an old one would be lost.
        if self.whole == Some(size) {
            return self.layer.commit();
        }
        let whole = size.rect();
        self.whole = Some(size);
        self.draw_around(size);
        self.hold_pointer(wayland);
        self.put_control(wayland);
        self.viewport.set_destination(whole.width, whole.height);
        let surface = self.layer.wl_surface();
        surface.attach(Some(&self.nothing), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        surface.commit();
        self.draw();
    }

    /// Lets the pointer take the frame where it is now, from the next commit of the layer.
    /// That never moves, so places on it always mean the same.
    fn hold_pointer(&self, wayland: &Wayland) {
        if let Ok(region) = Region::new(&wayland.compositor) {
            let (grip, area) = (recording::grip(self.area), self.area);
            region.add(grip.x, grip.y, grip.width, grip.height);
            region.subtract(area.x, area.y, area.width, area.height);
            let surface = self.layer.wl_surface();
            surface.set_input_region(Some(region.wl_region()));
        }
    }

    pub fn is_frame(&self, surface: &WlSurface) -> bool {
        self.layer.wl_surface() == surface
    }

    /// Lets the user move the area by its frame. Returns where it should be now. `area` is
    /// where it is, or is about to be.
    pub fn on_frame_pointer(
        &mut self,
        wayland: &Wayland,
        event: &PointerEvent,
        area: Rect,
    ) -> Option<Rect> {
        match event.kind {
            PointerEventKind::Press { button, .. } if button == BTN_LEFT => {
                self.taken = Some((event.position, area));
            }
            PointerEventKind::Motion { .. } => {
                let ((x, y), from) = self.taken?;
                let by = |now: f64, before: f64| (now - before).round() as i32;
                let (right, down) = (by(event.position.0, x), by(event.position.1, y));
                return Some(recording::moved(from, right, down, self.whole?));
            }
            PointerEventKind::Release { button, .. } if button == BTN_LEFT => {
                self.let_go_of_frame(wayland);
            }
            PointerEventKind::Leave { .. } => self.let_go_of_frame(wayland),
            _ => {}
        }
        None
    }

    fn let_go_of_frame(&mut self, wayland: &Wayland) {
        if self.taken.take().is_some() {
            self.hold_pointer(wayland);
            self.layer.commit();
        }
    }

    /// Moves the area with all that belongs to it, at once.
    pub fn move_to(&mut self, wayland: &Wayland, area: Rect) {
        let Some(size) = self.whole else {
            return;
        };
        let (right, down) = (area.x - self.area.x, area.y - self.area.y);
        self.area = area;
        self.draw_around(size);
        if let Some(camera) = &mut self.camera {
            camera.at.x += right;
            camera.at.y += down;
            camera.subsurface.set_position(camera.at.x, camera.at.y);
            camera.handle.put(area, &self.nothing);
        }
        if self.taken.is_none() {
            self.hold_pointer(wayland);
        }
        let mut is_new = false;
        // The bar stays where it is.
        if self.choices.is_none() {
            match (recording::control(area, size), &self.control) {
                (Some(at), Some(control)) => control.subsurface.set_position(at.x, at.y),
                (None, _) => self.control = None,
                (Some(_), None) => {
                    self.put_control(wayland);
                    is_new = true;
                }
            }
        }
        self.layer.commit();
        if is_new {
            self.draw();
        }
    }

    /// Makes the compositor show the monitor again, so that a frame under way comes now.
    pub fn nudge(&self) {
        let surface = self.layer.wl_surface();
        surface.attach(Some(&self.nothing), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        surface.commit();
    }

    /// Makes the bar or the control. To be drawn after the next commit of the layer, which
    /// moves it to its place.
    fn put_control(&mut self, wayland: &Wayland) {
        let Some(size) = self.whole else {
            return;
        };
        let place = if self.choices.is_some() {
            Some(recording::bar(size))
        } else {
            recording::control(self.area, size)
        };
        self.control = place.and_then(|at| {
            let surface = wayland.compositor.create_surface(&wayland.queue);
            let parent = self.layer.wl_surface();
            let subsurface =
                wayland
                    .subcompositor
                    .get_subsurface(&surface, parent, &wayland.queue, Silent);
            subsurface.set_position(at.x, at.y);
            // Its picture changes without the rest.
            subsurface.set_desync();
            Some(Control {
                surface,
                subsurface,
                pool: SlotPool::new(4, &wayland.shm).ok()?,
                hovered: None,
                pressed: None,
            })
        });
    }

    /// The choosing is over.
    pub fn start(&mut self, wayland: &Wayland) {
        self.choices = None;
        self.put_control(wayland);
        if let Some(whole) = self.whole {
            self.draw_around(whole);
        }
        self.layer.commit();
        self.draw();
    }

    /// Shows what is chosen, if that is still possible.
    pub fn choose(&mut self, choices: Choices) {
        if self.choices.is_some() {
            self.choices = Some(choices);
            self.draw();
        }
    }

    /// Draws the frame, and makes the rest darker except during a pause.
    fn draw_around(&mut self, monitor: Size) {
        let line = if self.is_paused || self.choices.is_some() {
            &self.paused_line
        } else {
            &self.line
        };
        for (patch, place) in self
            .lines
            .iter_mut()
            .zip(recording::frame(self.area, self.thickness))
        {
            patch.put(place.intersection(monitor.rect()), line);
        }
        let Some(shade) = &self.shade else {
            return;
        };
        for (patch, place) in
            self.shades
                .iter_mut()
                .zip(recording::rest(self.area, self.thickness, monitor))
        {
            let place = if self.is_paused {
                Rect::default()
            } else {
                place
            };
            patch.put(place, shade);
        }
    }

    /// Shows how long the video is, and whether it is paused.
    pub fn tell(&mut self, seconds: u32, is_paused: bool) {
        if (self.seconds, self.is_paused) == (seconds, is_paused) {
            return;
        }
        let is_other = self.is_paused != is_paused;
        (self.seconds, self.is_paused) = (seconds, is_paused);
        self.draw();
        if is_other && let Some(whole) = self.whole {
            self.draw_around(whole);
            self.layer.commit();
        }
    }

    fn draw(&mut self) {
        let Some(control) = &mut self.control else {
            return;
        };
        let scale = self.scale;
        let picture = match &self.choices {
            Some(choices) => draw::bar(choices, control.hovered, scale),
            None => draw::control(self.seconds, self.is_paused, control.hovered, scale),
        };
        let picture = picture.ok_or("no memory".to_string());
        let shown =
            picture.and_then(|picture| show(&control.surface, &mut control.pool, &picture, scale));
        if let Err(error) = shown {
            log(&format!("cannot draw the control of a recording: {error}"));
        }
    }

    /// Shows a dark box for the pictures of a camera, and returns their size in pixels.
    pub fn show_camera(&mut self, wayland: &Wayland, choices: &Choices) -> Option<Size> {
        let size = recording::camera(self.area)?;
        let scale = self.scale;
        let at = recording::camera_place(self.area, size, choices.place);
        let pixels = Size {
            width: size.width * scale,
            height: size.height * scale,
        };
        let parent = self.layer.wl_surface();
        let surface = wayland.compositor.create_surface(&wayland.queue);
        // The one above it has the pointer.
        let nothing = Region::new(&wayland.compositor).ok()?;
        surface.set_input_region(Some(nothing.wl_region()));
        let subsurface =
            wayland
                .subcompositor
                .get_subsurface(&surface, parent, &wayland.queue, Silent);
        subsurface.set_desync();
        let mut camera = CameraBox {
            size,
            at,
            surface,
            subsurface,
            pool: SlotPool::new(4, &wayland.shm).ok()?,
            scale,
            edges: draw::edges(size, scale)?,
            handle: Patch::new(wayland, parent).ok()?,
            taken: None,
        };
        // The bar stays above both.
        if let Some(Control { surface, .. }) = &self.control {
            camera.handle.put_below(surface);
            camera.subsurface.place_below(surface);
            camera.handle.put_above(&camera.surface);
        }
        camera.handle.put(self.area, &self.nothing);
        camera.hold_pointer(wayland, self.area);
        camera.subsurface.set_position(at.x, at.y);
        let dark = [34, 34, 34, 0].repeat(pixels.width as usize * pixels.height as usize);
        self.camera = Some(camera);
        self.layer.commit();
        self.draw_camera(&dark);
        Some(pixels)
    }

    /// Whether the area is large enough for a camera.
    pub fn has_room(&self) -> bool {
        recording::camera(self.area).is_some()
    }

    pub fn hide_camera(&mut self) {
        self.camera = None;
    }

    /// Shows a picture of the size that it asked for.
    pub fn draw_camera(&mut self, picture: &[u8]) {
        if let Some(Err(error)) = self.camera.as_mut().map(|camera| camera.draw(picture)) {
            log(&format!("cannot draw the camera: {error}"));
        }
    }

    pub fn is_camera(&self, surface: &WlSurface) -> bool {
        let camera = self.camera.as_ref();
        camera.is_some_and(|camera| camera.handle.is_on(surface))
    }

    /// Lets the user move the picture of the camera within the area. Returns its place once
    /// it has a new one.
    pub fn on_camera_pointer(
        &mut self,
        wayland: &Wayland,
        event: &PointerEvent,
    ) -> Option<(u16, u16)> {
        let camera = self.camera.as_mut()?;
        match event.kind {
            PointerEventKind::Press { button, .. } if button == BTN_LEFT => {
                camera.taken = Some((event.position, camera.at));
            }
            PointerEventKind::Motion { .. } => {
                let ((x, y), from) = camera.taken?;
                let moved = |now: f64, before: f64| (now - before).round() as i32;
                let at = Point {
                    x: from.x.saturating_add(moved(event.position.0, x)),
                    y: from.y.saturating_add(moved(event.position.1, y)),
                };
                let at = recording::camera_in(self.area, camera.size, at);
                if at != camera.at {
                    camera.at = at;
                    camera.subsurface.set_position(at.x, at.y);
                    self.layer.commit();
                }
            }
            PointerEventKind::Release { button, .. } if button == BTN_LEFT => {
                return self.let_go(wayland);
            }
            // Something else has taken the pointer, such as a lock screen.
            PointerEventKind::Leave { .. } => return self.let_go(wayland),
            _ => {}
        }
        None
    }

    /// Leaves the area and the camera where they are now. Returns the place of the camera if
    /// the user was moving it.
    pub fn let_go(&mut self, wayland: &Wayland) -> Option<(u16, u16)> {
        self.let_go_of_frame(wayland);
        let camera = self.camera.as_mut()?;
        camera.taken.take()?;
        camera.hold_pointer(wayland, self.area);
        self.layer.commit();
        Some(recording::camera_share(self.area, camera.size, camera.at))
    }

    /// Returns the button that the user has clicked.
    pub fn on_pointer(&mut self, event: &PointerEvent) -> Option<Button> {
        let control = self.control.as_mut();
        let control = control.filter(|control| control.surface == event.surface)?;
        // While a button is held, the pointer may be anywhere.
        let (x, y) = event.position;
        let hovered = match event.kind {
            PointerEventKind::Leave { .. } => None,
            _ if self.choices.is_some() => recording::bar_button(x, y),
            _ => recording::button(x, y),
        };
        let mut clicked = None;
        match event.kind {
            PointerEventKind::Leave { .. } => control.pressed = None,
            PointerEventKind::Press { button, .. } if button == BTN_LEFT => {
                control.pressed = hovered;
            }
            PointerEventKind::Release { button, .. } if button == BTN_LEFT => {
                let pressed = control.pressed.take();
                clicked = pressed.filter(|_| pressed == hovered);
            }
            _ => {}
        }
        if control.hovered != hovered {
            control.hovered = hovered;
            self.draw();
        }
        clicked
    }
}

impl CameraBox {
    /// Lets the pointer take the picture where it is now, from the next commit of the layer.
    fn hold_pointer(&self, wayland: &Wayland, area: Rect) {
        let place = Rect {
            x: self.at.x - area.x,
            y: self.at.y - area.y,
            ..self.size.rect()
        };
        self.handle.hold_pointer(wayland, place);
    }

    fn draw(&mut self, picture: &[u8]) -> Result<(), String> {
        let side = |length: u32| i32::try_from(length * self.scale).unwrap_or(i32::MAX);
        let (width, height) = (side(self.size.width), side(self.size.height));
        let format = wl_shm::Format::Argb8888;
        let buffer = self.pool.create_buffer(width, height, width * 4, format);
        let (buffer, canvas) = buffer.map_err(|error| error.to_string())?;
        // It may be a little longer, as buffers start at round places.
        let canvas = canvas.get_mut(..picture.len());
        let canvas = canvas.ok_or("it has another size")?;
        canvas.copy_from_slice(picture);
        let pixels = canvas.as_chunks_mut::<4>().0;
        for pixel in &mut *pixels {
            pixel[3] = 255;
        }
        for edge in &self.edges {
            if let Some(pixel) = pixels.get_mut(edge.at) {
                *pixel = edge.apply(*pixel);
            }
        }
        self.surface.set_buffer_scale(side(1));
        let attached = buffer.attach_to(&self.surface);
        attached.map_err(|error| error.to_string())?;
        self.surface.damage_buffer(0, 0, width, height);
        self.surface.commit();
        Ok(())
    }
}

impl Drop for CameraBox {
    fn drop(&mut self) {
        self.subsurface.destroy();
        self.surface.destroy();
    }
}

impl Drop for RecordView {
    fn drop(&mut self) {
        self.lines.clear();
        self.shades.clear();
        self.control = None;
        self.camera = None;
        self.viewport.destroy();
        self.nothing.destroy();
        self.line.destroy();
        self.paused_line.destroy();
        if let Some(shade) = &self.shade {
            shade.destroy();
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.subsurface.destroy();
        self.surface.destroy();
    }
}
