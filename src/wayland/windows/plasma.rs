// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Frame, Size, Windows};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};
use wayland_protocols_plasma::plasma_window_management::client::{
    org_kde_plasma_window as window, org_kde_plasma_window_management as manager,
};

#[derive(Default)]
struct Snapshot {
    windows: Vec<(Frame, bool)>,
}

pub(super) fn query(size: Size, desktop: Frame) -> Option<Windows> {
    // Keep these short-lived protocol objects separate from the overlay queue.
    let conn = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<Snapshot>(&conn).ok()?;
    let qh = queue.handle();
    globals
        .bind::<manager::OrgKdePlasmaWindowManagement, _, _>(&qh, 13..=16, ())
        .ok()?;
    let mut data = Snapshot::default();
    // The first round announces the windows. The second delivers their geometry.
    queue.roundtrip(&mut data).ok()?;
    queue.roundtrip(&mut data).ok()?;
    let frames = data
        .windows
        .into_iter()
        .filter_map(|(frame, hidden)| (!hidden).then_some(frame));
    Windows::project(desktop, frames, size)
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Snapshot {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<manager::OrgKdePlasmaWindowManagement, ()> for Snapshot {
    fn event(
        s: &mut Self,
        manager: &manager::OrgKdePlasmaWindowManagement,
        event: manager::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let manager::Event::WindowWithUuid { uuid, .. } = event {
            manager.get_window_by_uuid(uuid, qh, s.windows.len());
            s.windows.push(Default::default());
        }
    }
}
impl Dispatch<window::OrgKdePlasmaWindow, usize> for Snapshot {
    fn event(
        s: &mut Self,
        _: &window::OrgKdePlasmaWindow,
        event: window::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let (frame, hidden) = &mut s.windows[*index];
        match event {
            window::Event::Geometry {
                x,
                y,
                width,
                height,
            } => *frame = (x, y, width as i32, height as i32),
            window::Event::StateChanged { flags } => {
                *hidden = flags & manager::State::Minimized as u32 != 0
            }
            window::Event::Unmapped => *hidden = true,
            _ => {}
        }
    }
}
