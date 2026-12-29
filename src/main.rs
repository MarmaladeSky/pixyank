// SPDX-License-Identifier: GPL-3.0-or-later

#![deny(unreachable_pub)]

mod display;
mod inspect;
mod ocr;
mod render;
mod session;
mod wait;
mod wayland;
mod windows;
mod x11;

use std::{env, process::ExitCode};

const HELP: &str = "pixyank — Capture text from anywhere at your screen

Usage: pixyank [OPTIONS]

Hover over an outline to preview text. Click its copy icon to copy the whole block.
Drag across text within a block to copy it on release.
Tab and Shift+Tab cycle through blocks. Enter or Ctrl+C copies the focused block.
Click the background or press Esc to dismiss without copying.
Uses PP-OCRv5 with Vulkan detection and CPU recognition. Falls back to Tesseract.

Options:
  -h, --help    Print help";

fn main() -> ExitCode {
    let mut help = false;
    for arg in env::args_os().skip(1) {
        if arg != "-h" && arg != "--help" {
            eprintln!("Unexpected argument: {arg:?}\nTry 'pixyank --help' for usage.");
            return ExitCode::from(2);
        }
        help = true;
    }
    if help {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match session::freeze() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pixyank: {error}");
            ExitCode::FAILURE
        }
    }
}
