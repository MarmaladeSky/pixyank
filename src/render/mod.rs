mod text;

use crate::{ocr::Block, windows::Rect as Bounds};
use image::RgbaImage;
use tiny_skia::{Paint, PathBuilder, PixmapMut, Rect, Stroke, Transform};

// Lay out once per frame size. Rendering and input share the exact same boxes.
pub fn buttons(blocks: &[Block], (w, h): (u32, u32), scale: f32) -> Vec<Bounds> {
    let side = ((22. * scale).round() as u32).clamp(1, w.min(h));
    let gap = (2. * scale).ceil() as u32;
    let mut placed = Vec::with_capacity(blocks.len());
    for block in blocks {
        let b = block.bounds;
        let right = b.x + b.width;
        let bottom = b.y + b.height;
        let y = b.y.saturating_sub(side.saturating_sub(b.height) / 2);
        let x = right.saturating_sub(side);
        let candidates = [
            (right + gap, y),
            (b.x.saturating_sub(side + gap), y),
            (x, b.y.saturating_sub(side + gap)),
            (x, bottom + gap),
            (x, y),
            (b.x, y),
        ];
        let button = candidates
            .into_iter()
            .map(|(x, y)| Bounds {
                x: x.min(w - side),
                y: y.min(h - side),
                width: side,
                height: side,
            })
            .min_by_key(|r| {
                (
                    placed.iter().filter(|&&other| r.intersects(other)).count(),
                    blocks.iter().any(|other| r.intersects(other.bounds)),
                )
            })
            .unwrap();
        placed.push(button);
    }
    placed
}

fn copy_icon(canvas: &mut PixmapMut, button: Bounds, active: bool) {
    let unit = button.width as f32 / 22.;
    let square = |offset: f32, side: f32| {
        Rect::from_xywh(
            button.x as f32 + offset * unit,
            button.y as f32 + offset * unit,
            side * unit,
            side * unit,
        )
        .unwrap()
    };
    let mut paint = Paint::default();
    let mut fill = |offset, side, [r, g, b]: [u8; 3]| {
        paint.set_color_rgba8(r, g, b, 255);
        canvas.fill_rect(square(offset, side), &paint, Transform::identity(), None);
    };
    let ink = [12, 24, 40];
    let accent = if active {
        [255, 202, 74]
    } else {
        [54, 222, 231]
    };
    fill(0., 22., accent);
    fill(1., 20., ink);
    for offset in [4., 8.] {
        fill(offset, 10., accent);
        fill(offset + 1.5, 7., ink);
    }
}

pub fn draw(
    image: &RgbaImage,
    blocks: &[Block],
    buttons: &[Bounds],
    hover: Option<usize>,
    selection: Option<std::ops::Range<usize>>,
    message: Option<&str>,
    scale: f32,
) -> RgbaImage {
    let (w, h) = image.dimensions();
    let mut pixels = image.clone();
    let mut canvas = PixmapMut::from_bytes(&mut pixels, w, h).unwrap();
    let mut paint = Paint::default();
    let mut anchor = None;
    for (i, block) in blocks.iter().enumerate() {
        let b = block.bounds;
        let active = hover == Some(i);
        let width = if active { 3. } else { 1.5 };
        let stroke = ((width + 2.) * scale).min(b.width.min(b.height) as f32 * 0.8);
        let rect = Rect::from_xywh(
            b.x as f32 + stroke / 2.,
            b.y as f32 + stroke / 2.,
            b.width as f32 - stroke,
            b.height as f32 - stroke,
        )
        .unwrap();
        let path = PathBuilder::from_rect(rect);
        if active {
            anchor = Some(rect);
        }
        for (weight, [r, g, b]) in [
            (stroke, [12, 24, 40]),
            (
                (width * scale).min(stroke),
                if active {
                    [255, 202, 74]
                } else {
                    [54, 222, 231]
                },
            ),
        ] {
            paint.set_color_rgba8(r, g, b, 255);
            canvas.stroke_path(
                &path,
                &paint,
                &Stroke {
                    width: weight,
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }
    }
    for (i, &button) in buttons.iter().enumerate() {
        copy_icon(&mut canvas, button, hover == Some(i));
    }
    let preview_text = hover.and_then(|i| {
        let block = &blocks[i];
        let Some(range) = selection else {
            return Some(block.text.as_str());
        };
        paint.set_color_rgba8(45, 144, 255, 110);
        for b in block.highlights(range.clone()) {
            let rect =
                Rect::from_xywh(b.x as f32, b.y as f32, b.width as f32, b.height as f32).unwrap();
            canvas.fill_rect(rect, &paint, Transform::identity(), None);
        }
        let text = block.selected(range);
        (!text.is_empty()).then_some(text)
    });
    if let Some(label) = message.or(preview_text) {
        preview(&mut canvas, label, anchor, scale);
        if let Some(i) = hover {
            copy_icon(&mut canvas, buttons[i], true);
        }
    }
    pixels
}

fn preview(canvas: &mut PixmapMut, label: &str, anchor: Option<Rect>, scale: f32) {
    let (w, h) = (canvas.width() as f32, canvas.height() as f32);
    let padding = 10. * scale;
    let columns = ((w - 2. * padding) / (10. * scale)).clamp(1., 80.) as usize;
    let rows = ((h - 2. * padding) / (22. * scale)).max(1.) as usize;
    let mut lines = Vec::new();
    for line in label.lines() {
        let chars: Vec<_> = line.chars().collect();
        lines.extend(
            chars
                .chunks(columns)
                .take(rows - lines.len())
                .map(<[_]>::to_vec),
        );
        if lines.len() == rows {
            break;
        }
    }
    let width = 2. * padding + lines.iter().map(Vec::len).max().unwrap_or(0) as f32 * 10. * scale;
    let height = 2. * padding + lines.len() as f32 * 22. * scale;
    let (x, y) = match anchor {
        Some(rect) => {
            let below = rect.bottom() + padding;
            let y = if below + height <= h {
                below
            } else {
                rect.top() - height - padding
            };
            (rect.left(), y)
        }
        None => ((w - width) / 2., padding),
    };
    let x = x.min(w - width).max(0.);
    let y = y.min(h - height).max(0.);
    let mut paint = Paint::default();
    paint.set_color_rgba8(15, 24, 39, 255);
    canvas.fill_rect(
        Rect::from_xywh(x, y, width, height).unwrap(),
        &paint,
        Transform::identity(),
        None,
    );
    text::draw(canvas, &lines, x + padding, y + padding, scale);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::Job;
    use image::Rgba;
    use std::sync::Arc;

    #[test]
    fn scaled_buttons_avoid_adjacent_blocks_and_stay_on_screen() {
        let blocks = [180, 260].map(|x| {
            Block::new(
                Bounds {
                    x,
                    y: 100,
                    width: 60,
                    height: 20,
                },
                "",
            )
        });
        let buttons = buttons(&blocks, (320, 120), 2.);
        assert_eq!(buttons.len(), blocks.len());
        assert!(!buttons[0].intersects(buttons[1]));
        for b in buttons {
            assert_eq!(b.width, 44);
            assert!(b.x + b.width <= 320 && b.y + b.height <= 120);
            assert!(blocks.iter().all(|block| !b.intersects(block.bounds)));
        }
    }

    #[test]
    #[ignore = "requires tesseract and English language data"]
    fn recognize_small_text_on_both_backgrounds() {
        let mut image = RgbaImage::from_pixel(480, 120, Rgba([22, 25, 28, 255]));
        let mut canvas = PixmapMut::from_bytes(&mut image, 480, 120).unwrap();
        let path = "src/wayland/windows/mod.rs";
        text::draw(&mut canvas, &[path.chars().collect()], 40., 40., 0.8);
        let frame = (0, 0, 480, 120);
        for _ in 0..2 {
            let windows =
                crate::windows::Windows::project(frame, [frame], image.dimensions()).unwrap();
            let blocks = Job::tesseract(Arc::new(image.clone()), windows)
                .unwrap()
                .finish()
                .unwrap();
            assert_eq!(blocks.len(), 1, "{blocks:?}");
            assert_eq!(blocks[0].text, path);
            image::imageops::invert(&mut image);
        }
    }

    #[test]
    #[ignore = "requires tesseract and English language data"]
    fn recognize_two_blocks() {
        let mut image = RgbaImage::from_pixel(1200, 600, Rgba([12, 18, 25, 255]));
        let mut canvas = PixmapMut::from_bytes(&mut image, 1200, 600).unwrap();
        let lines = [
            "Your verification code is 827491",
            "Expires in ten minutes.",
        ]
        .map(|line| line.chars().collect());
        text::draw(&mut canvas, &lines, 40., 40., 2.);
        text::draw(
            &mut canvas,
            &["Project meeting".chars().collect()],
            760.,
            440.,
            2.,
        );
        let image = Arc::new(image);
        let windows = crate::windows::Windows::project(
            (0, 0, 1200, 600),
            [(0, 0, 720, 600), (720, 0, 480, 600)],
            (1200, 600),
        )
        .unwrap();
        if let Some(helper) = crate::ocr::helper() {
            let mut job = Job::ncnn(&helper, image.clone(), windows.clone()).unwrap();
            let blocks = job.finish().unwrap();
            let code = &blocks[0];
            assert_eq!(
                code.selected(code.caret((560., 64.))..code.caret((680., 64.))),
                "827491",
                "{}",
                code.text
            );
        }
        let blocks = Job::tesseract(image.clone(), windows)
            .unwrap()
            .finish()
            .unwrap();
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        let buttons = buttons(&blocks, image.dimensions(), 1.);
        let outlines = draw(&image, &blocks, &buttons, None, None, None, 1.);
        let hovered = draw(&image, &blocks, &buttons, Some(1), None, None, 1.);
        assert!(outlines != *image);
        assert!(hovered != outlines);
        assert_eq!(
            blocks[0].text,
            "Your verification code is 827491\nExpires in ten minutes."
        );
        assert_eq!(blocks[1].text, "Project meeting");
        let code = &blocks[0];
        let start = code.caret((560., 64.));
        assert_eq!(code.selected(start..code.caret((680., 64.))), "827491");
        assert_eq!(
            code.selected(start..code.caret((501., 106.))),
            "827491\nExpires in ten minutes."
        );
    }
}
