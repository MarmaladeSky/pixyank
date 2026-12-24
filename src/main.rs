mod session;
mod wayland;
mod x11;

use std::{env, process::ExitCode};

const HELP: &str = "pixyank — Capture text from anywhere at your screen

Usage: pixyank [OPTIONS]

Run without options to freeze the X11 or Wayland desktop. Click or press Esc to dismiss.

Options:
  -h, --help  Print help";

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    if args.len() > 0 {
        if let Some(arg) = args.find(|arg| arg != "-h" && arg != "--help") {
            eprintln!("Unexpected argument: {arg:?}\nTry 'pixyank --help' for usage.");
            return ExitCode::from(2);
        }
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
