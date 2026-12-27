# pixyank design

pixyank — Capture text from anywhere at your screen

Through M5, pixyank supports capture, recognition and whole-block copying on
X11 and Wayland. Later milestones add precise selection and copy confirmation.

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
   center of the overlay for 600–800 ms. Omit the copied text from the message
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
pointer clears keyboard focus and restores hover previews. Hover alone never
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
| Application | Rust, GTK4 via gtk-rs, GLib                      | Desktop activation, event loop, windows and input              |
| X11         | x11rb                                            | M1 desktop capture, fullscreen overlay and input               |
| Wayland     | wayland-client, grim, zbus                       | Direct screencopy or the XDG Screenshot portal                 |
| Recognition | PP-OCRv5 Mobile, ncnn, Tesseract 5 fallback | Local OCR with text geometry                    |
| Images      | image                                            | Decode portal images and convert pixel formats                 |
| Drawing     | Cairo and Pango                                  | Outlines, highlights and Unicode text layout                   |
| Clipboard   | `xclip` on X11, `wl-copy` on Wayland             | Serve copied UTF-8 text after dismissal                               |
| Concurrency | std::thread and GLib                             | Run OCR off the UI thread and deliver results                  |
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

Defer GTK4 until the interactive UI needs it. The planned fullscreen window
uses a custom drawing area. Draw the frozen screenshot first, followed by
dimming and block boundaries, selection
highlights, focus and copy controls, then the confirmation. A frozen image keeps
geometry stable even if the underlying application changes. No continuous
capture is needed.

[Fullscreen placement](https://docs.gtk.org/gtk4/method.Window.fullscreen_on_monitor.html)
and keyboard focus depend on the window manager or compositor. Verify both on
GNOME, KDE Plasma and a tiling Wayland compositor.

Store recognition geometry in screenshot pixels. Use one reversible
`DisplayMapping` for drawing and pointer hit testing. Account for image offsets,
viewport size, scaling and any OCR preprocessing. A 3840 × 2160 image displayed
at 200% scaling can occupy 1920 × 1080 logical units.

Validate a single display first. Model multiple outputs independently for mixed
scaling. When the portal provides insufficient layout metadata, fit the entire
screenshot into one window and use its actual displayed bounds for input
mapping.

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

PP-OCRv5 currently returns line boxes. Partial selection will require finer
geometry from each engine. For the fallback, use Tesseract's
[symbol-level bounding boxes](https://tesseract-ocr.github.io/tessapi/5.x/a00062_source.html)
to support partial selection. For example, a user should be able to drag over
just `827491` in “Your verification code is 827491”.

Map the pointer to the nearest valid text boundary and normalize reversed drags.
Preserve meaningful spaces and line breaks in copied ranges. Use Unicode-safe
boundaries because a recognized symbol may span multiple bytes or code points.
Perform selection against the existing document without rerunning OCR.

### Window boundaries

Capture the window layout before mapping the overlay. X11 supplies mapped
root children in stacking order. On Wayland, probe Sway IPC, Hyprland IPC,
the Plasma window management protocol and the Pixyank GNOME Shell extension
in sequence. Stop at the first nonempty layout that maps to the screenshot.
The screenshot portal alone supplies no window coordinates. Hyprland and
Plasma currently require a single output for geometry detection.

Group OCR words only when their combined bounds fit inside a single visible
window, including the space between the words. Check the frontmost window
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

Keep detections outside known windows separate. Without a usable layout, show
individual PP-OCRv5 lines or Tesseract words. Omit a single OCR token that
straddles a known boundary because TSV cannot divide its text reliably.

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

- Run GTK and input handling on the main thread. Use one OCR worker initially.
  Deliver results through the GLib event loop.
- Associate work with a session ID. On cancellation, close the UI promptly,
  request cancellation where supported and discard stale results.
- Route repeated launches through
  [application activation](https://docs.gtk.org/gio/method.Application.activate.html).
  Focus an existing interactive session or start a new capture if only the
  clipboard owner remains.
- If recognition finds no text, show a brief message and dismiss. Report capture
  or OCR initialization errors clearly. If copying fails, keep the selection
  available for retry and suppress the success message.

### Clipboard ownership

On X11 and Wayland a process may need to keep serving clipboard contents after
the window closes. Exiting immediately can make a later paste fail. See
[Linux clipboard ownership](https://docs.rs/arboard/latest/arboard/trait.SetExtLinux.html).

M4 sends the selected block as UTF-8 through a pipe to `xclip -selection clipboard`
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
