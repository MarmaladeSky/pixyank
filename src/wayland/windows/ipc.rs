// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Frame, Size, Windows};
use serde_json::Value;
use std::{
    env,
    io::{BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::Duration,
};

const LIMIT: usize = 16 * 1024 * 1024;

pub(super) fn sway(size: Size) -> Option<Windows> {
    let mut socket = connect(Path::new(&env::var_os("SWAYSOCK")?))?;
    // i3 IPC: magic, empty payload and GET_TREE, in native byte order.
    let mut header = *b"i3-ipc\0\0\0\0\0\0\0\0";
    header[10..].copy_from_slice(&4u32.to_ne_bytes());
    socket.write_all(&header).ok()?;
    socket.read_exact(&mut header).ok()?;
    if &header[..6] != b"i3-ipc" || header[10..] != 4u32.to_ne_bytes() {
        return None;
    }
    let len = u32::from_ne_bytes(header[6..10].try_into().ok()?) as usize;
    if len > LIMIT {
        return None;
    }
    let tree: Value = serde_json::from_reader(BufReader::new(socket.take(len as u64))).ok()?;
    sway_layout(&tree, size)
}

pub(super) fn hyprland(size: Size) -> Option<Windows> {
    let path = PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?)
        .join("hypr")
        .join(env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?)
        .join(".socket.sock");
    let query = |command: &[u8]| -> Option<Value> {
        let mut socket = connect(&path)?;
        socket.write_all(command).ok()?;
        serde_json::from_reader(BufReader::new(socket.take(LIMIT as u64))).ok()
    };
    hypr_layout(&query(b"j/monitors")?, &query(b"j/clients")?, size)
}

fn sway_layout(tree: &Value, size: Size) -> Option<Windows> {
    let mut pending = vec![tree];
    let mut frames = Vec::new();
    while let Some(node) = pending.pop() {
        if node["visible"] == true && matches!(node["type"].as_str(), Some("con" | "floating_con"))
        {
            frames.push(rect(node)?);
        }
        for key in ["nodes", "floating_nodes"] {
            if let Some(children) = node[key].as_array() {
                pending.extend(children);
            }
        }
    }
    Windows::project(rect(tree)?, frames, size)
}

fn hypr_layout(monitors: &Value, clients: &Value, size: Size) -> Option<Windows> {
    let monitors = monitors.as_array()?;
    let frames = monitors
        .iter()
        .map(monitor_frame)
        .collect::<Option<Vec<_>>>()?;
    let desktop = crate::windows::desktop(&frames)?;
    let visible = monitors
        .iter()
        .flat_map(|m| [&m["activeWorkspace"]["id"], &m["specialWorkspace"]["id"]])
        .filter_map(number)
        .collect::<Vec<_>>();
    let mut frames = Vec::new();
    for client in clients.as_array()? {
        if client["mapped"] != true || client["hidden"] == true {
            continue;
        }
        let id = number(&client["workspace"]["id"])?;
        if !visible.contains(&id) && client["pinned"] != true {
            continue;
        }
        frames.push((
            number(&client["at"][0])?,
            number(&client["at"][1])?,
            number(&client["size"][0])?,
            number(&client["size"][1])?,
        ));
    }
    Windows::project(desktop, frames, size)
}

fn rect(node: &Value) -> Option<Frame> {
    let r = &node["rect"];
    Some((
        number(&r["x"])?,
        number(&r["y"])?,
        number(&r["width"])?,
        number(&r["height"])?,
    ))
}

fn monitor_frame(monitor: &Value) -> Option<Frame> {
    let scale = monitor["scale"].as_f64()?;
    if !scale.is_finite() || scale <= 0. {
        return None;
    }
    let mut w = number(&monitor["width"])?;
    let mut h = number(&monitor["height"])?;
    if number(&monitor["transform"])? % 2 != 0 {
        std::mem::swap(&mut w, &mut h);
    }
    Some((
        number(&monitor["x"])?,
        number(&monitor["y"])?,
        (w as f64 / scale).round() as i32,
        (h as f64 / scale).round() as i32,
    ))
}

fn number(value: &Value) -> Option<i32> {
    value.as_i64()?.try_into().ok()
}

fn connect(path: &Path) -> Option<UnixStream> {
    let socket = UnixStream::connect(path).ok()?;
    let timeout = Some(Duration::from_millis(200));
    socket.set_read_timeout(timeout).ok()?;
    socket.set_write_timeout(timeout).ok()?;
    Some(socket)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::{Coverage, Rect};
    use serde_json::json;

    #[test]
    fn sway_uses_visible_floating_and_tiled_windows() {
        let tree = json!({"rect":{"x":0,"y":0,"width":100,"height":100},"nodes":[
            {"type":"con","visible":true,"rect":{"x":0,"y":0,"width":50,"height":100}},
            {"type":"con","visible":false,"rect":{"x":0,"y":0,"width":10,"height":100}}],
            "floating_nodes":[{"type":"floating_con","visible":true,"rect":{"x":50,"y":0,"width":50,"height":100}}]});
        let layout = sway_layout(&tree, (100, 100)).unwrap();
        let word = Rect {
            x: 5,
            y: 5,
            width: 10,
            height: 5,
        };
        assert_eq!(layout.coverage(word), Coverage::Inside);
        assert_eq!(
            layout.coverage(Rect { x: 45, ..word }),
            Coverage::CrossesEdge
        );
        assert_eq!(layout.coverage(Rect { x: 60, ..word }), Coverage::Inside);
    }

    #[test]
    fn hyprland_projects_visible_workspaces_on_rotated_and_fractional_outputs() {
        let monitors = json!([
            {"width":100,"height":200,"scale":1,"transform":1,"x":-200,"y":0,"activeWorkspace":{"id":1}},
            {"width":300,"height":150,"scale":1.5,"transform":0,"x":0,"y":0,"activeWorkspace":{"id":2}}
        ]);
        let clients = json!([
            {"mapped":true,"workspace":{"id":1},"at":[-200,0],"size":[100,100]},
            {"mapped":true,"workspace":{"id":2},"at":[100,0],"size":[100,100]}
        ]);
        let layout = hypr_layout(&monitors, &clients, (600, 150)).unwrap();
        let at = |x| {
            layout.coverage(Rect {
                x,
                y: 10,
                width: 10,
                height: 10,
            })
        };
        assert_eq!(at(5), Coverage::Inside);
        assert_eq!(at(300), Coverage::Unknown);
        assert_eq!(at(580), Coverage::Inside);
    }

    #[test]
    fn hyprland_excludes_other_workspaces_and_projects_logical_pixels() {
        let monitors = json!([{"width":200,"height":100,"scale":2,"transform":0,"x":0,"y":0,"activeWorkspace":{"id":2}}]);
        let clients = json!([
            {"mapped":true,"workspace":{"id":2},"at":[0,0],"size":[50,50]},
            {"mapped":true,"workspace":{"id":3},"at":[50,0],"size":[50,50]}]);
        let layout = hypr_layout(&monitors, &clients, (200, 100)).unwrap();
        let word = Rect {
            x: 80,
            y: 20,
            width: 10,
            height: 5,
        };
        assert_eq!(layout.coverage(word), Coverage::Inside);
        assert_eq!(layout.coverage(Rect { x: 120, ..word }), Coverage::Unknown);
    }
}
