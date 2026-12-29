# Validation plan

## Automated checks

Run `nix flake check` to build the package and run all tests on the current
architecture. For development, use `nix develop` and `cargo test --locked`.
Add `-- --include-ignored` for the local OCR tests.

For timings, run these inside the development shell on an idle machine.

```sh
cargo test --locked --release hacker_news -- --ignored --nocapture --test-threads=1
cargo test --locked --release repeated_sessions -- --ignored --nocapture --test-threads=1
```

The first checks 21 stories in the [browser fixture](tests/fixtures/hacker_news_in_browser.png)
with both engines, with and without window geometry. The second runs ten
1080p sessions and reports frame, OCR and redraw times, open descriptors,
threads and resident memory. PP-OCRv5 runs on the CPU in tests.

## Desktop checks

[Set up a shortcut](README.md#run) on X11 and Wayland. Put the following text
in one window and `Project meeting` in another. Set the clipboard to
`unchanged` before cancellation tests. Paste into a different app to check copies.

```text
Your verification code is 827491
Expires in ten minutes.
```

- **Capture.** Freeze a ticking clock. Scroll, then dismiss with Esc or a
  background button release. Check focus returns, the click stays within the
  overlay and the clipboard is unchanged. Check for a fresh frame on relaunch.
- **Recognition.** Cancel during OCR and check that late results stay hidden.
  A blank screen should briefly show a no-text notice. Launching twice during
  recognition or selection should show only one overlay.
- **Grouping.** Align both windows, then cover part of a line with a floating
  window. Check that previews stay separate. Without geometry, check that
  nearby lines group together and separate columns stay apart.
- **Copy.** Try the button and keyboard paths. Check Tab wraps in both
  directions and pointer motion restores hover. Copy both lines, then just
  `827491` in both directions. Repeat with a partial word, Unicode and a
  multiline selection. Check the confirmation omits the copied text and the
  clipboard survives dismissal, including without a clipboard manager.
- **Displays.** Test 100%, 125%, 150% and 200% scaling, then offset adjacent
  100% and 200% displays vertically. Check selection near corners and seams.
  Controls and notices should stay on the chosen display. Check input at
  the edges of a single fitted Wayland view too.

On a compositor offering wlr-screencopy, verify direct capture with
`DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent ./result/bin/pixyank`.
On a portal-only desktop, try approval and cancellation. After cancellation,
check the clipboard and relaunch.

## Performance targets

Compare cold and warm launches over ten sessions. Record hardware, resolution
and backend. Time portal permission separately and check for accumulating
windows, workers or buffers.

| Operation | Target |
| --- | --- |
| First frame after authorization | Under 150 ms |
| OCR at 1080p | Under 1 s |
| Redraw | Under 16 ms |
| Clipboard publication | Under 50 ms |
| Confirmation | 600–800 ms |

## Pending release check

Install the release on clean AMD64 and ARM64 Linux desktops without a checkout.
Run `pixyank --help` and repeat capture, keyboard and drag copy, paste after
dismissal and cancellation on X11 and Wayland. Record results separately for
each combination, including any untested configurations.
