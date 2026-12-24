mod document;
pub use document::Block;

use crate::windows::Windows;
use image::RgbaImage;
use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    process::{Child, Command, Stdio},
    sync::Arc,
    thread::{self, JoinHandle},
};

pub struct Job {
    child: Child,
    worker: Option<JoinHandle<io::Result<Vec<Block>>>>,
    pub ready: UnixStream,
}

impl Job {
    pub fn start(image: Arc<RgbaImage>, windows: Windows) -> io::Result<Self> {
        let executable = std::env::var_os("PIXYANK_TESSERACT").unwrap_or_else(|| {
            option_env!("PIXYANK_TESSERACT")
                .unwrap_or("tesseract")
                .into()
        });
        let mut command = Command::new(executable);
        // Sparse text mode handles isolated controls and mixed desktop layouts.
        // OpenMP overhead is particularly high on many short lines.
        let dpi = if scale(&image) == 2 { "192" } else { "96" };
        command.env("OMP_THREAD_LIMIT", "1").args([
            "stdin", "stdout", "-l", "eng", "--dpi", dpi, "--psm", "11", "tsv",
        ]);
        Self::spawn(command, image, windows)
    }

    fn spawn(mut command: Command, image: Arc<RgbaImage>, windows: Windows) -> io::Result<Self> {
        let (ready, signal) = UnixStream::pair()?;
        let executable = command.get_program().to_string_lossy().into_owned();
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => io::Error::new(error.kind(), format!(
                    "Cannot find {executable}. Install Tesseract with English data or set PIXYANK_TESSERACT to its executable."
                )),
                _ => error,
            })?;
        let mut input = child.stdin.take().unwrap();
        let mut output = child.stdout.take().unwrap();
        // Closing the signal socket wakes the display loop even on worker failure.
        let worker = thread::spawn(move || {
            let _signal = signal;
            let (w, h) = image.dimensions();
            let scale = scale(&image);
            write_image(&image, scale, &mut input)?;
            drop(input);
            let mut tsv = String::new();
            output.read_to_string(&mut tsv)?;
            document::parse(&tsv, (w, h), &windows, scale)
        });
        Ok(Self {
            child,
            worker: Some(worker),
            ready,
        })
    }

    pub fn finish(&mut self) -> io::Result<Vec<Block>> {
        let result = self
            .worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| io::Error::other("OCR worker failed"))?;
        if !self.child.wait()?.success() {
            return Err(io::Error::other(
                "Tesseract failed. Check the English language data.",
            ));
        }
        result
    }
}

// Double the input for small desktop fonts. Cap the extra work on large displays.
fn scale(image: &RgbaImage) -> u32 {
    if image.width() as u64 * image.height() as u64 <= 3_700_000 {
        2
    } else {
        1
    }
}

// Stream grayscale rows to Tesseract. Only the OCR copy changes polarity or size.
fn write_image(image: &RgbaImage, scale: u32, mut out: impl Write) -> io::Result<()> {
    let (width, height) = image.dimensions();
    writeln!(out, "P5\n{} {}\n255", width * scale, height * scale)?;
    let luma = |&[r, g, b, _]: &[u8; 4]| {
        ((77 * u32::from(r) + 150 * u32::from(g) + 29 * u32::from(b)) >> 8) as u8
    };
    let pixels = image.as_raw().as_chunks::<4>().0;
    let sample = pixels.iter().step_by(257);
    let invert = sample.clone().filter(|p| luma(p) < 128).count() > sample.len() / 2;
    let mut prev = Vec::new();
    let mut row = Vec::with_capacity((width * scale) as usize);
    let mut blend = vec![0; (width * scale) as usize];
    for source in pixels.chunks_exact(width as usize) {
        row.clear();
        let mut gray = source.iter().map(|pixel| {
            let value = luma(pixel);
            if invert { 255 - value } else { value }
        });
        if scale == 1 {
            row.extend(gray);
            out.write_all(&row)?;
            continue;
        }
        // At 2x each new pixel lies a quarter of the way between source pixels.
        let mut left = gray.next().unwrap();
        row.push(left);
        for right in gray {
            row.extend([quarter(left, right), quarter(right, left)]);
            left = right;
        }
        row.push(left);
        if prev.is_empty() {
            out.write_all(&row)?;
        } else {
            for (a, b) in [(&prev, &row), (&row, &prev)] {
                for ((v, &x), &y) in blend.iter_mut().zip(a).zip(b) {
                    *v = quarter(x, y);
                }
                out.write_all(&blend)?;
            }
        }
        std::mem::swap(&mut prev, &mut row);
    }
    out.write_all(&prev)
}

fn quarter(a: u8, b: u8) -> u8 {
    ((3 * u16::from(a) + u16::from(b) + 2) / 4) as u8
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grayscale_stream_preserves_edges_and_inverts_dark_frames() {
        let image = RgbaImage::from_fn(2, 2, |x, y| {
            let v = (x * 80 + y * 40) as u8;
            image::Rgba([v, v, v, 255])
        });
        let mut bytes = Vec::new();
        write_image(&image, 1, &mut bytes).unwrap();
        assert_eq!(
            bytes.strip_prefix(b"P5\n2 2\n255\n").unwrap(),
            [255, 175, 215, 135]
        );
        bytes.clear();
        write_image(&image, 2, &mut bytes).unwrap();
        assert_eq!(
            bytes.strip_prefix(b"P5\n4 4\n255\n").unwrap(),
            [
                255, 235, 195, 175, 245, 225, 185, 165, 225, 205, 165, 145, 215, 195, 155, 135
            ]
        );
    }

    #[test]
    fn dropping_a_job_reaps_the_child() {
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        let job = Job::spawn(cmd, Arc::new(RgbaImage::new(100, 100)), Windows::default()).unwrap();
        let pid = job.child.id();
        drop(job);
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    }

    #[test]
    fn missing_executable_is_reported() {
        let result = Job::spawn(
            Command::new("/no/such/tesseract"),
            Arc::new(RgbaImage::new(1, 1)),
            Windows::default(),
        );
        let error = result.err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(error.to_string().contains("PIXYANK_TESSERACT"));
    }
}
