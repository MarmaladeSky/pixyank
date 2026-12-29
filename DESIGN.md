# Pixyank design

## Session

[main](src/main.rs) handles arguments before opening a display.
[session](src/session.rs) holds a per-user lock for the session, chooses a
backend and runs the event loop. It prefers `XDG_SESSION_TYPE` because XWayland
can expose `DISPLAY` on a Wayland desktop.

Both backends return a [Capture](src/display.rs) containing one frozen image,
window geometry and an overlay. The session calls `events`, `present` and
`wait` on the overlay. Each backend owns its native resources and releases
them on drop. Neither backend calls into the session.

[Inspector](src/inspect.rs) tracks recognition, focus, selection and notices.
It returns `Action::None`, `Dismiss` or `Copy` for user input. The session
publishes the borrowed text and reports the result before the next event.
Only the text goes to `xclip` or `wl-copy`. The helper can keep serving paste
requests after Pixyank exits. Keep screenshots and recognized text out of logs.

A failed copy preserves the target for retry. Success disables further copies
and shows a confirmation on the selected block's monitor. The 700 ms timer
starts after presentation so rendering time doesn't shorten the confirmation.

## Capture and coordinates

[X11](src/x11.rs) copies the root and its children into a pixmap before
mapping the overlay. RandR monitor bounds are usable when they match the root.
On dismissal, restore focus only if the overlay still owns it.

[Wayland](src/wayland/mod.rs) tries `grim` when the compositor offers
wlr-screencopy. An inherited socket can't be reused by the helper.
If direct capture is unavailable, fails or exceeds five seconds, request a
screenshot through the portal. Cancelling the prompt ends the session.

All input, OCR and [rendering](src/render/mod.rs) use screenshot pixels.
[Window geometry](src/windows.rs) projects shared monitor edges together to
handle negative origins and fractional scaling. With compatible xdg-output
geometry and wp_viewporter, [Wayland](src/wayland/overlay.rs) gives each
output a viewport into the same shared buffer pool. Otherwise it fits the
image into one surface and accounts for letterboxing when mapping input.
Valid monitor boundaries still constrain grouping and controls.

## Recognition and selection

An [OCR job](src/ocr/mod.rs) streams the image to a child process on a worker
thread. Closing the worker's signal socket wakes the [display poll](src/wait.rs).
Dropping the job kills and reaps the child before joining the worker.

The [PP-OCRv5 helper](scripts/ppocr.cpp) detects regions with Vulkan and
recognizes native-resolution crops in parallel on the CPU. Failure triggers
one Tesseract attempt on the same image. An empty result counts as success.

Both engines emit TSV followed by symbol boxes. The [parser](src/ocr/document.rs)
keeps UTF-8 byte ranges as it joins words and lines. Missing boxes use even
spacing. A drag stays in one block and uses symbol midpoints as caret
boundaries, preserving interior spaces and line breaks in either direction.

X11 supplies windows in stacking order. [Wayland](src/wayland/windows/mod.rs)
uses the first usable layout from Sway, Hyprland, Plasma or GNOME. Each merge
checks the entire proposed rectangle, including gaps, against monitor edges
and occluding windows. Without stacking order, any intersecting edge can
block a merge. Without window geometry, alignment and spacing guide grouping.
