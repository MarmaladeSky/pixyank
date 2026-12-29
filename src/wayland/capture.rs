// SPDX-License-Identifier: GPL-3.0-or-later

use super::Result;
use image::DynamicImage;
use rustix::fs::{MemfdFlags, memfd_create};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufReader, Seek},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use url::Url;
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const DESKTOP: &str = "org.freedesktop.portal.Desktop";
const ROOT: &str = "/org/freedesktop/portal/desktop";

pub(super) fn screenshot(screencopy: bool) -> Result<Option<DynamicImage>> {
    let direct = screencopy.then(|| {
        let grim = option_env!("PIXYANK_GRIM").unwrap_or("grim");
        capture_png(
            Command::new(grim)
                .stdin(Stdio::null())
                .args(["-t", "png", "-l", "0", "-"]),
            Duration::from_secs(5),
        )
    });
    // The portal is always the last attempt. Never retry a cancelled prompt.
    choose(direct, portal)
}

fn choose(
    direct: Option<Result<DynamicImage>>,
    portal: impl FnOnce() -> Result<Option<DynamicImage>>,
) -> Result<Option<DynamicImage>> {
    match direct {
        Some(Ok(image)) => Ok(Some(image)),
        Some(Err(error)) => portal()
            .map_err(|e| format!("Wayland capture failed. grim: {error}. Portal: {e}").into()),
        None => portal().map_err(|e| format!("Wayland screencopy unavailable. Portal: {e}").into()),
    }
}

// Keep the PNG in memory. A stalled compositor must not block portal fallback.
fn capture_png(command: &mut Command, timeout: Duration) -> Result<DynamicImage> {
    let mut file = File::from(memfd_create("pixyank-capture", MemfdFlags::CLOEXEC)?);
    let mut child = command
        .stdout(file.try_clone()?)
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            child.wait()?;
            return Err("capture timed out".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    if !status.success() {
        return Err(status.to_string().into());
    }
    file.rewind()?;
    Ok(image::ImageReader::with_format(BufReader::new(file), image::ImageFormat::Png).decode()?)
}

fn portal() -> Result<Option<DynamicImage>> {
    let bus = Connection::session().map_err(|e| format!("Cannot open session bus: {e}"))?;
    let portal = Proxy::new(&bus, DESKTOP, ROOT, "org.freedesktop.portal.Screenshot")?;

    // Subscribe before calling Screenshot so even an immediate response is queued.
    let sender = bus
        .unique_name()
        .ok_or("Missing D-Bus name")?
        .as_str()
        .trim_start_matches(':')
        .replace('.', "_");
    let token = format!("pixyank_{}", std::process::id());
    let path = format!("{ROOT}/request/{sender}/{token}");
    let request = Proxy::new(
        &bus,
        DESKTOP,
        path.as_str(),
        "org.freedesktop.portal.Request",
    )?;
    let mut responses = request.receive_signal("Response")?;
    let options = HashMap::from([
        ("handle_token", Value::from(token.as_str())),
        ("interactive", Value::from(false)),
    ]);
    let handle: OwnedObjectPath = portal
        .call("Screenshot", &("", options))
        .map_err(|e| format!("Cannot request screenshot from xdg-desktop-portal: {e}"))?;
    if handle.as_str() != path {
        return Err("Unexpected screenshot portal request path".into());
    }

    let response = responses.next().ok_or("Screenshot portal disconnected")?;
    let (status, results) = response.body().deserialize()?;
    decode(status, results)
}

fn decode(status: u32, results: HashMap<String, OwnedValue>) -> Result<Option<DynamicImage>> {
    match status {
        0 => {
            let uri = <&str>::try_from(results.get("uri").ok_or("Missing screenshot URI")?)?;
            let path = Url::parse(uri)?
                .to_file_path()
                .map_err(|_| "Expected a local screenshot URI")?;
            let image = image::ImageReader::open(path)?
                .with_guessed_format()?
                .decode()?;
            Ok(Some(image))
        }
        1 => Ok(None),
        _ => Err(format!("Screenshot request failed (response {status}). Check the active desktop portal's Screenshot backend.").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use zbus::zvariant::Str;

    #[test]
    fn direct_capture_does_not_contact_the_portal() -> Result<()> {
        let mut file = File::from(memfd_create("test", MemfdFlags::CLOEXEC)?);
        let image = DynamicImage::new_rgba8(3, 2);
        image.write_to(&mut file, image::ImageFormat::Png)?;
        file.rewind()?;
        let direct = capture_png(Command::new("cat").stdin(file), Duration::from_secs(2));
        let result = choose(Some(direct), || panic!("unexpected portal request"))?;
        assert_eq!(result, Some(image));
        Ok(())
    }

    #[test]
    fn unavailable_or_broken_screencopy_falls_back_once() -> Result<()> {
        let image = DynamicImage::new_rgba8(2, 2);
        for direct in [
            None,
            Some(capture_png(
                &mut Command::new("false"),
                Duration::from_secs(1),
            )),
            Some(capture_png(
                &mut Command::new("true"),
                Duration::from_secs(1),
            )),
            Some(capture_png(
                Command::new("sleep").arg("30"),
                Duration::from_millis(10),
            )),
        ] {
            let mut called = false;
            let result = choose(direct, || {
                called = true;
                Ok(Some(image.clone()))
            })?;
            assert!(called);
            assert_eq!(result.as_ref(), Some(&image));
        }
        Ok(())
    }

    #[test]
    fn portal_cancellation_stops_and_failure_explains_both_attempts() {
        let failed = || Some(Err("timeout".into()));
        assert!(
            choose(failed(), || decode(1, HashMap::new()))
                .unwrap()
                .is_none()
        );
        let error = choose(failed(), || decode(2, HashMap::new()))
            .unwrap_err()
            .to_string();
        assert!(error.contains("grim: timeout") && error.contains("response 2"));
    }

    #[test]
    fn cancellation_is_distinct_from_failure() {
        assert!(decode(1, HashMap::new()).unwrap().is_none());
        assert!(decode(2, HashMap::new()).is_err());
        assert!(decode(0, HashMap::new()).is_err());
        assert!(decode(0, with_uri("https://example.org/image.png")).is_err());
    }

    #[test]
    fn decodes_local_png_and_rejects_invalid_data() -> Result<()> {
        let mut file = File::from(memfd_create("test", MemfdFlags::CLOEXEC)?);
        let uri = format!("file:///proc/self/fd/{}", file.as_raw_fd());
        assert!(decode(0, with_uri(&uri)).is_err());
        let image = DynamicImage::new_rgba8(3, 2);
        image.write_to(&mut file, image::ImageFormat::Png)?;
        assert_eq!(decode(0, with_uri(&uri))?, Some(image));
        Ok(())
    }

    fn with_uri(uri: &str) -> HashMap<String, OwnedValue> {
        HashMap::from([("uri".into(), OwnedValue::from(Str::from(uri.to_owned())))])
    }
}
