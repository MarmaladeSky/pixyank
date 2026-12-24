use std::error::Error;
use x11rb::{
    CURRENT_TIME,
    connection::Connection,
    protocol::{Event, xproto::*},
};

const ESCAPE: Keysym = 0xff1b;

pub fn freeze() -> Result<(), Box<dyn Error>> {
    let (conn, screen) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[screen];
    let frame = capture(&conn, screen)?;
    let previous = conn.get_input_focus()?.reply()?;
    let overlay = conn.generate_id()?;

    let attributes = CreateWindowAux::new()
        .background_pixmap(frame)
        .override_redirect(1)
        .event_mask(
            EventMask::KEY_PRESS
                | EventMask::BUTTON_PRESS
                | EventMask::BUTTON_RELEASE
                | EventMask::FOCUS_CHANGE
                | EventMask::STRUCTURE_NOTIFY,
        );
    conn.create_window(
        screen.root_depth,
        overlay,
        screen.root,
        0,
        0,
        screen.width_in_pixels,
        screen.height_in_pixels,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &attributes,
    )?
    .check()?;
    conn.map_window(overlay)?.check()?;
    conn.set_input_focus(InputFocus::PARENT, overlay, CURRENT_TIME)?
        .check()?;

    loop {
        match conn.wait_for_event()? {
            Event::ButtonRelease(button) if matches!(button.detail, 1..=3) => break,
            Event::KeyPress(key) => {
                let mapping = conn.get_keyboard_mapping(key.detail, 1)?.reply()?;
                if mapping.keysyms.first() == Some(&ESCAPE) {
                    break;
                }
            }
            Event::FocusOut(event) if event.mode == NotifyMode::NORMAL => return Ok(()),
            Event::UnmapNotify(_) | Event::DestroyNotify(_) => return Ok(()),
            _ => {}
        }
    }

    if conn.get_input_focus()?.reply()?.focus == overlay {
        conn.set_input_focus(previous.revert_to, previous.focus, CURRENT_TIME)?
            .check()?;
    }
    // Closing the connection destroys the overlay and releases its pixmap.
    Ok(())
}

fn capture(conn: &impl Connection, screen: &Screen) -> Result<Pixmap, Box<dyn Error>> {
    let (width, height) = (screen.width_in_pixels, screen.height_in_pixels);
    let frame = conn.generate_id()?;
    let gc = conn.generate_id()?;

    // Copy the desktop, including child windows, in the server's native pixel format.
    let options = CreateGCAux::new().subwindow_mode(SubwindowMode::INCLUDE_INFERIORS);
    conn.create_pixmap(screen.root_depth, frame, screen.root, width, height)?
        .check()?;
    conn.create_gc(gc, screen.root, &options)?.check()?;
    conn.copy_area(screen.root, frame, gc, 0, 0, 0, 0, width, height)?
        .check()?;
    Ok(frame)
}
