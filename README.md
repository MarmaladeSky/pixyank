# Pixyank

Copy text from anywhere on your Linux desktop. Pixyank freezes the screen,
recognizes text locally and lets you preview what will go on the clipboard.

## Run

From this checkout, run `nix run .` on X11 or Wayland. For a desktop shortcut,
run `nix build` and bind the absolute path of `result/bin/pixyank`.

- Hover to preview a block. Click its copy button to copy the whole block.
- Drag across text in either direction. Release to copy the selection.
- Use Tab or Shift+Tab to focus a block, then Enter or Ctrl+C to copy.
- Press Esc or click the background to cancel. If copying fails, Ctrl+C retries.

## Setup

The Nix package includes both OCR engines and the capture and clipboard helpers.
For a standalone build, run `cargo build --release --locked` and use
`target/release/pixyank`. Put Tesseract with English data on your shortcut's
`PATH`, along with `xclip` on X11 or `wl-copy` and `grim` on Wayland.
Wayland falls back to the desktop Screenshot portal over the session bus.

| Environment variable | Effect |
| --- | --- |
| `PIXYANK_NCNN` | Path to the PP-OCRv5 helper. Set to an empty string to use Tesseract alone. |
| `PIXYANK_NCNN_CPU=1` | Run PP-OCRv5 without Vulkan. |
| `PIXYANK_TESSERACT` | Override the Tesseract executable. |

### Optional GNOME Wayland extension

For better text grouping, the extension shares visible window rectangles over
the session bus. Window titles and screenshots stay private. To install locally,
run these commands, log out and back in, then run
`gnome-extensions enable windows@pixyank.local`.

```sh
dir="${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions/windows@pixyank.local"
mkdir -p "$dir"
cp gnome/metadata.json gnome/extension.js LICENSE "$dir/"
```

See the [design](DESIGN.md) and [validation plan](PLAN.md) for development.

## License

Pixyank is licensed under [GPL-3.0-or-later](LICENSE). The [Hack font](licenses/Hack.txt)
and [third-party OCR components](licenses/ocr/README.md) retain their own licenses.
