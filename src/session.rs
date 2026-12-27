use std::{
    env,
    error::Error,
    fs::{File, TryLockError},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

// Keep the file in place. Removing it could let two launches lock different
// inodes. Closing the descriptor releases the lock, even after a crash.
fn lock_in(dir: &Path) -> io::Result<Option<File>> {
    let uid = rustix::process::getuid().as_raw();
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(dir.join(format!("pixyank-{uid}.lock")))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

fn acquire() -> io::Result<Option<File>> {
    if let Some(dir) = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
        && dir.is_absolute()
        && let Ok(lock) = lock_in(&dir)
    {
        return Ok(lock);
    }
    lock_in(&env::temp_dir())
}

pub fn freeze() -> Result<(), Box<dyn Error>> {
    let session = env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let present = |name| env::var_os(name).is_some_and(|value| !value.is_empty());

    let capture = match session.as_str() {
        "wayland" => crate::wayland::freeze,
        "x11" => crate::x11::freeze,
        _ if present("WAYLAND_DISPLAY") => crate::wayland::freeze,
        _ if present("DISPLAY") => crate::x11::freeze,
        _ => return Err("No Wayland or X11 display found.".into()),
    };
    let Some(_lock) = acquire()? else {
        return Ok(());
    };
    capture()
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
