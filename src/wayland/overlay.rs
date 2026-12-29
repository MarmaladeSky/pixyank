// SPDX-License-Identifier: GPL-3.0-or-later

use super::Result;
use crate::{
    display::{Capture, Input, Overlay, Point, Update},
    wait::{Ready, Wait},
    windows::{Frame, Rect, desktop},
};
use image::{DynamicImage, GenericImageView, RgbaImage, imageops};
use rustix::fs::{MemfdFlags, memfd_create};
use std::{fs::File, io::Write, os::fd::AsFd};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    WEnum::Value,
    delegate_noop,
    globals::{GlobalList, GlobalListContents},
    protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_surface,
    },
};
use wayland_protocols::{
    wp::viewporter::client::{wp_viewport, wp_viewporter},
    xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base},
    xdg::xdg_output::zv1::client::{zxdg_output_manager_v1 as outputs, zxdg_output_v1 as output},
};

struct Wayland {
    queue: EventQueue<State>,
    shm: wl_shm::WlShm,
    state: State,
}

#[derive(Default)]
pub(super) struct State {
    logical: Vec<Frame>,
    views: Vec<View>,
    entered: Option<usize>,
    pointer: Option<Point>,
    modifiers: u32,
    input: Vec<Input>,
}

struct View {
    surface: wl_surface::WlSurface,
    viewport: Option<wp_viewport::WpViewport>,
    split: bool,
    source: Rect,
    size: (u32, u32),
    configured: bool,
    drawn: Option<(u32, u32)>,
}

pub(super) fn open(
    globals: GlobalList,
    mut queue: EventQueue<State>,
    image: DynamicImage,
) -> Result<Capture<impl Overlay>> {
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=1, ())?;
    let shell: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=1, ())?;
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ())?;
    globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=1, ())?;

    let mut state = State::default();
    let outputs = state.outputs(&globals, &mut queue)?;
    let size = image.dimensions();
    let mut windows = super::windows::detect(size, desktop(&state.logical));
    let viewporter = globals
        .bind::<wp_viewporter::WpViewporter, _, _>(&qh, 1..=1, ())
        .ok();
    if outputs.len() > 1 {
        windows.set_monitors(&state.logical, size);
    }
    // Output boundaries are useful even if the display can only show a fitted image.
    let split = !windows.outputs().is_empty() && viewporter.is_some();
    let count = if split { windows.outputs().len() } else { 1 };
    for i in 0..count {
        let surface = compositor.create_surface(&qh, i);
        let window = shell.get_xdg_surface(&surface, &qh, i);
        let toplevel = window.get_toplevel(&qh, i);
        toplevel.set_title("pixyank".into());
        toplevel.set_app_id("pixyank".into());
        toplevel.set_fullscreen(if split { outputs.get(i) } else { None });
        let viewport = viewporter
            .as_ref()
            .map(|v| v.get_viewport(&surface, &qh, ()));
        let source = if split {
            windows.outputs()[i]
        } else {
            Rect::full(size)
        };
        let initial = if split {
            let (_, _, w, h) = state.logical[i];
            (w as u32, h as u32)
        } else {
            size
        };
        surface.commit();
        state.views.push(View {
            surface,
            viewport,
            split,
            source,
            size: initial,
            configured: false,
            drawn: None,
        });
    }
    Ok(Capture {
        image: image.into_rgba8(),
        windows,
        overlay: Wayland { queue, shm, state },
    })
}

impl Overlay for Wayland {
    fn events(&mut self) -> Result<Update> {
        self.queue.dispatch_pending(&mut self.state)?;
        let state = &mut self.state;
        let first = &state.views[0];
        let scale = map_pointer(None, (first.source.width, first.source.height), first.size).1;
        Ok(Update {
            input: std::mem::take(&mut state.input),
            pointer: state.pointer,
            scale: ui_scale(scale),
            resized: state.views.iter().any(|v| v.drawn != Some(v.size)),
            configured: state.views.iter().all(|v| v.configured),
        })
    }

    fn present(&mut self, frame: RgbaImage) -> Result<()> {
        let first = &self.state.views[0];
        let pixels = if first.split {
            frame
        } else {
            fit(
                DynamicImage::ImageRgba8(frame),
                first.size.0,
                first.size.1,
                first.viewport.is_some(),
            )
        };
        upload(
            &self.shm,
            &self.queue.handle(),
            pixels,
            &mut self.state.views,
        )?;
        self.queue.flush()?;
        Ok(())
    }

    fn wait(&mut self, wait: Wait<'_>) -> Result<Ready> {
        self.queue.flush()?;
        let Some(guard) = self.queue.prepare_read() else {
            return Ok(Ready::Input);
        };
        let ready = wait.poll(&self.queue)?;
        if ready == Ready::Input {
            guard.read()?;
        }
        Ok(ready)
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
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

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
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

impl Dispatch<xdg_toplevel::XdgToplevel, usize> for State {
    fn event(
        state: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                let view = &mut state.views[*index];
                view.configured = false;
                if width > 0 && height > 0 {
                    view.size = (width as u32, height as u32);
                }
            }
            xdg_toplevel::Event::Close => state.input.push(Input::Close),
            _ => {}
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, usize> for State {
    fn event(
        state: &mut Self,
        window: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            window.ack_configure(serial);
            state.views[*index].configured = true;
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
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

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_keyboard::Event::*;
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
                if let Some(input) = key_event(key, state.modifiers) {
                    state.input.push(input);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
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
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                state.entered = surface.data::<usize>().copied();
                state.motion(surface_x, surface_y);
            }
            Motion {
                surface_x,
                surface_y,
                ..
            } => state.motion(surface_x, surface_y),
            Leave { .. } => {
                state.entered = None;
                state.pointer = None;
            }
            Button {
                button: 0x110,
                state: Value(action),
                ..
            } => state.input.push(Input::Primary {
                down: action == wl_pointer::ButtonState::Pressed,
                point: state.pointer,
            }),
            Button {
                button: 0x111..=0x112,
                state: Value(wl_pointer::ButtonState::Released),
                ..
            } => state.input.push(Input::OtherButtonReleased),
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for State {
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

impl Dispatch<output::ZxdgOutputV1, usize> for State {
    fn event(
        state: &mut Self,
        _: &output::ZxdgOutputV1,
        event: output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let r = &mut state.logical[*index];
        match event {
            output::Event::LogicalPosition { x, y } => (r.0, r.1) = (x, y),
            output::Event::LogicalSize { width, height } => (r.2, r.3) = (width, height),
            _ => {}
        }
    }
}

impl Dispatch<wl_surface::WlSurface, usize> for State {
    fn event(
        _: &mut Self,
        _: &wl_surface::WlSurface,
        _: wl_surface::Event,
        _: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_output::WlOutput);
delegate_noop!(State: ignore outputs::ZxdgOutputManagerV1);

delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wp_viewporter::WpViewporter);
delegate_noop!(State: ignore wp_viewport::WpViewport);

impl State {
    fn outputs(
        &mut self,
        globals: &GlobalList,
        queue: &mut EventQueue<Self>,
    ) -> Result<Vec<wl_output::WlOutput>> {
        let qh = queue.handle();
        let Ok(manager) = globals.bind::<outputs::ZxdgOutputManagerV1, _, _>(&qh, 1..=2, ()) else {
            return Ok(Vec::new());
        };
        let names = globals.contents().with_list(|list| {
            list.iter()
                .filter(|g| g.interface == "wl_output")
                .map(|g| g.name)
                .collect::<Vec<_>>()
        });
        let mut screens = Vec::new();
        for (i, name) in names.into_iter().enumerate() {
            let screen = globals.registry().bind(name, 1, &qh, ());
            manager.get_xdg_output(&screen, &qh, i);
            screens.push(screen);
            self.logical.push(Default::default());
        }
        queue.roundtrip(self)?;
        Ok(screens)
    }

    fn motion(&mut self, x: f64, y: f64) {
        let Some(i) = self.entered else { return };
        let point = Some(self.views[i].point((x, y)));
        if self.pointer != point {
            self.input.push(Input::Motion);
            self.pointer = point;
        }
    }
}

impl View {
    fn point(&self, pos: (f64, f64)) -> (f64, f64) {
        let size = self.drawn.unwrap_or(self.size);
        if self.split {
            project(pos, self.source, size)
        } else {
            map_pointer(Some(pos), (self.source.width, self.source.height), size)
                .0
                .unwrap()
        }
    }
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

fn upload(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<State>,
    pixels: RgbaImage,
    views: &mut [View],
) -> Result<()> {
    let (w, h) = pixels.dimensions();
    let len = i32::try_from(pixels.len())?;
    let mut file = File::from(memfd_create("pixyank", MemfdFlags::CLOEXEC)?);
    file.write_all(&xrgb(pixels))?;
    let pool = shm.create_pool(file.as_fd(), len, qh, ());
    // Each surface gets a separate wl_buffer and release event. All views
    // share the same immutable pixels through the pool.
    let split = views.len() > 1;
    for view in views {
        if let Some(viewport) = &view.viewport {
            if split {
                let r = view.source;
                viewport.set_source(r.x.into(), r.y.into(), r.width.into(), r.height.into());
            }
            viewport.set_destination(view.size.0 as i32, view.size.1 as i32);
        }
        let buffer = pool.create_buffer(
            0,
            w as i32,
            h as i32,
            w as i32 * 4,
            wl_shm::Format::Xrgb8888,
            qh,
            (),
        );
        view.surface.attach(Some(&buffer), 0, 0);
        view.surface.damage(0, 0, i32::MAX, i32::MAX);
        view.surface.commit();
        view.drawn = Some(view.size);
    }
    pool.destroy();
    Ok(())
}

fn xrgb(mut pixels: RgbaImage) -> Vec<u8> {
    // XRGB8888 stores blue first on little-endian Linux.
    pixels.pixels_mut().for_each(|p| p.0.swap(0, 2));
    pixels.into_raw()
}

// Linux evdev key codes and standard XKB modifier masks.
fn key_event(key: u32, modifiers: u32) -> Option<Input> {
    const KEY_ESC: u32 = 1;
    const SHIFT: u32 = 1;
    const CTRL: u32 = 4;
    const KEY_TAB: u32 = 15;
    const KEY_ENTER: u32 = 28;
    const KEY_KPENTER: u32 = 96;
    const KEY_C: u32 = 46;
    match key {
        KEY_ESC => Some(Input::Escape),
        KEY_TAB => Some(Input::Tab {
            shift: modifiers & SHIFT != 0,
        }),
        KEY_ENTER | KEY_KPENTER => Some(Input::Enter),
        KEY_C if modifiers & CTRL != 0 => Some(Input::CtrlC),
        _ => None,
    }
}

fn project((x, y): (f64, f64), src: Rect, (w, h): (u32, u32)) -> (f64, f64) {
    (
        src.x as f64 + x * src.width as f64 / w as f64,
        src.y as f64 + y * src.height as f64 / h as f64,
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::Windows;
    use image::Rgba;

    #[test]
    fn key_events() {
        assert_eq!(key_event(1, 0), Some(Input::Escape));
        assert_eq!(key_event(15, 0), Some(Input::Tab { shift: false }));
        assert_eq!(key_event(15, 1), Some(Input::Tab { shift: true }));
        assert_eq!(key_event(28, 0), Some(Input::Enter));
        assert_eq!(key_event(46, 0), None);
        assert_eq!(key_event(46, 4), Some(Input::CtrlC));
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
    fn mixed_outputs_share_edges_and_map_both_drag_endpoints() {
        use crate::windows::Coverage;

        // A 1280×720 panel at 100% beside a 3840×2160 panel at 200%.
        // The capture uses one pixel density across the logical desktop.
        let displays = [(-1280, 180, 1280, 720), (0, 0, 1920, 1080)];
        let size = (6400, 2160);
        let mut windows = Windows::default();
        windows.set_monitors(&displays, size);
        let outputs = windows.outputs();
        assert_eq!(project((0., 0.), outputs[0], (1280, 720)), (0., 360.));
        assert_eq!(
            project((1280., 720.), outputs[0], (1280, 720)),
            (2560., 1800.)
        );
        assert_eq!(project((0., 180.), outputs[1], (1920, 1080)), (2560., 360.));
        assert_eq!(
            windows.coverage(Rect {
                x: 2559,
                y: 500,
                width: 2,
                height: 20
            }),
            Coverage::CrossesEdge
        );

        for (i, x, y, start, end) in [(0, 1220., 79., 2460., 2540.), (1, 0., 259., 2580., 2660.)] {
            let (_, _, w, h) = displays[i];
            let map = |x| project((x, y), outputs[i], (w as u32, h as u32));
            assert_eq!(map(x + 10.), (start, 518.));
            assert_eq!(map(x + 50.), (end, 518.));
        }
    }

    #[test]
    fn incompatible_layout_uses_the_fitted_view() {
        for frames in [
            [(0, 0, 100, 100), (0, 0, 100, 100)],
            [(0, 0, 100, 100), (100, 0, 100, 100)],
            [(0, 0, 100, 100), (100, 0, 0, 100)],
        ] {
            let mut windows = Windows::default();
            windows.set_monitors(&frames, (200, 200));
            assert!(windows.outputs().is_empty());
        }
        let point = map_pointer(Some((99., 74.)), (200, 100), (100, 100)).0;
        assert_eq!(point, Some((198., 98.)));
    }

    #[test]
    fn scaled_surfaces_map_back_to_full_resolution() {
        let image = (3840, 2160);
        for (surface, scale) in [
            (image, 1_f32),
            ((3072, 1728), 1.25),
            ((2560, 1440), 1.5),
            ((1920, 1080), 2.),
        ] {
            let position = (300. / scale as f64, 150. / scale as f64);
            let (point, ratio) = map_pointer(Some(position), image, surface);
            assert_eq!(point, Some((300., 150.)));
            assert_eq!(ui_scale(ratio), scale.sqrt());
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
