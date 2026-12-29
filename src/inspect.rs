// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    ocr::{Block, Job},
    render,
    wait::Wait,
    windows::Windows,
};
use image::RgbaImage;
use std::{
    io,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) struct Inspector {
    image: Arc<RgbaImage>,
    state: State,
    controls: Controls,
    active: Option<usize>,
    dirty: bool,
    layout: render::Layout,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Shortcut {
    Next,
    Previous,
    Copy,
}

#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action<'a> {
    None,
    Dismiss,
    Copy(&'a str),
}

enum State {
    Recognizing(Job, Option<Windows>),
    Ready(Vec<Block>),
    Copied(Option<Instant>),
    Notice(&'static str, Instant, Option<io::Error>),
}

#[derive(Default)]
struct Controls {
    focus: Option<usize>,
    pressed: Option<usize>,
    selection: Option<Selection>,
    pending_copy: Option<usize>,
    failed: bool,
}

struct Selection {
    block: usize,
    anchor: usize,
    end: usize,
}

impl Inspector {
    pub(crate) fn new(image: RgbaImage, windows: Windows) -> Self {
        let layout = render::Layout::new(image.dimensions(), windows.outputs());
        let image = Arc::new(image);
        let state = Self::recognize(&image, windows, crate::ocr::helper().as_deref());
        Self::with_state(image, layout, state)
    }

    pub(crate) fn expired(&self) -> bool {
        matches!(&self.state, State::Notice(_, until, _) | State::Copied(Some(until)) if Instant::now() >= *until)
    }

    pub(crate) fn pointer_moved(&mut self) {
        if !self.controls.failed {
            self.controls.focus = None;
        }
    }

    pub(crate) fn primary(&mut self, down: bool, point: Option<(f64, f64)>) -> Action<'_> {
        if matches!(self.state, State::Copied(_)) {
            return Action::None;
        }
        self.controls.focus = None;
        let hit = self.layout.hit(point);
        if down {
            self.controls.pressed = hit;
            self.controls.failed = false;
            self.controls.selection = None;
            self.dirty = true;
            if hit.is_none()
                && let State::Ready(blocks) = &self.state
                && let Some(point) = point
                && let Some(block) = blocks.iter().position(|b| b.bounds().contains(point))
            {
                let anchor = blocks[block].caret(point);
                self.controls.selection = Some(Selection {
                    block,
                    anchor,
                    end: anchor,
                });
            }
            return Action::None;
        }
        // Release can arrive in the same batch as the press, before a redraw.
        self.extend_selection(point);
        if let Some(s) = &self.controls.selection
            && !s.range().is_empty()
        {
            return self.request_copy(s.block);
        }
        if let Some(i) = self.controls.pressed.take()
            && hit == Some(i)
        {
            return self.request_copy(i);
        }
        Action::Dismiss
    }

    pub(crate) fn shortcut(&mut self, key: Shortcut) -> Action<'_> {
        let State::Ready(blocks) = &self.state else {
            return Action::None;
        };
        let count = blocks.len();
        let focus = self.controls.focus;
        self.controls.focus = Some(match key {
            Shortcut::Next => focus.map_or(0, |i| (i + 1) % count),
            Shortcut::Previous => (focus.unwrap_or(0) + count - 1) % count,
            Shortcut::Copy => {
                let target = self.controls.selection.as_ref().map(|s| s.block).or(focus);
                return target.map_or(Action::None, |i| self.request_copy(i));
            }
        });
        self.dirty |= self.controls.failed || self.controls.selection.is_some();
        self.controls.selection = None;
        self.controls.failed = false;
        Action::None
    }

    // The session reports the result before processing the next input event.
    pub(crate) fn copy_finished(&mut self, result: io::Result<()>) {
        let (State::Ready(blocks), Some(i)) = (&self.state, self.controls.pending_copy.take())
        else {
            return;
        };
        self.dirty = true;
        match result {
            Ok(()) => {
                self.controls = Controls::default();
                self.layout.position_notice(&blocks[i]);
                self.state = State::Copied(None);
            }
            Err(error) => {
                eprintln!("pixyank: {error}");
                self.controls.focus = Some(i);
                self.controls.failed = true;
            }
        }
    }

    pub(crate) fn redraw(
        &mut self,
        pointer: Option<(f64, f64)>,
        scale: f32,
        resized: bool,
    ) -> Option<RgbaImage> {
        self.extend_selection(pointer);
        let (blocks, message): (&[Block], _) = match &self.state {
            State::Recognizing(..) => (&[], Some("Recognizing text…")),
            State::Ready(blocks) => (
                blocks,
                self.controls
                    .failed
                    .then_some("Copy failed. Ctrl+C to retry, Esc to cancel."),
            ),
            State::Copied(_) => (&[], Some("Copied to clipboard")),
            State::Notice(text, ..) => (&[], Some(*text)),
        };
        if self.layout.update_buttons(blocks, scale, resized) {
            self.controls.pressed = None;
        }
        let selection = self.controls.selection.as_ref();
        let active = selection
            .map(|s| s.block)
            .or(self.controls.focus)
            .or_else(|| self.layout.hit(pointer))
            .or_else(|| {
                pointer.and_then(|point| blocks.iter().position(|b| b.bounds().contains(point)))
            });
        if !self.dirty && !resized && self.active == active {
            return None;
        }
        self.active = active;
        self.dirty = false;
        Some(self.layout.draw(
            &self.image,
            blocks,
            active,
            selection.map(Selection::range),
            message,
            scale,
        ))
    }

    // Start the confirmation timer only after the frame is on its way to the display.
    pub(crate) fn wait_for(&mut self) -> Wait<'_> {
        match &mut self.state {
            State::Recognizing(job, _) => Wait::OrSignal(job.ready_fd()),
            State::Copied(until) => Wait::Until(
                *until.get_or_insert_with(|| Instant::now() + Duration::from_millis(700)),
            ),
            State::Notice(_, until, _) => Wait::Until(*until),
            State::Ready(_) => Wait::Input,
        }
    }

    pub(crate) fn recognition_ready(&mut self) {
        let State::Recognizing(job, fallback) = &mut self.state else {
            return;
        };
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

    pub(crate) fn finish(self) -> io::Result<()> {
        match self.state {
            State::Notice(text, _, Some(e)) => Err(io::Error::other(format!("{text}: {e}"))),
            _ => Ok(()),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_blocks(size: (u32, u32), blocks: Vec<Block>) -> Self {
        Self::with_state(
            Arc::new(RgbaImage::new(size.0, size.1)),
            render::Layout::new(size, &[]),
            State::Ready(blocks),
        )
    }

    fn recognize(
        image: &Arc<RgbaImage>,
        windows: Windows,
        helper: Option<&std::ffi::OsStr>,
    ) -> State {
        if let Some(path) = helper {
            match Job::ncnn(path, image.clone(), windows.clone()) {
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

    fn with_state(image: Arc<RgbaImage>, layout: render::Layout, state: State) -> Self {
        Self {
            layout,
            image,
            state,
            controls: Controls::default(),
            active: None,
            dirty: true,
        }
    }

    fn extend_selection(&mut self, point: Option<(f64, f64)>) {
        if let (State::Ready(blocks), Some(selection), Some(point)) =
            (&self.state, &mut self.controls.selection, point)
            && !self.controls.failed
        {
            let end = blocks[selection.block].caret(point);
            self.dirty |= selection.end != end;
            selection.end = end;
        }
    }

    fn request_copy(&mut self, i: usize) -> Action<'_> {
        let State::Ready(blocks) = &self.state else {
            return Action::None;
        };
        let block = &blocks[i];
        let text = match &self.controls.selection {
            Some(s) => block.selected(s.range()),
            None => block.text(),
        };
        if text.is_empty() {
            return Action::None;
        }
        self.controls.pending_copy = Some(i);
        Action::Copy(text)
    }
}

impl Selection {
    fn range(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.end)..self.anchor.max(self.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{wait::Ready, windows::Rect};
    use image::Rgba;
    use std::os::unix::net::UnixStream;

    #[test]
    fn confirmation_stays_on_the_screen_of_the_copied_block() {
        let mut inspector = ready();
        let left = Rect::full((200, 180));
        let right = Rect {
            x: 200,
            y: 20,
            height: 160,
            ..left
        };
        inspector.layout = render::Layout::new((400, 180), &[left, right]);
        assert_eq!(inspector.shortcut(Shortcut::Previous), Action::None);
        assert_eq!(inspector.shortcut(Shortcut::Copy), Action::Copy("other"));
        inspector.copy_finished(Ok(()));
        let frame = inspector.redraw(None, 1., false).unwrap();
        assert_ne!(frame[(300, 31)], inspector.image[(300, 31)]);
        assert!(
            frame
                .enumerate_pixels()
                .all(|(x, y, p)| right.contains((x.into(), y.into()))
                    || *p == inspector.image[(x, y)])
        );
    }

    #[test]
    fn confirmation_expires_without_input_or_a_second_copy() {
        let mut inspector = ready();
        assert_eq!(inspector.shortcut(Shortcut::Next), Action::None);
        assert_eq!(
            inspector.shortcut(Shortcut::Copy),
            Action::Copy("one\n  two")
        );
        inspector.copy_finished(Ok(()));
        assert_confirmation(&mut inspector);
        let (display, _peer) = UnixStream::pair().unwrap();
        let start = Instant::now();
        assert!(!inspector.wait(&display).unwrap());
        assert!(inspector.expired());
        let State::Copied(Some(deadline)) = inspector.state else {
            unreachable!()
        };
        assert!((600..=800).contains(&(deadline - start).as_millis()));
        inspector.finish().unwrap();
    }

    #[test]
    fn failed_button_can_be_retried_from_the_keyboard() {
        let mut inspector = ready();
        inspector.redraw(None, 1., false);
        let button = Some((312., 51.));
        assert_eq!(inspector.primary(true, button), Action::None);
        assert_eq!(inspector.primary(false, button), Action::Copy("other"));
        inspector.copy_finished(Err(io::Error::other("offline")));
        inspector.pointer_moved();
        inspector.redraw(None, 1., false);
        assert_eq!(inspector.active, Some(1));
        assert_eq!(inspector.shortcut(Shortcut::Copy), Action::Copy("other"));
        inspector.copy_finished(Ok(()));
        assert_confirmation(&mut inspector);
    }

    #[test]
    fn release_copies_only_the_dragged_text_in_either_direction() {
        for (start, end, expected) in [
            ((80., 50.), (140., 50.), "827491"),
            ((140., 50.), (80., 50.), "827491"),
            ((90., 50.), (120., 50.), "274"),
            ((70., 72.), (80., 50.), "827491\nCafé"),
            ((60., 72.), (130., 72.), "é today"),
            ((80., 50.), (270., 50.), "827491"),
        ] {
            let mut inspector = selectable();
            assert_eq!(inspector.primary(true, Some(start)), Action::None);
            assert_eq!(inspector.primary(false, Some(end)), Action::Copy(expected));
            inspector.copy_finished(Ok(()));
            assert_confirmation(&mut inspector);
        }
    }

    #[test]
    fn drag_highlights_each_line_and_preserves_failed_copy_for_retry() {
        let mut inspector = selectable();
        let start = Some((80., 50.));
        let end = Some((70., 72.));
        assert_eq!(inspector.primary(true, start), Action::None);
        let before = inspector.redraw(start, 1., false).unwrap();
        let during = inspector.redraw(end, 1., false).unwrap();
        for point in [(90, 50), (50, 72)] {
            assert_ne!(before[point], during[point]);
        }
        for point in [(50, 50), (90, 72)] {
            assert_eq!(before[point], during[point]);
        }
        assert!(inspector.redraw(end, 1., false).is_none());
        assert_eq!(inspector.primary(false, end), Action::Copy("827491\nCafé"));
        inspector.copy_finished(Err(io::Error::other("offline")));
        inspector.redraw(start, 1., false);
        assert_eq!(
            inspector.shortcut(Shortcut::Copy),
            Action::Copy("827491\nCafé")
        );
        inspector.copy_finished(Ok(()));
        assert_confirmation(&mut inspector);
    }

    #[test]
    fn empty_drag_and_background_press_leave_clipboard_untouched() {
        for x in [80., 180.] {
            let mut inspector = selectable();
            assert_eq!(inspector.primary(true, Some((x, 50.))), Action::None);
            assert_eq!(inspector.primary(false, Some((81., 50.))), Action::Dismiss);
        }
    }

    #[test]
    fn keyboard_focus_wraps_and_overrides_hover_until_motion() {
        use Shortcut::*;
        let mut inspector = ready();
        let pointer = Some((240., 50.));
        inspector.redraw(pointer, 1., false);
        assert_eq!(inspector.active, Some(1));
        assert_eq!(inspector.shortcut(Copy), Action::None);
        for (key, expected) in [
            (Next, 0),
            (Next, 1),
            (Next, 0),
            (Previous, 1),
            (Previous, 0),
        ] {
            assert_eq!(inspector.shortcut(key), Action::None);
            assert!(inspector.redraw(pointer, 1., false).is_some());
            assert_eq!(inspector.active, Some(expected));
        }
        inspector.pointer_moved();
        inspector.redraw(Some((241., 50.)), 1., false);
        assert_eq!(inspector.active, Some(1));
        assert_eq!(inspector.shortcut(Copy), Action::None);
    }

    #[test]
    fn keyboard_copy_keeps_focus_for_retry() {
        let mut inspector = ready();
        assert_eq!(inspector.shortcut(Shortcut::Previous), Action::None);
        assert_eq!(inspector.shortcut(Shortcut::Copy), Action::Copy("other"));
        inspector.copy_finished(Err(io::Error::other("offline")));
        assert!(matches!(inspector.state, State::Ready(_)));
        inspector.pointer_moved();
        assert_eq!(inspector.shortcut(Shortcut::Copy), Action::Copy("other"));
        inspector.copy_finished(Ok(()));
        assert_confirmation(&mut inspector);
    }

    #[test]
    fn resizing_cancels_a_pending_button_press() {
        let mut inspector = ready();
        let button = Some((122., 51.));
        inspector.redraw(button, 1., false);
        assert_eq!(inspector.primary(true, button), Action::None);
        inspector.redraw(button, 1., true);
        assert_eq!(inspector.primary(false, button), Action::Dismiss);
    }

    #[test]
    fn copy_requires_matching_press_and_release_and_allows_retry() {
        let mut inspector = ready();
        let frame = inspector.redraw(None, 1., false).unwrap();
        let first = Some((122., 51.));
        let second = Some((312., 51.));
        assert_ne!(frame[(112, 40)], inspector.image[(112, 40)]);
        assert_eq!(inspector.primary(false, first), Action::Dismiss);
        assert_eq!(inspector.primary(true, first), Action::None);
        assert_eq!(inspector.primary(false, second), Action::Dismiss);
        assert_eq!(inspector.primary(true, None), Action::None);
        assert_eq!(inspector.primary(false, first), Action::Dismiss);
        assert_eq!(inspector.primary(true, first), Action::None);
        assert_eq!(inspector.primary(false, first), Action::Copy("one\n  two"));
        inspector.copy_finished(Err(io::Error::other("offline")));
        assert!(inspector.redraw(first, 1., false).is_some());
        assert_eq!(inspector.primary(true, first), Action::None);
        assert_eq!(inspector.primary(false, first), Action::Copy("one\n  two"));
        inspector.copy_finished(Ok(()));
        assert_confirmation(&mut inspector);
    }

    #[test]
    #[ignore = "ten headless 1080p sessions with local OCR, run alone in release mode"]
    fn repeated_sessions() -> io::Result<()> {
        let image = image::open("tests/fixtures/hacker_news_in_browser.png")
            .map_err(io::Error::other)?
            .resize_exact(1920, 1080, image::imageops::FilterType::Triangle)
            .into_rgba8();
        let desktop = (0, 0, 1920, 1080);
        let windows = Windows::project(desktop, [desktop], image.dimensions()).unwrap();
        let (display, _peer) = UnixStream::pair()?;
        for run in 1..=10 {
            let frame = image.clone();
            let start = Instant::now();
            let mut inspector = Inspector::new(frame, windows.clone());
            let screenshot = Arc::downgrade(&inspector.image);
            drop(inspector.redraw(None, 1., true).unwrap());
            let first = start.elapsed();
            while matches!(inspector.state, State::Recognizing(..)) {
                inspector.wait(&display)?;
            }
            let ready = start.elapsed();
            let State::Ready(ref blocks) = inspector.state else {
                panic!("no OCR results")
            };
            assert!(blocks.len() > 1);
            let start = Instant::now();
            for _ in 0..10 {
                assert_eq!(inspector.shortcut(Shortcut::Next), Action::None);
                drop(inspector.redraw(None, 1., false).unwrap());
                assert!(inspector.redraw(None, 1., false).is_none());
            }
            let redraw = start.elapsed() / 10;
            inspector.finish()?;
            assert!(screenshot.upgrade().is_none());
            let count = |path| std::fs::read_dir(path).map(|entries| entries.count()).ok();
            let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
            let rss = status
                .lines()
                .find(|l| l.starts_with("VmRSS"))
                .unwrap_or("");
            eprintln!(
                "run {run}: frame {first:?}, ready {ready:?}, redraw {redraw:?}, fds {:?}, tasks {:?}, {rss}",
                count("/proc/self/fd"),
                count("/proc/self/task")
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires tesseract and English language data"]
    fn failed_helper_retries_once_on_the_same_frame() {
        let (display, _peer) = UnixStream::pair().unwrap();
        let image = Arc::new(RgbaImage::from_pixel(320, 240, Rgba([255; 4])));
        let state = Inspector::recognize(&image, Windows::default(), Some("false".as_ref()));
        let layout = render::Layout::new(image.dimensions(), &[]);
        let mut inspector = Inspector::with_state(image, layout, state);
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
        if crate::ocr::helper().is_some() {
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

    fn ready() -> Inspector {
        let block = |x, text: &str| Block::for_test(x, 40, 80, 30, text);
        Inspector::with_blocks(
            (400, 180),
            vec![block(30, "one\n  two"), block(220, "other")],
        )
    }

    fn selectable() -> Inspector {
        let rows = "level\tpage_num\tblock_num\n\
            5\t1\t1\t1\t1\t1\t30\t40\t110\t20\t95\tCode 827491\n\
            5\t1\t1\t1\t2\t1\t30\t62\t100\t20\t95\tCafé today\n\
            5\t1\t2\t1\t1\t1\t240\t40\t50\t20\t95\tOther";
        let frame = (0, 0, 400, 180);
        let windows = Windows::project(frame, [frame], (400, 180)).unwrap();
        let blocks = crate::ocr::test_blocks(rows, (400, 180), &windows);
        assert_eq!(blocks.len(), 2);
        let mut inspector = Inspector::with_blocks((400, 180), blocks);
        inspector.redraw(None, 1., false);
        inspector
    }

    fn assert_confirmation(inspector: &mut Inspector) {
        assert!(matches!(inspector.state, State::Copied(None)));
        let frame = inspector.redraw(Some((45., 51.)), 1., false).unwrap();
        let expected = inspector.layout.draw(
            &inspector.image,
            &[],
            None,
            None,
            Some("Copied to clipboard"),
            1.,
        );
        assert!(frame == expected);
        assert_eq!(inspector.shortcut(Shortcut::Copy), Action::None);
        assert_eq!(inspector.primary(false, None), Action::None);
        assert!(inspector.redraw(None, 1., false).is_none());
    }

    impl Inspector {
        fn wait(&mut self, display: &UnixStream) -> io::Result<bool> {
            let ready = self.wait_for().poll(display)?;
            if ready == Ready::Signal {
                self.recognition_ready();
            }
            Ok(ready == Ready::Input)
        }
    }
}
