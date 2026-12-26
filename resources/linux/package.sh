#!/bin/sh
# Packages target/release/watch-tower for Debian, Fedora, openSUSE and Arch with
# nfpm.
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
for packager in deb rpm archlinux; do
    nfpm package --config resources/linux/nfpm.yaml --packager "$packager" --target "$out"
done
echo "Packaged Watch Tower $VERSION, which needs glibc $GLIBC_VERSION or later, in $out"
