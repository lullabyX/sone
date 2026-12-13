# Sourced by the build scripts. Before a format's first build it says what
# Docker will download and how much disk that takes, and asks first. Builds
# whose builder images already exist go straight through, as do --yes and
# SONE_BUILD_YES=1.

declare -A SONE_FORMAT_IMAGE=(
    [deb]=sone-deb-builder
    [rpm-fedora]=sone-rpm-builder
    [rpm-opensuse]=sone-rpm-opensuse-builder
    [pacman]=sone-pacman-builder
    [appimage]=sone-appimage-builder
    [webkit]=sone-webkit-builder
)
declare -A SONE_FORMAT_BASE=(
    [deb]="ubuntu:22.04 (Docker Hub, official image)"
    [rpm-fedora]="fedora:42 (Docker Hub, official image)"
    [rpm-opensuse]="opensuse/tumbleweed (Docker Hub, official image)"
    [pacman]="archlinux:latest (Docker Hub, official image)"
    [appimage]="ghcr.io/pkgforge-dev/archlinux, pinned by digest (GitHub Container Registry)"
    [webkit]="ghcr.io/pkgforge-dev/archlinux, pinned by digest (GitHub Container Registry)"
)
# Builder image sizes measured 2026-12-13, in GB.
declare -A SONE_FORMAT_GB=(
    [deb]=2.7 [rpm-fedora]=3.1 [rpm-opensuse]=3.1 [pacman]=3.9 [appimage]=4.6 [webkit]=2.8
)

sone_docker_check() {
    if ! command -v docker >/dev/null 2>&1; then
        echo "Error: SONE's packages are built inside Docker, which isn't installed." >&2
        echo "Install it: https://docs.docker.com/engine/install/" >&2
        exit 1
    fi
    if ! docker info >/dev/null 2>&1; then
        echo "Error: Docker isn't running, or your user can't use it." >&2
        echo "Start it (e.g. 'sudo systemctl start docker') and check your user is in the 'docker' group." >&2
        exit 1
    fi
}

sone_ask() {
    if [[ ! -t 0 ]]; then
        echo "Not running in a terminal: re-run with --yes to allow the download." >&2
        exit 1
    fi
    local reply
    read -r -p "Continue? [y/N] " reply
    if [[ "$reply" != [yY]* ]]; then
        echo "Cancelled." >&2
        exit 1
    fi
    export SONE_BUILD_YES=1
}

sone_preflight() {
    sone_docker_check
    local missing=() format
    for format in "$@"; do
        docker image inspect "${SONE_FORMAT_IMAGE[$format]}" >/dev/null 2>&1 || missing+=("$format")
    done
    ((${#missing[@]})) || return 0
    [[ "${SONE_BUILD_YES:-}" == 1 ]] && return 0

    local total
    total=$(for format in "${missing[@]}"; do echo "${SONE_FORMAT_GB[$format]}"; done | awk '{s += $1} END {printf "%.0f", s}')
    {
        echo ""
        echo "SONE builds its packages inside Docker, so they don't depend on what's installed"
        echo "on this machine. This is the first build of: ${missing[*]}. Docker will download:"
        echo ""
        for format in "${missing[@]}"; do
            printf "  %-13s %s\n" "$format" "${SONE_FORMAT_BASE[$format]}"
        done
        echo ""
        echo "plus the distro packages, Rust crates and npm packages the build needs, and keep"
        echo "a builder image per format: about $total GB of disk in total. Later builds reuse it."
        echo ""
        echo "  Remove it all again:   pnpm build:clean"
        echo "  Build one format only: ./build-scripts/build/deb.sh (or rpm.sh, pacman.sh, appimage.sh)"
        echo ""
    } >&2
    sone_ask
}

# For the package tests: asks before pulling distro images that aren't on this
# machine yet. With SONE_TEST_LIST_IMAGES=1 it only lists them on fd 3 (for
# test/all.sh, which asks once for every test it runs in parallel) and exits.
sone_image_preflight() {
    if [[ "${SONE_TEST_LIST_IMAGES:-}" == 1 ]]; then
        printf '%s\n' "$@" >&3
        exit 0
    fi
    sone_docker_check
    local missing=() image
    for image in "$@"; do
        docker image inspect "$image" >/dev/null 2>&1 || missing+=("$image")
    done
    ((${#missing[@]})) || return 0
    [[ "${SONE_BUILD_YES:-}" == 1 ]] && return 0
    {
        echo ""
        echo "The package tests install SONE in clean containers of each target distro."
        echo "These official distro images (Docker Hub) aren't on this machine yet and will be"
        echo "downloaded, about 0.1-0.4 GB each:"
        echo ""
        printf "  %s\n" "${missing[@]}"
        echo ""
        echo "Docker keeps them for later runs; each run also pulls their updates. The test"
        echo "containers themselves are removed when they finish."
        echo "Remove the images again with: docker image rm <name>"
        echo ""
    } >&2
    sone_ask
}
