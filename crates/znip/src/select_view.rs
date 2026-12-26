//! The surfaces for selecting: every monitor shows what was on it when it was captured,
//! and gets darker around the selection.
//!
//! The picture is only drawn once, straight from the memory of the capture. The parts
//! above it are single pixels that the compositor stretches, so moving the pointer costs
//! nothing, however large the monitor is.

use crate::capture::Pixels;
use crate::daemon::App;
use crate::wayland::{Silent, Wayland};
use smithay_client_toolkit::compositor::Region;
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::output::OutputInfo;
use smithay_client_toolkit::seat::pointer::{BTN_LEFT, BTN_RIGHT, PointerEvent, PointerEventKind};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerSurface,
};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_keyboard::{self, KeyState, WlKeyboard};
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use znip_core::geometry::{Point, Rect, Size};
use znip_core::selection::Selection;

/// The number of the key, wherever the keyboard layout has moved Escape.
const ESCAPE: u32 = 1;
/// How dark it is around the selection, of `u32::MAX`.
const SHADE: u32 = u32::MAX / 5 * 2;

/// Dropping it ends the selection.
pub struct SelectView {
    screens: Vec<Screen>,
    keyboard: Option<WlKeyboard>,
    shade: WlBuffer,
    line: WlBuffer,
}

/// A monitor with what was on it.
pub struct Frozen {
    pub output: WlOutput,
    pub info: OutputInfo,
    pub pixels: Pixels,
}

struct Screen {
    /// Only gone when the view is about to end.
    frozen: Option<Frozen>,
    picture: WlBuffer,
    viewport: WpViewport,
    layer: LayerSurface,
    /// Four that are dark and four lines.
    patches: Vec<Patch>,
    /// Unknown until the compositor tells the size.
    selection: Option<(Size, Selection)>,
}

/// A stretched pixel.
struct Patch {
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: WpViewport,
    place: Rect,
}

/// What the user wants.
pub enum Choice {
    Cancel,
    /// A part of a monitor, on a surface of that size.
    Region(Box<Frozen>, Rect, Size),
}

impl SelectView {
    /// Covers every monitor that was captured.
    pub fn new(wayland: &Wayland, frozen: Vec<Frozen>) -> Result<Self, String> {
        let pixels = wayland.pixels.as_ref();
        let pixels = pixels.ok_or("the compositor lacks wp_single_pixel_buffer_manager_v1")?;
        let queue = &wayland.queue;
        let pixel =
            |light, alpha| pixels.create_u32_rgba_buffer(light, light, light, alpha, queue, Silent);
        let mut view = Self {
            screens: Vec::new(),
            keyboard: wayland.keyboard(Keys),
            shade: pixel(0, SHADE),
            line: pixel(u32::MAX, u32::MAX),
        };
        for frozen in frozen {
            view.screens.push(Screen::new(wayland, frozen)?);
        }
        Ok(view)
    }

    /// Listens to the keyboard that the seat has now, if any.
    pub fn listen(&mut self, wayland: &Wayland) {
        self.deafen();
        self.keyboard = wayland.keyboard(Keys);
    }

    fn deafen(&mut self) {
        if let Some(keyboard) = self.keyboard.take()
            && keyboard.version() >= wl_keyboard::REQ_RELEASE_SINCE
        {
            keyboard.release();
        }
    }

    /// Whether it was one of its surfaces.
    pub fn configured(&mut self, layer: &LayerSurface, size: Size) -> bool {
        let Some(screen) = self.screens.iter_mut().find(|s| s.layer == *layer) else {
            return false;
        };
        let is_known = screen.selection.as_ref().is_some_and(|(s, _)| *s == size);
        if !is_known && size.width > 0 && size.height > 0 {
            screen.selection = Some((size, Selection::new(size)));
            screen.show(size);
            screen.update(&self.shade, &self.line);
        }
        true
    }

    /// Without the monitor of that surface. Returns whether any is left.
    pub fn closed(&mut self, layer: &LayerSurface) -> bool {
        self.screens.retain(|screen| screen.layer != *layer);
        !self.screens.is_empty()
    }

    pub fn has(&self, surface: &WlSurface) -> bool {
        let mut screens = self.screens.iter();
        screens.any(|screen| screen.layer.wl_surface() == surface)
    }

    pub fn on_pointer(&mut self, event: &PointerEvent) -> Option<Choice> {
        let is_here = |screen: &&mut Screen| *screen.layer.wl_surface() == event.surface;
        let screen = self.screens.iter_mut().find(is_here)?;
        let (size, selection) = screen.selection.as_mut()?;
        let at = Point {
            x: event.position.0.floor() as i32,
            y: event.position.1.floor() as i32,
        };
        match event.kind {
            PointerEventKind::Press { button, .. } if button == BTN_RIGHT => {
                return Some(Choice::Cancel);
            }
            PointerEventKind::Press { button, .. } if button == BTN_LEFT => selection.press(at),
            PointerEventKind::Motion { .. } => selection.drag(at),
            PointerEventKind::Release { button, .. } if button == BTN_LEFT => {
                if let Some(rect) = selection.release() {
                    let size = *size;
                    let frozen = Box::new(screen.frozen.take()?);
                    return Some(Choice::Region(frozen, rect, size));
                }
            }
            _ => return None,
        }
        screen.update(&self.shade, &self.line);
        None
    }
}

impl Drop for SelectView {
    fn drop(&mut self) {
        self.screens.clear();
        self.deafen();
        self.shade.destroy();
        self.line.destroy();
    }
}

impl Screen {
    fn new(wayland: &Wayland, mut frozen: Frozen) -> Result<Self, String> {
        let viewports = wayland.viewports.as_ref();
        let viewports = viewports.ok_or("the compositor lacks wp_viewporter")?;
        let queue = &wayland.queue;
        let surface = wayland.compositor.create_surface(queue);
        let viewport = viewports.get_viewport(&surface, queue, Silent);
        let layer = wayland.layers.create_layer_surface(
            queue,
            surface,
            Layer::Overlay,
            Some("znip-select"),
            Some(&frozen.output),
        );
        layer.set_anchor(Anchor::all());
        // Over bars too.
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        let nothing = Region::new(&wayland.compositor).map_err(|error| error.to_string())?;
        let patch = |_| {
            let surface = wayland.compositor.create_surface(queue);
            // The pointer goes through to the picture.
            surface.set_input_region(Some(nothing.wl_region()));
            let parent = layer.wl_surface();
            Patch {
                subsurface: wayland
                    .subcompositor
                    .get_subsurface(&surface, parent, queue, Silent),
                viewport: viewports.get_viewport(&surface, queue, Silent),
                surface,
                place: Rect::default(),
            }
        };
        let patches = (0..8).map(patch).collect();
        // The compositor answers with the size.
        layer.commit();
        Ok(Self {
            picture: frozen.pixels.buffer(queue),
            frozen: Some(frozen),
            viewport,
            layer,
            patches,
            selection: None,
        })
    }

    /// Shows the picture, on a surface of that size.
    fn show(&self, size: Size) {
        let Some(frozen) = &self.frozen else {
            return;
        };
        let side = |length: u32| i32::try_from(length).unwrap_or(i32::MAX);
        let surface = self.layer.wl_surface();
        surface.attach(Some(&self.picture), 0, 0);
        surface.set_buffer_transform(frozen.pixels.turned());
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        self.viewport
            .set_destination(side(size.width), side(size.height));
    }

    fn update(&mut self, shade: &WlBuffer, line: &WlBuffer) {
        let Some((_, selection)) = &self.selection else {
            return;
        };
        let dark = selection.around().map(|place| (place, shade));
        let lines = selection.lines().map(|place| (place, line));
        for (patch, (place, pixel)) in self.patches.iter_mut().zip(dark.into_iter().chain(lines)) {
            patch.put(place, pixel);
        }
        // All of them move with it at once.
        self.layer.commit();
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.patches.clear();
        self.viewport.destroy();
        self.picture.destroy();
    }
}

impl Patch {
    fn put(&mut self, place: Rect, pixel: &WlBuffer) {
        if place == self.place {
            return;
        }
        self.place = place;
        if place.is_empty() {
            self.surface.attach(None, 0, 0);
        } else {
            self.subsurface.set_position(place.x, place.y);
            self.viewport.set_destination(place.width, place.height);
            self.surface.attach(Some(pixel), 0, 0);
            self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        }
        self.surface.commit();
    }
}

impl Drop for Patch {
    fn drop(&mut self) {
        self.viewport.destroy();
        self.subsurface.destroy();
        self.surface.destroy();
    }
}

/// Marks the keyboard, which only exists while something is selected.
pub struct Keys;

impl Dispatch2<WlKeyboard, App> for Keys {
    fn event(
        &self,
        app: &mut App,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        if let wl_keyboard::Event::Key {
            key: ESCAPE,
            state: WEnum::Value(KeyState::Pressed),
            ..
        } = event
        {
            app.choose(Choice::Cancel);
        }
    }
}
