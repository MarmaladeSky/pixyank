// SPDX-License-Identifier: GPL-3.0-or-later

use std::process::Command;

#[test]
fn help_works_without_a_display() {
    let short = pixyank().arg("-h").output().unwrap();
    let long = pixyank().arg("--help").output().unwrap();
    assert!(short.status.success() && long.status.success());
    assert_eq!(short.stdout, long.stdout);
    assert!(short.stdout.starts_with(b"pixyank"));
}

#[test]
fn invalid_arguments_take_precedence_over_help() {
    let result = pixyank().args(["-h", "--unknown"]).output().unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
}

#[test]
fn missing_display_is_a_runtime_error() {
    let result = pixyank().output().unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("X11"));
}

#[test]
fn wayland_connection_error_takes_precedence_over_xwayland() {
    for variable in ["XDG_SESSION_TYPE", "WAYLAND_DISPLAY"] {
        let result = pixyank()
            .env(variable, "wayland")
            .env("DISPLAY", "invalid")
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&result.stderr).contains("Wayland"));
    }
}

#[test]
fn repeated_launch_skips_capture_until_the_session_ends() {
    let dir = std::env::temp_dir().join(format!("pixyank-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let uid = rustix::process::getuid().as_raw();
    let path = dir.join(format!("pixyank-{uid}.lock"));
    let session = std::fs::File::create(&path).unwrap();
    session.try_lock().unwrap();
    let mut cmd = pixyank();
    cmd.env("XDG_RUNTIME_DIR", &dir)
        .env("WAYLAND_DISPLAY", "missing");
    let duplicate = cmd.output().unwrap();
    drop(session);
    let next = cmd.output().unwrap();
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
    assert!(duplicate.status.success());
    assert!(duplicate.stderr.is_empty());
    assert!(!next.status.success());
    assert!(String::from_utf8_lossy(&next.stderr).contains("Wayland"));
}

fn pixyank() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pixyank"));
    cmd.env_clear();
    cmd
}
