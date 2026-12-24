use std::{env, process::ExitCode};

const HELP: &str = "pixyank — Capture text from anywhere at your screen

Usage: pixyank [OPTIONS]

Options:
  -h, --help  Print help";

fn main() -> ExitCode {
    for arg in env::args_os().skip(1) {
        if arg != "-h" && arg != "--help" {
            eprintln!("Unexpected argument: {arg:?}\nTry 'pixyank --help' for usage.");
            return ExitCode::from(2);
        }
    }

    println!("{HELP}");
    ExitCode::SUCCESS
}
