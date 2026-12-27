use crate::{
    inspect::{Inspector, Shortcut},
    session::copy_x11,
    windows::Windows,
};
use image::{Rgba, RgbaImage};
use std::error::Error;
use x11rb::image::{BitsPerPixel, ColorComponent, Image, ImageOrder, PixelLayout};
use x11rb::{
    CURRENT_TIME,
    connection::Connection,
    protocol::{Event, xproto::*},
};

const ESCAPE: Keysym = 0xff1b;
const TAB: Keysym = 0xff09;
const ISO_LEFT_TAB: Keysym = 0xfe20;
const RETURN: Keysym = 0xff0d;
const KP_ENTER: Keysym = 0xff8d;

fn shortcut(symbol: Keysym, state: KeyButMask) -> Option<Shortcut> {
    match symbol {
        TAB if state.contains(KeyButMask::SHIFT) => Some(Shortcut::Previous),
        ISO_LEFT_TAB => Some(Shortcut::Previous),
        TAB => Some(Shortcut::Next),
        RETURN | KP_ENTER => Some(Shortcut::Copy),
        0x63 | 0x43 if state.contains(KeyButMask::CONTROL) => Some(Shortcut::Copy),
        _ => None,
    }
}

pub fn freeze() -> Result<(), Box<dyn Error>> {
    let (conn, screen) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[screen];
    let (frame, gc) = capture(&conn, screen)?;
    let mut windows = windows(&conn, screen)?;
    windows.outputs = monitors(&conn, screen).unwrap_or_default();
    let previous = conn.get_input_focus()?.reply()?;
    let overlay = conn.generate_id()?;

    let attributes = CreateWindowAux::new()
        .background_pixmap(frame)
        .override_redirect(1)
        .event_mask(
            EventMask::KEY_PRESS
                | EventMask::BUTTON_PRESS
                | EventMask::BUTTON_RELEASE
                | EventMask::POINTER_MOTION
                | EventMask::ENTER_WINDOW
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

    let visual = screen
        .allowed_depths
        .iter()
        .flat_map(|depth| &depth.visuals)
        .find(|v| v.visual_id == screen.root_visual)
        .ok_or("Missing X11 root visual")?;
    let layout = PixelLayout::from_visual_type(*visual)?;
    let (mut native, _) = Image::get(
        &conn,
        frame,
        0,
        0,
        screen.width_in_pixels,
        screen.height_in_pixels,
    )?;
    let mut inspector = Inspector::new(decode(&native, layout), windows);
    let mut pointer = None;
    while !inspector.expired() {
        let Some(event) = conn.poll_for_event()? else {
            if let Some(pixels) = inspector.redraw(pointer, 1., false) {
                encode(&pixels, &mut native, layout);
                native.put(&conn, frame, gc, 0, 0)?;
                conn.change_window_attributes(
                    overlay,
                    &ChangeWindowAttributesAux::new().background_pixmap(frame),
                )?;
                conn.clear_area(false, overlay, 0, 0, 0, 0)?;
                conn.flush()?;
                continue;
            }
            inspector.wait(conn.stream())?;
            continue;
        };
        match event {
            Event::EnterNotify(e) => pointer = Some((e.event_x.into(), e.event_y.into())),
            Event::MotionNotify(e) => {
                inspector.pointer_moved();
                pointer = Some((e.event_x.into(), e.event_y.into()));
            }
            Event::ButtonPress(e) | Event::ButtonRelease(e) if e.detail == 1 => {
                pointer = Some((e.event_x.into(), e.event_y.into()));
                let down = e.response_type & 0x7f == BUTTON_PRESS_EVENT;
                if inspector.primary(down, pointer, copy_x11) {
                    break;
                }
            }
            Event::ButtonRelease(e) if matches!(e.detail, 2 | 3) => break,
            Event::KeyPress(key) => {
                let mapping = conn.get_keyboard_mapping(key.detail, 1)?.reply()?;
                let Some(&symbol) = mapping.keysyms.first() else {
                    continue;
                };
                if symbol == ESCAPE {
                    break;
                }
                if let Some(key) = shortcut(symbol, key.state) {
                    inspector.shortcut(key, copy_x11);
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
    Ok(inspector.finish()?)
}

// X11 input and the root pixmap already share pixel coordinates.
fn monitors(conn: &impl Connection, screen: &Screen) -> Option<Vec<crate::windows::Rect>> {
    use x11rb::protocol::randr::ConnectionExt;
    let reply = conn
        .randr_get_monitors(screen.root, true)
        .ok()?
        .reply()
        .ok()?;
    let frames: Vec<_> = reply
        .monitors
        .into_iter()
        .map(|m| (m.x.into(), m.y.into(), m.width.into(), m.height.into()))
        .collect();
    let size = (
        screen.width_in_pixels.into(),
        screen.height_in_pixels.into(),
    );
    if crate::windows::desktop(&frames)? != (0, 0, size.0 as i32, size.1 as i32) {
        return None;
    }
    Windows::monitors(&frames, size)
}

// Query root children before mapping our own overlay. Reparenting window
// managers place the frame here, so geometry is already relative to the root.
fn windows(conn: &impl Connection, screen: &Screen) -> Result<Windows, Box<dyn Error>> {
    let children = conn.query_tree(screen.root)?.reply()?.children;
    let mut requests = Vec::with_capacity(children.len());
    for id in children.into_iter().rev() {
        requests.push((conn.get_window_attributes(id)?, conn.get_geometry(id)?));
    }
    let frames = requests.into_iter().filter_map(|(attributes, geometry)| {
        // A window may have closed between QueryTree and these replies.
        let attrs = attributes.reply().ok()?;
        if attrs.class != WindowClass::INPUT_OUTPUT || attrs.map_state != MapState::VIEWABLE {
            return None;
        }
        let g = geometry.reply().ok()?;
        let border = 2 * i32::from(g.border_width);
        Some((
            g.x.into(),
            g.y.into(),
            i32::from(g.width) + border,
            i32::from(g.height) + border,
        ))
    });
    let (w, h) = (screen.width_in_pixels, screen.height_in_pixels);
    Ok(
        Windows::project((0, 0, w.into(), h.into()), frames, (w.into(), h.into()))
            .unwrap_or_default()
            .stacked(),
    )
}

fn capture(conn: &impl Connection, screen: &Screen) -> Result<(Pixmap, Gcontext), Box<dyn Error>> {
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
    Ok((frame, gc))
}

// Most X11 desktops use padded 24-bit color. Avoid per-pixel mask
// conversion on every hover, while retaining support for other visuals.
fn xrgb(native: &Image, layout: PixelLayout) -> bool {
    let byte = |shift| ColorComponent::new(8, shift).unwrap();
    native.bits_per_pixel() == BitsPerPixel::B32
        && native.byte_order() == ImageOrder::LsbFirst
        && layout == PixelLayout::new(byte(16), byte(8), byte(0))
}

fn decode(native: &Image, layout: PixelLayout) -> RgbaImage {
    if xrgb(native, layout) {
        let mut data = native.data().to_vec();
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        return RgbaImage::from_raw(native.width().into(), native.height().into(), data).unwrap();
    }
    RgbaImage::from_fn(native.width().into(), native.height().into(), |x, y| {
        let (r, g, b) = layout.decode(native.get_pixel(x as u16, y as u16));
        Rgba([(r >> 8) as u8, (g >> 8) as u8, (b >> 8) as u8, 255])
    })
}

fn encode(pixels: &RgbaImage, native: &mut Image, layout: PixelLayout) {
    if xrgb(native, layout) {
        let (output, _) = native.data_mut().as_chunks_mut::<4>();
        let (input, _) = pixels.as_chunks::<4>();
        for (to, &[r, g, b, _]) in output.iter_mut().zip(input) {
            *to = [b, g, r, 0];
        }
        return;
    }
    for (x, y, pixel) in pixels.enumerate_pixels() {
        let [r, g, b, _] = pixel.0.map(|v| u16::from(v) * 257);
        native.put_pixel(x as u16, y as u16, layout.encode((r, g, b)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::image::{BitsPerPixel, ColorComponent, ImageOrder, ScanlinePad};

    #[test]
    fn navigation_and_copy_shortcuts() {
        let plain = KeyButMask::default();
        assert_eq!(shortcut(TAB, plain), Some(Shortcut::Next));
        assert_eq!(shortcut(TAB, KeyButMask::SHIFT), Some(Shortcut::Previous));
        assert_eq!(shortcut(ISO_LEFT_TAB, plain), Some(Shortcut::Previous));
        assert_eq!(shortcut(RETURN, plain), Some(Shortcut::Copy));
        assert_eq!(shortcut(0x63, plain), None);
        assert_eq!(shortcut(0x63, KeyButMask::CONTROL), Some(Shortcut::Copy));
    }

    #[test]
    fn pixel_roundtrip_with_padding_and_byte_order() {
        let component = |shift| ColorComponent::new(8, shift).unwrap();
        let layout = PixelLayout::new(component(16), component(8), component(0));
        for (bpp, order) in [
            (BitsPerPixel::B32, ImageOrder::LsbFirst),
            (BitsPerPixel::B24, ImageOrder::LsbFirst),
            (BitsPerPixel::B24, ImageOrder::MsbFirst),
        ] {
            let mut native = Image::allocate(1, 2, ScanlinePad::Pad32, 24, bpp, order);
            native.put_pixel(0, 0, 0x112233);
            native.put_pixel(0, 1, 0x445566);
            let pixels = decode(&native, layout);
            assert_eq!(pixels[(0, 1)], Rgba([0x44, 0x55, 0x66, 255]));
            native.data_mut().fill(0);
            encode(&pixels, &mut native, layout);
            assert_eq!(native.get_pixel(0, 0), 0x112233);
            assert_eq!(native.get_pixel(0, 1), 0x445566);
        }
    }
}
