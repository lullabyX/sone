#!/usr/bin/env bash
# Usage: ./build-scripts/test/appimage.sh [path/to/SONE_*_x86_64.AppImage] [--yes]
# Auto-finds in dist/appimage/. Containers get only Xvfb, dbus, xdotool and a font
# with fontconfig: no GStreamer, WebKitGTK or FUSE, so the bundle and the no-FUSE
# fallback are tested.
set -euo pipefail

cd "$(dirname "$0")/../.."
source build-scripts/test/common.sh
# shellcheck source=../build/preflight.sh
source build-scripts/build/preflight.sh
ARGS=()
for arg in "$@"; do
    if [[ "$arg" == --yes ]]; then export SONE_BUILD_YES=1; else ARGS+=("$arg"); fi
done
set -- ${ARGS[@]+"${ARGS[@]}"}

# ── Find AppImage ─────────────────────────────────────────────────────────────
APPIMAGE="${1:-}"
if [[ -z "$APPIMAGE" ]]; then
    APPIMAGE=$(ls dist/appimage/SONE_*_x86_64.AppImage 2>/dev/null | head -1 || true)
fi

if [[ -z "$APPIMAGE" || ! -f "$APPIMAGE" ]]; then
    echo "ERROR: No AppImage found. Build first or pass path as argument."
    exit 1
fi

APPIMAGE=$(realpath "$APPIMAGE")

# ── Distro definitions ────────────────────────────────────────────────────────
# label|image|install_cmd|info (info = informational, counted as SKIP)
APT="apt-get update && apt-get install -y --no-install-recommends xvfb dbus-x11 xdotool fontconfig fonts-dejavu-core"
DNF="dnf install -y --setopt=install_weak_deps=False xorg-x11-server-Xvfb dbus-x11 xdotool fontconfig dejavu-sans-fonts"
DISTROS=(
    "Fedora 44|fedora:44|$DNF|"
    "Fedora 45|fedora:45|$DNF|"
    "Arch Linux|archlinux:latest|pacman -Syu --noconfirm xorg-server-xvfb dbus xdotool fontconfig ttf-dejavu|"
    "openSUSE TW|opensuse/tumbleweed|zypper --non-interactive install --no-recommends xorg-x11-server-Xvfb dbus-1-daemon dbus-1-tools xdotool fontconfig dejavu-fonts|"
    "Debian 12|debian:12|$APT|"
    "Debian 13|debian:13|$APT|"
    "Ubuntu 22.04|ubuntu:22.04|$APT|"
    "Ubuntu 24.04|ubuntu:24.04|$APT|"
    "Ubuntu 26.04|ubuntu:26.04|$APT|"
    "Alpine (musl)|alpine:latest|apk add --no-cache bash xvfb dbus dbus-x11 xdotool fontconfig font-dejavu|info"
)
mapfile -t IMAGES < <(distro_images "${DISTROS[@]}")
sone_image_preflight "${IMAGES[@]}"

echo "=== SONE AppImage Multi-Distro Test ==="
echo "AppImage: $APPIMAGE"
echo ""
echo "Running smoke tests across ${#DISTROS[@]} distros..."
echo "─────────────────────────────────────────────────"

TEST_SCRIPT=$(mktemp /tmp/sone-test-XXXXXX.sh)
trap 'rm -f "$TEST_SCRIPT"' EXIT
write_appimage_test_script "$TEST_SCRIPT"

RUN_TIMEOUT=300

# ── Run all tests ─────────────────────────────────────────────────────────────
for distro in "${DISTROS[@]}"; do
    IFS='|' read -r label image install_cmd info <<< "$distro"

    if ! docker pull "$image" > /dev/null 2>&1; then
        printf "%-26s %s\n" "$label" "SKIP"
        SKIPPED=$((SKIPPED + 1))
        continue
    fi

    INFORMATIONAL=0
    [[ "$info" == "info" ]] && INFORMATIONAL=1
    run_test "$label" "$image" "$install_cmd" "$TEST_SCRIPT" \
        -v "$APPIMAGE:/appimage/$(basename "$APPIMAGE"):ro"
done
INFORMATIONAL=0

print_summary
