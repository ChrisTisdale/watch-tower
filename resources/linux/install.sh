#!/bin/sh
# Installs the Watch Tower desktop entry and icons, so Wayland compositors
# (and X11 desktops) show the application's name and icon.
#
# Usage: install.sh [executable]
#
# The executable defaults to target/release/watch-tower; the desktop entry
# runs it from where it is; themes and catalogs are compiled in.
# Files go under $XDG_DATA_HOME (~/.local/share by default); set DATA_DIR
# to install elsewhere, such as /usr/local/share.
set -eu

app_id=io.github.christisdale.WatchTower
here=$(cd "$(dirname "$0")" && pwd)
icons="$here/../icons"

exe=${1:-"$here/../../target/release/watch-tower"}
if [ ! -x "$exe" ]; then
    echo "No executable at $exe; build it first with cargo build --release" >&2
    exit 1
fi
exe=$(cd "$(dirname "$exe")" && pwd)/$(basename "$exe")

data=${DATA_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}}

install -d "$data/applications" \
    "$data/icons/hicolor/scalable/apps" \
    "$data/icons/hicolor/256x256/apps"

# Quote the path for the Exec key: inside quotes, \ " ` and $ take a
# backslash, and the key's own escaping doubles every backslash.
# Desktops may track the process they start, so it must be the one with the
# window: --role desktop makes it the running Watch Tower if there is none.
quoted=$(printf '%s' "$exe" | sed 's/[\\"`$]/\\&/g; s/\\/\\\\/g')
EXEC_LINE="Exec=\"$quoted\" --role desktop %F" awk '/^Exec=/ { print ENVIRON["EXEC_LINE"]; next } { print }' \
    "$here/$app_id.desktop" > "$data/applications/$app_id.desktop"
install -m 644 "$icons/watch-tower.svg" "$data/icons/hicolor/scalable/apps/$app_id.svg"
install -m 644 "$icons/watch-tower.png" "$data/icons/hicolor/256x256/apps/$app_id.png"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q "$data/applications" || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$data/icons/hicolor" || true
fi

echo "Installed $app_id for $exe under $data"
