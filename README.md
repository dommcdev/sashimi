# Sashimi

A Linux-only Rune previewer. The prototype shows JPEG, PNG, WebP, BMP, still GIF, the first page of a PDF, or the first 16 KiB of UTF-8 text. Space, Escape, **q** or × closes it. Video, audio and Quire are benchmarked separately; they aren't wired into the viewer yet.

![Sashimi displaying the synthetic photo fixture](bench/preview.png)

## Try it

Build with Rust, pkg-config, libjpeg-turbo, GLib/GIO, Cairo, Poppler GLib and Rune's Linux build dependencies.

```sh
cargo build --release
target/release/sashimi /path/to/photo.jpg
```

For Nautilus 51, `./nautilus.sh enable` installs a per-user D-Bus activation file pointing at this checkout's release binary. `./nautilus.sh disable` removes it. Log out and back in if the previous service is running. Only one previewer owns the name at once. Other file managers can bind the standalone command to a shortcut; for fast repeat previews they can call `ShowFile` on the resident service instead.

The adapter implements `org.gnome.NautilusPreviewer2.ShowFile(ssbs)`, `Close`, `Visible`, `ParentHandle` and arrow-key `SelectionEvent`. It forwards activation tokens. Native transient parenting to the exported Wayland/X11 handle is still pending; a tiling compositor may tile the window. No remote URIs, file-management actions, spreadsheets or slides.

The service starts windowless, keeps Rune alive, decodes off the UI thread, coalesces queued selections and rejects stale completions. A slow file can still occupy the worker until it returns. This prototype uses in-process libraries, not Sushi's image sandbox.

## Reproduce

See [measurements and recommendations](bench/RESULTS.md). Run from this directory. Window tests need Mutter, PyGObject and a working Wayland graphics stack. They run a private session bus and compositor. Set `SWITCH=1` for selection changes instead of closing after each file.

```sh
dbus-run-session -- mutter --headless --no-x11 --virtual-monitor 1280x900 \
  --wayland-display sashimi-test -- python3 bench/window.py sashimi IMAGE PDF IMAGE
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

Backend probes (separate dependencies from the viewer):

```sh
cc -O3 bench/images.c -o target/images $(pkg-config --cflags --libs gdk-pixbuf-2.0 vips libturbojpeg glycin-2)
target/images PHOTO.jpg
target/images PHOTO.png

# Quire as a sibling checkout; the first argument pays for engine initialization.
cargo run --release --manifest-path bench/quire/Cargo.toml -- FILE.docx ANOTHER.docx

# FFmpeg, GStreamer, mpv development libraries and FFmpeg encoders.
bench/media/make_fixtures.sh
bench/media/build.sh
python3 -I bench/media/bench.py
```
