mod capture;
mod overlay;
mod windows;

use wayland_client::{Connection, globals::registry_queue_init};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn freeze() -> Result<()> {
    let inherited_socket = std::env::var_os("WAYLAND_SOCKET").is_some();
    let conn =
        Connection::connect_to_env().map_err(|e| format!("Cannot connect to Wayland: {e}"))?;
    let (globals, queue) = registry_queue_init::<overlay::Overlay>(&conn)?;
    // A helper can reconnect by display name, but not via a consumed socket FD.
    let screencopy = !inherited_socket
        && globals.contents().with_list(|list| {
            list.iter()
                .any(|g| g.interface == "zwlr_screencopy_manager_v1")
        });
    if let Some(image) = capture::screenshot(screencopy)? {
        let layout = windows::detect((image.width(), image.height()));
        overlay::show(&conn, globals, queue, image, layout)?;
    }
    Ok(())
}
