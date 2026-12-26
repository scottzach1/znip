//! The surfaces for selecting, one for each monitor. For a region they show what was on
//! it when it was captured, and get darker around the selection. To pick a window they
//! are transparent, and only the window below the pointer gets lighter.
//!
//! The picture is only drawn once, straight from the memory of the capture. The parts
//! above it are single pixels that the compositor stretches, so moving the pointer costs
//! nothing, however large the monitor is.

use crate::capture::Pixels;
use crate::daemon::App;
use crate::jobs::Monitor;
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
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use znip_core::bspwm::{self, Placed, Window};
use znip_core::geometry::{Point, Rect, Size};
use znip_core::selection::{self, Selection};

/// The number of the key, wherever the keyboard layout has moved Escape.
const ESCAPE: u32 = 1;
/// How dark it is around the selection, of `u32::MAX`.
const SHADE: u32 = u32::MAX / 5 * 2;

/// How thick the line around a window is.
const EDGE: i32 = 3;

/// Dropping it ends the selection.
pub struct SelectView {
    screens: Vec<Screen>,
    keyboard: Option<WlKeyboard>,
    /// For the first four patches: what is around a region, or on a window.
    shade: WlBuffer,
    /// For the others.
    line: WlBuffer,
    /// Only to pick one.
    windows: Option<Windows>,
}

/// The windows on screen.
struct Windows {
    placed: Vec<Placed>,
    hovered: Option<usize>,
    /// Where the button went down.
    pressed: Option<usize>,
}

struct Screen {
    info: OutputInfo,
    /// What was on it. Only gone when the view is about to end.
    pixels: Option<Pixels>,
    /// That, or something transparent.
    picture: WlBuffer,
    viewport: WpViewport,
    layer: LayerSurface,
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
    Region(Box<OutputInfo>, Pixels, Rect, Size),
    /// A window, and the monitor with the pointer.
    Window(Window, Box<OutputInfo>),
}

impl SelectView {
    /// To select a part of one of the monitors that were captured.
    pub fn region(wayland: &Wayland, frozen: Vec<(Monitor, Pixels)>) -> Result<Self, String> {
        let mut view = Self::new(wayland, [0, 0, 0, SHADE], [u32::MAX; 4])?;
        for (monitor, mut pixels) in frozen {
            let picture = pixels.buffer(&wayland.queue);
            let screen = Screen::new(wayland, monitor, picture, Some(pixels))?;
            view.screens.push(screen);
        }
        Ok(view)
    }

    /// To pick one of these windows, which go from the bottom to the top.
    pub fn windows(wayland: &Wayland, placed: Vec<Placed>) -> Result<Self, String> {
        // Or it would be unclear what the keyboard and mouse are waiting for.
        if placed.is_empty() {
            return Err("there is no window to pick".into());
        }
        let [red, green, blue] = [u32::MAX / 4, u32::MAX / 2, u32::MAX];
        // The colours have to be multiplied with how opaque they are.
        let light = [red / 4, green / 4, blue / 4, u32::MAX / 4];
        let mut view = Self::new(wayland, light, [red, green, blue, u32::MAX])?;
        view.windows = Some(Windows {
            placed,
            hovered: None,
            pressed: None,
        });
        for monitor in wayland.outputs() {
            let nothing = pixel(wayland, [0; 4])?;
            let screen = Screen::new(wayland, monitor, nothing, None)?;
            view.screens.push(screen);
        }
        // Without a surface nothing could end it.
        if view.screens.is_empty() {
            return Err("there is no monitor".into());
        }
        Ok(view)
    }

    fn new(wayland: &Wayland, shade: [u32; 4], line: [u32; 4]) -> Result<Self, String> {
        Ok(Self {
            screens: Vec::new(),
            shade: pixel(wayland, shade)?,
            line: pixel(wayland, line)?,
            keyboard: wayland.keyboard(Keys),
            windows: None,
        })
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
            screen.select(&self.shade, &self.line);
            self.highlight();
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
        // When it goes up, or the window below would get that.
        if matches!(event.kind, PointerEventKind::Release { button, .. } if button == BTN_RIGHT) {
            return Some(Choice::Cancel);
        }
        if let Some(windows) = &mut self.windows {
            let before = windows.hovered;
            match event.kind {
                PointerEventKind::Leave { .. } => windows.hovered = None,
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    let (x, y) = screen.info.logical_position.unwrap_or_default();
                    let at = Point {
                        x: x.saturating_add(at.x),
                        y: y.saturating_add(at.y),
                    };
                    windows.hovered = bspwm::window_at(&windows.placed, at);
                }
                PointerEventKind::Press { button, .. } if button == BTN_LEFT => {
                    windows.pressed = windows.hovered;
                }
                PointerEventKind::Release { button, .. } if button == BTN_LEFT => {
                    let pressed = windows.pressed.take()?;
                    if windows.hovered == Some(pressed) {
                        let window = windows.placed.get(pressed)?.window.clone();
                        return Some(Choice::Window(window, Box::new(screen.info.clone())));
                    }
                }
                _ => {}
            }
            if windows.hovered != before {
                self.highlight();
            }
            return None;
        }
        match event.kind {
            PointerEventKind::Press { button, .. } if button == BTN_LEFT => selection.press(at),
            PointerEventKind::Motion { .. } => selection.drag(at),
            PointerEventKind::Release { button, .. } if button == BTN_LEFT => {
                if let Some(rect) = selection.release() {
                    let info = Box::new(screen.info.clone());
                    return Some(Choice::Region(info, screen.pixels.take()?, rect, *size));
                }
            }
            _ => return None,
        }
        screen.select(&self.shade, &self.line);
        None
    }

    /// Shows which window would be picked, on every monitor that it is on.
    fn highlight(&mut self) {
        let Some(Windows {
            placed, hovered, ..
        }) = &self.windows
        else {
            return;
        };
        let window = hovered.and_then(|hovered| placed.get(hovered));
        let window = window.map_or(Rect::default(), |window| window.content);
        let light = hovered.map_or_else(Default::default, |hovered| {
            bspwm::uncovered(placed, hovered)
        });
        for screen in &mut self.screens {
            let Some((size, _)) = &screen.selection else {
                continue;
            };
            let (x, y) = screen.info.logical_position.unwrap_or_default();
            let here = |rect: Rect| {
                let rect = Rect {
                    x: rect.x.saturating_sub(x),
                    y: rect.y.saturating_sub(y),
                    ..rect
                };
                rect.intersection(size.rect())
            };
            let edges = selection::edges(here(window), EDGE);
            screen.put(light.map(here), edges, &self.shade, &self.line);
        }
    }
}

/// A buffer to stretch, with red, green, blue and opacity.
fn pixel(wayland: &Wayland, [red, green, blue, alpha]: [u32; 4]) -> Result<WlBuffer, String> {
    let pixels = wayland.pixels.as_ref();
    let pixels = pixels.ok_or("the compositor lacks wp_single_pixel_buffer_manager_v1")?;
    Ok(pixels.create_u32_rgba_buffer(red, green, blue, alpha, &wayland.queue, Silent))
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
    fn new(
        wayland: &Wayland,
        (output, info): Monitor,
        picture: WlBuffer,
        pixels: Option<Pixels>,
    ) -> Result<Self, String> {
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
            Some(&output),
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
            info,
            picture,
            pixels,
            viewport,
            layer,
            patches,
            selection: None,
        })
    }

    /// Sets the picture for a surface of that size. It shows once the patches are there.
    fn show(&self, size: Size) {
        let side = |length: u32| i32::try_from(length).unwrap_or(i32::MAX);
        let surface = self.layer.wl_surface();
        surface.attach(Some(&self.picture), 0, 0);
        if let Some(pixels) = &self.pixels {
            surface.set_buffer_transform(pixels.turned());
        }
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        self.viewport
            .set_destination(side(size.width), side(size.height));
    }

    /// Shows the region.
    fn select(&mut self, shade: &WlBuffer, line: &WlBuffer) {
        if self.pixels.is_some()
            && let Some((_, selection)) = &self.selection
        {
            self.put(selection.around(), selection.lines(), shade, line);
        }
    }

    fn put(&mut self, shades: [Rect; 4], lines: [Rect; 4], shade: &WlBuffer, line: &WlBuffer) {
        let shades = shades.map(|place| (place, shade));
        let lines = lines.map(|place| (place, line));
        for (patch, (place, pixel)) in self.patches.iter_mut().zip(shades.into_iter().chain(lines))
        {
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
