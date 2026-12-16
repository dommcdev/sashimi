# Sashimi

A fast, Linux-only file previewer built on Rune, meant as a drop-in replacement for GNOME Sushi (Nautilus' Space-bar preview).

It previews:

- **Images:** JPEG (including CMYK), PNG, WebP, BMP, GIF, APNG, TIFF, ICO, SVG, HEIF/HEIC. Images show at full resolution; only those beyond 8192 px on the long edge are reduced (with a sharper render when you zoom in).
- **PDF:** every page, via Poppler, with a high-resolution render when zoomed.
- **Word documents:** DOCX, DOCM, DOTX, DOC, ODT and RTF, laid out by [Quire](https://github.com/dommcdev/quire). The first page shows immediately; the rest of the document follows.
- **Video and audio:** GStreamer playback with seek, pause and mute; audio shows tags and cover art. A video shows a still first frame (freedesktop thumbnail or single-threaded FFmpeg) until playback starts.
- **Text** (first 64 KiB, UTF-8/UTF-16), **folders** and **ZIP-based archives** (as listings).

Remote files from Nautilus (SMB, SFTP, and other gvfs locations) work too. Sashimi reads them through gvfs' FUSE path when it exists. Otherwise it copies the file into a small cache (`~/.cache/sashimi/remote`, last 8 files) with a progress message, mounting the share first if needed. Remote folders are listed through GIO. `sashimi` and `sashimi --toggle` also accept such URIs.

Spreadsheets and slides are not supported yet.

![Sashimi displaying the synthetic photo fixture](bench/preview.png)

## Controls

| Key | Action |
|---|---|
| Space, Escape, q | Close |
| Enter, o | Open in the default app |
| f | Toggle fullscreen |
| + / − / 0 | Zoom in / out / fit (also wheel, pinch, double-click; drag to pan) |
| PgUp / PgDn, [ / ], Home / End | Change page |
| Arrow keys | Next/previous file in Nautilus; otherwise page or seek |
| k or p, m, j / l | Play/pause, mute, seek ±10 s |

## Install

CI builds every push to `main` as the `nightly` release (and `v*` tags as versioned releases) on current Arch Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/dommcdev/sashimi/main/install.sh | sh
```

This installs to `~/.local/lib/sashimi` (linked from `~/.local/bin/sashimi`), registers it as Nautilus' previewer and restarts any running copy. Poppler is bundled, so system Poppler updates can't break it. It needs `libjpeg-turbo`, `cairo` and `glib2`, plus GStreamer for media and optionally FFmpeg for video posters. Rerun it to update.

## Build

Requires Rust, pkg-config, libjpeg-turbo, GLib/GIO, Cairo, Poppler GLib, GStreamer (at run time) and Rune's Linux build dependencies. FFmpeg is optional (video posters). Quire must be checked out next to this repository:

```sh
git clone https://github.com/dommcdev/quire ../quire
cargo build --release
target/release/sashimi /path/to/file
```

## Nautilus

For Nautilus 51, `./nautilus.sh enable` installs a per-user D-Bus activation file pointing at this checkout's release binary; `./nautilus.sh disable` removes it. Log out and back in if Sushi is still running, since only one previewer can own the name at a time.

Sashimi implements `org.gnome.NautilusPreviewer2.ShowFile(ssbs)`, `Close`, `Visible`, `ParentHandle` and arrow-key `SelectionEvent`, and forwards activation tokens. Other file managers can bind `sashimi FILE` to a shortcut, or `sashimi --toggle FILE` to reuse the resident service for faster repeat previews. Native transient parenting is not implemented yet, so a tiling compositor may tile the window (Hyprland: float `initial_title = "^Sashimi$"`). Remote URIs are not supported.

## How it stays fast

- One resident, windowless process; each request reuses the Rune runtime, fonts and the Quire engine.
- Separate worker lanes for quick files, images, videos, Word documents and PDFs, so a slow file never blocks the next selection. Queued selections are coalesced and stale results are dropped.
- The window maps once the content is ready, or after 45 ms for slow files, so the first frame usually already contains the preview.
- Only images beyond 8K are reduced (JPEGs via libjpeg-turbo's DCT scaling, PNGs row by row); Nautilus thumbnails are used as an immediate placeholder; recent images are cached in RAM.
- Rune's client-side title-bar frame is compiled out (Sashimi is borderless), which removes helper processes from every window open.

Kabigon, private headless Mutter, time from `ShowFile` to the content frame:

| File | Drawn |
|---|---|
| Text, after the first window | 6 ms |
| 1000×667 JPEG | 10 ms |
| 2-page PDF | 12 ms |
| DOCX with drawings | 35 ms |
| 4K JPEG, full resolution | 45 ms |
| 10 MP PNG (uncached / cached) | 70 / 15 ms |
| 1080p H.264 (poster / playing) | 53 / 186 ms |
| MP3 | 19 ms |

## Reproduce

See [measurements and recommendations](bench/RESULTS.md). Run from this directory. Window tests need Mutter, PyGObject and a working Wayland graphics stack; they use a private session bus and compositor. Set `SWITCH=1` for selection changes instead of closing after each file.

```sh
dbus-run-session -- mutter --headless --no-x11 --virtual-monitor 1280x900 \
  --wayland-display sashimi-test -- python3 bench/window.py sashimi FILE...
# Replace sashimi with sushi, standalone, loupe, papers or mpv as appropriate.

(
export XDG_DATA_HOME="$(mktemp -d)" XDG_SESSION_TYPE=wayland GSETTINGS_BACKEND=memory
export XDG_CONFIG_HOME="$XDG_DATA_HOME/config" XDG_CACHE_HOME="$XDG_DATA_HOME/cache"
./nautilus.sh enable
WAYLAND_DISPLAY=sashimi-test dbus-run-session -- mutter --headless --no-x11 \
  --virtual-monitor 1280x900 --wayland-display sashimi-test -- python3 bench/activation.py
# Actual Nautilus: Space, Left, Space via Mutter's private virtual keyboard.
WAYLAND_DISPLAY=sashimi-test dbus-run-session -- mutter --headless --no-x11 \
  --virtual-monitor 1280x900 --wayland-display sashimi-test -- python3 bench/nautilus.py
./nautilus.sh disable
)
```

`target/release/sashimi --snap OUT.png --settle -- FILE` (built with `--features tooling`) renders one preview to a PNG without a compositor.

Backend probes (separate dependencies from the viewer):

```sh
cc -O3 bench/images.c -o target/images $(pkg-config --cflags --libs gdk-pixbuf-2.0 vips libturbojpeg glycin-2)
target/images PHOTO.jpg

cargo run --release --manifest-path bench/quire/Cargo.toml -- FILE.docx ANOTHER.docx

bench/media/make_fixtures.sh && bench/media/build.sh && python3 -I bench/media/bench.py
```

## License

MIT, see [LICENSE](LICENSE). Release builds bundle [Poppler](https://poppler.freedesktop.org/), which is GPL-licensed; its license texts ship in `licenses/poppler/` and its source is available from the Poppler project.
