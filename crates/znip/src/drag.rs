//! Dragging a card into another program, with the usual `wl_data_device`. The program gets
//! a file, or the picture itself.

use crate::clipboard::{FILES, PNG, tell};
use crate::daemon::App;
use crate::draw;
use crate::log::log;
use crate::programs;
use crate::store;
use crate::wayland::{Silent, show};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::shm::slot::SlotPool;
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::sync::Arc;
use wayland_client::backend::ObjectData;
use wayland_client::protocol::wl_data_device::{self as device, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::DndAction;
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::protocol::wl_data_source::{self as source, WlDataSource};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, QueueHandle};
use znip_core::cards::CardId;
use znip_core::name;

const MP4: &str = "video/mp4";

/// Marks the Wayland objects of this file, so that their events come here.
struct Drags;

/// A card that is being dragged.
pub struct Drag {
    card: CardId,
    /// Of the file for the other program.
    number: u64,
    source: WlDataSource,
    icon: WlSurface,
    /// Has the pixels of the icon.
    _pool: SlotPool,
    /// The user let go over a program that wants it, which may know the file by now.
    is_dropped: bool,
}

impl Drop for Drag {
    fn drop(&mut self) {
        // Ends it, if the user has not let go yet.
        self.source.destroy();
        self.icon.destroy();
    }
}

/// What a program can get.
struct Dragged {
    number: u64,
    file: Arc<File>,
    /// What is in it.
    kind: &'static str,
    /// The line for [`FILES`].
    address: String,
}

impl App {
    /// The user drags a card. `serial` is from pressing the button on `origin`.
    pub fn drag(&mut self, card: CardId, serial: u32, origin: &WlSurface) {
        if self.is_ending || !self.cards.drag(card) {
            return;
        }
        // Whatever happens, it needs another press to begin again.
        self.view.let_go();
        let number = self.new_id();
        match self.start_drag(card, number, serial, origin) {
            Ok(drag) => self.drags.push(drag),
            Err(error) => {
                programs::notify(&error);
                let now = self.now();
                let effects = self.cards.dropped(card, false, now);
                self.carry_out(effects);
            }
        }
    }

    fn start_drag(
        &mut self,
        card: CardId,
        number: u64,
        serial: u32,
        origin: &WlSurface,
    ) -> Result<Drag, String> {
        let wayland = &mut self.wayland;
        let manager = wayland.drags.as_ref();
        let manager = manager.ok_or("the compositor does not let znip drag")?;
        let seat = wayland.seats.seats().next().ok_or("there is no seat")?;
        let scale = wayland.largest_scale();
        let queue = &wayland.queue;
        let device = wayland
            .drag_device
            .get_or_insert_with(|| manager.get_data_device(&seat, queue, Drags));
        let about = self.about.get(&card).ok_or("the capture is gone")?;
        let small = self.pictures.get(&card).ok_or("the capture is gone")?;
        let stem = store::stem(&self.config, about)?;

        let picture = draw::dragged(small, scale).ok_or("there is no memory for it")?;
        let mut pool = SlotPool::new(4, &wayland.shm).map_err(|error| error.to_string())?;

        let kind = if about.video.is_some() { MP4 } else { PNG };
        let folder = match &self.recordings {
            Ok(recordings) if kind == MP4 => recordings,
            _ => &self.folder,
        };
        let path = folder.lend(card, number, &stem)?;
        let file = File::open(&path).map_err(|error| {
            folder.take_back(number);
            format!("cannot drag the capture: {error}")
        })?;
        let dragged = Dragged {
            number,
            file: Arc::new(file),
            kind,
            address: format!("{}\r\n", name::uri(path.as_os_str().as_bytes())),
        };
        let source = manager.create_data_source(queue, dragged);
        // Most programs take the first one that they know.
        source.offer(FILES.into());
        source.offer(kind.into());
        source.set_actions(DndAction::Copy);
        let icon = wayland.compositor.create_surface(queue);
        device.start_drag(Some(&source), origin, Some(&icon), serial);
        if let Err(error) = show(&icon, &mut pool, &picture, scale) {
            log(&format!("cannot draw what is dragged: {error}"));
        }
        Ok(Drag {
            card,
            number,
            source,
            icon,
            _pool: pool,
            is_dropped: false,
        })
    }

    /// The drag is over, and another program may have taken the picture.
    fn on_dropped(&mut self, number: u64, is_taken: bool) {
        let place = self.drags.iter().position(|drag| drag.number == number);
        let Some(drag) = place.map(|place| self.drags.remove(place)) else {
            return;
        };
        if !drag.is_dropped {
            // Its card may be gone, and with it what kind it was. Numbers are never used twice.
            for folder in std::iter::once(&self.folder).chain(&self.recordings) {
                folder.take_back(number);
            }
        }
        // The result of an editor from before a restart lets a card be dragged again.
        if self.drags.iter().all(|other| other.card != drag.card) {
            let effects = self.cards.dropped(drag.card, is_taken, self.now());
            self.carry_out(effects);
        }
    }

    /// Ends the drag that no program has got yet.
    pub fn end_drag(&mut self) {
        let held = self.drags.iter().find(|drag| !drag.is_dropped);
        if let Some(number) = held.map(|drag| drag.number) {
            self.on_dropped(number, false);
        }
    }

    /// Deletes all files that other programs got. Their cards are closed after this.
    pub fn forget_dragged(&mut self) {
        self.end_drag();
        self.drags.clear();
        for folder in std::iter::once(&self.folder).chain(&self.recordings) {
            folder.take_all_back();
        }
    }
}

impl Dispatch2<WlDataSource, App> for Dragged {
    fn event(
        &self,
        app: &mut App,
        _: &WlDataSource,
        event: source::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        match event {
            source::Event::Send { mime_type, fd } if mime_type == self.kind => {
                app.pastes.give(self.file.clone(), fd);
            }
            source::Event::Send { mime_type, fd } if mime_type == FILES => {
                if let Err(error) = tell(&fd, &self.address) {
                    log(&format!("cannot give a program the file: {error}"));
                }
            }
            source::Event::DndDropPerformed => {
                let mut drags = app.drags.iter_mut();
                if let Some(drag) = drags.find(|drag| drag.number == self.number) {
                    drag.is_dropped = true;
                }
            }
            source::Event::DndFinished => app.on_dropped(self.number, true),
            source::Event::Cancelled => app.on_dropped(self.number, false),
            _ => {}
        }
    }
}

impl Dispatch2<WlDataDevice, App> for Drags {
    fn event(
        &self,
        app: &mut App,
        _: &WlDataDevice,
        event: device::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        match event {
            // What others drag over a card, or copy, is not znip's business. Its own card
            // comes by too, and destroying the offer before that has left would end it.
            device::Event::Enter { id, .. } => {
                if let Some(offer) = std::mem::replace(&mut app.wayland.drag_offer, id) {
                    offer.destroy();
                }
            }
            device::Event::Leave | device::Event::Drop => {
                if let Some(offer) = app.wayland.drag_offer.take() {
                    offer.destroy();
                }
            }
            device::Event::Selection { id: Some(offer) } => offer.destroy(),
            _ => {}
        }
    }

    fn event_created_child(_: u16, queue: &QueueHandle<App>) -> Arc<dyn ObjectData> {
        // The only objects that a device makes.
        queue.make_data::<WlDataOffer, _>(Silent)
    }
}
