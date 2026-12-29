// SPDX-License-Identifier: GPL-3.0-or-later

mod capture;
mod overlay;
mod windows;

use crate::display::{Capture, Overlay, Result};
use wayland_client::{Connection, globals::registry_queue_init};

pub(crate) fn capture() -> Result<Option<Capture<impl Overlay>>> {
    let inherited_socket = std::env::var_os("WAYLAND_SOCKET").is_some();
    let conn =
        Connection::connect_to_env().map_err(|e| format!("Cannot connect to Wayland: {e}"))?;
    let (globals, queue) = registry_queue_init(&conn)?;
    // A helper can reconnect by display name, but not via a consumed socket FD.
    let screencopy = !inherited_socket
        && globals.contents().with_list(|list| {
            list.iter()
                .any(|g| g.interface == "zwlr_screencopy_manager_v1")
        });
    let Some(image) = capture::screenshot(screencopy)? else {
        return Ok(None);
    };
    Ok(Some(overlay::open(globals, queue, image)?))
}
