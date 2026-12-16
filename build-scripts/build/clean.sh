#!/usr/bin/env bash
# Usage: ./build-scripts/build/clean.sh [--yes]   (also: pnpm build:clean)
# Removes the Docker images SONE's build scripts made. Docker's build cache is
# shared with every other project on this machine, so clearing it is asked
# separately.
set -euo pipefail

YES=false
for arg in "$@"; do
    case "$arg" in
        --yes) YES=true ;;
        *) echo "Unknown flag: $arg"; exit 1 ;;
    esac
done

ask() {
    $YES && return 0
    [[ -t 0 ]] || { echo "Not running in a terminal: re-run with --yes." >&2; exit 1; }
    local reply
    read -r -p "$1 [y/N] " reply
    [[ "$reply" == [yY]* ]]
}

if ! docker info >/dev/null 2>&1; then
    echo "Error: Docker isn't installed or isn't running." >&2
    exit 1
fi

mapfile -t IMAGES < <(docker image ls --filter 'reference=sone-*' --format '{{.Repository}}:{{.Tag}}')
if ((${#IMAGES[@]})); then
    echo "SONE's builder images:"
    docker image ls --filter 'reference=sone-*' --format '  {{.Repository}}:{{.Tag}}  {{.Size}}'
    if ask "Remove them?"; then
        docker image rm "${IMAGES[@]}"
    fi
else
    echo "No SONE builder images found."
fi

echo ""
echo "Docker's build cache (shared with all projects on this machine):"
docker system df --format '  {{.Type}}: {{.Size}}' | grep -i 'build cache' || true
if ask "Clear Docker's whole build cache too?"; then
    docker builder prune -f
fi

echo ""
echo "Left in place:"
echo "  base images other projects may use: ubuntu:22.04, fedora:42, opensuse/tumbleweed,"
echo "    archlinux:latest, ghcr.io/pkgforge-dev/archlinux (remove with 'docker image rm <name>')"
echo "  the AppImage's WebKit package: ${XDG_CACHE_HOME:-$HOME/.cache}/sone-build (delete the folder to remove)"
