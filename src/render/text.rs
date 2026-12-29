// SPDX-License-Identifier: GPL-3.0-or-later

use skrifa::{
    FontRef, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
};
use tiny_skia::{FillRule, Paint, PathBuilder, PixmapMut, Transform};

pub(super) fn draw(canvas: &mut PixmapMut, lines: &[Vec<char>], x: f32, y: f32, scale: f32) {
    let font = FontRef::new(epaint_default_fonts::HACK_REGULAR).unwrap();
    let map = font.charmap();
    let outlines = font.outline_glyphs();
    let mut paint = Paint::default();
    paint.set_color_rgba8(250, 252, 255, 255);
    for (i, line) in lines.iter().enumerate() {
        for (j, &ch) in line.iter().enumerate() {
            let Some(glyph) = map.map(ch).and_then(|id| outlines.get(id)) else {
                continue;
            };
            let mut pen = Pen::default();
            let settings = DrawSettings::unhinted(Size::new(16.), LocationRef::default());
            if glyph.draw(settings, &mut pen).is_ok()
                && let Some(path) = pen.0.finish()
            {
                let transform = Transform::from_row(
                    scale,
                    0.,
                    0.,
                    -scale,
                    x + j as f32 * 10. * scale,
                    y + (16. + i as f32 * 22.) * scale,
                );
                canvas.fill_path(&path, &paint, FillRule::Winding, transform, None);
            }
        }
    }
}

#[derive(Default)]
struct Pen(PathBuilder);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to(a, b, x, y);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.cubic_to(a, b, c, d, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}
