mod inspect;
mod ocr;
mod render;
mod session;
mod wayland;
mod windows;
mod x11;

use std::{env, process::ExitCode};

const HELP: &str = "pixyank — Capture text from anywhere at your screen

Usage: pixyank [OPTIONS]

Hover over an outline to preview text. Click its copy icon to copy the whole block.
Tab and Shift+Tab cycle through blocks. Enter or Ctrl+C copies the focused block.
Click the background or press Esc to dismiss without copying.
Uses PP-OCRv5 with Vulkan detection and CPU recognition. Falls back to Tesseract.

Options:
  -h, --help          Print help
  --benchmark IMAGE   Print cold OCR times and text for a PNG or JPEG";

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let result = match args.as_slice() {
        [] => session::freeze(),
        [flag, path] if flag == "--benchmark" => ocr::benchmark(path).map_err(Into::into),
        _ => {
            if let Some(arg) = args.iter().find(|a| *a != "-h" && *a != "--help") {
                eprintln!("Unexpected argument: {arg:?}\nTry 'pixyank --help' for usage.");
                return ExitCode::from(2);
            }
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pixyank: {error}");
            ExitCode::FAILURE
        }
    }
}
