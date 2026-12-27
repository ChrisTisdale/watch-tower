#!/bin/sh
# Installs Watch Tower from its extracted archive, which you can delete
# afterwards. To update, run this from the newer archive.
#
# Usage: install.sh [--prefix folder] [--uninstall]
#
# Installs for the current user, in ~/.local, unless --prefix names another
# folder, such as /usr/local for all users. To uninstall, use the same --prefix.
set -eu

usage() {
    echo "Usage: install.sh [--prefix folder] [--uninstall]"
}

app_id=io.github.christisdale.WatchTower
prefix=
uninstall=false
while [ $# -gt 0 ]; do
    case $1 in
        --prefix)
            if [ -z "${2:-}" ]; then
                usage >&2
                exit 2
            fi
            prefix=$2
            shift
            ;;
        --uninstall) uninstall=true ;;
        -h | --help)
            usage
            exit
            ;;
        *)
            usage >&2
            exit 2
            ;;
    esac
    shift
done

if [ -n "$prefix" ]; then
    case $prefix in
        /*) ;;
        *) prefix=$PWD/$prefix ;;
    esac
    bin=$prefix/bin
    data=$prefix/share
else
    bin=$HOME/.local/bin
    data=${XDG_DATA_HOME:-$HOME/.local/share}
fi

cd "$(dirname "$0")"

# Replaces the file instead of writing to it, because it may be running, or be
# a link to a build.
install_file() {
    install -d "$(dirname "$3")"
    install -m "$1" "$2" "$3.new"
    mv -f "$3.new" "$3"
}

refresh_desktop() {
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q "$data/applications" || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q -t "$data/icons/hicolor" || true
    fi
}

shared_files=$(cd share && find . -type f)

if $uninstall; then
    rm -f "$bin/watch-tower"
    for file in $shared_files; do
        rm -f "$data/$file"
    done
    rmdir "$data/licenses/watch-tower" 2>/dev/null || true
    refresh_desktop
    echo "Removed Watch Tower from $bin and $data"
    exit
fi

if ! bin/watch-tower --version >/dev/null; then
    echo "Watch Tower can't run on this system, so nothing was installed." >&2
    echo "It needs x86_64 Linux with glibc @GLIBC_VERSION@ or later, and these libraries:" >&2
    echo "libxcb, libxkbcommon, libxkbcommon-x11, fontconfig and freetype" >&2
    exit 1
fi

install_file 755 bin/watch-tower "$bin/watch-tower"
for file in $shared_files; do
    install_file 644 "share/$file" "$data/$file"
done

# The desktop may not have the bin folder on its PATH, so Exec needs the full
# path. Inside quotes, \ " ` and $ take a backslash, and the key's own escaping
# doubles every backslash.
quoted=$(printf '%s' "$bin/watch-tower" | sed 's/[\\"`$]/\\&/g; s/\\/\\\\/g')
desktop=$data/applications/$app_id.desktop
EXEC_LINE="Exec=\"$quoted\" --role desktop %F" awk '/^Exec=/ { print ENVIRON["EXEC_LINE"]; next } { print }' \
    "share/applications/$app_id.desktop" > "$desktop"

refresh_desktop
echo "Installed Watch Tower in $bin and $data"
case ":$PATH:" in
    *":$bin:"*) ;;
    *) echo "Add $bin to your PATH to run watch-tower from a terminal" ;;
esac
