mod capture;
mod overlay;
mod windows;

use wayland_client::Connection;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn freeze() -> Result<()> {
    let conn =
        Connection::connect_to_env().map_err(|e| format!("Cannot connect to Wayland: {e}"))?;
    if let Some(image) = capture::screenshot()? {
        let layout = windows::detect((image.width(), image.height()));
        overlay::show(&conn, image, layout)?;
    }
    Ok(())
}
