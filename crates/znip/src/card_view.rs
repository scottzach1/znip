//! The surfaces with the cards, one for each monitor that has any.
//!
//! A surface is as high as the monitor and mostly transparent, so it does not have to
//! change its size with every card. Only the cards themselves take clicks.

use crate::draw::{self, Hover};
use crate::log::log;
use crate::wayland::Wayland;
use smithay_client_toolkit::compositor::Region;
use smithay_client_toolkit::seat::pointer::{BTN_LEFT, PointerEvent, PointerEventKind};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerSurface,
};
use smithay_client_toolkit::shm::slot::SlotPool;
use std::collections::HashMap;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_shm;
use wayland_client::protocol::wl_surface::WlSurface;
use znip_core::cards::{self, Action, CardId, Cards, Scene};
use znip_core::config::Corner;
use znip_core::geometry::{Point, Size};
use znip_core::picture::Picture;

/// After closing a card another one takes its place. A click that follows at once was
/// meant for the first.
const QUIET: u64 = 400;

#[derive(Default)]
pub struct CardView {
    surfaces: Vec<Surface>,
    pointer: Option<Pointer>,
    /// Until when clicks do not count.
    quiet_until: u64,
}

struct Surface {
    /// The name of the monitor.
    output: String,
    corner: Corner,
    layer: LayerSurface,
    pool: SlotPool,
    /// In logical pixels. Unknown until the compositor tells.
    size: Option<Size>,
    drawn: Option<Drawn>,
}

/// What a surface shows.
#[derive(PartialEq)]
struct Drawn {
    scene: Scene,
    hover: Hover,
    size: Size,
    scale: u32,
}

struct Pointer {
    /// Not the layer surface, which would keep it on the screen.
    surface: WlSurface,
    at: Point,
    pressed: Option<(CardId, Action)>,
}

impl CardView {
    /// Brings every surface up to date. While `is_hidden` they are transparent, for
    /// everything that is captured after this over the same connection.
    pub fn refresh(
        &mut self,
        wayland: &Wayland,
        cards: &Cards,
        pictures: &HashMap<CardId, Picture>,
        is_hidden: bool,
        now: u64,
    ) {
        let outputs: Vec<_> = wayland.outputs().collect();
        let names: Vec<_> = outputs
            .iter()
            .map(|(_, info)| info.name.clone().unwrap_or_default())
            .collect();
        let corner = cards.corner();
        self.surfaces.retain(|surface| {
            let has_cards = !cards.scene(&surface.output, &names, 0).cards.is_empty();
            has_cards && names.contains(&surface.output) && surface.corner == corner
        });
        for ((output, info), name) in outputs.iter().zip(&names) {
            if cards.scene(name, &names, 0).cards.is_empty() {
                continue;
            }
            let known = self.surfaces.iter().position(|s| s.output == *name);
            let Some(surface) = known else {
                match Surface::new(wayland, output, name, corner) {
                    Ok(surface) => self.surfaces.push(surface),
                    Err(error) => log(&format!("cannot show the cards: {error}")),
                }
                continue;
            };
            let surface = &mut self.surfaces[surface];
            let Some(size) = surface.size else {
                continue;
            };
            let mut scene = Scene::default();
            if !is_hidden {
                let height = i32::try_from(size.height).unwrap_or(i32::MAX);
                scene = cards.scene(name, &names, height);
            }
            let pointer = self
                .pointer
                .as_ref()
                .filter(|p| p.surface == *surface.layer.wl_surface());
            let drawn = Drawn {
                hover: pointer.and_then(|pointer| scene.hit(pointer.at)),
                scene,
                size,
                scale: info.scale_factor.clamp(1, 4).unsigned_abs(),
            };
            // Another card has come to the pointer, and a click was meant for the last one.
            if let Some(before) = &surface.drawn
                && let Some(pointer) = pointer
                && drawn.hover.map(|(card, _)| card)
                    != before.scene.hit(pointer.at).map(|(card, _)| card)
            {
                self.quiet_until = now + QUIET;
            }
            if surface.drawn.as_ref() != Some(&drawn)
                && let Err(error) = surface.draw(drawn, wayland, pictures)
            {
                log(&format!("cannot draw the cards: {error}"));
            }
        }
    }

    pub fn configured(&mut self, layer: &LayerSurface, size: Size) {
        if let Some(surface) = self.surfaces.iter_mut().find(|s| s.layer == *layer) {
            surface.size = Some(size);
        }
    }

    pub fn closed(&mut self, layer: &LayerSurface) {
        self.surfaces.retain(|surface| surface.layer != *layer);
    }

    pub fn pointer_gone(&mut self) {
        self.pointer = None;
    }

    /// Follows the pointer, and returns the button that was clicked: pressed and let go
    /// on the same one.
    pub fn on_pointer(&mut self, event: &PointerEvent, now: u64) -> Option<(CardId, Action)> {
        let is_here = |surface: &&Surface| *surface.layer.wl_surface() == event.surface;
        let surface = self.surfaces.iter().find(is_here)?;
        let at = Point {
            x: event.position.0.floor() as i32,
            y: event.position.1.floor() as i32,
        };
        // What the user sees, not what may have changed since.
        let hit = |at| surface.drawn.as_ref()?.scene.hit(at);
        match event.kind {
            PointerEventKind::Leave { .. } => self.pointer = None,
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                let pressed = self.pointer.take().and_then(|pointer| pointer.pressed);
                self.pointer = Some(Pointer {
                    surface: event.surface.clone(),
                    at,
                    pressed,
                });
            }
            PointerEventKind::Press { button, .. } if button == BTN_LEFT => {
                let pointer = self.pointer.as_mut()?;
                let (card, action) = hit(pointer.at)?;
                pointer.pressed = action
                    .map(|a| (card, a))
                    .filter(|_| now >= self.quiet_until);
            }
            PointerEventKind::Release { button, .. } if button == BTN_LEFT => {
                let pointer = self.pointer.as_mut()?;
                let pressed = pointer.pressed.take()?;
                let (card, action) = hit(pointer.at)?;
                if Some(pressed) == action.map(|action| (card, action)) {
                    self.quiet_until = now + QUIET;
                    return Some(pressed);
                }
            }
            _ => {}
        }
        None
    }
}

impl Surface {
    fn new(
        wayland: &Wayland,
        output: &WlOutput,
        name: &str,
        corner: Corner,
    ) -> Result<Self, String> {
        let pool = SlotPool::new(4, &wayland.shm).map_err(|error| error.to_string())?;
        let queue = &wayland.queue;
        let surface = wayland.compositor.create_surface(queue);
        let layer = wayland.layers.create_layer_surface(
            queue,
            surface,
            Layer::Overlay,
            Some("znip-cards"),
            Some(output),
        );
        let side = match corner {
            Corner::BottomLeft | Corner::TopLeft => Anchor::LEFT,
            Corner::BottomRight | Corner::TopRight => Anchor::RIGHT,
        };
        layer.set_anchor(side | Anchor::TOP | Anchor::BOTTOM);
        layer.set_size((cards::WIDTH + 2 * cards::EDGE).unsigned_abs(), 0);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        // The compositor answers with the height.
        layer.commit();
        Ok(Self {
            output: name.into(),
            corner,
            layer,
            pool,
            size: None,
            drawn: None,
        })
    }

    fn draw(
        &mut self,
        what: Drawn,
        wayland: &Wayland,
        pictures: &HashMap<CardId, Picture>,
    ) -> Result<(), String> {
        let Drawn {
            scene,
            hover,
            size,
            scale,
        } = &what;
        let picture = draw::cards(scene, pictures, *hover, *size, *scale);
        let picture = picture.ok_or("no memory, or no size")?;
        let side = |length: u32| i32::try_from(length).map_err(|error| error.to_string());
        let (width, height) = (side(picture.width())?, side(picture.height())?);
        let format = wl_shm::Format::Argb8888;
        let buffer = self.pool.create_buffer(width, height, width * 4, format);
        let (buffer, canvas) = buffer.map_err(|error| error.to_string())?;
        let pixels = canvas.as_chunks_mut::<4>().0.iter_mut();
        for (to, &[red, green, blue, alpha]) in pixels.zip(picture.data().as_chunks::<4>().0) {
            *to = [blue, green, red, alpha];
        }
        let region = Region::new(&wayland.compositor).map_err(|error| error.to_string())?;
        for card in &scene.cards {
            let rect = card.rect;
            region.add(rect.x, rect.y, rect.width, rect.height);
        }
        let surface = self.layer.wl_surface();
        surface.set_input_region(Some(region.wl_region()));
        surface.set_buffer_scale(side(*scale)?);
        buffer
            .attach_to(surface)
            .map_err(|error| error.to_string())?;
        surface.damage_buffer(0, 0, width, height);
        surface.commit();
        self.drawn = Some(what);
        Ok(())
    }
}
