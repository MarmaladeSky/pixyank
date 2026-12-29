// SPDX-License-Identifier: GPL-3.0-or-later

mod ipc;
mod plasma;

use crate::windows::{Frame, Windows};
use std::time::Duration;
use zbus::blocking::connection::Builder;

type Size = (u32, u32);
type Provider<'a> = &'a dyn Fn(Size) -> Option<Windows>;

pub(super) fn detect(size: Size, desktop: Option<Frame>) -> Windows {
    first_match(
        size,
        &[
            &ipc::sway,
            &ipc::hyprland,
            &|size| plasma::query(size, desktop?),
            &gnome,
        ],
    )
}

fn first_match(size: Size, providers: &[Provider]) -> Windows {
    providers
        .iter()
        .find_map(|probe| probe(size))
        .unwrap_or_default()
}

fn gnome(size: Size) -> Option<Windows> {
    let bus = Builder::session()
        .ok()?
        .method_timeout(Duration::from_millis(250))
        .build()
        .ok()?;
    let reply = bus
        .call_method(
            Some("org.gnome.Shell"),
            "/org/gnome/Shell/Extensions/Pixyank",
            Some("org.gnome.Shell.Extensions.Pixyank"),
            "Layout",
            &(),
        )
        .ok()?;
    let (desktop, frames): (Frame, Vec<Frame>) = reply.body().deserialize().ok()?;
    Windows::project(desktop, frames, size).map(Windows::stacked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::{Coverage, Rect};

    #[test]
    fn skips_absent_or_incompatible_providers_and_stops_on_first_match() {
        let providers: &[Provider] = &[
            &|_| None,
            &|size| Windows::project((0, 0, 100, 50), [(0, 0, 10, 10)], size),
            &|size| Windows::project((0, 0, 100, 100), [(500, 500, 10, 10)], size),
            &|size| Windows::project((0, 0, 100, 100), [(0, 0, 50, 50)], size),
            &|_| panic!("must not query the next provider"),
        ];
        let word = Rect {
            x: 10,
            y: 10,
            width: 5,
            height: 5,
        };
        assert_eq!(
            first_match((100, 100), providers).coverage(word),
            Coverage::Inside
        );
        assert_eq!(
            first_match((100, 100), &providers[..3]).coverage(word),
            Coverage::Unknown
        );
    }
}
