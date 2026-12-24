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
        command.args(["stdin", "stdout", "-l", "eng", "--dpi", "96", "tsv"]);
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
            writeln!(input, "P6\n{w} {h}\n255")?;
            let mut line = Vec::with_capacity(w as usize * 3);
            for row in image.rows() {
                line.clear();
                for pixel in row {
                    line.extend_from_slice(&pixel.0[..3]);
                }
                input.write_all(&line)?;
            }
            drop(input);
            let mut tsv = String::new();
            output.read_to_string(&mut tsv)?;
            document::parse(&tsv, (w, h), &windows)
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
