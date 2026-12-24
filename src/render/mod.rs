mod text;

use crate::ocr::Block;
use image::RgbaImage;
use tiny_skia::{Paint, PathBuilder, PixmapMut, Rect, Stroke, Transform};

pub fn draw(
    image: &RgbaImage,
    blocks: &[Block],
    hover: Option<usize>,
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
    if let Some(label) = message.or_else(|| hover.map(|i| blocks[i].text.as_str())) {
        preview(&mut canvas, label, anchor, scale);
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
        let blocks = Job::tesseract(image.clone(), windows)
            .unwrap()
            .finish()
            .unwrap();
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        let outlines = draw(&image, &blocks, None, None, 1.);
        let hovered = draw(&image, &blocks, Some(1), None, 1.);
        assert!(outlines != *image);
        assert!(hovered != outlines);
        assert_eq!(
            blocks[0].text,
            "Your verification code is 827491\nExpires in ten minutes."
        );
        assert_eq!(blocks[1].text, "Project meeting");
    }
}
