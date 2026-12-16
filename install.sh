#!/bin/sh
# Installs the latest Sashimi build into ~/.local/bin and makes it Nautilus' previewer.
# The repository is private, so this downloads with an authenticated `gh`:
#
#   gh api repos/dommcdev/sashimi/contents/install.sh -H 'Accept: application/vnd.github.raw' | sh
#
# SASHIMI_VERSION=v0.1.0 picks a release (default: nightly, the latest build of main).
# Builds target current Arch Linux; rerun after a Poppler soname bump.
set -eu

REPO=dommcdev/sashimi
TAG=${SASHIMI_VERSION:-nightly}
ASSET=sashimi-x86_64-linux.tar.gz
BIN="$HOME/.local/bin"
SERVICE="${XDG_DATA_HOME:-$HOME/.local/share}/dbus-1/services/org.gnome.NautilusPreviewer.service"
MARKER='# Sashimi preview service'

[ "$(uname -m)" = x86_64 ] || { echo "sashimi: only x86_64 Linux builds are published" >&2; exit 1; }
command -v gh >/dev/null || { echo "sashimi: needs the GitHub CLI (gh), logged in" >&2; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo "Downloading Sashimi ($TAG)…"
gh release download "$TAG" -R "$REPO" -p "$ASSET" -D "$tmp"
tar -xzf "$tmp/$ASSET" -C "$tmp"

missing=$(ldd "$tmp/sashimi/sashimi" | grep 'not found' || true)
if [ -n "$missing" ]; then
    echo "sashimi: missing libraries (Arch: sudo pacman -S poppler-glib libjpeg-turbo cairo):" >&2
    echo "$missing" >&2
    exit 1
fi

mkdir -p "$BIN"
install -m755 "$tmp/sashimi/sashimi" "$BIN/sashimi"

if [ -e "$SERVICE" ] && ! grep -Fxq "$MARKER" "$SERVICE"; then
    echo "Not replacing an existing preview service override: $SERVICE" >&2
else
    mkdir -p "$(dirname "$SERVICE")"
    printf '%s\n' "$MARKER" '[D-BUS Service]' 'Name=org.gnome.NautilusPreviewer' \
        "Exec=\"$BIN/sashimi\" --service" > "$SERVICE"
    # Let the session bus see the file now, and retire a running copy so the next Space starts this one.
    busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig >/dev/null 2>&1 || true
    pkill -x sashimi 2>/dev/null || true
fi

echo "Installed Sashimi $(cut -c1-7 "$tmp/sashimi/VERSION") to $BIN/sashimi"
command -v gst-launch-1.0 >/dev/null || echo "Tip: install GStreamer (gst-plugins-good, gst-libav) for audio and video."
command -v ffmpeg >/dev/null || echo "Tip: install ffmpeg for instant video posters."
