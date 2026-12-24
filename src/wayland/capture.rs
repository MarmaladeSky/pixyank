use super::Result;
use image::DynamicImage;
use std::collections::HashMap;
use url::Url;
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const DESKTOP: &str = "org.freedesktop.portal.Desktop";
const ROOT: &str = "/org/freedesktop/portal/desktop";

pub fn screenshot() -> Result<Option<DynamicImage>> {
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
        _ => Err("The desktop portal could not capture the screen".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::fs::{MemfdFlags, memfd_create};
    use std::{fs::File, os::fd::AsRawFd};
    use zbus::zvariant::Str;

    fn with_uri(uri: &str) -> HashMap<String, OwnedValue> {
        HashMap::from([("uri".into(), OwnedValue::from(Str::from(uri.to_owned())))])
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
}
