use super::Result;
use crate::{
    inspect::{Inspector, Shortcut},
    session::copy_wayland,
};
use image::{DynamicImage, GenericImageView, RgbaImage, imageops};
use rustix::fs::{MemfdFlags, memfd_create};
use std::{fs::File, io::Write, os::fd::AsFd};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle,
    WEnum::Value,
    delegate_noop,
    globals::{GlobalList, GlobalListContents},
    protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_surface,
    },
};
use wayland_protocols::{
    wp::viewporter::client::{wp_viewport, wp_viewporter},
    xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base},
};

enum Input {
    Primary(bool, Option<(f64, f64)>),
    Motion,
    Shortcut(Shortcut),
}

#[derive(Default)]
pub(super) struct Overlay {
    size: (i32, i32),
    configured: bool,
    dismissed: bool,
    pointer: Option<(f64, f64)>,
    modifiers: u32,
    input: Vec<Input>,
}

pub fn show(
    conn: &Connection,
    globals: GlobalList,
    mut queue: EventQueue<Overlay>,
    image: DynamicImage,
    windows: crate::windows::Windows,
) -> Result<()> {
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=1, ())?;
    let shell: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=1, ())?;
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ())?;
    globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=1, ())?;

    let surface = compositor.create_surface(&qh, ());
    let window = shell.get_xdg_surface(&surface, &qh, ());
    let toplevel = window.get_toplevel(&qh, ());
    toplevel.set_title("pixyank".into());
    toplevel.set_app_id("pixyank".into());
    toplevel.set_fullscreen(None);
    surface.commit();

    let viewport = globals
        .bind::<wp_viewporter::WpViewporter, _, _>(&qh, 1..=1, ())
        .ok()
        .map(|v| v.get_viewport(&surface, &qh, ()));
    let mut state = Overlay::default();
    while !state.configured && !state.dismissed {
        queue.blocking_dispatch(&mut state)?;
    }
    if state.dismissed {
        return Ok(());
    }
    let mut inspector = Inspector::new(image.into_rgba8(), windows);
    let mut drawn = None;
    loop {
        queue.dispatch_pending(&mut state)?;
        if state.dismissed || inspector.expired() {
            return Ok(inspector.finish()?);
        }
        let original = inspector.dimensions();
        // Preserve keyboard and pointer event order within a dispatch batch.
        for input in state.input.drain(..) {
            let done = match input {
                Input::Motion => {
                    inspector.pointer_moved();
                    continue;
                }
                Input::Shortcut(key) => inspector.shortcut(key, copy_wayland),
                Input::Primary(down, pointer) => {
                    let (point, _) = map_pointer(pointer, original, drawn.unwrap_or(original));
                    inspector.primary(down, point, copy_wayland)
                }
            };
            if done {
                return Ok(inspector.finish()?);
            }
        }
        if state.configured {
            let size = match state.size {
                (w, h) if w > 0 && h > 0 => (w as u32, h as u32),
                _ => original,
            };
            let (point, scale) = map_pointer(state.pointer, original, size);
            if let Some(frame) = inspector.redraw(point, ui_scale(scale), drawn != Some(size)) {
                let (width, height) = size;
                if let Some(viewport) = &viewport {
                    viewport.set_destination(width as i32, height as i32);
                }
                let pixels = fit(
                    DynamicImage::ImageRgba8(frame),
                    width,
                    height,
                    viewport.is_some(),
                );
                let buffer = upload(&shm, &qh, pixels)?;
                surface.attach(Some(&buffer), 0, 0);
                surface.damage(0, 0, i32::MAX, i32::MAX);
                surface.commit();
                drawn = Some(size);
            }
        }
        conn.flush()?;
        if let Some(guard) = queue.prepare_read()
            && inspector.wait(conn)?
        {
            guard.read()?;
        }
    }
}

// On HiDPI screens, grow controls more slowly than the screenshot scale.
// Pointer coordinates and OCR bounds always use the full resolution.
fn ui_scale(scale: f32) -> f32 {
    scale.min(scale.sqrt())
}

fn map_pointer(
    pointer: Option<(f64, f64)>,
    (iw, ih): (u32, u32),
    (w, h): (u32, u32),
) -> (Option<(f64, f64)>, f32) {
    let ratio = (w as f64 / iw as f64).min(h as f64 / ih as f64);
    let dw = (ratio * iw as f64).round().max(1.);
    let dh = (ratio * ih as f64).round().max(1.);
    let left = ((w as f64 - dw) / 2.).floor();
    let top = ((h as f64 - dh) / 2.).floor();
    let point = pointer.map(|(x, y)| ((x - left) * iw as f64 / dw, (y - top) * ih as f64 / dh));
    (point, ratio.recip() as f32)
}

fn fit(image: DynamicImage, width: u32, height: u32, can_scale: bool) -> RgbaImage {
    // Let the compositor scale the original pixels when the aspect ratios match.
    let same_ratio = u64::from(image.width()) * u64::from(height)
        == u64::from(image.height()) * u64::from(width);
    if image.dimensions() == (width, height) || (can_scale && same_ratio) {
        return image.into_rgba8();
    }
    let scaled = image.resize(width, height, imageops::FilterType::Triangle);
    if scaled.dimensions() == (width, height) {
        return scaled.into_rgba8();
    }
    let x = (width - scaled.width()) / 2;
    let y = (height - scaled.height()) / 2;
    let mut canvas = RgbaImage::new(width, height);
    imageops::replace(&mut canvas, &scaled, x.into(), y.into());
    canvas
}

fn xrgb(mut pixels: RgbaImage) -> Vec<u8> {
    // XRGB8888 stores blue first on little-endian Linux.
    pixels.pixels_mut().for_each(|p| p.0.swap(0, 2));
    pixels.into_raw()
}

fn upload(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<Overlay>,
    pixels: RgbaImage,
) -> Result<wl_buffer::WlBuffer> {
    let (w, h) = pixels.dimensions();
    let len = i32::try_from(pixels.len())?;
    let mut file = File::from(memfd_create("pixyank", MemfdFlags::CLOEXEC)?);
    file.write_all(&xrgb(pixels))?;
    let pool = shm.create_pool(file.as_fd(), len, qh, ());
    let buffer = pool.create_buffer(
        0,
        w as i32,
        h as i32,
        w as i32 * 4,
        wl_shm::Format::Xrgb8888,
        qh,
        (),
    );
    pool.destroy();
    Ok(buffer)
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Overlay {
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

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Overlay {
    fn event(
        _: &mut Self,
        shell: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            shell.pong(serial);
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Overlay {
    fn event(
        state: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                state.configured = false;
                state.size = (width, height);
            }
            xdg_toplevel::Event::Close => state.dismissed = true,
            _ => {}
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for Overlay {
    fn event(
        state: &mut Self,
        window: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            window.ack_configure(serial);
            state.configured = true;
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Overlay {
    fn event(
        _: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Keyboard) {
                seat.get_keyboard(qh, ());
            }
            if caps.contains(wl_seat::Capability::Pointer) {
                seat.get_pointer(qh, ());
            }
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Overlay {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_keyboard::Event::*;
        const KEY_ESC: u32 = 1;
        match event {
            Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                ..
            } => {
                state.modifiers = mods_depressed | mods_latched | mods_locked;
            }
            Leave { .. } => state.modifiers = 0,
            Key {
                key,
                state: Value(wl_keyboard::KeyState::Pressed),
                ..
            } => {
                if key == KEY_ESC {
                    state.dismissed = true;
                } else if let Some(action) = shortcut(key, state.modifiers) {
                    state.input.push(Input::Shortcut(action));
                }
            }
            _ => {}
        }
    }
}

// Linux evdev key codes and standard XKB modifier masks.
fn shortcut(key: u32, modifiers: u32) -> Option<Shortcut> {
    const SHIFT: u32 = 1;
    const CTRL: u32 = 4;
    const KEY_TAB: u32 = 15;
    const KEY_ENTER: u32 = 28;
    const KEY_KPENTER: u32 = 96;
    const KEY_C: u32 = 46;
    match key {
        KEY_TAB if modifiers & SHIFT != 0 => Some(Shortcut::Previous),
        KEY_TAB => Some(Shortcut::Next),
        KEY_ENTER | KEY_KPENTER => Some(Shortcut::Copy),
        KEY_C if modifiers & CTRL != 0 => Some(Shortcut::Copy),
        _ => None,
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for Overlay {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_pointer::Event::*;
        match event {
            Enter {
                surface_x,
                surface_y,
                ..
            }
            | Motion {
                surface_x,
                surface_y,
                ..
            } => {
                let point = Some((surface_x, surface_y));
                if state.pointer != point {
                    state.input.push(Input::Motion);
                    state.pointer = point;
                }
            }
            Leave { .. } => state.pointer = None,
            Button {
                button: 0x110,
                state: Value(action),
                ..
            } => state.input.push(Input::Primary(
                action == wl_pointer::ButtonState::Pressed,
                state.pointer,
            )),
            Button {
                button: 0x111..=0x112,
                state: Value(wl_pointer::ButtonState::Released),
                ..
            } => state.dismissed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for Overlay {
    fn event(
        _: &mut Self,
        buffer: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        buffer.destroy();
    }
}

delegate_noop!(Overlay: ignore wl_compositor::WlCompositor);
delegate_noop!(Overlay: ignore wl_surface::WlSurface);
delegate_noop!(Overlay: ignore wl_shm::WlShm);
delegate_noop!(Overlay: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Overlay: ignore wp_viewporter::WpViewporter);
delegate_noop!(Overlay: ignore wp_viewport::WpViewport);

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn navigation_and_copy_shortcuts() {
        assert_eq!(shortcut(15, 0), Some(Shortcut::Next));
        assert_eq!(shortcut(15, 1), Some(Shortcut::Previous));
        assert_eq!(shortcut(28, 0), Some(Shortcut::Copy));
        assert_eq!(shortcut(46, 0), None);
        assert_eq!(shortcut(46, 4), Some(Shortcut::Copy));
    }

    #[test]
    fn maps_pointer_through_scale_and_letterboxing() {
        let (point, scale) = map_pointer(Some((125., 100.)), (1000, 400), (500, 400));
        assert_eq!(point, Some((250., 0.)));
        assert_eq!(scale, 2.);
        assert!(
            map_pointer(Some((50., 99.)), (1000, 400), (500, 400))
                .0
                .unwrap()
                .1
                < 0.
        );
    }

    #[test]
    fn compact_controls_keep_their_hit_targets_on_scaled_outputs() {
        use crate::{ocr::Block, render, windows::Rect};

        let block = Block {
            bounds: Rect {
                x: 100,
                y: 100,
                width: 200,
                height: 60,
            },
            text: "Example".into(),
        };
        let image = (3840, 2160);
        for (surface, side) in [(image, 22), ((2560, 1440), 27), ((1920, 1080), 31)] {
            let (_, scale) = map_pointer(None, image, surface);
            let button = render::buttons(std::slice::from_ref(&block), image, ui_scale(scale))[0];
            assert_eq!(button.width, side);
            let point = |x: u32| {
                let pos = (
                    x as f64 / scale as f64,
                    (button.y + 5) as f64 / scale as f64,
                );
                map_pointer(Some(pos), image, surface).0.unwrap()
            };
            assert!(button.contains(point(button.x + side - 1)));
            assert!(!button.contains(point(button.x + side + 1)));
        }
    }

    #[test]
    fn keeps_native_resolution_only_when_the_compositor_can_scale() {
        let image = DynamicImage::new_rgba8(8, 4);
        assert_eq!(fit(image.clone(), 4, 2, true).dimensions(), (8, 4));
        assert_eq!(fit(image, 4, 2, false).dimensions(), (4, 2));
    }

    #[test]
    fn centers_an_uncropped_image_and_converts_it_to_xrgb() {
        let color = Rgba([10, 20, 30, 255]);
        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(4, 2, color));
        let pixels = fit(image, 4, 4, true);
        assert_eq!(pixels[(0, 0)], Rgba([0; 4]));
        assert_eq!(pixels[(0, 1)], color);
        assert_eq!(pixels[(3, 2)], color);
        assert_eq!(pixels[(3, 3)], Rgba([0; 4]));
        assert_eq!(&xrgb(pixels)[16..20], &[30, 20, 10, 255]);
    }
}
