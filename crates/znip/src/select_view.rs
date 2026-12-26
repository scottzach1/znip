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

/// The colour of what is about windows. Red, green, blue and opacity.
const ACCENT: [u32; 4] = [u32::MAX / 4, u32::MAX / 2, u32::MAX, u32::MAX];
/// How thick the line around a window is.
const EDGE: i32 = 3;

/// Dropping it ends the selection.
pub struct SelectView {
    /// Shows the screen as it is, to pick a window.
    is_live: bool,
    screens: Vec<Screen>,
    keyboard: Option<WlKeyboard>,
    /// For the first four patches: what is around a region, or on a window.
    shade: WlBuffer,
    /// For the others, around a region.
    line: WlBuffer,
    /// The same around a window.
    accent: WlBuffer,
    /// Those that a click can mean.
    windows: Option<Windows>,
}

/// The windows on screen.
struct Windows {
    placed: Vec<Placed>,
    hovered: Option<usize>,
    /// Where the button went down.
    pressed: Option<usize>,
}

impl Windows {
    fn new(placed: Vec<Placed>) -> Self {
        Self {
            placed,
            hovered: None,
            pressed: None,
        }
    }

    /// The window that a drag on a monitor means.
    fn snap(&self, screen: &Screen, rect: Rect) -> Option<usize> {
        let (size, _) = screen.selection.as_ref()?;
        let everywhere = |rect: Rect| {
            let Point { x, y } = screen.everywhere(Point {
                x: rect.x,
                y: rect.y,
            });
            Rect { x, y, ..rect }
        };
        bspwm::snap(&self.placed, everywhere(rect), everywhere(size.rect()))
    }
}

struct Screen {
    info: OutputInfo,
    /// What was on it. Not there if the view is live, or about to end.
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
    pixel: Option<WlBuffer>,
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
    /// To select a part of one of the monitors that were captured, or one of the windows,
    /// which go from the bottom to the top.
    pub fn frozen(
        wayland: &Wayland,
        frozen: Vec<(Monitor, Pixels)>,
        windows: Option<Vec<Placed>>,
    ) -> Result<Self, String> {
        let mut view = Self::new(wayland, [0, 0, 0, SHADE])?;
        view.windows = windows.map(Windows::new);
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
        // The colours have to be multiplied with how opaque they are.
        let light = ACCENT.map(|part| part / 4);
        let mut view = Self::new(wayland, light)?;
        view.is_live = true;
        view.windows = Some(Windows::new(placed));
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

    fn new(wayland: &Wayland, shade: [u32; 4]) -> Result<Self, String> {
        Ok(Self {
            is_live: false,
            screens: Vec::new(),
            shade: pixel(wayland, shade)?,
            line: pixel(wayland, [u32::MAX; 4])?,
            accent: pixel(wayland, ACCENT)?,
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
            let windows = self.windows.as_ref();
            let selection = if windows.is_some_and(|windows| !windows.placed.is_empty()) {
                Selection::on_windows(size)
            } else {
                Selection::new(size)
            };
            screen.selection = Some((size, selection));
            screen.show(size);
            self.update();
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
        let at = Point {
            x: event.position.0.floor() as i32,
            y: event.position.1.floor() as i32,
        };
        let place = screen.everywhere(at);
        let (size, selection) = screen.selection.as_mut()?;
        let size = *size;
        // When it goes up, or the window below would get that.
        if matches!(event.kind, PointerEventKind::Release { button, .. } if button == BTN_RIGHT) {
            return Some(Choice::Cancel);
        }
        let is_left = |button| button == BTN_LEFT;
        let is_press =
            matches!(event.kind, PointerEventKind::Press { button, .. } if is_left(button));
        let is_release =
            matches!(event.kind, PointerEventKind::Release { button, .. } if is_left(button));
        let mut has_changed = false;
        if let Some(windows) = &mut self.windows {
            let hovered = match event.kind {
                PointerEventKind::Leave { .. } => None,
                _ => bspwm::window_at(&windows.placed, place),
            };
            has_changed = hovered != windows.hovered;
            windows.hovered = hovered;
            if is_press {
                windows.pressed = hovered;
            }
        }
        if self.is_live {
            let windows = self.windows.as_mut()?;
            if is_release
                && let Some(pressed) = windows.pressed.take()
                && windows.hovered == Some(pressed)
            {
                let window = windows.placed.get(pressed)?.window.clone();
                return Some(Choice::Window(window, Box::new(screen.info.clone())));
            }
            if has_changed {
                self.update();
            }
            return None;
        }
        match event.kind {
            _ if is_press => selection.press(at),
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => selection.drag(at),
            PointerEventKind::Leave { .. } => {}
            _ if is_release => {
                let dragged = selection.dragged();
                let rect = selection.release();
                let meant = self.windows.as_mut().and_then(|windows| {
                    let pressed = windows.pressed.take();
                    let meant = match dragged {
                        Some(rect) => windows.snap(screen, rect),
                        None => pressed,
                    };
                    Some(windows.placed.get(meant?)?.window.clone())
                });
                let info = Box::new(screen.info.clone());
                if let Some(window) = meant {
                    return Some(Choice::Window(window, info));
                }
                if let Some(rect) = rect {
                    return Some(Choice::Region(info, screen.pixels.take()?, rect, size));
                }
            }
            _ => return None,
        }
        self.update();
        None
    }

    /// Shows what would be captured now.
    fn update(&mut self) {
        if self.is_live {
            return self.highlight();
        }
        let mut dragged = None;
        for screen in &self.screens {
            let rect = screen.selection.as_ref().and_then(|(_, s)| s.dragged());
            if let Some(rect) = rect {
                dragged = Some((screen.layer.wl_surface().clone(), rect));
                let windows = self.windows.as_ref();
                if let Some(meant) = windows.and_then(|windows| windows.snap(screen, rect)) {
                    return self.cut_out_window(Some(meant));
                }
            }
        }
        let Some((surface, rect)) = dragged else {
            let windows = self.windows.as_ref();
            return self.cut_out_window(windows.and_then(|w| w.pressed.or(w.hovered)));
        };
        for screen in &mut self.screens {
            let is_here = *screen.layer.wl_surface() == surface;
            let rect = if is_here { rect } else { Rect::default() };
            screen.cut_out(rect, selection::frame(rect), &self.shade, &self.line);
        }
    }

    /// Leaves a window bright on every monitor that it is on, and the rest dark.
    fn cut_out_window(&mut self, window: Option<usize>) {
        let placed = self.windows.as_ref().and_then(|w| w.placed.get(window?));
        let window = placed.map_or(Rect::default(), |placed| placed.content);
        for screen in &mut self.screens {
            screen.cut_out(
                screen.here(window),
                screen.edges(window),
                &self.shade,
                &self.accent,
            );
        }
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
            if screen.selection.is_none() {
                continue;
            }
            let edges = screen.edges(window);
            let light = light.map(|rect| screen.here(rect));
            screen.put(light, edges, &self.shade, &self.accent);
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
        self.accent.destroy();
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
                pixel: None,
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

    /// The lines of a window that are on this monitor. None where it goes on to another.
    fn edges(&self, window: Rect) -> [Rect; 4] {
        selection::edges(window, EDGE).map(|line| self.here(line))
    }

    /// The part of a place on all monitors that is on this one, from its own corner.
    fn here(&self, rect: Rect) -> Rect {
        let (x, y) = self.info.logical_position.unwrap_or_default();
        let rect = Rect {
            x: rect.x.saturating_sub(x),
            y: rect.y.saturating_sub(y),
            ..rect
        };
        let size = self.selection.as_ref().map(|(size, _)| size.rect());
        rect.intersection(size.unwrap_or_default())
    }

    /// The other way round.
    fn everywhere(&self, at: Point) -> Point {
        let (x, y) = self.info.logical_position.unwrap_or_default();
        Point {
            x: x.saturating_add(at.x),
            y: y.saturating_add(at.y),
        }
    }

    /// Leaves a part bright, with lines around it.
    fn cut_out(&mut self, rect: Rect, lines: [Rect; 4], shade: &WlBuffer, line: &WlBuffer) {
        if let Some((size, _)) = &self.selection {
            let whole = size.rect();
            let lines = lines.map(|line| line.intersection(whole));
            self.put(selection::around(whole, rect), lines, shade, line);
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
        if place == self.place && (place.is_empty() || self.pixel.as_ref() == Some(pixel)) {
            return;
        }
        self.place = place;
        self.pixel = Some(pixel.clone());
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
