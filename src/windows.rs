// SPDX-License-Identifier: GPL-3.0-or-later

// Desktop coordinates may be negative. OCR coordinates are always screenshot pixels.
pub type Frame = (i32, i32, i32, i32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    const PADDING: u32 = 5;

    pub fn full((width, height): (u32, u32)) -> Self {
        Self {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    pub fn contains(self, (x, y): (f64, f64)) -> bool {
        (self.x as f64..self.right() as f64).contains(&x)
            && (self.y as f64..self.bottom() as f64).contains(&y)
    }

    pub fn padded(
        self,
        (width, height): (u32, u32),
        neighbors: &[Self],
        windows: &Windows,
    ) -> Self {
        let x = self.x.saturating_sub(Self::PADDING);
        let y = self.y.saturating_sub(Self::PADDING);
        let mut padded = Self {
            x,
            y,
            width: self.right().saturating_add(Self::PADDING).min(width) - x,
            height: self.bottom().saturating_add(Self::PADDING).min(height) - y,
        };
        if windows.coverage(padded) != Coverage::Inside {
            return self;
        }
        // Leave a visible gap between stacked items, without clipping their text.
        let padding = neighbors
            .iter()
            .filter(|r| r.x < self.right() && self.x < r.right())
            .filter_map(|r| {
                r.y.checked_sub(self.bottom())
                    .or_else(|| self.y.checked_sub(r.bottom()))
            })
            .map(|gap| gap.saturating_sub(1) / 2)
            .fold(Self::PADDING, u32::min);
        padded.y = self.y.saturating_sub(padding);
        padded.height = self.bottom().saturating_add(padding).min(height) - padded.y;
        padded
    }

    fn right(self) -> u32 {
        self.x + self.width
    }
    fn bottom(self) -> u32 {
        self.y + self.height
    }

    pub fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            width: self.right().max(other.right()) - x,
            height: self.bottom().max(other.bottom()) - y,
        }
    }

    pub fn near(self, other: Self) -> bool {
        // Allow wider gaps between labels than between rows. Always join
        // touching outlines, but cap the reach of tall paragraphs.
        let height = self.height.min(other.height).min(24);
        let dx = self
            .x
            .max(other.x)
            .saturating_sub(self.right().min(other.right()));
        let dy = self
            .y
            .max(other.y)
            .saturating_sub(self.bottom().min(other.bottom()));
        dx <= (5 * height).div_ceil(2).clamp(2 * Self::PADDING, 28)
            && dy <= height.max(2 * Self::PADDING)
    }

    pub fn intersects(self, other: Self) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    fn encloses(self, other: Self) -> bool {
        self.x <= other.x
            && self.y <= other.y
            && self.right() >= other.right()
            && self.bottom() >= other.bottom()
    }
}

#[derive(PartialEq, Debug)]
pub enum Coverage {
    Inside,
    CrossesEdge,
    Unknown,
}

pub fn desktop(frames: &[Frame]) -> Option<Frame> {
    let &(mut left, mut top, _, _) = frames.first()?;
    let (mut right, mut bottom) = (left, top);
    for &(x, y, w, h) in frames {
        if w <= 0 || h <= 0 {
            return None;
        }
        left = left.min(x);
        top = top.min(y);
        right = right.max(x.checked_add(w)?);
        bottom = bottom.max(y.checked_add(h)?);
    }
    Some((
        left,
        top,
        right.checked_sub(left)?,
        bottom.checked_sub(top)?,
    ))
}

#[derive(Clone, Default)]
pub struct Windows {
    pub outputs: Vec<Rect>,
    frames: Vec<Rect>,
    front_to_back: bool,
}

impl Windows {
    pub fn project(
        desktop: Frame,
        frames: impl IntoIterator<Item = Frame>,
        (width, height): (u32, u32),
    ) -> Option<Self> {
        let (left, top, w, h) = desktop;
        if w <= 0
            || h <= 0
            || (w as f64 * height as f64 - h as f64 * width as f64).abs() > f64::from(w.max(h))
        {
            return None;
        }
        let project = |position: i32, origin: i32, length: i32, size: u32| {
            ((f64::from(position) - f64::from(origin)) * size as f64 / length as f64)
                .round()
                .clamp(0., size as f64) as u32
        };
        let frames: Vec<_> = frames
            .into_iter()
            .filter_map(|(x, y, fw, fh)| {
                let right = project(x.checked_add(fw)?, left, w, width);
                let bottom = project(y.checked_add(fh)?, top, h, height);
                let x = project(x, left, w, width);
                let y = project(y, top, h, height);
                (right > x && bottom > y).then(|| Rect {
                    x,
                    y,
                    width: right - x,
                    height: bottom - y,
                })
            })
            .collect();
        (!frames.is_empty()).then_some(Self {
            frames,
            ..Self::default()
        })
    }

    // Project shared edges once in desktop coordinates. Mirrored, overlapping
    // or incomplete layouts use the single fitted view.
    pub fn monitors(frames: &[Frame], size: (u32, u32)) -> Option<Vec<Rect>> {
        let outputs = Self::project(desktop(frames)?, frames.iter().copied(), size)?.frames;
        if outputs.len() != frames.len()
            || outputs
                .iter()
                .enumerate()
                .any(|(i, r)| outputs[..i].iter().any(|other| r.intersects(*other)))
        {
            return None;
        }
        Some(outputs)
    }

    pub fn stacked(mut self) -> Self {
        self.front_to_back = true;
        self
    }

    // Check the entire proposed rectangle, including gaps between words.
    // With no stacking order, every intersecting window is a possible occluder.
    pub fn coverage(&self, bounds: Rect) -> Coverage {
        if !self.outputs.is_empty() && !self.outputs.iter().any(|r| r.encloses(bounds)) {
            return Coverage::CrossesEdge;
        }
        let mut covered = Coverage::Unknown;
        for frame in self.frames.iter().filter(|frame| frame.intersects(bounds)) {
            if !frame.encloses(bounds) {
                return Coverage::CrossesEdge;
            }
            if self.front_to_back {
                return Coverage::Inside;
            }
            covered = Coverage::Inside;
        }
        covered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(x: u32, width: u32) -> Rect {
        Rect {
            x,
            y: 10,
            width,
            height: 10,
        }
    }

    #[test]
    fn negative_origin_clipping_and_fractional_scale() {
        let layout =
            Windows::project((-100, 0, 200, 100), [(-150, 0, 150, 100)], (300, 150)).unwrap();
        assert_eq!(layout.coverage(strip(0, 150)), Coverage::Inside);
        assert_eq!(layout.coverage(strip(148, 10)), Coverage::CrossesEdge);
        assert_eq!(layout.coverage(strip(150, 10)), Coverage::Unknown);
    }

    #[test]
    fn floating_window_blocks_a_join_across_the_gap() {
        let screen = (0, 0, 100, 50);
        let windows = Windows::project(screen, [(40, 0, 20, 50), screen], (100, 50))
            .unwrap()
            .stacked();
        assert_eq!(windows.coverage(strip(10, 80)), Coverage::CrossesEdge);
        assert_eq!(windows.coverage(strip(40, 20)), Coverage::Inside);
        let reversed = Windows::project(screen, [screen, (40, 0, 20, 50)], (100, 50)).unwrap();
        assert_eq!(reversed.coverage(strip(10, 80)), Coverage::CrossesEdge);
        assert_eq!(reversed.stacked().coverage(strip(10, 80)), Coverage::Inside);
    }
}
