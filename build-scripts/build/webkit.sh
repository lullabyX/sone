#!/usr/bin/env bash
# Usage: ./build-scripts/build/webkit.sh [--force] [--yes]
# Builds the AppImage's webkit2gtk-4.1: Arch's PKGBUILD plus the backports of
# WebKit bugs 324546 and 199376 (build-scripts/build/patches/), in the same
# pinned Arch image and archive date as appimage.sh. Caches the package outside
# git and pins its sha256 in appimage-pins.env. Takes about 20 minutes on 16 jobs.
#
# Env: SONE_WEBKIT_CACHE (default ~/.cache/sone-build/webkit),
#      SONE_WEBKIT_JOBS (default 16), SONE_WEBKIT_MEMORY (default 44g).
set -euo pipefail

cd "$(dirname "$0")/../.."

# shellcheck source=preflight.sh
source build-scripts/build/preflight.sh
ARGS=()
for arg in "$@"; do
    if [[ "$arg" == --yes ]]; then export SONE_BUILD_YES=1; else ARGS+=("$arg"); fi
done
set -- ${ARGS[@]+"${ARGS[@]}"}

export DOCKER_BUILDKIT=1
IMAGE="sone-webkit-builder"
PINS="build-scripts/build/appimage-pins.env"
RECIPE="build-scripts/build/webkit"
PATCHES=(build-scripts/build/patches/webkitgtk-*.patch)
CACHE="${SONE_WEBKIT_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/sone-build/webkit}"
JOBS="${SONE_WEBKIT_JOBS:-16}"
MEMORY="${SONE_WEBKIT_MEMORY:-44g}"

# shellcheck source=appimage-pins.env
source "$PINS"
# shellcheck disable=SC1091,SC2154
PKGVER=$(source "$RECIPE/PKGBUILD" && echo "$pkgver-$pkgrel")
PKG="webkit2gtk-4.1-$PKGVER-x86_64.pkg.tar.zst"

if [[ "${1:-}" != "--force" && -f "$CACHE/pkg/$PKG" && "${WEBKIT_PKG:-}" == "$PKG" ]] \
    && echo "${WEBKIT_PKG_SHA256:-}  $CACHE/pkg/$PKG" | sha256sum -c --status -; then
    echo "$PKG is cached and matches the pin; nothing to do (--force rebuilds)."
    exit 0
fi

sone_preflight webkit
echo "=== Building $PKG (Arch archive $ARCH_ARCHIVE_DATE, $JOBS jobs) ==="
docker build --build-arg "ARCH_IMAGE_DIGEST=$ARCH_IMAGE_DIGEST" \
    --build-arg "ARCH_ARCHIVE_DATE=$ARCH_ARCHIVE_DATE" \
    -f build-scripts/build/Dockerfile.webkit -t "$IMAGE" "$RECIPE"

mkdir -p "$CACHE"/{src,ccache,pkg}
rm -rf "$CACHE/work"
mkdir -p "$CACHE/work/startdir" "$CACHE/work/out"
cp "$RECIPE/PKGBUILD" "${PATCHES[@]}" "$CACHE/work/startdir/"
cp -r "$RECIPE/keys" "$CACHE/work/keys"

START=$(date +%s)
docker run --rm --user "$(id -u):$(id -g)" --memory "$MEMORY" \
    -e HOME=/tmp/home -e CCACHE_DIR=/cache/ccache -e CCACHE_MAXSIZE=30G \
    -e SRCDEST=/cache/src -e BUILDDIR=/cache/work/build -e PKGDEST=/cache/work/out \
    -e CMAKE_BUILD_PARALLEL_LEVEL="$JOBS" \
    -v "$CACHE:/cache" -w /cache/work/startdir "$IMAGE" bash -c '
set -euo pipefail
mkdir -p "$HOME/.config/pacman"
echo "BUILDENV=(!distcc color ccache check !sign)" > "$HOME/.config/pacman/makepkg.conf"
gpg --batch --quiet --import /cache/work/keys/*.asc
nice -n 10 makepkg --noconfirm --cleanbuild
ccache --show-stats | head -n 12
'
echo "Build took $(( ($(date +%s) - START) / 60 )) min"

[[ -f "$CACHE/work/out/$PKG" ]] || { echo "ERROR: $PKG was not produced." >&2; exit 1; }
find "$CACHE/pkg" -name '*.pkg.tar.zst' -delete
mv "$CACHE/work/out/$PKG" "$CACHE/pkg/$PKG"
rm -rf "$CACHE/work"
SHA=$(sha256sum "$CACHE/pkg/$PKG" | cut -d' ' -f1)

set_pin() {
    if grep -q "^$1=" "$PINS"; then
        sed -i "s|^$1=.*|$1=$2|" "$PINS"
    else
        echo "$1=$2" >> "$PINS"
    fi
}
set_pin WEBKIT_PKG "$PKG"
set_pin WEBKIT_PKG_SHA256 "$SHA"
set_pin WEBKIT_PKG_ARCHIVE_DATE "$ARCH_ARCHIVE_DATE"

echo ""
echo "=== Cached $CACHE/pkg/$PKG ==="
echo "sha256 $SHA, pinned in $PINS"
