#!/usr/bin/env bash
# Usage: ./build-scripts/test/appimage-update.sh
# End-to-end AppImage self-update rehearsal. Builds AppImage X (the current
# version, compiled against a throwaway minisign key and a local fake release)
# and X+1 (a plain build with the patch version bumped), signs X+1 with
# sign-release.sh, serves it from a container on an internal Docker network,
# then runs X in Fedora with `--self-update-now` and checks the swap and the
# restart into X+1. Unprivileged, no FUSE. Both builds use throwaway copies of
# the working tree; nothing in it is modified.
set -euo pipefail

cd "$(dirname "$0")/../.."
ROOT=$PWD

X=$(jq -r .version src-tauri/tauri.conf.json)
IFS=. read -r MAJOR MINOR PATCH <<< "$X"
X1="$MAJOR.$MINOR.$((PATCH + 1))"
TAG=$$
NET="sone-rehearsal-$TAG"
SERVER="sone-rehearsal-server-$TAG"
RUNNER_IMAGE="sone-rehearsal-fedora"
RELEASE_URL="http://releases:8080/releases/latest"
ALPINE_IMAGE=$(sed -n 's/^ALPINE_IMAGE="\(.*\)"$/\1/p' build-scripts/sign-release.sh)

WORK=$(mktemp -d)
cleanup() {
    docker rm -f "$SERVER" > /dev/null 2>&1 || true
    docker network rm "$NET" > /dev/null 2>&1 || true
    rm -rf "$WORK"
}
trap cleanup EXIT

echo "=== SONE AppImage update rehearsal: $X -> $X1 ==="

copy_tree() {
    mkdir -p "$1"
    git ls-files -z -c -o --exclude-standard --deduplicate \
        | tar --null --ignore-failed-read -T - -cf - 2>/dev/null \
        | tar -xf - -C "$1"
}

echo ""
echo "=== Throwaway signing key ==="
printf 'FROM %s\nRUN apk add --no-cache minisign\n' "$ALPINE_IMAGE" \
    | docker build -q -t sone-minisign - > /dev/null
mkdir -p "$WORK/key"
docker run --rm --user "$(id -u):$(id -g)" --network none -v "$WORK/key:/key" sone-minisign \
    minisign -G -W -p /key/test.pub -s /key/test.key > /dev/null
PUBKEY=$(sed -n 2p "$WORK/key/test.pub")
[[ -n "$PUBKEY" ]] || { echo "ERROR: key generation failed"; exit 1; }

echo ""
echo "=== Build X ($X) with the test release URL and key ==="
copy_tree "$WORK/x"
(cd "$WORK/x" && SONE_UPDATE_REHEARSAL=1 SONE_TEST_RELEASE_URL="$RELEASE_URL" \
    SONE_TEST_RELEASE_PUBKEY="$PUBKEY" ./build-scripts/build/appimage.sh)
X_IMG="$WORK/x/dist/appimage/SONE_${X}_x86_64.AppImage"

echo ""
echo "=== Build X+1 ($X1) as a plain build ==="
copy_tree "$WORK/x1"
jq --arg v "$X1" '.version = $v' "$WORK/x1/src-tauri/tauri.conf.json" > "$WORK/conf.json"
mv "$WORK/conf.json" "$WORK/x1/src-tauri/tauri.conf.json"
sed -i "0,/^version = \"$X\"/s//version = \"$X1\"/" "$WORK/x1/src-tauri/Cargo.toml"
sed -i "/^name = \"sone\"$/{n;s/^version = \"$X\"/version = \"$X1\"/}" "$WORK/x1/src-tauri/Cargo.lock"
(cd "$WORK/x1" && env -u SONE_TEST_RELEASE_URL -u SONE_TEST_RELEASE_PUBKEY \
    -u SONE_UPDATE_REHEARSAL SONE_ALLOW_PLACEHOLDER_KEY=1 ./build-scripts/build/appimage.sh)
X1_NAME="SONE_${X1}_x86_64.AppImage"

echo ""
echo "=== Sign X+1 ==="
(cd "$WORK/x1" && MINISIGN_KEY="$WORK/key/test.key" ./build-scripts/sign-release.sh "$X1" "dist/appimage/$X1_NAME")
rm -rf "$WORK/key"

SRV="$WORK/srv"
mkdir -p "$SRV/releases" "$SRV/download"
for f in "$X1_NAME" SHA256SUMS SHA256SUMS.minisig; do
    ln "$WORK/x1/dist/release/$f" "$SRV/download/$f" 2>/dev/null || cp "$WORK/x1/dist/release/$f" "$SRV/download/$f"
done
asset() { jq -n --arg n "$1" --argjson s "$(stat -c %s "$SRV/download/$1")" \
    '{name: $n, size: $s, state: "uploaded", browser_download_url: ("http://releases:8080/download/" + $n)}'; }
jq -n --arg tag "v$X1" --argjson a "$(asset "$X1_NAME")" --argjson b "$(asset SHA256SUMS)" \
    --argjson c "$(asset SHA256SUMS.minisig)" \
    '{tag_name: $tag, html_url: "http://releases:8080/release", assets: [$a, $b, $c]}' \
    > "$SRV/releases/latest"

echo ""
echo "=== Run X in Fedora 44 ==="
docker build -q -t "$RUNNER_IMAGE" - > /dev/null << 'EOF'
FROM fedora:44
RUN dnf install -y --setopt=install_weak_deps=False xorg-x11-server-Xvfb dbus-x11 xdotool python3 \
    && dnf clean all
EOF
docker network create --internal "$NET" > /dev/null
docker run -d --rm --name "$SERVER" --network "$NET" --network-alias releases \
    -v "$SRV:/srv:ro" "$RUNNER_IMAGE" python3 -m http.server 8080 --directory /srv > /dev/null

cat > "$WORK/inner.sh" << 'TESTEOF'
#!/usr/bin/env bash
set -u
set -m
APP="/apps/SONE_${XV}_x86_64.AppImage"
RECORD="$HOME/.config/sone/appimage-last-version"
LOG=/tmp/app.log
result() { echo "CHECK:$1:$2:$3"; }
same() { [[ -f "$1" && -f "$2" && "$(sha256sum < "$1")" == "$(sha256sum < "$2")" ]]; }

mkdir -p /apps
cp /in/x.AppImage "$APP"
chmod +x "$APP"
[[ -e /dev/fuse ]] && echo "INFO:fuse_device:present" || echo "INFO:fuse_device:absent"

eval "$(dbus-launch --sh-syntax)"
export DBUS_SESSION_BUS_ADDRESS
Xvfb :99 -screen 0 1024x768x24 &
export DISPLAY=:99
sleep 1

mkfifo /tmp/gate
exec 3<> /tmp/gate
"$APP" --self-update-now < /tmp/gate > "$LOG" 2>&1 &
APP_PID=$!

for _ in $(seq 1 360); do
    grep -q '^self-update: ' "$LOG" && break
    kill -0 "$APP_PID" 2>/dev/null || break
    sleep 0.5
done
REPORT=$(grep -m1 '^self-update: ' "$LOG")
[[ "$REPORT" == "self-update: installed $X1V" ]] && r=PASS || r=FAIL
result install_reported "$r" "${REPORT:-none}"
[[ "$(cat "$RECORD" 2>/dev/null)" == "$XV" ]] && r=PASS || r=FAIL
result x_recorded_its_version "$r" "$(cat "$RECORD" 2>/dev/null || echo missing)"
same "$APP" /in/x1.AppImage && r=PASS || r=FAIL
result appimage_is_x1 "$r" "$APP"
same "$APP.previous" /in/x.AppImage && r=PASS || r=FAIL
result previous_is_x "$r" "$APP.previous"

echo >&3

for _ in $(seq 1 360); do
    [[ "$(cat "$RECORD" 2>/dev/null)" == "$X1V" && ! -e "$APP.previous" ]] && break
    kill -0 "$APP_PID" 2>/dev/null || break
    sleep 0.5
done
[[ "$(cat "$RECORD" 2>/dev/null)" == "$X1V" ]] && r=PASS || r=FAIL
result relaunch_runs_x1 "$r" "recorded=$(cat "$RECORD" 2>/dev/null || echo missing)"
[[ ! -e "$APP.previous" ]] && r=PASS || r=FAIL
result previous_cleaned "$r" "$APP.previous"
grep -qF "[updater] removed $APP.previous after updating" "$LOG" && r=PASS || r=FAIL
result active_after_relaunch "$r" "cleanup ran under active_appimage"

WINDOW=FAIL
for _ in $(seq 1 60); do
    xdotool search --name SONE > /dev/null 2>&1 && { WINDOW=PASS; break; }
    sleep 0.5
done
result relaunch_window "$WINDOW" "after restart"
sleep 3
n=$(grep -c '\[updater\] install requested' "$LOG")
kill -0 "$APP_PID" 2>/dev/null && [[ "$n" == 1 ]] && r=PASS || r=FAIL
result x1_ignores_flag "$r" "installs=$n"

kill -TERM -- "-$APP_PID" 2>/dev/null
sleep 1
kill -KILL -- "-$APP_PID" 2>/dev/null
echo "LOG_START"
grep -E 'self-update|\[updater\]|\[render\]|panicked|ERROR' "$LOG" | tail -40
echo "LOG_END"
TESTEOF

OUTPUT=$(timeout 900 docker run --rm --network "$NET" \
    --security-opt seccomp=unconfined \
    -e XV="$X" -e X1V="$X1" \
    -v "$X_IMG:/in/x.AppImage:ro" \
    -v "$WORK/x1/dist/release/$X1_NAME:/in/x1.AppImage:ro" \
    -v "$WORK/inner.sh:/rehearsal.sh:ro" \
    "$RUNNER_IMAGE" bash /rehearsal.sh 2>&1) || true

echo "$OUTPUT" | sed -n '/^LOG_START$/,/^LOG_END$/p' | grep -v '^LOG_\(START\|END\)$' || true
echo ""
echo "$OUTPUT" | grep -E '^(CHECK|INFO):' || true
echo ""
CHECKS=$(echo "$OUTPUT" | grep -c '^CHECK:' || true)
FAILS=$(echo "$OUTPUT" | grep -c '^CHECK:[^:]*:FAIL' || true)
if [[ "$CHECKS" -eq 0 ]]; then
    echo "FAIL: no checks ran"
    echo "$OUTPUT" | tail -40
    exit 1
elif [[ "$FAILS" -gt 0 ]]; then
    echo "FAIL: $FAILS of $CHECKS checks failed"
    exit 1
fi
echo "PASS: $CHECKS checks"
