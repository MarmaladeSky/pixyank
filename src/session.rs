// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    display::{Capture, Input, Overlay, Result},
    inspect::{Action, Inspector, Shortcut},
    wait::{Ready, Wait},
};
use std::{
    env,
    fs::{File, TryLockError},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub(super) fn freeze() -> Result<()> {
    let session = env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let present = |name| env::var_os(name).is_some_and(|value| !value.is_empty());

    let wayland = match session.as_str() {
        "wayland" => true,
        "x11" => false,
        _ if present("WAYLAND_DISPLAY") => true,
        _ if present("DISPLAY") => false,
        _ => return Err("No Wayland or X11 display found.".into()),
    };
    let Some(_lock) = acquire()? else {
        return Ok(());
    };
    if wayland {
        let Some(capture) = crate::wayland::capture()? else {
            return Ok(()); // Portal cancelled.
        };
        run(capture, copy_wayland)
    } else {
        run(crate::x11::capture()?, copy_x11)
    }
}

fn run(capture: Capture<impl Overlay>, copy: fn(&str) -> io::Result<()>) -> Result<()> {
    let inspector = Inspector::new(capture.image, capture.windows);
    interact(inspector, capture.overlay, copy)
}

fn interact(
    mut inspector: Inspector,
    mut overlay: impl Overlay,
    mut copy: impl FnMut(&str) -> io::Result<()>,
) -> Result<()> {
    'active: while !inspector.expired() {
        let update = overlay.events()?;
        for event in update.input {
            let action = match event {
                Input::Motion => {
                    inspector.pointer_moved();
                    continue;
                }
                Input::Primary { down, point } => inspector.primary(down, point),
                Input::Tab { shift: true } => inspector.shortcut(Shortcut::Previous),
                Input::Tab { shift: false } => inspector.shortcut(Shortcut::Next),
                Input::Enter | Input::CtrlC => inspector.shortcut(Shortcut::Copy),
                Input::Escape | Input::OtherButtonReleased | Input::Close => Action::Dismiss,
            };
            match action {
                Action::None => {}
                Action::Dismiss => break 'active,
                Action::Copy(text) => {
                    let result = copy(text);
                    inspector.copy_finished(result);
                }
            }
        }
        if !update.configured {
            overlay.wait(Wait::Input)?;
            continue;
        }
        if let Some(frame) = inspector.redraw(update.pointer, update.scale, update.resized) {
            overlay.present(frame)?;
            // Sending a frame can buffer more input before the socket is polled.
            continue;
        }
        if overlay.wait(inspector.wait_for())? == Ready::Signal {
            inspector.recognition_ready();
        }
    }
    Ok(inspector.finish()?)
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

// Both tools take ownership in a background process until the next copy.
// Only the selected UTF-8 text crosses the pipe, never the screenshot.
fn copy_x11(text: &str) -> std::io::Result<()> {
    publish(
        option_env!("PIXYANK_XCLIP").unwrap_or("xclip"),
        &["-selection", "clipboard"],
        text,
    )
}

fn copy_wayland(text: &str) -> std::io::Result<()> {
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
    use crate::{display::Update, ocr, windows::Windows};
    use image::RgbaImage;

    #[test]
    fn session_routes_navigation_copy_and_dismissal() {
        use Input::*;
        assert_eq!(replay(vec![Tab { shift: false }, Enter]), ["Code 827491"]);
        assert_eq!(replay(vec![Tab { shift: true }, CtrlC]), ["Other"]);
        for exit in [Escape, OtherButtonReleased, Close] {
            assert!(replay(vec![Tab { shift: false }, exit, Enter]).is_empty());
        }
    }

    #[test]
    fn session_uses_each_button_events_own_coordinates() {
        let primary = |down, x| Input::Primary {
            down,
            point: Some((x, 50.)),
        };
        assert_eq!(
            replay(vec![
                primary(true, 80.),
                Input::Motion,
                primary(false, 140.)
            ]),
            ["827491"]
        );
        assert!(replay(vec![primary(true, 180.), primary(false, 180.)]).is_empty());
    }

    #[test]
    fn failed_drag_copy_retries_the_same_selection_on_ctrl_c() {
        let events = vec![
            Input::Primary {
                down: true,
                point: Some((90., 50.)),
            },
            Input::Primary {
                down: false,
                point: Some((120., 50.)),
            },
            Input::Motion,
        ];
        let mut attempts = Vec::new();
        let frames = replay_with_writer(events, |text| {
            attempts.push(text.to_owned());
            if attempts.len() == 1 {
                return Err(io::Error::other("offline"));
            }
            Ok(())
        });
        assert_eq!(attempts, ["274", "274"]);
        assert_eq!(frames, 3); // Initial outline, failure, confirmation.
    }

    #[test]
    fn helper_receives_exact_utf8_and_reports_failure() {
        let script = r#"test "$(cat; printf .)" = '  Prüfcode  123
第二行
.'"#;
        let args = ["-c", script];
        publish("sh", &args, "  Prüfcode  123\n第二行\n").unwrap();
        assert!(publish("sh", &args, "other").is_err());
    }

    fn replay(events: Vec<Input>) -> Vec<String> {
        let mut copies = Vec::new();
        let frames = replay_with_writer(events, |text| {
            copies.push(text.to_owned());
            Ok(())
        });
        assert_eq!(frames, if copies.is_empty() { 1 } else { 2 });
        copies
    }

    fn replay_with_writer(events: Vec<Input>, copy: impl FnMut(&str) -> io::Result<()>) -> usize {
        let rows = "level\tpage_num\tblock_num\n\
            5\t1\t1\t1\t1\t1\t30\t40\t110\t20\t95\tCode 827491\n\
            5\t1\t2\t1\t1\t1\t240\t40\t50\t20\t95\tOther";
        let size = (400, 180);
        let blocks = ocr::test_blocks(rows, size, &Windows::default());
        let mut frames = 0;
        let overlay = ScriptedOverlay {
            batches: vec![vec![], events, vec![Input::CtrlC], vec![Input::Close]].into_iter(),
            frames: &mut frames,
        };
        interact(Inspector::with_blocks(size, blocks), overlay, copy).unwrap();
        frames
    }

    struct ScriptedOverlay<'a> {
        batches: std::vec::IntoIter<Vec<Input>>,
        frames: &'a mut usize,
    }

    impl Overlay for ScriptedOverlay<'_> {
        fn events(&mut self) -> Result<Update> {
            Ok(Update {
                input: self.batches.next().expect("unexpected extra frame"),
                pointer: None,
                scale: 1.,
                resized: false,
                configured: true,
            })
        }

        fn present(&mut self, frame: RgbaImage) -> Result<()> {
            assert_eq!(frame.dimensions(), (400, 180));
            *self.frames += 1;
            Ok(())
        }

        fn wait(&mut self, wait: Wait<'_>) -> Result<Ready> {
            assert!(matches!(wait, Wait::Until(_)), "expected copy confirmation");
            Ok(Ready::Input)
        }
    }
}
