#!/bin/sh
# Installs the latest Sashimi build (with its own Poppler) into ~/.local/lib/sashimi, links
# ~/.local/bin/sashimi to it, and makes it Nautilus' previewer.
#
#   curl -fsSL https://raw.githubusercontent.com/dommcdev/sashimi/main/install.sh | sh
#
# SASHIMI_VERSION=v0.1.0 picks a release (default: nightly, the latest build of main).
# Builds target current Arch Linux.
set -eu

REPO=dommcdev/sashimi
TAG=${SASHIMI_VERSION:-nightly}
ASSET=sashimi-x86_64-linux.tar.gz
BIN="$HOME/.local/bin"
DEST="$HOME/.local/lib/sashimi"
SERVICE="${XDG_DATA_HOME:-$HOME/.local/share}/dbus-1/services/org.gnome.NautilusPreviewer.service"
MARKER='# Sashimi preview service'

[ "$(uname -m)" = x86_64 ] || { echo "sashimi: only x86_64 Linux builds are published" >&2; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo "Downloading Sashimi ($TAG)…"
curl -fL --progress-bar -o "$tmp/$ASSET" "https://github.com/$REPO/releases/download/$TAG/$ASSET" || {
    echo "sashimi: download failed (no release '$TAG'?). See https://github.com/$REPO/releases" >&2
    exit 1
}
tar -xzf "$tmp/$ASSET" -C "$tmp"

missing=$(ldd "$tmp/sashimi/sashimi" | grep 'not found' || true)
if [ -n "$missing" ]; then
    echo "sashimi: missing libraries (Arch: sudo pacman -S libjpeg-turbo cairo glib2):" >&2
    echo "$missing" >&2
    exit 1
fi

# Swap the whole directory so a running copy never sees a half-written lib/.
mkdir -p "$BIN" "$(dirname "$DEST")"
rm -rf "$DEST.new"
cp -a "$tmp/sashimi" "$DEST.new"
rm -rf "$DEST.old"
[ -e "$DEST" ] && mv "$DEST" "$DEST.old"
mv "$DEST.new" "$DEST"
rm -rf "$DEST.old"
[ -L "$BIN/sashimi" ] || rm -f "$BIN/sashimi"
ln -sfn "$DEST/sashimi" "$BIN/sashimi"

if [ -e "$SERVICE" ] && ! grep -Fxq "$MARKER" "$SERVICE"; then
    echo "Not replacing an existing preview service override: $SERVICE" >&2
else
    mkdir -p "$(dirname "$SERVICE")"
    printf '%s\n' "$MARKER" '[D-BUS Service]' 'Name=org.gnome.NautilusPreviewer' \
        "Exec=\"$DEST/sashimi\" --service" > "$SERVICE"
    # Let the session bus see the file now, and retire a running copy so the next Space starts this one.
    busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig >/dev/null 2>&1 || true
    pkill -x sashimi 2>/dev/null || true
fi

echo "Installed Sashimi $(cut -c1-7 "$tmp/sashimi/VERSION") to $DEST (linked from $BIN/sashimi)"
command -v gst-launch-1.0 >/dev/null || echo "Tip: install GStreamer (gst-plugins-good, gst-libav) for audio and video."
command -v ffmpeg >/dev/null || echo "Tip: install ffmpeg for instant video posters."
