mod x11;

use std::{env, process::ExitCode};

const HELP: &str = "pixyank — Capture text from anywhere at your screen

Usage: pixyank [OPTIONS]

Run without options to freeze the X11 desktop. Click or press Esc to dismiss.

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

    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pixyank: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let session = env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let has_display = |name| env::var_os(name).is_some_and(|value| !value.is_empty());

    if session == "wayland" || (session != "x11" && has_display("WAYLAND_DISPLAY")) {
        return Err("Wayland capture is not supported yet. Use an X11 session.".into());
    }
    if !has_display("DISPLAY") {
        return Err("No X11 display found. Launch pixyank from an X11 session.".into());
    }

    x11::freeze()
}
