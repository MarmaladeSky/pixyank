use std::process::Command;

fn pixyank() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pixyank"));
    cmd.env_clear();
    cmd
}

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
