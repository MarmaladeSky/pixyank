use crate::{
    ocr::{Block, Job},
    render,
    windows::{Rect, Windows},
};
use image::RgbaImage;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io,
    os::fd::AsFd,
    sync::Arc,
    time::{Duration, Instant},
};

enum State {
    Recognizing(Job, Option<Windows>),
    Ready(Vec<Block>),
    Notice(&'static str, Instant, Option<io::Error>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Shortcut {
    Next,
    Previous,
    Copy,
}

#[derive(Default)]
struct Controls {
    buttons: Vec<Rect>,
    focus: Option<usize>,
    pressed: Option<usize>,
    failed: bool,
}

impl Controls {
    fn hit(&self, point: Option<(f64, f64)>) -> Option<usize> {
        let point = point?;
        self.buttons
            .iter()
            .rposition(|button| button.contains(point))
    }
}

pub struct Inspector {
    image: Arc<RgbaImage>,
    state: State,
    controls: Controls,
    active: Option<usize>,
    dirty: bool,
}

impl Inspector {
    pub fn new(image: RgbaImage, windows: Windows) -> Self {
        let image = Arc::new(image);
        let state = Self::recognize(&image, windows, crate::ocr::helper().as_deref());
        Self {
            image,
            state,
            controls: Controls::default(),
            active: None,
            dirty: true,
        }
    }

    fn recognize(
        image: &Arc<RgbaImage>,
        windows: Windows,
        helper: Option<&std::ffi::OsStr>,
    ) -> State {
        if let Some(path) = helper {
            match Job::ncnn(path, false, image.clone(), windows.clone()) {
                Ok(job) => return State::Recognizing(job, Some(windows)),
                Err(e) => eprintln!("pixyank: {e}, falling back to Tesseract"),
            }
        }
        match Job::tesseract(image.clone(), windows) {
            Ok(job) => State::Recognizing(job, None),
            Err(e) => State::Notice(
                "Could not start Tesseract",
                Instant::now() + Duration::from_millis(1200),
                Some(e),
            ),
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        self.image.dimensions()
    }

    pub fn pointer_moved(&mut self) {
        self.controls.focus = None;
    }

    pub fn shortcut(&mut self, key: Shortcut, copy: impl FnOnce(&str) -> io::Result<()>) -> bool {
        let State::Ready(blocks) = &self.state else {
            return false;
        };
        let count = blocks.len();
        let focus = self.controls.focus;
        self.controls.focus = Some(match key {
            Shortcut::Next => focus.map_or(0, |i| (i + 1) % count),
            Shortcut::Previous => (focus.unwrap_or(0) + count - 1) % count,
            Shortcut::Copy => return focus.is_some_and(|i| self.copy_block(i, copy)),
        });
        self.dirty |= self.controls.failed;
        self.controls.failed = false;
        false
    }

    // Dismiss on release. Only a complete primary click on one button copies.
    pub fn primary(
        &mut self,
        down: bool,
        point: Option<(f64, f64)>,
        copy: impl FnOnce(&str) -> io::Result<()>,
    ) -> bool {
        self.pointer_moved();
        let hit = self.controls.hit(point);
        if down {
            self.controls.pressed = hit;
            return false;
        }
        if let Some(i) = self.controls.pressed.take()
            && hit == Some(i)
        {
            return self.copy_block(i, copy);
        }
        true
    }

    fn copy_block(&mut self, i: usize, copy: impl FnOnce(&str) -> io::Result<()>) -> bool {
        if let State::Ready(blocks) = &self.state
            && let Err(error) = copy(&blocks[i].text)
        {
            eprintln!("pixyank: {error}");
            self.controls.failed = true;
            self.dirty = true;
            return false;
        }
        true
    }

    pub fn redraw(
        &mut self,
        pointer: Option<(f64, f64)>,
        scale: f32,
        resized: bool,
    ) -> Option<RgbaImage> {
        let (blocks, message): (&[Block], _) = match &self.state {
            State::Recognizing(..) => (&[], Some("Recognizing text…")),
            State::Ready(blocks) => (
                blocks,
                self.controls.failed.then_some("Copy failed. Try again."),
            ),
            State::Notice(text, ..) => (&[], Some(*text)),
        };
        if resized || self.controls.buttons.len() != blocks.len() {
            self.controls.buttons = render::buttons(blocks, self.dimensions(), scale);
            self.controls.pressed = None;
        }
        let active = self
            .controls
            .focus
            .or_else(|| self.controls.hit(pointer))
            .or_else(|| {
                pointer.and_then(|point| blocks.iter().position(|b| b.bounds.contains(point)))
            });
        if !self.dirty && !resized && self.active == active {
            return None;
        }
        self.active = active;
        self.dirty = false;
        Some(render::draw(
            &self.image,
            blocks,
            &self.controls.buttons,
            active,
            message,
            scale,
        ))
    }

    pub fn expired(&self) -> bool {
        matches!(&self.state, State::Notice(_, until, _) if Instant::now() >= *until)
    }

    pub fn finish(self) -> io::Result<()> {
        match self.state {
            State::Notice(text, _, Some(e)) => Err(io::Error::other(format!("{text}: {e}"))),
            _ => Ok(()),
        }
    }

    // Wait for display events, worker completion or the end of a brief notice.
    // Return true only when the display socket has data to read.
    pub fn wait(&mut self, display: &impl AsFd) -> io::Result<bool> {
        let mut fds = vec![PollFd::new(display, PollFlags::IN)];
        let timeout = match &self.state {
            State::Recognizing(job, _) => {
                fds.push(PollFd::new(&job.ready, PollFlags::IN));
                None
            }
            State::Notice(_, until, _) => {
                Some(Timespec::try_from(until.saturating_duration_since(Instant::now())).unwrap())
            }
            State::Ready(_) => None,
        };
        poll(&mut fds, timeout.as_ref())?;
        let readable = !fds[0].revents().is_empty();
        if fds.get(1).is_some_and(|fd| !fd.revents().is_empty())
            && let State::Recognizing(job, fallback) = &mut self.state
        {
            let result = job.finish();
            let until = Instant::now() + Duration::from_millis(1200);
            self.state = match result {
                Ok(blocks) if blocks.is_empty() => State::Notice("No text found", until, None),
                Ok(blocks) => State::Ready(blocks),
                Err(e) => match fallback.take() {
                    Some(windows) => {
                        eprintln!("pixyank: {e}, falling back to Tesseract");
                        Self::recognize(&self.image, windows, None)
                    }
                    None => State::Notice("Recognition failed", until, Some(e)),
                },
            };
            self.dirty = true;
        }
        Ok(readable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use std::os::unix::net::UnixStream;

    fn ready() -> Inspector {
        let block = |x, text: &str| Block {
            bounds: Rect {
                x,
                y: 40,
                width: 80,
                height: 30,
            },
            text: text.into(),
        };
        Inspector {
            image: Arc::new(RgbaImage::new(400, 180)),
            state: State::Ready(vec![block(30, "one\n  two"), block(220, "other")]),
            controls: Controls::default(),
            dirty: true,
            active: None,
        }
    }

    #[test]
    fn keyboard_focus_wraps_and_overrides_hover_until_motion() {
        use Shortcut::*;
        let mut inspector = ready();
        let pointer = Some((240., 50.));
        inspector.redraw(pointer, 1., false);
        assert_eq!(inspector.active, Some(1));
        let never = |_: &str| -> io::Result<()> { panic!("unexpected copy") };
        assert!(!inspector.shortcut(Copy, never));
        for (key, expected) in [
            (Next, 0),
            (Next, 1),
            (Next, 0),
            (Previous, 1),
            (Previous, 0),
        ] {
            assert!(!inspector.shortcut(key, never));
            assert!(inspector.redraw(pointer, 1., false).is_some());
            assert_eq!(inspector.active, Some(expected));
        }
        inspector.pointer_moved();
        inspector.redraw(Some((241., 50.)), 1., false);
        assert_eq!(inspector.active, Some(1));
        assert!(!inspector.shortcut(Copy, never));
    }

    #[test]
    fn keyboard_copy_keeps_focus_for_retry() {
        let mut inspector = ready();
        assert!(!inspector.shortcut(Shortcut::Previous, |_| unreachable!()));
        assert!(!inspector.shortcut(Shortcut::Copy, |_| Err(io::Error::other("offline"))));
        assert!(inspector.shortcut(Shortcut::Copy, |text| {
            assert_eq!(text, "other");
            Ok(())
        }));
    }

    #[test]
    fn copy_requires_matching_press_and_release_and_allows_retry() {
        let mut inspector = ready();
        let frame = inspector.redraw(None, 1., false).unwrap();
        let first = Some((122., 51.));
        let second = Some((312., 51.));
        assert_ne!(frame[(112, 40)], inspector.image[(112, 40)]);
        let never = |_: &str| -> io::Result<()> { panic!("unexpected copy") };
        assert!(inspector.primary(false, first, never));
        assert!(!inspector.primary(true, first, never));
        assert!(inspector.primary(false, second, never));
        assert!(!inspector.primary(true, None, never));
        assert!(inspector.primary(false, first, never));
        assert!(!inspector.primary(true, first, never));
        assert!(!inspector.primary(false, first, |_| Err(io::Error::other("offline"))));
        assert!(inspector.redraw(first, 1., false).is_some());
        assert!(!inspector.primary(true, first, never));
        let mut copied = String::new();
        assert!(inspector.primary(false, first, |s| {
            copied.push_str(s);
            Ok(())
        }));
        assert_eq!(copied, "one\n  two");
    }

    #[test]
    #[ignore = "requires tesseract and English language data"]
    fn failed_helper_retries_once_on_the_same_frame() {
        let (display, _peer) = UnixStream::pair().unwrap();
        let image = Arc::new(RgbaImage::from_pixel(320, 240, Rgba([255; 4])));
        let state = Inspector::recognize(&image, Windows::default(), Some("false".as_ref()));
        let mut inspector = Inspector {
            image,
            state,
            controls: Controls::default(),
            active: None,
            dirty: false,
        };
        assert!(matches!(inspector.state, State::Recognizing(_, Some(_))));
        inspector.wait(&display).unwrap();
        assert!(matches!(inspector.state, State::Recognizing(_, None)));
        inspector.wait(&display).unwrap();
        assert!(matches!(
            inspector.state,
            State::Notice("No text found", _, None)
        ));
    }

    #[test]
    #[ignore = "requires tesseract and English language data"]
    fn blank_frame_wakes_without_input_then_dismisses() {
        let (display, _peer) = UnixStream::pair().unwrap();
        let mut inspector = Inspector::new(
            RgbaImage::from_pixel(320, 240, Rgba([255; 4])),
            Default::default(),
        );
        // The flake runs the packaged helper on CPU in its headless check.
        if crate::ocr::helper().is_some() && std::env::var_os("PIXYANK_NCNN_CPU").is_some() {
            assert!(matches!(inspector.state, State::Recognizing(_, Some(_))));
            assert!(!inspector.wait(&display).unwrap());
            assert!(matches!(
                inspector.state,
                State::Notice("No text found", _, None)
            ));
        }
        while matches!(inspector.state, State::Recognizing(..)) {
            assert!(!inspector.wait(&display).unwrap());
        }
        assert!(matches!(
            inspector.state,
            State::Notice("No text found", _, None)
        ));
        assert!(inspector.redraw(None, 1., false).is_some());
        assert!(!inspector.wait(&display).unwrap());
        assert!(inspector.expired());
    }
}
