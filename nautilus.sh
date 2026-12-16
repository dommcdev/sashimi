#!/bin/sh
# Opt in per user. D-Bus searches this directory before /usr/share.
set -eu
data=${XDG_DATA_HOME:-$HOME/.local/share}
file=$data/dbus-1/services/org.gnome.NautilusPreviewer.service
marker='# Sashimi preview service'
if [ -e "$file" ] && ! grep -Fxq "$marker" "$file"; then
    echo "An existing override is in use: $file" >&2
    exit 1
fi
case ${1:-} in
    enable)
        exe=$(realpath "$(dirname "$0")/target/release/sashimi")
        test -x "$exe" || { echo 'Run cargo build --release first.' >&2; exit 1; }
        mkdir -p "$(dirname "$file")"
        printf '%s\n' "$marker" '[D-BUS Service]' 'Name=org.gnome.NautilusPreviewer' "Exec=\"$exe\" --service" > "$file"
        ;;
    disable) rm -f "$file" ;;
    *) echo "Usage: $0 enable|disable" >&2; exit 1 ;;
esac
echo 'Takes effect when the current preview service exits or at next login.'
