// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    display::{Capture, Input, Overlay, Point, Result, Update},
    wait::{Ready, Wait},
    windows::Windows,
};
use image::{Rgba, RgbaImage};
use x11rb::image::{BitsPerPixel, ColorComponent, Image, ImageOrder, PixelLayout};
use x11rb::{
    CURRENT_TIME,
    connection::Connection,
    protocol::{Event, xproto::*},
    rust_connection::RustConnection,
};

const ESCAPE: Keysym = 0xff1b;
const TAB: Keysym = 0xff09;
const ISO_LEFT_TAB: Keysym = 0xfe20;
const RETURN: Keysym = 0xff0d;
const KP_ENTER: Keysym = 0xff8d;

fn key(symbol: Keysym, state: KeyButMask) -> Option<Input> {
    match symbol {
        ESCAPE => Some(Input::Escape),
        TAB | ISO_LEFT_TAB => Some(Input::Tab {
            shift: symbol == ISO_LEFT_TAB || state.contains(KeyButMask::SHIFT),
        }),
        RETURN | KP_ENTER => Some(Input::Enter),
        0x63 | 0x43 if state.contains(KeyButMask::CONTROL) => Some(Input::CtrlC),
        _ => None,
    }
}

struct X11 {
    conn: RustConnection,
    overlay: Window,
    previous: GetInputFocusReply,
    frame: Pixmap,
    gc: Gcontext,
    native: Image<'static>,
    layout: PixelLayout,
    pointer: Option<Point>,
}

pub fn capture() -> Result<Capture<impl Overlay>> {
    let (conn, screen) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[screen];
    let (frame, gc) = root_pixmap(&conn, screen)?;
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
    let (native, _) = Image::get(
        &conn,
        frame,
        0,
        0,
        screen.width_in_pixels,
        screen.height_in_pixels,
    )?;
    Ok(Capture {
        image: decode(&native, layout),
        windows,
        overlay: X11 {
            conn,
            overlay,
            previous,
            frame,
            gc,
            native,
            layout,
            pointer: None,
        },
    })
}

impl Overlay for X11 {
    fn events(&mut self) -> Result<Update> {
        let mut input = Vec::new();
        while let Some(event) = self.conn.poll_for_event()? {
            let action = match event {
                Event::EnterNotify(e) => {
                    self.pointer = Some((e.event_x.into(), e.event_y.into()));
                    continue;
                }
                Event::MotionNotify(e) => {
                    self.pointer = Some((e.event_x.into(), e.event_y.into()));
                    Input::Motion
                }
                Event::ButtonPress(e) | Event::ButtonRelease(e) if e.detail == 1 => {
                    self.pointer = Some((e.event_x.into(), e.event_y.into()));
                    Input::Primary {
                        down: e.response_type & 0x7f == BUTTON_PRESS_EVENT,
                        point: self.pointer,
                    }
                }
                Event::ButtonRelease(e) if matches!(e.detail, 2 | 3) => Input::OtherButtonReleased,
                Event::KeyPress(e) => {
                    let mapping = self.conn.get_keyboard_mapping(e.detail, 1)?.reply()?;
                    let Some(action) = mapping
                        .keysyms
                        .first()
                        .and_then(|&symbol| key(symbol, e.state))
                    else {
                        continue;
                    };
                    action
                }
                // Mapping over a focused root can queue FocusOut followed by FocusIn.
                Event::FocusOut(e)
                    if e.mode == NotifyMode::NORMAL
                        && self.conn.get_input_focus()?.reply()?.focus != self.overlay =>
                {
                    Input::Close
                }
                Event::UnmapNotify(_) | Event::DestroyNotify(_) => Input::Close,
                _ => continue,
            };
            input.push(action);
        }
        Ok(Update {
            input,
            pointer: self.pointer,
            scale: 1.,
            resized: false,
            configured: true,
        })
    }

    fn present(&mut self, pixels: RgbaImage) -> Result<()> {
        encode(&pixels, &mut self.native, self.layout);
        self.native.put(&self.conn, self.frame, self.gc, 0, 0)?;
        self.conn.change_window_attributes(
            self.overlay,
            &ChangeWindowAttributesAux::new().background_pixmap(self.frame),
        )?;
        self.conn.clear_area(false, self.overlay, 0, 0, 0, 0)?;
        self.conn.flush()?;
        Ok(())
    }

    fn wait(&mut self, wait: Wait<'_>) -> Result<Ready> {
        Ok(wait.poll(self.conn.stream())?)
    }
}

impl Drop for X11 {
    fn drop(&mut self) {
        // Never steal focus from a window the user switched to.
        if let Ok(cookie) = self.conn.get_input_focus()
            && let Ok(current) = cookie.reply()
            && current.focus == self.overlay
            && let Ok(restore) = self.conn.set_input_focus(
                self.previous.revert_to,
                self.previous.focus,
                CURRENT_TIME,
            )
        {
            let _ = restore.check();
        }
        // Closing the connection also destroys the overlay and pixmap.
    }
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
fn windows(conn: &impl Connection, screen: &Screen) -> Result<Windows> {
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

fn root_pixmap(conn: &impl Connection, screen: &Screen) -> Result<(Pixmap, Gcontext)> {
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
    fn key_events() {
        let plain = KeyButMask::default();
        assert_eq!(key(ESCAPE, plain), Some(Input::Escape));
        assert_eq!(key(TAB, plain), Some(Input::Tab { shift: false }));
        assert_eq!(
            key(TAB, KeyButMask::SHIFT),
            Some(Input::Tab { shift: true })
        );
        assert_eq!(key(ISO_LEFT_TAB, plain), Some(Input::Tab { shift: true }));
        assert_eq!(key(RETURN, plain), Some(Input::Enter));
        assert_eq!(key(0x63, plain), None);
        assert_eq!(key(0x63, KeyButMask::CONTROL), Some(Input::CtrlC));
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
