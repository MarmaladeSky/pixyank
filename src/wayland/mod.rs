mod capture;
mod overlay;

use wayland_client::Connection;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn freeze() -> Result<()> {
    let conn =
        Connection::connect_to_env().map_err(|e| format!("Cannot connect to Wayland: {e}"))?;
    if let Some(image) = capture::screenshot()? {
        overlay::show(&conn, image)?;
    }
    Ok(())
}
