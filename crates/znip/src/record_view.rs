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
use znip_core::recording;

/// Red, green, blue and opacity.
const RED: [u32; 4] = [u32::MAX, u32::MAX / 4, u32::MAX / 4, u32::MAX];

/// Dropping it takes everything off the screen.
pub struct RecordView {
    area: Rect,
    /// As large as the monitor, and transparent.
    layer: LayerSurface,
    viewport: WpViewport,
    nothing: WlBuffer,
    line: WlBuffer,
    lines: Vec<Patch>,
    /// Not there if the area leaves no room for it.
    control: Option<Control>,
    seconds: u32,
}

struct Control {
    surface: WlSurface,
    subsurface: WlSubsurface,
    pool: SlotPool,
    is_hovered: bool,
    is_pressed: bool,
}

impl RecordView {
    pub fn new(wayland: &Wayland, output: &WlOutput, area: Rect) -> Result<Self, String> {
        let viewports = wayland.viewports.as_ref();
        let viewports = viewports.ok_or("the compositor lacks wp_viewporter")?;
        let nothing = pixel(wayland, [0; 4])?;
        let line = pixel(wayland, RED)?;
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
            layer,
            viewport,
            nothing,
            line,
            lines,
            control: None,
            seconds: 0,
        })
    }

    /// Whether it was its surface.
    pub fn configured(&mut self, wayland: &Wayland, layer: &LayerSurface, size: Size) -> bool {
        if self.layer != *layer {
            return false;
        }
        let whole = size.rect();
        if whole.is_empty() {
            return true;
        }
        for (patch, place) in self.lines.iter_mut().zip(recording::frame(self.area)) {
            patch.put(place.intersection(whole), &self.line);
        }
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
                is_hovered: false,
                is_pressed: false,
            })
        });
        self.draw(wayland);
        self.viewport.set_destination(whole.width, whole.height);
        let surface = self.layer.wl_surface();
        surface.attach(Some(&self.nothing), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        surface.commit();
        true
    }

    /// Shows how long it has been recording.
    pub fn tell(&mut self, wayland: &Wayland, seconds: u32) {
        if self.seconds != seconds {
            self.seconds = seconds;
            self.draw(wayland);
        }
    }

    fn draw(&mut self, wayland: &Wayland) {
        let Some(control) = &mut self.control else {
            return;
        };
        let scale = wayland.largest_scale();
        let picture = draw::control(self.seconds, control.is_hovered, scale);
        let picture = picture.ok_or("no memory".to_string());
        let shown =
            picture.and_then(|picture| show(&control.surface, &mut control.pool, &picture, scale));
        if let Err(error) = shown {
            log(&format!("cannot draw the control of a recording: {error}"));
        }
    }

    /// Returns whether the user clicked the control.
    pub fn on_pointer(&mut self, wayland: &Wayland, event: &PointerEvent) -> bool {
        let control = self.control.as_mut();
        let Some(control) = control.filter(|control| control.surface == event.surface) else {
            return false;
        };
        let was_hovered = control.is_hovered;
        match event.kind {
            PointerEventKind::Enter { .. } => control.is_hovered = true,
            PointerEventKind::Leave { .. } => {
                (control.is_hovered, control.is_pressed) = (false, false);
            }
            PointerEventKind::Press { button, .. } if button == BTN_LEFT => {
                control.is_pressed = true;
            }
            PointerEventKind::Release { button, .. } if button == BTN_LEFT => {
                let (x, y) = event.position;
                let size = recording::CONTROL;
                // While it is held, the pointer may be anywhere.
                let is_on =
                    (0.0..size.width.into()).contains(&x) && (0.0..size.height.into()).contains(&y);
                return std::mem::take(&mut control.is_pressed) && is_on;
            }
            _ => {}
        }
        if control.is_hovered != was_hovered {
            self.draw(wayland);
        }
        false
    }
}

impl Drop for RecordView {
    fn drop(&mut self) {
        self.lines.clear();
        self.control = None;
        self.viewport.destroy();
        self.nothing.destroy();
        self.line.destroy();
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.subsurface.destroy();
        self.surface.destroy();
    }
}
