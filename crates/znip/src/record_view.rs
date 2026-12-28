//! What shows that something is recorded: a frame around the area, and a control with the
//! time that ends it. All of it is outside of the area, and so not in the recording.

use crate::draw;
use crate::log::log;
use crate::select_view::{Patch, pixel};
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
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use znip_core::geometry::{Rect, Size};
use znip_core::recording::{self, Button};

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
    /// The monitor, once its size is known.
    whole: Option<Rect>,
    /// As large as the monitor, and transparent.
    layer: LayerSurface,
    viewport: WpViewport,
    nothing: WlBuffer,
    line: WlBuffer,
    paused_line: WlBuffer,
    lines: Vec<Patch>,
    /// Not there if the area leaves no room for it.
    control: Option<Control>,
    seconds: u32,
    is_paused: bool,
}

struct Control {
    surface: WlSurface,
    subsurface: WlSubsurface,
    pool: SlotPool,
    hovered: Option<Button>,
    pressed: Option<Button>,
}

impl RecordView {
    pub fn new(wayland: &Wayland, output: &WlOutput, area: Rect) -> Result<Self, String> {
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
        let lines = (0..4).map(|_| Patch::new(wayland, layer.wl_surface()));
        let lines = lines.collect::<Result<_, _>>()?;
        // The compositor answers with the size.
        layer.commit();
        Ok(Self {
            area,
            whole: None,
            layer,
            viewport,
            nothing,
            line,
            paused_line,
            lines,
            control: None,
            seconds: 0,
            is_paused: false,
        })
    }

    pub fn is_on(&self, layer: &LayerSurface) -> bool {
        self.layer == *layer
    }

    /// Shows everything on a monitor of that size.
    pub fn configured(&mut self, wayland: &Wayland, size: Size) {
        let whole = size.rect();
        self.whole = Some(whole);
        self.draw_lines(whole);
        self.control = recording::control(self.area, size).and_then(|at| {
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
        self.draw(wayland);
        self.viewport.set_destination(whole.width, whole.height);
        let surface = self.layer.wl_surface();
        surface.attach(Some(&self.nothing), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        surface.commit();
    }

    fn draw_lines(&mut self, whole: Rect) {
        let line = if self.is_paused {
            &self.paused_line
        } else {
            &self.line
        };
        for (patch, place) in self.lines.iter_mut().zip(recording::frame(self.area)) {
            patch.put(place.intersection(whole), line);
        }
    }

    /// Shows how long the video is, and whether it is paused.
    pub fn tell(&mut self, wayland: &Wayland, seconds: u32, is_paused: bool) {
        if (self.seconds, self.is_paused) == (seconds, is_paused) {
            return;
        }
        let is_other = self.is_paused != is_paused;
        (self.seconds, self.is_paused) = (seconds, is_paused);
        self.draw(wayland);
        if is_other && let Some(whole) = self.whole {
            self.draw_lines(whole);
            self.layer.commit();
        }
    }

    fn draw(&mut self, wayland: &Wayland) {
        let Some(control) = &mut self.control else {
            return;
        };
        let scale = wayland.largest_scale();
        let picture = draw::control(self.seconds, self.is_paused, control.hovered, scale);
        let picture = picture.ok_or("no memory".to_string());
        let shown =
            picture.and_then(|picture| show(&control.surface, &mut control.pool, &picture, scale));
        if let Err(error) = shown {
            log(&format!("cannot draw the control of a recording: {error}"));
        }
    }

    /// Returns the button that the user has clicked.
    pub fn on_pointer(&mut self, wayland: &Wayland, event: &PointerEvent) -> Option<Button> {
        let control = self.control.as_mut();
        let control = control.filter(|control| control.surface == event.surface)?;
        // While a button is held, the pointer may be anywhere.
        let (x, y) = event.position;
        let hovered = match event.kind {
            PointerEventKind::Leave { .. } => None,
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
            self.draw(wayland);
        }
        clicked
    }
}

impl Drop for RecordView {
    fn drop(&mut self) {
        self.lines.clear();
        self.control = None;
        self.viewport.destroy();
        self.nothing.destroy();
        self.line.destroy();
        self.paused_line.destroy();
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.subsurface.destroy();
        self.surface.destroy();
    }
}
