use std::{env, error::Error};

pub fn freeze() -> Result<(), Box<dyn Error>> {
    let session = env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let present = |name| env::var_os(name).is_some_and(|value| !value.is_empty());

    match session.as_str() {
        "wayland" => crate::wayland::freeze(),
        "x11" => crate::x11::freeze(),
        _ if present("WAYLAND_DISPLAY") => crate::wayland::freeze(),
        _ if present("DISPLAY") => crate::x11::freeze(),
        _ => Err("No Wayland or X11 display found.".into()),
    }
}

// Both tools take ownership in a background process until the next copy.
// Only the selected UTF-8 text crosses the pipe, never the screenshot.
pub fn copy_x11(text: &str) -> std::io::Result<()> {
    publish(
        option_env!("PIXYANK_XCLIP").unwrap_or("xclip"),
        &["-selection", "clipboard"],
        text,
    )
}

pub fn copy_wayland(text: &str) -> std::io::Result<()> {
    publish(
        option_env!("PIXYANK_WL_COPY").unwrap_or("wl-copy"),
        &["--type", "text/plain;charset=utf-8"],
        text,
    )
}

fn publish(program: &str, args: &[&str], text: &str) -> std::io::Result<()> {
    use std::{
        io::{self, Write},
        process::{Command, Stdio},
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| io::Error::new(e.kind(), format!("Cannot start {program}: {e}")))?;
    let written = child.stdin.take().unwrap().write_all(text.as_bytes());
    let status = child.wait()?;
    if !status.success() {
        return Err(io::Error::other(format!("{program} failed ({status})")));
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_receives_exact_utf8_and_reports_failure() {
        let script = r#"test "$(cat; printf .)" = '  Prüfcode  123
第二行
.'"#;
        let args = ["-c", script];
        publish("sh", &args, "  Prüfcode  123\n第二行\n").unwrap();
        assert!(publish("sh", &args, "other").is_err());
    }
}
