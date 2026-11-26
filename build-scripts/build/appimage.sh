#!/usr/bin/env bash
# Usage: ./build-scripts/build/appimage.sh [--no-cache]
# Output: ./dist/appimage/SONE_<version>_x86_64.AppImage and .zsync
set -euo pipefail

cd "$(dirname "$0")/../.."

export DOCKER_BUILDKIT=1
IMAGE="sone-appimage-builder"
OUTDIR="dist/appimage"
PINS="build-scripts/build/appimage-pins.env"
DOCKER_ARGS=()

if [[ "${1:-}" == "--no-cache" ]]; then
    DOCKER_ARGS+=(--no-cache)
fi

while IFS='=' read -r key value; do
    [[ -n "$key" ]] && DOCKER_ARGS+=(--build-arg "$key=$value")
done < "$PINS"
# shellcheck source=appimage-pins.env
source "$PINS"

echo "=== Building AppImage in Docker (pinned Arch) ==="
echo ""

docker build "${DOCKER_ARGS[@]}" -f build-scripts/build/Dockerfile.appimage -t "$IMAGE" .

echo ""
echo "Extracting AppImage..."
rm -rf "$OUTDIR"
mkdir -p "$OUTDIR"
CONTAINER=$(docker create "$IMAGE")
docker cp "$CONTAINER:/output/." "$OUTDIR/"
docker rm "$CONTAINER" > /dev/null

APPIMAGE=$(ls "$OUTDIR"/SONE_*_x86_64.AppImage 2>/dev/null | head -1)
if [[ -z "$APPIMAGE" ]]; then
    echo "ERROR: No AppImage found in $OUTDIR after build."
    exit 1
fi
NAME=$(basename "$APPIMAGE")

echo ""
echo "=== Build checks (bare pinned Arch, no GStreamer or WebKitGTK) ==="
docker run --rm -v "$PWD/$OUTDIR:/out:ro" -e NAME="$NAME" \
    "ghcr.io/pkgforge-dev/archlinux@$ARCH_IMAGE_DIGEST" bash -c '
set -uo pipefail
FAILED=0
result() { if [[ "$2" == 0 ]]; then echo "CHECK:$1:PASS"; else echo "CHECK:$1:FAIL"; FAILED=1; fi; }

cd /tmp
cp "/out/$NAME" ./app.AppImage
./app.AppImage --appimage-extract > /dev/null
ROOT=$(cd squashfs-root && pwd -P)

leaks=$(find "$ROOT" \( -name "libnvidia*" -o -name "libcuda*" -o -name "libnvcuvid*" \))
[[ -n "$leaks" ]] && echo "$leaks"
result nvidia_free "$([[ -z "$leaks" ]]; echo $?)"

LD="$(echo "$ROOT"/shared/lib/ld-linux*.so*)"
LIBPATH=$(sed "s|^+|$ROOT/shared/lib|" "$ROOT/shared/lib/lib.path" | paste -sd:)
bad=0
while IFS= read -r -d "" f; do
    head -c 4 "$f" | grep -q ELF || continue
    out=$("$LD" --library-path "$LIBPATH" --list "$f" 2>&1) || true
    while read -r line; do
        case "$line" in
            *"not found"*|*"error while loading"*) echo "unresolved: $f: $line"; bad=1 ;;
            *"=> /"*) p=${line#*=> }; p=${p%% (*}
                [[ "$p" == "$ROOT"/* ]] || { echo "host leak: $f: $line"; bad=1; } ;;
        esac
    done <<< "$out"
done < <(find "$ROOT" -type f -print0)
result no_host_leak "$bad"

helpers=0
for h in WebKitWebProcess WebKitNetworkProcess; do
    [[ -n "$(find "$ROOT" -name "$h" -print -quit)" ]] || { echo "missing $h"; helpers=1; }
done
result webkit_helpers "$helpers"

selfcheck=$(APPIMAGE_EXTRACT_AND_RUN=1 HOME=/tmp/home ./app.AppImage --gst-selfcheck 2>&1)
status=$?
echo "$selfcheck"
result gst_selfcheck "$status"

expected="gh-releases-zsync|lullabyX|sone|latest|SONE_*_x86_64.AppImage.zsync"
upinfo=$(./app.AppImage --appimage-updateinformation 2>&1)
zs=1
[[ -s "/out/$NAME.zsync" && "$upinfo" == "$expected" ]] && zs=0
[[ "$zs" == 0 ]] || echo "update info: $upinfo"
result zsync_present "$zs"

exit "$FAILED"
'

echo ""
echo "=== Build complete ==="
ls -lh "$OUTDIR"
