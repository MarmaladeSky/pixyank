use super::Result;
use image::{DynamicImage, GenericImageView, RgbaImage, imageops};
use rustix::fs::{MemfdFlags, memfd_create};
use std::{fs::File, io::Write, os::fd::AsFd};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    WEnum::Value,
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_surface,
    },
};
use wayland_protocols::{
    wp::viewporter::client::{wp_viewport, wp_viewporter},
    xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base},
};

#[derive(Default)]
struct Overlay {
    size: (i32, i32),
    configured: bool,
    dismissed: bool,
}

pub fn show(conn: &Connection, image: DynamicImage) -> Result<()> {
    let (globals, mut queue) = registry_queue_init::<Overlay>(conn)?;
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
    let mut drawn = None;
    loop {
        queue.blocking_dispatch(&mut state)?;
        if state.dismissed {
            return Ok(());
        }
        if !state.configured || drawn == Some(state.size) {
            continue;
        }

        let (w, h) = state.size;
        let (width, height) = if w > 0 && h > 0 {
            (w as u32, h as u32)
        } else {
            image.dimensions()
        };
        if let Some(viewport) = &viewport {
            viewport.set_destination(width as i32, height as i32);
        }
        let pixels = fit(&image, width, height, viewport.is_some());
        let buffer = upload(&shm, &qh, pixels)?;
        surface.attach(Some(&buffer), 0, 0);
        surface.damage(0, 0, i32::MAX, i32::MAX);
        surface.commit();
        drawn = Some(state.size);
    }
}

fn fit(image: &DynamicImage, width: u32, height: u32, can_scale: bool) -> RgbaImage {
    // Let the compositor scale the original pixels when the aspect ratios match.
    let same_ratio = u64::from(image.width()) * u64::from(height)
        == u64::from(image.height()) * u64::from(width);
    if image.dimensions() == (width, height) || (can_scale && same_ratio) {
        return image.to_rgba8();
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
        const KEY_ESC: u32 = 1;
        if let wl_keyboard::Event::Key {
            key: KEY_ESC,
            state: Value(wl_keyboard::KeyState::Pressed),
            ..
        } = event
        {
            state.dismissed = true;
        }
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
        // Linux input codes for left, right and middle mouse buttons.
        if let wl_pointer::Event::Button {
            button: 0x110..=0x112,
            state: Value(wl_pointer::ButtonState::Released),
            ..
        } = event
        {
            state.dismissed = true;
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
    fn keeps_native_resolution_only_when_the_compositor_can_scale() {
        let image = DynamicImage::new_rgba8(8, 4);
        assert_eq!(fit(&image, 4, 2, true).dimensions(), (8, 4));
        assert_eq!(fit(&image, 4, 2, false).dimensions(), (4, 2));
    }

    #[test]
    fn centers_an_uncropped_image_and_converts_it_to_xrgb() {
        let color = Rgba([10, 20, 30, 255]);
        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(4, 2, color));
        let pixels = fit(&image, 4, 4, true);
        assert_eq!(pixels[(0, 0)], Rgba([0; 4]));
        assert_eq!(pixels[(0, 1)], color);
        assert_eq!(pixels[(3, 2)], color);
        assert_eq!(pixels[(3, 3)], Rgba([0; 4]));
        assert_eq!(&xrgb(pixels)[16..20], &[30, 20, 10, 255]);
    }
}
