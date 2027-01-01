#!/bin/sh
# Packages target/release/watch-tower for Debian, Fedora, openSUSE and Arch with
# nfpm, and in an archive with install scripts for other distributions.
#
# Usage: package.sh [output folder]
#
# The packages require the newest glibc version that the executable uses, which
# depends on the system it was built on. Set GLIBC_VERSION to require another.
set -eu

cd "$(dirname "$0")/../.."
out=${1:-target/packages}
exe=target/release/watch-tower

if [ ! -x "$exe" ]; then
    echo "No executable at $exe; build it first with cargo build --release" >&2
    exit 1
fi

if [ -z "${GLIBC_VERSION:-}" ]; then
    GLIBC_VERSION=$(objdump -T "$exe" | sed -n 's/.*GLIBC_\([0-9][0-9.]*\).*/\1/p' | sort -Vu | tail -n 1)
fi
if [ -z "$GLIBC_VERSION" ]; then
    echo "Couldn't find the glibc version that $exe needs" >&2
    exit 1
fi
VERSION=$(cargo pkgid --package watch-tower | sed 's/.*[#@]//')
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export GLIBC_VERSION VERSION SOURCE_DATE_EPOCH

mkdir -p "$out"
for packager in deb rpm; do
    nfpm package --config resources/linux/nfpm.yaml --packager "$packager" --target "$out"
done

# nfpm leaves the -beta.1 of a pre-release out of the version pacman sees. It
# keeps 1.0.0beta.1, which pacman sorts before 1.0.0.
VERSION=$(echo "$VERSION" | sed 's/-//') \
    nfpm package --config resources/linux/nfpm.yaml --packager archlinux --target "$out"

name=watch-tower-$VERSION-linux-x86_64
staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
root=$staging/$name
share=$root/share
app_id=io.github.christisdale.WatchTower

install -d "$root/bin" \
    "$share/applications" \
    "$share/icons/hicolor/scalable/apps" \
    "$share/icons/hicolor/256x256/apps" \
    "$share/man/man1" \
    "$share/licenses/watch-tower"
install -m 755 "$exe" "$root/bin/watch-tower"
install -m 644 "resources/linux/$app_id.desktop" "$share/applications/$app_id.desktop"
install -m 644 resources/icons/watch-tower.svg "$share/icons/hicolor/scalable/apps/$app_id.svg"
install -m 644 resources/icons/watch-tower.png "$share/icons/hicolor/256x256/apps/$app_id.png"
install -m 644 resources/man/watch-tower.1 "$share/man/man1/watch-tower.1"
install -m 644 LICENSE.md "$share/licenses/watch-tower/LICENSE.md"
sed "s/@GLIBC_VERSION@/$GLIBC_VERSION/" resources/linux/archive/install.sh > "$root/install.sh"
chmod 755 "$root/install.sh"
install -m 755 resources/linux/archive/install.fish "$root/install.fish"

tar --create --file "$out/$name.tar.gz" --use-compress-program 'gzip -n' \
    --sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner \
    --directory "$staging" "$name"

echo "Packaged Watch Tower $VERSION, which needs glibc $GLIBC_VERSION or later, in $out"
