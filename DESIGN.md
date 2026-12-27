# pixyank design

pixyank — Capture text from anywhere at your screen

Through M8, pixyank supports capture, recognition, whole-block copying, mouse
selection, clipboard retries and multi-display overlays on X11 and Wayland.

## Goals

- Launch on demand from a desktop keyboard shortcut on Linux with X11 or
  Wayland.
- Let the user copy a whole text block or a precise selection from a frozen
  screen.
- Recognize text locally on AMD64 and ARM64. Keep screenshots and recognized
  text out of logs.
- Keep the interface responsive during recognition and release capture resources
  promptly.

## Capture session

1. The user binds a desktop shortcut to `pixyank`. Running the binary without
   arguments starts a capture. Both help flags work without initializing the GUI
   or OCR.
2. Capture the desktop before showing any pixyank window. Initialize the OCR
   worker concurrently with capture.
3. Show the frozen screenshot fullscreen as soon as it is available. Allow
   cancellation while recognition runs.
4. Draw an outline around each recognized text block. Give every block a copy
   button. Slightly dim the surrounding screen, preserve the original appearance
   of the text and show the OCR result on hover or keyboard focus so the user
   can verify what will be copied.
5. Let the user navigate blocks, click a copy button or drag across text.
   Highlight the active block and the selected text distinctly.
6. Once the clipboard accepts the text, show **Copied to clipboard** at the top
   center of the overlay for 700 ms. Omit the copied text from the message
   to protect sensitive content.
7. Dismiss the overlay and release image and OCR resources. Keep serving
   clipboard requests if needed.

### Controls

| Input                  | Action                                                     |
| ---------------------- | ---------------------------------------------------------- |
| Tab / Shift+Tab        | Focus the next or previous block in reading order          |
| Enter                  | Copy the focused block                                     |
| Ctrl+C                 | Copy the selection, falling back to the focused block      |
| Click a copy button    | Copy its entire block                                      |
| Hover or focus         | Highlight the block and preview recognized text            |
| Drag across text       | Choose a range, including parts of words or multiple lines |
| Release after dragging | Copy the nonempty selection immediately                    |
| Click the background   | Dismiss without copying on mouse button release             |
| Esc                    | Cancel the session without initiating a copy               |

Tab starts at the first block and Shift+Tab starts at the last. Both wrap.
Keyboard focus highlights the block and shows its text preview. Moving the
pointer clears keyboard focus and restores hover previews unless a failed
copy is waiting for a retry. Hover alone never
enables keyboard copying.

In M1 the whole screenshot is the background. Releasing the left, middle or
right mouse button dismisses it just like Esc. Scrolling leaves it open.
The overlay consumes the click so it cannot activate the application below.

Once interactive controls are available, copy buttons and text selection take
precedence over background dismissal. An empty drag leaves the clipboard
unchanged. A possible extension is Ctrl+A to select all recognized text.

## Technology choices

| Area        | Proposed tools                                   | Responsibility                                                 |
| ----------- | ------------------------------------------------ | -------------------------------------------------------------- |
| Application | Rust, rustix                                     | Session lock, event polling and deadlines              |
| X11         | x11rb                                            | M1 desktop capture, fullscreen overlay and input               |
| Wayland     | wayland-client, grim, zbus                       | Direct screencopy or the XDG Screenshot portal                 |
| Recognition | PP-OCRv5 Mobile, ncnn, Tesseract 5 fallback | Local OCR with text geometry                    |
| Images      | image                                            | Decode portal images and convert pixel formats                 |
| Drawing     | tiny-skia and skrifa                             | Outlines, highlights and text previews                   |
| Clipboard   | `xclip` on X11, `wl-copy` on Wayland             | Serve copied UTF-8 text after dismissal                               |
| Concurrency | std::thread and UnixStream                             | Run OCR off the UI thread and deliver results                  |
| Diagnostics | thiserror and tracing                            | Typed errors and timing measurements                           |

Use the desktop's shortcut configuration. A global key listener and a
permanently running capture service are outside the initial scope.

## Capture and display

For the shared backend, expose an asynchronous `CaptureBackend` interface that
reports capabilities and returns a `Screenshot` with available display mapping information. Select the
backend from the desktop session. A Wayland session may expose `DISPLAY` through
XWayland, so that variable alone cannot identify native X11.

### X11

M1 uses `x11rb` to copy the root window and its children into a server-side
pixmap before mapping the overlay. The pixmap supplies the background of a
fullscreen X11 window. Esc and mouse dismissal share the same focus restoration
and cleanup path. Closing the X11 connection releases the window and pixmap.

When OCR needs pixels in application memory, evaluate
[MIT-SHM capture](https://docs.rs/x11rb/latest/x11rb/protocol/shm/fn.get_image.html)
to reduce transfer overhead where available. Keep a normal image request as a
fallback.

### Wayland

Check the compositor registry for `zwlr_screencopy_manager_v1` before opening
the overlay. If available, use `grim` to stream a PNG into anonymous memory.
This path works independently of desktop names, D-Bus and portal routing.
Skip the helper for inherited Wayland sockets because it needs its own connection.

When direct capture is unavailable, fails or times out after five seconds,
request a non-interactive screenshot through the
[Screenshot portal](https://github.com/flatpak/xdg-desktop-portal/blob/main/data/org.freedesktop.portal.Screenshot.xml)
using zbus. Decode the returned local URI. The portal may prompt for permission.
Cancellation ends the session without trying another backend. Report capture
failures without changing the clipboard or desktop configuration.

### Overlay and coordinates

Keep one frozen image, one OCR job and one selection across all outputs.
Store OCR bounds and button hit targets in screenshot pixels. Constrain
grouping, controls and previews to the output containing the text. Place
the copy confirmation at the top center of that output.

On X11, use RandR monitor rectangles when they match the root pixmap.
Coordinates already refer to root pixels. If monitor data is unavailable,
keep the root-sized overlay.

On Wayland, read logical rectangles from xdg-output. Project the edges of
each rectangle into the screenshot using the combined desktop bounds,
including negative origins and vertical offsets. When the layout matches
the image and wp_viewporter is available, request one fullscreen surface
per output. Give each surface a separate buffer referencing the same
shared memory pool. Its viewport crops the correct part of the image.
Map pointer events from the configured surface size back into that crop.

If the output layout is missing, overlapping or incompatible with the image,
or viewport cropping is unavailable, fit the complete image into one surface.
Account for letterboxing when mapping input. The compositor controls actual
fullscreen placement. Verify placement and focus on real desktops.

## Recognition and selection

The default engine runs PP-OCRv5 Mobile in a separate ncnn helper. Vulkan
detects text regions and CPU workers recognize the lines in parallel using
native-resolution crops. If Vulkan is unavailable or the helper fails, retry
once with Tesseract on the same screenshot. Both engines feed the same
window-aware grouping code. An empty result is a successful scan.

### Shared data model

| Type             | Data                                                          |
| ---------------- | ------------------------------------------------------------- |
| `Point`, `Rect`  | Coordinates and bounds in a defined coordinate space          |
| `Screenshot`     | Shared pixel buffer, dimensions, stride and format            |
| `DisplayMapping` | Transform between image pixels and window coordinates         |
| `Document`       | Recognized text, ordered blocks and text ranges               |
| `TextBlock`      | Bounds, lines, confidence and reading order                   |
| `TextLine`       | Ordered words and bounds                                      |
| `Word`           | Recognized text, symbols, confidence and bounds               |
| `Symbol`         | Recognized text fragment, bounds and range in the document    |
| `Selection`      | Anchor and current position in document order                 |
| `Session`        | Current state, image, recognition result, focus and selection |

Both engines emit TSV followed by symbol boxes from the same recognition pass.
Tesseract provides `makebox` output. The PP-OCRv5 helper estimates horizontal
edges halfway between adjacent CTC emissions. Missing boxes fall back to even
spacing within the OCR token. Each symbol keeps its UTF-8 byte range as words
and lines are joined.

A primary press on text anchors the drag to one block. Choose the nearest row
and use symbol midpoints to locate the caret. Highlight each selected line
and preview the exact text. Reversing the drag gives the same range. On
release, copy from the first selected symbol through the last, preserving
interior spaces and line breaks. An empty range dismisses without copying.
If copying fails, keep the range highlighted for a Ctrl+C retry.

### Window boundaries

Capture the window layout before mapping the overlay. X11 supplies mapped
root children in stacking order. On Wayland, probe Sway IPC, Hyprland IPC,
the Plasma window management protocol and the Pixyank GNOME Shell extension
in sequence. Stop at the first nonempty layout that maps to the screenshot.
The screenshot portal alone supplies no window coordinates. Hyprland uses
the visible workspaces and logical sizes of all monitors. Plasma uses the
combined logical desktop reported by xdg-output.

Where window geometry is available, require the combined bounds to fit inside
one visible window, including the space between words. Check the frontmost window
first when stacking order is available. Otherwise treat every intersecting
edge as a possible boundary. This can split a block behind a floating window.
Merge overlapping or nearby fragments before drawing outlines. Allow roughly
two and a half text heights horizontally and one vertically, capped at 28 and 24 screenshot
pixels respectively. Join touching padded outlines as well. Recheck the full
rectangle after each merge, including any newly enclosed gaps. Order fragments
left to right within rows and preserve line breaks between rows. Each resulting
block has one copy button. In lists, keep a smaller caption with its headline
and start a new block when the next headline returns to the left margin.
Include detached list numbers with the corresponding title. Limit vertical
padding to leave space between items and stay within the same visible window.

Where geometry is missing, reconstruct Tesseract lines from consecutive words
separated by at most one line height. Group nearby lines when they share a
left margin or center and overlap horizontally by at least half the shorter
width. Compare individual lines so a detached list number does not shift the
margin. This fallback cannot guarantee separation between unknown windows.
Reject any merge that crosses a known edge and omit individual OCR tokens
that straddle one.

## Program structure

M1 keeps startup and argument handling in `src/main.rs` and the X11 session
in `src/x11.rs`. Introduce the following modules within the same Cargo package
as each feature is built.

```text
src/
├── main.rs                Entry point and exit codes
├── cli.rs                 Argument parsing and help
├── app.rs                 GTK activation and application lifetime
├── session.rs             Capture lifecycle and state transitions
├── error.rs               Typed errors
├── capture/
│   ├── mod.rs             CaptureBackend and backend selection
│   ├── x11.rs             X11 capture
│   └── wayland.rs         Portal capture
├── ocr/
│   ├── mod.rs             OcrEngine and worker coordination
│   ├── tesseract.rs       Tesseract adapter
│   └── preprocess.rs      Optional image preparation
├── model/
│   ├── mod.rs
│   ├── geometry.rs        Bounds and display mapping
│   ├── screenshot.rs      Pixel storage and metadata
│   └── document.rs        Recognized text hierarchy
├── interaction/
│   ├── mod.rs
│   ├── selection.rs       Ranges and text extraction
│   ├── navigation.rs      Focus and reading order
│   └── hit_test.rs        Pointer-to-text mapping
├── ui/
│   ├── mod.rs
│   ├── window.rs          Fullscreen window and input events
│   ├── overlay.rs         Block controls and previews
│   ├── renderer.rs        Screenshot and highlights
│   └── notification.rs    Timed confirmation
└── clipboard.rs           Ownership and persistence
tests/
└── fixtures/              Synthetic screenshots and expected results
```

The application owns the session and coordinates capture, OCR, interaction, UI
and clipboard services. Keep the model and interaction logic independent of GTK,
Tesseract and platform APIs so they can be tested without a display.

## State and resource lifetime

```text
Idle → Capturing → Recognizing → Interactive ⇄ Selecting
                                    │             │
                                    └──→ Copying ←┘
                                            │
                                       Confirming
                                            │
                                Dismiss and free resources
                                            │
                                  ClipboardOwner or Exit
```

- Acquire a per-user file lock before capture. Use `XDG_RUNTIME_DIR` when
  available and fall back to the temporary directory. A repeated launch exits
  successfully without capturing or interrupting the current session. The OS
  releases the lock when the session ends, even if a clipboard helper lives on.
- The X11 and Wayland loops poll for display events, OCR completion and notice
  deadlines. Cancellation drops the OCR job. Empty results and recognition
  errors show brief notices.
- On clipboard success, clear the controls and render only the frozen image
  and confirmation. Start the 700 ms timer after flushing that frame. Further
  copy inputs cannot republish the text or restart the timer.
- On clipboard failure, retain the exact range or focused block even after
  pointer movement. Show Ctrl+C to retry and Esc to cancel. Starting a new
  selection or moving focus with Tab clears the error.

### Clipboard ownership

On X11 and Wayland a process may need to keep serving clipboard contents after
the window closes. Exiting immediately can make a later paste fail. See
[Linux clipboard ownership](https://docs.rs/arboard/latest/arboard/trait.SetExtLinux.html).

Pixyank sends the selected text as UTF-8 through a pipe to `xclip -selection clipboard`
on X11 or `wl-copy --type text/plain;charset=utf-8` on Wayland. The helper
serves subsequent paste requests in the background until another owner takes
over. Pixyank can release its screenshot and exit after the helper starts
successfully. If publication fails, keep the overlay open for another attempt.

The button layout uses screenshot coordinates for both drawing and hit testing.
A primary click must start and end on the same button to copy. The Wayland
backend maps each event through the scale and offsets of the displayed frame.

## Performance and validation

These are initial engineering targets. Measure cold and warm launches separately
on both architectures.

| Operation                               | Target                |
| --------------------------------------- | --------------------- |
| Show captured image after authorization | Under 150 ms          |
| OCR on a typical 1080p desktop          | Under 1 second        |
| Interaction and redraw                  | Under 16 ms per frame |
| Publish clipboard text                  | Under 50 ms           |
| Confirmation visibility                 | 600–800 ms            |

A single RGBA buffer uses about 7.9 MiB at 1080p, 14.1 MiB at 1440p and 31.6 MiB
at 4K. Share immutable buffers where possible, redraw on changes and measure the
cost of conversion and preprocessing. Record timings separately for portal
interaction, image decoding, OCR and rendering.

Test reading order, Unicode ranges, reverse drags, multiline selection, empty
selections and coordinate round trips without a desktop. On real desktops,
verify permission cancellation, focus, mixed DPI, repeated activation, clipboard
persistence after dismissal and behavior with and without a clipboard manager.

## Distribution

Support native AMD64 and ARM64 Linux builds first. The Nix package bundles
the ncnn helper, OpenCV, Vulkan loader, models and Tesseract fallback. Cross-compilation will
require target libraries, development files and target-aware pkg-config
configuration in addition to the existing Zig linker setup.

Keep language models independently installable. Consider Debian/Ubuntu packages,
Fedora RPMs and an Arch PKGBUILD, followed by Flatpak after validating portal
behavior.

## Runnable milestones

See [PLAN.md](PLAN.md) for milestones, launch instructions and manual acceptance
tests.
