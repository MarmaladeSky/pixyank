use crate::{
    ocr::{Block, Job},
    render,
    windows::Windows,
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

pub struct Inspector {
    image: Arc<RgbaImage>,
    state: State,
    hover: Option<usize>,
    dirty: bool,
}

impl Inspector {
    pub fn new(image: RgbaImage, windows: Windows) -> Self {
        let image = Arc::new(image);
        let state = Self::recognize(&image, windows, crate::ocr::helper().as_deref());
        Self {
            image,
            state,
            hover: None,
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

    pub fn redraw(
        &mut self,
        pointer: Option<(f64, f64)>,
        scale: f32,
        resized: bool,
    ) -> Option<RgbaImage> {
        let (blocks, message): (&[Block], _) = match &self.state {
            State::Recognizing(..) => (&[], Some("Recognizing text…")),
            State::Ready(blocks) => (blocks, None),
            State::Notice(text, ..) => (&[], Some(*text)),
        };
        let hover = pointer.and_then(|point| blocks.iter().position(|b| b.bounds.contains(point)));
        if !self.dirty && !resized && self.hover == hover {
            return None;
        }
        self.hover = hover;
        self.dirty = false;
        Some(render::draw(&self.image, blocks, hover, message, scale))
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

    #[test]
    #[ignore = "requires tesseract and English language data"]
    fn failed_helper_retries_once_on_the_same_frame() {
        let (display, _peer) = UnixStream::pair().unwrap();
        let image = Arc::new(RgbaImage::from_pixel(320, 240, Rgba([255; 4])));
        let state = Inspector::recognize(&image, Windows::default(), Some("false".as_ref()));
        let mut inspector = Inspector {
            image,
            state,
            hover: None,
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
