#!/usr/bin/env bash
# Usage: [SONE_ALLOW_PLACEHOLDER_KEY=1] ./build-scripts/build/appimage.sh [--no-cache] [--yes]
# Output: ./dist/appimage/SONE_<version>_x86_64.AppImage and .zsync
set -euo pipefail

cd "$(dirname "$0")/../.."

# shellcheck source=preflight.sh
source build-scripts/build/preflight.sh
ARGS=()
for arg in "$@"; do
    if [[ "$arg" == --yes ]]; then export SONE_BUILD_YES=1; else ARGS+=("$arg"); fi
done
set -- ${ARGS[@]+"${ARGS[@]}"}
sone_preflight appimage

export DOCKER_BUILDKIT=1
IMAGE="sone-appimage-builder"
OUTDIR="dist/appimage"
PINS="build-scripts/build/appimage-pins.env"
DOCKER_ARGS=()

if [[ "${1:-}" == "--no-cache" ]]; then
    DOCKER_ARGS+=(--no-cache)
fi

if [[ -n "${SONE_TEST_RELEASE_URL:-}${SONE_TEST_RELEASE_PUBKEY:-}" ]]; then
    if [[ "${SONE_UPDATE_REHEARSAL:-}" != 1 ]]; then
        echo "ERROR: SONE_TEST_RELEASE_URL/SONE_TEST_RELEASE_PUBKEY are set; refusing to build a release AppImage with test update overrides." >&2
        exit 1
    fi
    IMAGE+="-rehearsal"
    DOCKER_ARGS+=(--build-arg "SONE_TEST_RELEASE_URL=${SONE_TEST_RELEASE_URL:-}"
                  --build-arg "SONE_TEST_RELEASE_PUBKEY=${SONE_TEST_RELEASE_PUBKEY:-}")
fi

if grep -q '^pub const RELEASE_PUBKEY: &str = "RELEASE_PUBKEY_NOT_CONFIGURED";' src-tauri/src/updater.rs; then
    if [[ -n "${SONE_TEST_RELEASE_PUBKEY:-}" ]]; then
        echo "Release key is still the placeholder; this rehearsal build carries the test key instead."
    elif [[ "${SONE_ALLOW_PLACEHOLDER_KEY:-}" == 1 ]]; then
        echo "WARNING: building with the placeholder release key (SONE_ALLOW_PLACEHOLDER_KEY=1); this AppImage cannot self-update."
    else
        cat >&2 <<'EOF'
ERROR: the AppImage's release signing key isn't set up yet (RELEASE_PUBKEY in
src-tauri/src/updater.rs is still the placeholder), so it couldn't verify updates.

  For a local test build that won't self-update:
    SONE_ALLOW_PLACEHOLDER_KEY=1 pnpm build        (or ... ./build-scripts/build/appimage.sh)

  To set up the real key (once):
    minisign -G -p sone.pub -s ~/.minisign/sone.key
    then put the second line of sone.pub into RELEASE_PUBKEY and commit it.
    Back up ~/.minisign/sone.key and never commit it.
EOF
        exit 1
    fi
fi

while IFS='=' read -r key value; do
    [[ -n "$key" ]] && DOCKER_ARGS+=(--build-arg "$key=$value")
done < "$PINS"
# shellcheck source=appimage-pins.env
source "$PINS"

# The bundled WebKitGTK is SONE's own build (webkit.sh), never the snapshot's.
WEBKIT_DIR="${SONE_WEBKIT_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/sone-build/webkit}/pkg"
if [[ -z "${WEBKIT_PKG:-}" || -z "${WEBKIT_PKG_SHA256:-}" ]] \
    || ! echo "$WEBKIT_PKG_SHA256  $WEBKIT_DIR/$WEBKIT_PKG" | sha256sum -c --status - 2>/dev/null; then
    echo "ERROR: the patched WebKitGTK package ${WEBKIT_PKG:-(not pinned)} is missing from $WEBKIT_DIR or does not match WEBKIT_PKG_SHA256 in $PINS." >&2
    echo "       Build it first: ./build-scripts/build/webkit.sh" >&2
    exit 1
fi
if [[ "${WEBKIT_PKG_ARCHIVE_DATE:-}" != "$ARCH_ARCHIVE_DATE" ]]; then
    echo "ERROR: $WEBKIT_PKG was built against Arch archive ${WEBKIT_PKG_ARCHIVE_DATE:-(unknown)}, the AppImage uses $ARCH_ARCHIVE_DATE." >&2
    echo "       Rebuild it: ./build-scripts/build/webkit.sh --force" >&2
    exit 1
fi
WEBKIT_VERSION=${WEBKIT_PKG#webkit2gtk-4.1-}
WEBKIT_VERSION=${WEBKIT_VERSION%%+*}
DOCKER_ARGS+=(--build-context "webkit=$WEBKIT_DIR")

echo "=== Building AppImage in Docker (pinned Arch) ==="
echo ""

docker build "${DOCKER_ARGS[@]}" -f build-scripts/build/Dockerfile.appimage -t "$IMAGE" .

echo ""
echo "Extracting AppImage..."
STAGING="$OUTDIR.staging"
FAILED_DIR="$OUTDIR.failed"
rm -rf "$STAGING" "$FAILED_DIR"
mkdir -p "$STAGING"
CONTAINER=$(docker create "$IMAGE")
docker cp "$CONTAINER:/output/." "$STAGING/"
docker rm "$CONTAINER" > /dev/null

APPIMAGE=$(ls "$STAGING"/SONE_*_x86_64.AppImage 2>/dev/null | head -1)
if [[ -z "$APPIMAGE" ]]; then
    echo "ERROR: No AppImage found in $STAGING after build."
    rm -rf "$STAGING"
    exit 1
fi
NAME=$(basename "$APPIMAGE")

echo ""
echo "=== Build checks (bare pinned Arch, no GStreamer or WebKitGTK) ==="
CHECKS_RC=0
docker run --rm -v "$PWD/$STAGING:/out:ro" -e NAME="$NAME" -e WEBKIT_VERSION="$WEBKIT_VERSION" \
    "ghcr.io/pkgforge-dev/archlinux@$ARCH_IMAGE_DIGEST" bash -c '
set -uo pipefail
FAILED=0
result() { if [[ "$2" == 0 ]]; then echo "CHECK:$1:PASS"; else echo "CHECK:$1:FAIL"; FAILED=1; fi; }

cd /tmp
cp "/out/$NAME" ./app.AppImage
./app.AppImage --appimage-extract > /dev/null || { echo "extraction failed"; exit 1; }
[[ -d squashfs-root ]] || { echo "squashfs-root missing"; exit 1; }
ROOT=$(cd squashfs-root && pwd -P)

nv=0
leaks=$(find "$ROOT" \( -name "libnvidia*" -o -name "libcuda*" -o -name "libnvcuvid*" \)) || nv=1
[[ -n "$leaks" ]] && { echo "$leaks"; nv=1; }
result nvidia_free "$nv"

loaders=("$ROOT"/shared/lib/ld-linux*.so*)
LD=${loaders[0]}
bad=0
dynamic=0
if [[ ${#loaders[@]} -ne 1 || ! -x "$LD" || ! -f "$ROOT/shared/lib/lib.path" ]]; then
    echo "loader or lib.path missing: ${loaders[*]}"
    bad=1
else
    LIBPATH=$(sed "s|^+|$ROOT/shared/lib|" "$ROOT/shared/lib/lib.path" | paste -sd:)
    while IFS= read -r -d "" f; do
        head -c 4 "$f" | grep -q ELF || continue
        "$LD" --verify "$f" > /dev/null 2>&1
        case $? in
            1) continue ;;
            0|2) ;;
            *) echo "loader cannot inspect: $f"; bad=1; continue ;;
        esac
        dynamic=$((dynamic + 1))
        if ! out=$("$LD" --library-path "$LIBPATH" --list "$f" 2>&1); then
            echo "unresolved: $f: $out"
            bad=1
            continue
        fi
        while read -r line; do
            case "$line" in
                *"not found"*) echo "unresolved: $f: $line"; bad=1 ;;
                *"=> /"*) p=${line#*=> }; p=${p%% (*}
                    [[ "$p" == "$ROOT"/* ]] || { echo "host leak: $f: $line"; bad=1; } ;;
            esac
        done <<< "$out"
    done < <(find "$ROOT" -type f -print0)
    [[ $dynamic -gt 0 ]] || { echo "no dynamic ELFs inspected"; bad=1; }
fi
result no_host_leak "$bad"

helpers=0
for h in WebKitWebProcess WebKitNetworkProcess; do
    [[ -n "$(find "$ROOT" -name "$h" -print -quit)" ]] || { echo "missing $h"; helpers=1; }
done
result webkit_helpers "$helpers"

wk=0
hook="$ROOT/bin/01-path-mapping-hardcoded.hook"
tmp_lib=$(sed -n "s/^_tmp_lib=//p" "$hook" 2>/dev/null)
wklib=$(find "$ROOT" -name "libwebkit2gtk-4.1.so.*" -type f -print -quit)
if [[ -z "$wklib" ]]; then
    echo "libwebkit2gtk-4.1 missing"
    wk=1
else
    wkpaths=$(grep -aoE "/(usr/(local/)?lib(exec|64)?|tmp/[A-Za-z0-9_=-]+)/webkit2gtk-4\.1" "$wklib" | sort -u)
    echo "webkit helper dirs:" $wkpaths
    host=$(grep -v "^/tmp/" <<< "$wkpaths")
    [[ -z "$host" ]] || { echo "unpatched host path: $host"; wk=1; }
    if [[ -z "$tmp_lib" ]] || ! grep -qxF "/tmp/$tmp_lib/webkit2gtk-4.1" <<< "$wkpaths"; then
        echo "helper dir is not the one the path-mapping hook links (_tmp_lib=${tmp_lib:-unset})"
        wk=1
    fi
    for h in WebKitWebProcess WebKitNetworkProcess; do
        [[ -x "$ROOT/lib/webkit2gtk-4.1/$h" ]] || { echo "missing lib/webkit2gtk-4.1/$h"; wk=1; }
    done
fi
result webkit_paths "$wk"

# The bundled WebKitGTK must be the patched build: its version, an import only
# the bug 324546 backport adds (stock 2.54.3 and 2.54.4 never call it), and the
# variable only the bug 199376 backport reads.
wp=1
if [[ -n "$wklib" ]]; then
    ver=""
    for part in major minor micro; do
        addr=$(objdump -T "$wklib" | awk -v s="webkit_get_${part}_version" "\$NF == s { print \$1 }")
        n=""
        [[ -n "$addr" ]] && n=$(objdump -d --start-address="0x$addr" --stop-address=$((0x$addr + 16)) "$wklib" \
            | grep -oE "mov +\\\$0x[0-9a-f]+,%eax" | head -n 1 | grep -oE "0x[0-9a-f]+")
        ver+="$((${n:-0}))."
    done
    ver=${ver%.}
    echo "bundled WebKitGTK: $ver (expected $WEBKIT_VERSION)"
    imports=$(nm -D --undefined-only "$wklib")
    if grep -qw gtk_widget_queue_draw_area <<< "$imports"; then
        damage=yes
    else
        damage=no
    fi
    echo "bug 324546 backport (gtk_widget_queue_draw_area import): $damage"
    timer=no
    grep -qa SONE_VBLANK_TIMER_MAX_FPS "$wklib" && timer=yes
    echo "bug 199376 backport (SONE_VBLANK_TIMER_MAX_FPS): $timer"
    [[ "$ver" == "$WEBKIT_VERSION" && "$damage" == yes && "$timer" == yes ]] && wp=0
fi
result webkit_patched "$wp"

fc=1
fonts_conf="$ROOT/etc/fonts/sone-fonts.conf"
if [[ -f "$fonts_conf" ]]; then
    cachedirs=$(grep -oE "<cachedir[^>]*>[^<]*</cachedir>|<cachedir[^>]*/>" "$fonts_conf")
    echo "font cachedirs:" $cachedirs
    [[ "$cachedirs" == "<cachedir prefix=\"xdg\">sone/fontconfig</cachedir>" ]] \
        && [[ $(grep -o "<cachedir" "$fonts_conf" | wc -l) == 1 ]] && fc=0
else
    echo "missing etc/fonts/sone-fonts.conf"
fi
result fontconfig_private "$fc"

selfcheck=$(APPIMAGE_EXTRACT_AND_RUN=1 HOME=/tmp/home ./app.AppImage --gst-selfcheck 2>&1)
status=$?
echo "$selfcheck"
result gst_selfcheck "$status"

playcheck=$(APPIMAGE_EXTRACT_AND_RUN=1 HOME=/tmp/home ./app.AppImage --gst-playcheck 2>&1)
status=$?
echo "$playcheck"
result gst_playcheck "$status"

# SONE finds it through PATH, which AppRun starts with bin/. Without it, all
# outputs share one equalizer setting.
status=1
if [[ -x "$ROOT/bin/pactl" ]]; then
    APPIMAGE_EXTRACT_AND_RUN=1 HOME=/tmp/home ./app.AppImage pactl --version
    status=$?
else
    echo "missing bin/pactl"
fi
result pactl_runs "$status"

expected="gh-releases-zsync|lullabyX|sone|latest|SONE_*_x86_64.AppImage.zsync"
upinfo=$(./app.AppImage --appimage-updateinformation 2>&1)
zs=1
[[ -s "/out/$NAME.zsync" && "$upinfo" == "$expected" ]] && zs=0
[[ "$zs" == 0 ]] || echo "update info: $upinfo"
result zsync_present "$zs"

exit "$FAILED"
' || CHECKS_RC=$?

if [[ "$CHECKS_RC" != 0 ]]; then
    mv "$STAGING" "$FAILED_DIR"
    echo ""
    echo "ERROR: build checks failed; the AppImage was moved to $FAILED_DIR, not $OUTDIR." >&2
    exit 1
fi

rm -rf "$OUTDIR"
mv "$STAGING" "$OUTDIR"

echo ""
echo "=== Build complete ==="
ls -lh "$OUTDIR"
