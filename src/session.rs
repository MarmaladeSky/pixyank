use std::{env, error::Error};

pub fn freeze() -> Result<(), Box<dyn Error>> {
    let session = env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let present = |name| env::var_os(name).is_some_and(|value| !value.is_empty());

    match session.as_str() {
        "wayland" => crate::wayland::freeze(),
        "x11" => crate::x11::freeze(),
        _ if present("WAYLAND_DISPLAY") => crate::wayland::freeze(),
        _ if present("DISPLAY") => crate::x11::freeze(),
        _ => Err("No Wayland or X11 display found.".into()),
    }
}
