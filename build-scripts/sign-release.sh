#!/usr/bin/env bash
# Checksum and sign release assets for the AppImage self-updater.
#
# One-time key setup:
#   minisign -G -p sone.pub -s ~/.minisign/sone.key
# The public key (second line of sone.pub) goes into src-tauri/src/updater.rs.
# The secret key never enters the repo.
#
# Usage:
#   MINISIGN_KEY=~/.minisign/sone.key ./build-scripts/sign-release.sh <version> <asset>...
# Output: dist/release/ with the assets, SHA256SUMS and SHA256SUMS.minisig
# (trusted comment "sone <version>"). Upload all of it to the GitHub release.
#
# Uses host minisign if installed, otherwise a pinned Alpine container.
set -euo pipefail

ALPINE_IMAGE="alpine:3.24.4@sha256:f59abe656b692d901e184be3445e084786602108599d2a51d229c0f5a48c71bf"
MINISIGN_IMAGE="sone-minisign"
OUTDIR="dist/release"

usage() { echo "usage: MINISIGN_KEY=<secret key> $0 <version> <asset>..." >&2; exit 1; }

[[ $# -ge 2 ]] || usage
VERSION="$1"
shift
KEY="${MINISIGN_KEY:?set MINISIGN_KEY to the minisign secret key path}"
[[ -f "$KEY" ]] || { echo "secret key not found: $KEY" >&2; exit 1; }
KEY="$(realpath "$KEY")"

ASSETS=()
for asset in "$@"; do
    [[ -f "$asset" ]] || { echo "asset not found: $asset" >&2; exit 1; }
    resolved="$(realpath "$asset")"
    first="$(head -c 256 -- "$resolved" | tr -d '\0')"
    if [[ "$resolved" == "$KEY" || "${first%%$'\n'*}" == *"secret key"* ]]; then
        echo "refusing to publish a minisign secret key as a release asset: $asset" >&2
        exit 1
    fi
    ASSETS+=("$resolved")
done

cd "$(dirname "$0")/.."

CONF_VERSION="$(jq -r .version src-tauri/tauri.conf.json)"
if [[ "$VERSION" != "$CONF_VERSION" ]]; then
    echo "version $VERSION does not match src-tauri/tauri.conf.json ($CONF_VERSION)" >&2
    exit 1
fi

NAMES=()
for asset in "${ASSETS[@]}"; do
    [[ "$asset" != "$PWD/$OUTDIR/"* ]] || { echo "asset is inside $OUTDIR, which gets wiped: $asset" >&2; exit 1; }
    name="$(basename "$asset")"
    case "$name" in
        SHA256SUMS | SHA256SUMS.minisig) echo "asset name is reserved: $name" >&2; exit 1 ;;
    esac
    for seen in "${NAMES[@]}"; do
        [[ "$seen" != "$name" ]] || { echo "duplicate asset name: $name" >&2; exit 1; }
    done
    NAMES+=("$name")
done

rm -rf "$OUTDIR"
mkdir -p "$OUTDIR"
cp "${ASSETS[@]}" "$OUTDIR/"
(cd "$OUTDIR" && sha256sum -- "${NAMES[@]}" > SHA256SUMS)

echo "=== SHA256SUMS ==="
cat "$OUTDIR/SHA256SUMS"
echo ""

TRUSTED="sone $VERSION"
if command -v minisign >/dev/null; then
    minisign -S -s "$KEY" -m "$OUTDIR/SHA256SUMS" -t "$TRUSTED"
else
    echo "minisign not installed, using a container"
    printf 'FROM %s\nRUN apk add --no-cache minisign\n' "$ALPINE_IMAGE" \
        | docker build -q -t "$MINISIGN_IMAGE" - >/dev/null
    TTY_ARGS=(-i)
    [[ -t 0 ]] && TTY_ARGS+=(-t)
    docker run --rm "${TTY_ARGS[@]}" --user "$(id -u):$(id -g)" --network none \
        -v "$KEY:/key/sone.key:ro" \
        -v "$PWD/$OUTDIR:/release" \
        "$MINISIGN_IMAGE" \
        minisign -S -s /key/sone.key -m /release/SHA256SUMS -t "$TRUSTED"
fi

echo ""
echo "Signed $OUTDIR/SHA256SUMS with trusted comment \"$TRUSTED\""
ls -l "$OUTDIR"
