# pixyank implementation plan

M1–M8 have implementations for desktop testing. M9 covers installation on clean systems. Each milestone ends with a working binary and includes the earlier checks for the platforms already supported. Build any new dependencies, models and test assets into the milestone that first needs them. Document setup commands alongside that change.

## Manual test setup

Run commands from the repository root. Use the shortcut while the test content is visible. Set the clipboard to `unchanged` before cancellation tests and paste into a different application to verify the result.

### Nix

The flake builds natively on AMD64 and ARM64 Linux. It includes PP-OCRv5 Mobile, ncnn, the Vulkan loader and Tesseract 5 with English data. The desktop session supplies X11 or Wayland. The flake includes `grim` for direct Wayland capture. The fallback requires a session bus and a Screenshot portal backend.

- `nix run .` launches pixyank. Use `nix run . -- --help` to check the CLI.
- `nix build` creates `result/bin/pixyank`. Bind its absolute path to the shortcut. Rebuild after changing the source.
- `nix develop` supplies the Rust tools and both OCR engines for the Cargo commands below.
- `nix flake check` builds the package and runs the tests, including OCR, for the current architecture.

### Cargo

Run `cargo build` and bind the absolute path of `target/debug/pixyank` to a desktop shortcut. Outside the Nix environment, follow the M3 setup below.

Prepare a desktop with two widely separated text blocks in a large, high-contrast font. Put the first near the top left and the second near the bottom right. Keep the line break in the first block.

```text
Your verification code is 827491
Expires in ten minutes.
```

```text
Project meeting
```

## M0 — CLI baseline

**Launch** with `cargo run -- -h`, `cargo run -- --help` and `cargo run -- --unknown`.

**Check** that both help flags produce identical output and exit successfully. The unknown flag should print an error to stderr and exit with status 2. Starting with M1, running without arguments launches capture on X11.

## M1 — Freeze and dismiss an X11 desktop

**Launch** with `cargo run` in a single-monitor X11 session, then repeat using the shortcut.

**Check** with a ticking clock and a clickable control visible. M1 uses `x11rb` for both capture and display. The screenshot should fill the display and the clock should appear frozen.

1. Press Esc without clicking. The overlay should close.
2. Relaunch and scroll. The overlay should stay open.
3. Press and hold the left mouse button over the captured control. The overlay should stay open until release, then close without activating the underlying control. Repeat on fresh captures with the middle and right buttons.

After each dismissal, verify that the live clock advances, the previous application regains focus and the clipboard still contains `unchanged`. Each launch should capture a fresh frame.

## M2 — Freeze and dismiss a Wayland desktop

**Launch** with `cargo run` in a native Wayland session. Repeat M1 using the shortcut.

**Direct capture** — On Niri or another compositor advertising wlr-screencopy, verify that `DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent ./result/bin/pixyank` opens the overlay without a portal. Press Esc and check that the clipboard remains unchanged. Standalone Cargo builds need `grim` on PATH for this path.

**Portal fallback** — On a compositor without wlr-screencopy, check that approving any portal prompt opens the correct frozen desktop and Esc dismisses it. If prompted again, cancel the request. No overlay should remain and the clipboard should be unchanged. Verify a subsequent launch works. Repeat the X11 check to catch backend selection regressions.

## M3 — Inspect recognized text on screen

**Setup** — The Nix package embeds both engine paths. Run `nix run .` to use Vulkan detection and parallel CPU recognition. If the helper fails or Vulkan is unavailable, pixyank retries the same screenshot with Tesseract.

- Set `PIXYANK_NCNN_CPU=1` for CPU-only PP-OCRv5 or `PIXYANK_NCNN=""` for Tesseract alone.
- For standalone Cargo builds, set `PIXYANK_NCNN` to the helper path and provide `tesseract` with English data on PATH or via `PIXYANK_TESSERACT`. Launch settings override build-time paths.
- Run `cargo test --locked -- --include-ignored` in the same build environment to include local OCR tests.

Run `nix develop -c cargo test --locked --release hacker_news -- --ignored --nocapture --test-threads=1` to check
`tests/fixtures/hacker_news_in_browser.png` with both OCR engines on the CPU and report elapsed recognition times.
The tests expect 21 non-overlapping story blocks in reading order, each
containing a headline and its metadata, both with and without window geometry.
Browser controls and site navigation
are excluded. The flake also runs these tests during the package build.

**Window geometry** is detected automatically. X11 uses the window tree.
Wayland checks Sway, Hyprland, Plasma and the optional GNOME Shell extension
in sequence. If none supplies usable geometry, check that nearby aligned lines
share one outline and copy button. Check that side-by-side columns remain
separate and that a large vertical gap starts a new paragraph.

On GNOME Wayland, the included extension shares visible window rectangles
with session bus clients. It does not expose titles or screenshots. To install
it from this checkout, run the following commands, log out and back in, then
run `gnome-extensions enable windows@pixyank.local`.

```sh
dir="${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions/windows@pixyank.local"
mkdir -p "$dir"
cp gnome/metadata.json gnome/extension.js LICENSE "$dir/"
```

**Launch** with the shortcut on each backend using the two test blocks.
Place them in separate windows with the first lines aligned. Verify that
neither the outline nor the preview combines text from both windows. Repeat
with a floating window obscuring the middle of a line.

**Check** that the screenshot appears before recognition finishes. Each block should have a distinct aligned outline. Hover over each to verify the preview, including `827491` and the line break. Press Esc during recognition and confirm that late results never reopen the overlay. On a blank desktop, expect a brief no-text message and dismissal.

## M4 — Copy a whole block with one click

**Setup** — The flake includes both clipboard helpers. Standalone builds need `xclip` on X11 or `wl-copy` from `wl-clipboard` on Wayland on the shortcut’s PATH.

**Launch** with the shortcut. Click the first block’s copy button, wait for dismissal, then paste into another application.

**Check** that both lines and only those lines paste correctly. Paste again after a delay. Launch again and copy the second block. The next paste should contain only `Project meeting`. Repeat without a clipboard manager where possible to verify that the hidden clipboard owner keeps the text available.

## M5 — Copy without the mouse

**Launch** with the shortcut and leave the pointer still.

**Check** that Tab visibly focuses the first block, then the second. Shift+Tab should return to the first. Press Enter and verify the first block by pasting. Repeat using Ctrl+C on the second block. Check that Shift+Tab from the first block wraps to the last and Tab returns to the first. Move the pointer to restore hover previews. Cancel with Esc and verify that the previous copy survives.

## M6 — Copy a precise mouse selection

**Launch** with the shortcut. Drag across only `827491` and release. Repeat the multiline check with and without window geometry.

**Check** that the highlight follows the pointer and release copies exactly the six digits without spaces or another click. Repeat right to left, then drag from the digits through the end of the second line. Verify the line break survives. On a fresh capture, click empty space. The overlay should close and the clipboard should stay unchanged. Repeat with a partial word and supported non-ASCII text.

## M7 — Confirm copies and recover from failures

**Launch** with the shortcut and exercise the button, keyboard and drag paths separately.

**Check** that each successful copy shows one top-center “Copied to clipboard” message for 600–800 ms before dismissal. The message should omit the copied text. Cancellation and failed copies should never show success. Launch again during recognition and while selecting. Only one session should be visible.

**Failure checks** — Run `cargo test --locked inspect::tests` to exercise failed
copies and retries for the button, keyboard and drag paths. The tests report
a failed copy to the inspector and verify the text in the next copy action.
Run `cargo test --locked session::tests` to check clipboard helper exit handling
and retry a failed drag copy with Ctrl+C.

## M8 — Validate scaling, multiple displays and responsiveness

**Launch** with `cargo build --release` followed by `./target/release/pixyank`. Bind the release binary for shortcut tests.

**Desktop checks** — Repeat on X11 and Wayland at 100%, 125%, 150% and 200%.
Then place a 100% display beside a 200% display, offset vertically. Test text
near the outer corners and on either side of the seam. Check the following.

- Every output shows the corresponding part of the frozen desktop when the
  compositor exposes compatible geometry. For missing or ambiguous Wayland
  layouts, verify selection on the single fitted image, including its edges.
- Tab across the seam. Verify that buttons, previews and the copy confirmation
  stay on the same output as the selected block.
- Drag over the same six digits on each display, in both directions. Paste
  after each copy. A block must never combine text from different outputs.

**Headless checks** — Run the release tests below with the desktop idle.

```sh
nix develop -c cargo test --locked --release repeated_sessions -- --ignored --nocapture --test-threads=1
```

This measures ten sessions on a 1080p version of the Hacker News fixture.
PP-OCRv5 runs on the CPU in tests. Each session starts a fresh helper.
Compare the first run with the next nine. Check time to the first rendered
frame, time to OCR readiness, mean time over ten focus redraws, open file
descriptors, thread count and resident memory. Each session must release its
screenshot. The test excludes display I/O, portal prompts and clipboard access.

**Live measurements** — Compare cold and warm launches with the
[performance targets in DESIGN.md](DESIGN.md#performance-and-validation).
Record CPU, resolution, desktop, backend and timings. Separate permission
wait time from capture, rendering and clipboard publication. Repeat ten
sessions and check for accumulating windows, workers or screenshot buffers.

## M9 — Install and run on AMD64 and ARM64

**Launch** by installing the release package on a clean Linux desktop of each architecture and running `pixyank --help` followed by `pixyank`. Bind the installed executable to the shortcut.

**Check** that the documented installation provides the native libraries and selected OCR language model without a development checkout. Repeat capture, keyboard copy, drag copy, paste after dismissal and cancellation on X11 and Wayland for each architecture. Record each combination separately, including any that could not be tested.
