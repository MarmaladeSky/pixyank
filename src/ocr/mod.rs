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

#[derive(Clone, Copy, PartialEq)]
enum Engine {
    Tesseract,
    Ncnn,
}

pub struct Job {
    engine: Engine,
    child: Child,
    worker: Option<JoinHandle<io::Result<Vec<Block>>>>,
    pub ready: UnixStream,
}

pub fn helper() -> Option<std::ffi::OsString> {
    std::env::var_os("PIXYANK_NCNN")
        .or_else(|| option_env!("PIXYANK_NCNN").map(Into::into))
        .filter(|path| !path.is_empty())
}

impl Job {
    pub fn ncnn(
        executable: &std::ffi::OsStr,
        diagnostics: bool,
        image: Arc<RgbaImage>,
        windows: Windows,
    ) -> io::Result<Self> {
        let mut command = Command::new(executable);
        command
            .arg(image.width().to_string())
            .arg(image.height().to_string());
        #[cfg(test)]
        command.env("PIXYANK_NCNN_CPU", "1");
        if !diagnostics {
            command.stderr(Stdio::null());
        }
        Self::spawn(command, image, windows, Engine::Ncnn)
    }

    pub fn tesseract(image: Arc<RgbaImage>, windows: Windows) -> io::Result<Self> {
        let executable = std::env::var_os("PIXYANK_TESSERACT").unwrap_or_else(|| {
            option_env!("PIXYANK_TESSERACT")
                .unwrap_or("tesseract")
                .into()
        });
        let mut command = Command::new(executable);
        // Sparse text mode handles isolated controls and mixed desktop layouts.
        // OpenMP overhead is particularly high on many short lines.
        let dpi = if scale(&image) == 2 { "192" } else { "96" };
        command
            .stderr(Stdio::null())
            .env("OMP_THREAD_LIMIT", "1")
            .args([
                "stdin", "stdout", "-l", "eng", "--dpi", dpi, "--psm", "11", "tsv",
            ]);
        Self::spawn(command, image, windows, Engine::Tesseract)
    }

    fn spawn(
        mut command: Command,
        image: Arc<RgbaImage>,
        windows: Windows,
        engine: Engine,
    ) -> io::Result<Self> {
        let (ready, signal) = UnixStream::pair()?;
        let executable = command.get_program().to_string_lossy().into_owned();
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound if engine == Engine::Tesseract => io::Error::new(error.kind(), format!(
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
            let scale = match engine {
                Engine::Tesseract => {
                    let scale = scale(&image);
                    write_image(&image, scale, &mut input)?;
                    scale
                }
                Engine::Ncnn => {
                    input.write_all(image.as_raw())?;
                    1
                }
            };
            drop(input);
            let mut tsv = String::new();
            output.read_to_string(&mut tsv)?;
            document::parse(&tsv, (w, h), &windows, scale)
        });
        Ok(Self {
            engine,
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
            return Err(io::Error::other(match self.engine {
                Engine::Tesseract => "Tesseract failed. Check the English language data.",
                Engine::Ncnn => "PP-OCRv5 failed",
            }));
        }
        result
    }
}

// Time each cold job against the same pixels. Never count fallback as a GPU run.
pub fn benchmark(path: &std::ffi::OsStr) -> io::Result<()> {
    let image = Arc::new(image::open(path).map_err(io::Error::other)?.into_rgba8());
    let size = image.dimensions();
    let frame = (0, 0, size.0 as i32, size.1 as i32);
    let windows = Windows::project(frame, [frame], size)
        .ok_or_else(|| io::Error::other("Invalid benchmark dimensions"))?;
    let run = |name: &str, launch: &dyn Fn() -> io::Result<Job>| -> io::Result<()> {
        let start = std::time::Instant::now();
        let mut job = launch()?;
        let blocks = job.finish()?;
        println!(
            "{name}  {} ms  {} blocks",
            start.elapsed().as_millis(),
            blocks.len()
        );
        for block in blocks {
            println!("{}", block.text);
        }
        Ok(())
    };
    run("Tesseract", &|| {
        Job::tesseract(image.clone(), windows.clone())
    })?;
    if let Some(path) = helper() {
        run("PP-OCRv5", &|| {
            Job::ncnn(&path, true, image.clone(), windows.clone())
        })?;
    }
    Ok(())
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

    fn hacker_news(engine: Engine) -> io::Result<()> {
        let image = Arc::new(
            image::open("tests/fixtures/hacker_news_in_browser.png")
                .map_err(io::Error::other)?
                .into_rgba8(),
        );
        let frame = (0, 0, 3840, 2160);
        let windows = Windows::project(frame, [frame], image.dimensions()).unwrap();
        let mut job = match engine {
            Engine::Tesseract => Job::tesseract(image, windows)?,
            Engine::Ncnn => Job::ncnn(
                &helper().expect("Set PIXYANK_NCNN or run inside nix develop"),
                true,
                image,
                windows,
            )?,
        };

        // Ignore browser controls and the site navigation above the stories.
        let mut stories = job.finish()?;
        stories.retain(|block| block.bounds.y >= 250);
        assert_eq!(stories.len(), 21, "{stories:#?}");
        for (i, story) in stories.iter().enumerate() {
            let y = 285. + 91. * i as f64;
            let [title, metadata] = story.text.lines().collect::<Vec<_>>()[..] else {
                panic!("Expected a title and metadata in {story:?}");
            };
            assert!(
                !title.is_empty() && metadata.contains("points"),
                "{story:?}"
            );
            assert!(story.bounds.contains((420., y)), "{story:?}");
            assert!(story.bounds.contains((420., y + 38.)), "{story:?}");
        }
        for pair in stories.windows(2) {
            assert!(!pair[0].bounds.intersects(pair[1].bounds), "{pair:?}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the PP-OCRv5 helper and models"]
    fn hacker_news_ppocr() -> io::Result<()> {
        hacker_news(Engine::Ncnn)
    }

    #[test]
    #[ignore = "requires tesseract and English language data"]
    fn hacker_news_tesseract() -> io::Result<()> {
        hacker_news(Engine::Tesseract)
    }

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
    fn ncnn_uses_native_pixels_and_respects_window_boundaries() {
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            r#"
            test "$(wc -c)" -eq 8000 || exit 1
            printf 'level\tpage_num\tblock_num\n'
            printf '5\t1\t1\t1\t1\t1\t10\t2\t10\t8\t-1\tLeft line\n'
            printf '5\t1\t2\t1\t1\t1\t45\t2\t10\t8\t-1\tAcross\n'
        "#,
        ]);
        let windows = Windows::project(
            (0, 0, 100, 20),
            [(0, 0, 50, 20), (50, 0, 50, 20)],
            (100, 20),
        )
        .unwrap();
        let mut job = Job::spawn(
            cmd,
            Arc::new(RgbaImage::new(100, 20)),
            windows,
            Engine::Ncnn,
        )
        .unwrap();
        let blocks = job.finish().unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text, "Left line");
        assert_eq!(blocks[0].bounds.x, 5);
    }

    #[test]
    fn dropping_a_job_reaps_the_child() {
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        let job = Job::spawn(
            cmd,
            Arc::new(RgbaImage::new(100, 100)),
            Windows::default(),
            Engine::Tesseract,
        )
        .unwrap();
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
            Engine::Tesseract,
        );
        let error = result.err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(error.to_string().contains("PIXYANK_TESSERACT"));
    }
}
