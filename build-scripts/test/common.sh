#!/usr/bin/env bash
# Shared test infrastructure for SONE package testing.
# Source this file from individual test scripts.
#
# Required by caller before sourcing:
#   APP_CMD  — command to launch SONE inside the container (native: "/usr/bin/sone");
#              write_appimage_test_script runs /appimage/*.AppImage itself
#
# Provides:
#   write_test_script()  — writes the inner test script to $TEST_SCRIPT
#   run_test()           — runs a single distro test container
#   print_summary()      — prints pass/fail/skip summary, exits 1 on failures
#
# Caller manages: DISTROS array, PASSED/FAILED/SKIPPED/FAIL_DETAILS globals
# Optional: RUN_TIMEOUT (seconds, default 180); INFORMATIONAL=1 during a
#           run_test call reports its result but counts it as SKIP

PASSED=0
FAILED=0
SKIPPED=0
FAIL_DETAILS=""
SKIP_NOTES=""

# Write the inner test script that runs inside each container.
# Args: $1 = path to write, $2 = app launch command
write_test_script() {
    local script_path="$1"
    local app_cmd="$2"

    cat > "$script_path" << TESTEOF
#!/usr/bin/env bash
set -e

# ldd check
LDD_OUTPUT=\$(ldd /usr/bin/sone 2>&1 || true)
if echo "\$LDD_OUTPUT" | grep -q "not found"; then
    echo "LDD_MISSING:"
    echo "\$LDD_OUTPUT" | grep "not found"
    echo "LDD_END"
fi

# Start dbus session
eval \$(dbus-launch --sh-syntax)
export DBUS_SESSION_BUS_ADDRESS

# Start Xvfb
Xvfb :99 -screen 0 1024x768x24 &
XVFB_PID=\$!
export DISPLAY=:99
sleep 1

# Start app in background with debug logging
RUST_LOG=debug $app_cmd 2>/tmp/stderr.log &
APP_PID=\$!

# ── Poll for window (up to 15s) ──────────────────────────────────────────────
WINDOW_FOUND=0
for i in \$(seq 1 30); do
    if ! kill -0 \$APP_PID 2>/dev/null; then
        break
    fi
    if xdotool search --name "SONE" > /dev/null 2>&1; then
        WINDOW_FOUND=1
        break
    fi
    sleep 0.5
done

# Settle time for subsystems to initialize
if [[ \$WINDOW_FOUND -eq 1 ]]; then
    sleep 2
fi

# ── Run checks ───────────────────────────────────────────────────────────────
STDERR_CONTENT=""
if [[ -f /tmp/stderr.log ]]; then
    STDERR_CONTENT=\$(cat /tmp/stderr.log 2>/dev/null || true)
fi

# Check 1: window_created
if [[ \$WINDOW_FOUND -eq 1 ]]; then
    echo "CHECK:window_created:PASS:window_found"
elif ! kill -0 \$APP_PID 2>/dev/null; then
    echo "CHECK:window_created:FAIL:app_crashed_before_window"
else
    echo "CHECK:window_created:FAIL:no_window_within_15s"
fi

# Check 2: mpris_registered
APP_ALIVE=0
kill -0 \$APP_PID 2>/dev/null && APP_ALIVE=1
if [[ \$APP_ALIVE -eq 1 ]]; then
    DBUS_NAMES=\$(dbus-send --session --dest=org.freedesktop.DBus --type=method_call \
        --print-reply /org/freedesktop/DBus org.freedesktop.DBus.ListNames 2>/dev/null || true)
    if echo "\$DBUS_NAMES" | grep -q "org.mpris.MediaPlayer2.io.github.lullabyX.sone"; then
        echo "CHECK:mpris_registered:PASS:on_bus"
    elif echo "\$STDERR_CONTENT" | grep -q "MPRIS D-Bus server started"; then
        echo "CHECK:mpris_registered:WARN:started_different_bus"
    else
        echo "CHECK:mpris_registered:FAIL:not_on_bus"
    fi
else
    if echo "\$STDERR_CONTENT" | grep -q "MPRIS D-Bus server started"; then
        echo "CHECK:mpris_registered:WARN:started_then_crashed"
    else
        echo "CHECK:mpris_registered:FAIL:no_mpris_evidence"
    fi
fi

# Check 3: gstreamer_init
if echo "\$STDERR_CONTENT" | grep -q "DeviceMonitor found"; then
    echo "CHECK:gstreamer_init:PASS:device_monitor_ok"
elif echo "\$STDERR_CONTENT" | grep -qi "gstreamer.*error\|gst_init.*failed"; then
    echo "CHECK:gstreamer_init:FAIL:init_error"
elif echo "\$STDERR_CONTENT" | grep -qi "GStreamer"; then
    echo "CHECK:gstreamer_init:PASS:gst_loaded"
else
    echo "CHECK:gstreamer_init:WARN:no_gst_log_found"
fi

# Check 4: config_dir
if [[ -d "\$HOME/.config/sone" ]]; then
    echo "CHECK:config_dir:PASS:dir_exists"
else
    echo "CHECK:config_dir:FAIL:dir_missing"
fi

# Check 5: crypto_init
if [[ -f "\$HOME/.config/sone/sone.key" ]]; then
    echo "CHECK:crypto_init:PASS:key_file_exists"
elif echo "\$STDERR_CONTENT" | grep -qi "crypto.*error\|key.*error\|encryption.*fail"; then
    echo "CHECK:crypto_init:FAIL:crypto_error_in_log"
elif echo "\$STDERR_CONTENT" | grep -qi "crypto\|encrypt\|master.key\|sone\.key"; then
    echo "CHECK:crypto_init:PASS:crypto_log_found"
else
    echo "CHECK:crypto_init:WARN:no_crypto_evidence"
fi

# Check 6: no_crash
if kill -0 \$APP_PID 2>/dev/null; then
    echo "CHECK:no_crash:PASS:app_running"
else
    echo "CHECK:no_crash:FAIL:app_died"
fi

# Kill app
kill \$APP_PID 2>/dev/null || true
wait \$APP_PID 2>/dev/null || true
kill \$XVFB_PID 2>/dev/null || true

# Output stderr tail for diagnostics
if [[ -f /tmp/stderr.log ]]; then
    echo "STDERR_START"
    tail -30 /tmp/stderr.log
    echo "STDERR_END"
fi
TESTEOF
    chmod +x "$script_path"
}

# Write the AppImage test script. Runs the AppImage directly, so without
# /dev/fuse the runtime's extract-and-run fallback is what gets exercised.
# Args: $1 = path to write
write_appimage_test_script() {
    local script_path="$1"

    cat > "$script_path" << 'TESTEOF'
#!/usr/bin/env bash
set -e
set -m
shopt -s nullglob

apps=(/appimage/*.AppImage)
[[ ${#apps[@]} -eq 1 ]] || { echo "expected one AppImage in /appimage"; exit 1; }
APP=${apps[0]}
NAME=$(basename "$APP")

stop_app() {
    kill -TERM -- "-$1" 2>/dev/null || true
    sleep 1
    kill -KILL -- "-$1" 2>/dev/null || true
    wait "$1" 2>/dev/null || true
}

SHARED_FONT_CACHES=("$HOME/.cache/fontconfig" "$HOME/.cache/AppImage-Cache/fontconfig")
font_cache_listing() {
    local d entries
    for d in "${SHARED_FONT_CACHES[@]}"; do
        echo "== $d"
        entries=("$d"/* "$d"/.[!.]* "$d"/..?*)
        if [[ -d "$d" && ${#entries[@]} -gt 0 ]]; then
            stat -c '%n|%F|%s|%Y|%N' "${entries[@]}" | sort
        else
            echo missing
        fi
    done
}
FONT_SEED=ok
# Root could write the system font caches, which a normal user's fontconfig never does
for d in /var/cache/fontconfig /usr/lib/fontconfig/cache; do
    { rm -rf "$d" && mkdir -p "${d%/*}" && ln -s /dev/null/unwritable "$d"; } 2>/dev/null \
        || FONT_SEED=system_cache_writable
done
for d in "${SHARED_FONT_CACHES[@]}"; do
    { mkdir -p "$d" && echo sentinel > "$d/sone-test-sentinel"; } 2>/dev/null || FONT_SEED=seed_failed
done
FONT_CACHES_BEFORE=$(font_cache_listing)
[[ $(grep -c "/sone-test-sentinel|regular" <<< "$FONT_CACHES_BEFORE") == 2 ]] || FONT_SEED=listing_failed

[[ -e /dev/fuse ]] && echo "INFO:fuse_device:present" || echo "INFO:fuse_device:absent"
media=(/lib*/libgstreamer-1.0.so* /usr/lib*/libgstreamer-1.0.so* /usr/lib*/*/libgstreamer-1.0.so*
       /lib*/libwebkit2gtk-4.1.so* /usr/lib*/libwebkit2gtk-4.1.so* /usr/lib*/*/libwebkit2gtk-4.1.so*)
media_list="${media[*]}"
echo "INFO:host_media_libs:${media_list:-none}"

set +e
SELFCHECK=$("$APP" --gst-selfcheck 2>&1)
SELFCHECK_RC=$?
set -e
GST_VERSION=$(echo "$SELFCHECK" | grep '^gst ' || true)
if [[ $SELFCHECK_RC -eq 0 ]]; then
    echo "CHECK:gst_selfcheck:PASS:${GST_VERSION:-ok}"
else
    echo "CHECK:gst_selfcheck:FAIL:exit_$SELFCHECK_RC"
fi

set +e
PLAYCHECK=$("$APP" --gst-playcheck 2>&1)
PLAYCHECK_RC=$?
set -e
if [[ $PLAYCHECK_RC -eq 0 ]]; then
    echo "CHECK:gst_playcheck:PASS:flac_via_uridecodebin_and_concat"
else
    echo "CHECK:gst_playcheck:FAIL:exit_$PLAYCHECK_RC"
fi

descendants() {
    local -A kids=()
    local d s ppid pid c
    for d in /proc/[0-9]*; do
        s=$(cat "$d/stat" 2>/dev/null) || continue
        read -r _ ppid _ <<< "${s##*) }"
        kids[$ppid]+=" ${d#/proc/}"
    done
    local queue=("$1")
    while [[ ${#queue[@]} -gt 0 ]]; do
        pid=${queue[0]}
        queue=("${queue[@]:1}")
        for c in ${kids[$pid]:-}; do
            echo "$c"
            queue+=("$c")
        done
    done
}

# Sets WEB_PID, NET_PID and WEB_WHERE for WebKit helpers that run from SONE's own AppDir
find_webkit() {
    local p comm exe appdir="" web="" net=""
    WEB_PID=""; NET_PID=""; WEB_WHERE=""
    for p in $(descendants "$1"); do
        comm=$(cat "/proc/$p/comm" 2>/dev/null) || continue
        exe=$(readlink "/proc/$p/exe" 2>/dev/null) || continue
        case "$comm" in
            sone) appdir=${exe%/bin/sone} ;;
            WebKitWebProces) web="$p $exe" ;;
            WebKitNetworkPr) net="$p $exe" ;;
        esac
    done
    WEB_WHERE="${web#* } ${net#* }"
    [[ -n "$appdir" && "${web#* }" == "$appdir"/* ]] && WEB_PID=${web%% *}
    [[ -n "$appdir" && "${net#* }" == "$appdir"/* ]] && NET_PID=${net%% *}
    return 0
}

# Start dbus session
eval $(dbus-launch --sh-syntax)
export DBUS_SESSION_BUS_ADDRESS

# Start Xvfb
Xvfb :99 -screen 0 1024x768x24 &
XVFB_PID=$!
export DISPLAY=:99
sleep 1

RUST_LOG=debug "$APP" 2>/tmp/stderr.log &
APP_PID=$!

# ── Poll for window (up to 15s) ──────────────────────────────────────────────
WINDOW_FOUND=0
for i in $(seq 1 30); do
    if ! kill -0 $APP_PID 2>/dev/null; then
        break
    fi
    if xdotool search --name "SONE" > /dev/null 2>&1; then
        WINDOW_FOUND=1
        break
    fi
    sleep 0.5
done

# Settle time for subsystems to initialize
if [[ $WINDOW_FOUND -eq 1 ]]; then
    sleep 2
fi

# ── Run checks ───────────────────────────────────────────────────────────────
STDERR_CONTENT=""
if [[ -f /tmp/stderr.log ]]; then
    STDERR_CONTENT=$(cat /tmp/stderr.log 2>/dev/null || true)
fi

# Check 1: window_created
if [[ $WINDOW_FOUND -eq 1 ]]; then
    echo "CHECK:window_created:PASS:window_found"
elif ! kill -0 $APP_PID 2>/dev/null; then
    echo "CHECK:window_created:FAIL:app_crashed_before_window"
else
    echo "CHECK:window_created:FAIL:no_window_within_15s"
fi

# Check: webview_started (WebKit helpers from the AppDir, web process survives 2s)
WEBVIEW=no_window
if [[ $WINDOW_FOUND -eq 1 ]]; then
    for i in $(seq 1 20); do
        find_webkit $APP_PID
        [[ -n "$WEB_PID" && -n "$NET_PID" ]] && break
        kill -0 $APP_PID 2>/dev/null || break
        sleep 0.5
    done
    if [[ -z "$WEB_PID" || -z "$NET_PID" ]]; then
        WEBVIEW="helpers_not_running:${WEB_WHERE// /,}"
    else
        sleep 2
        if kill -0 "$WEB_PID" 2>/dev/null; then
            WEBVIEW=ok
        else
            WEBVIEW=web_process_exited
        fi
    fi
fi
if [[ $WEBVIEW == ok ]]; then
    echo "CHECK:webview_started:PASS:web_and_network_processes_running"
else
    echo "CHECK:webview_started:FAIL:$WEBVIEW"
fi

# Check 2: mpris_registered
APP_ALIVE=0
kill -0 $APP_PID 2>/dev/null && APP_ALIVE=1
if [[ $APP_ALIVE -eq 1 ]]; then
    DBUS_NAMES=$(dbus-send --session --dest=org.freedesktop.DBus --type=method_call \
        --print-reply /org/freedesktop/DBus org.freedesktop.DBus.ListNames 2>/dev/null || true)
    if echo "$DBUS_NAMES" | grep -q "org.mpris.MediaPlayer2.io.github.lullabyX.sone"; then
        echo "CHECK:mpris_registered:PASS:on_bus"
    elif echo "$STDERR_CONTENT" | grep -q "MPRIS D-Bus server started"; then
        echo "CHECK:mpris_registered:WARN:started_different_bus"
    else
        echo "CHECK:mpris_registered:FAIL:not_on_bus"
    fi
else
    if echo "$STDERR_CONTENT" | grep -q "MPRIS D-Bus server started"; then
        echo "CHECK:mpris_registered:WARN:started_then_crashed"
    else
        echo "CHECK:mpris_registered:FAIL:no_mpris_evidence"
    fi
fi

# Check 3: gstreamer_init
if echo "$STDERR_CONTENT" | grep -q "DeviceMonitor found"; then
    echo "CHECK:gstreamer_init:PASS:device_monitor_ok"
elif echo "$STDERR_CONTENT" | grep -qi "gstreamer.*error\|gst_init.*failed"; then
    echo "CHECK:gstreamer_init:FAIL:init_error"
elif echo "$STDERR_CONTENT" | grep -qi "GStreamer"; then
    echo "CHECK:gstreamer_init:PASS:gst_loaded"
else
    echo "CHECK:gstreamer_init:WARN:no_gst_log_found"
fi

# Check 4: config_dir
if [[ -d "$HOME/.config/sone" ]]; then
    echo "CHECK:config_dir:PASS:dir_exists"
else
    echo "CHECK:config_dir:FAIL:dir_missing"
fi

# Check 5: crypto_init
if [[ -f "$HOME/.config/sone/sone.key" ]]; then
    echo "CHECK:crypto_init:PASS:key_file_exists"
elif echo "$STDERR_CONTENT" | grep -qi "crypto.*error\|key.*error\|encryption.*fail"; then
    echo "CHECK:crypto_init:FAIL:crypto_error_in_log"
elif echo "$STDERR_CONTENT" | grep -qi "crypto\|encrypt\|master.key\|sone\.key"; then
    echo "CHECK:crypto_init:PASS:crypto_log_found"
else
    echo "CHECK:crypto_init:WARN:no_crypto_evidence"
fi

# Check 6: no_crash
if kill -0 $APP_PID 2>/dev/null; then
    echo "CHECK:no_crash:PASS:app_running"
else
    echo "CHECK:no_crash:FAIL:app_died"
fi

stop_app $APP_PID

# The AppImage's AppRun points XDG_CACHE_HOME at ~/.cache/AppImage-Cache, so look one level down too
strays=()
for d in "$HOME"/.cache/gstreamer-1.0 "$HOME"/.cache/*/gstreamer-1.0; do
    if [[ -e "$d" ]]; then strays+=("$d"); fi
done
registry=("$HOME"/.cache/sone/gstreamer-registry-*.bin "$HOME"/.cache/*/sone/gstreamer-registry-*.bin)
if [[ ${#strays[@]} -eq 0 ]]; then
    echo "CHECK:host_registry_untouched:PASS:registry=${registry[*]:-none}"
else
    echo "CHECK:host_registry_untouched:FAIL:${strays[*]}"
fi

# Check: portable_config
mkdir -p /tmp/portable
cp "$APP" "/tmp/portable/$NAME"
mkdir "/tmp/portable/$NAME.config"
RUST_LOG=debug "/tmp/portable/$NAME" 2>/tmp/portable.log &
PORTABLE_PID=$!
for i in $(seq 1 30); do
    [[ -d "/tmp/portable/$NAME.config/sone" ]] && break
    kill -0 $PORTABLE_PID 2>/dev/null || break
    sleep 0.5
done
stop_app $PORTABLE_PID
if [[ -d "/tmp/portable/$NAME.config/sone" ]]; then
    echo "CHECK:portable_config:PASS:sone_dir_created"
else
    echo "INFO:portable_config:unsupported"
fi

# Check: font_cache_private (the bundled fontconfig's cache format differs from the host's)
PRIVATE_FONT_CACHE="$HOME/.cache/AppImage-Cache/sone/fontconfig"
FONT_CACHES_AFTER=$(font_cache_listing)
if [[ $FONT_SEED != ok ]]; then
    echo "CHECK:font_cache_private:FAIL:$FONT_SEED"
elif [[ "$FONT_CACHES_AFTER" != "$FONT_CACHES_BEFORE" ]]; then
    echo "CHECK:font_cache_private:FAIL:shared_cache_changed"
    FONT_CACHE_DIFF=$(grep -Fxvf <(echo "$FONT_CACHES_BEFORE") <<< "$FONT_CACHES_AFTER" | sed 's/^/+ /'
                      grep -Fxvf <(echo "$FONT_CACHES_AFTER") <<< "$FONT_CACHES_BEFORE" | sed 's/^/- /')
elif [[ ! -d "$PRIVATE_FONT_CACHE" || -z "$(ls -A "$PRIVATE_FONT_CACHE" 2>/dev/null)" ]]; then
    echo "CHECK:font_cache_private:FAIL:no_private_cache"
else
    echo "CHECK:font_cache_private:PASS:$(( $(ls -A "$PRIVATE_FONT_CACHE" | wc -l) ))_files_in_private_cache"
fi

kill $XVFB_PID 2>/dev/null || true

# Output diagnostics
echo "STDERR_START"
if [[ $SELFCHECK_RC -ne 0 ]]; then
    echo "$SELFCHECK"
fi
if [[ $PLAYCHECK_RC -ne 0 ]]; then
    echo "$PLAYCHECK"
fi
if [[ -f /tmp/stderr.log ]]; then
    tail -30 /tmp/stderr.log
fi
if [[ -n "${FONT_CACHE_DIFF:-}" ]]; then
    echo "$FONT_CACHE_DIFF" | head -10
fi
echo "STDERR_END"
TESTEOF
    chmod +x "$script_path"
}

# Run a test in a Docker container.
# Args: $1=label, $2=image, $3=install_cmd, $4=test_script_path
#        $5=package_mount (e.g. "-v /path/to/pkg:/pkg:ro" or "-v /path:/appimage:ro")
run_test() {
    local label="$1"
    local image="$2"
    local install_cmd="$3"
    local test_script="$4"
    shift 4
    local extra_mounts=("$@")

    local output
    output=$(timeout "${RUN_TIMEOUT:-180}" docker run --rm \
        --security-opt seccomp=unconfined \
        "${extra_mounts[@]}" \
        -v "$test_script:/test.sh:ro" \
        "$image" \
        sh -c "{ $install_cmd; } > /tmp/install.log 2>&1 || { echo INSTALL_FAILED; tail -20 /tmp/install.log; echo INSTALL_END; exit 1; }; bash /test.sh" 2>&1) || true

    # Parse install failure
    local install_failed
    install_failed=$(echo "$output" | sed -n '/^INSTALL_FAILED$/,/^INSTALL_END$/p' | grep -v 'INSTALL_FAILED\|INSTALL_END' || true)

    # Parse ldd missing
    local ldd_missing
    ldd_missing=$(echo "$output" | sed -n '/^LDD_MISSING:$/,/^LDD_END$/p' | grep -v 'LDD_MISSING:\|LDD_END' || true)

    # Parse stderr
    local stderr
    stderr=$(echo "$output" | sed -n '/^STDERR_START$/,/^STDERR_END$/p' | grep -v 'STDERR_START\|STDERR_END' || true)

    # Parse CHECK lines
    local check_lines info_lines
    check_lines=$(echo "$output" | grep '^CHECK:' || true)
    info_lines=$(echo "$output" | grep '^INFO:' || true)

    # Determine overall result
    local result="PASS"
    local reason=""
    local check_passed=0
    local check_failed=0
    local check_warned=0
    local check_total=0

    if [[ -n "$install_failed" ]]; then
        result="FAIL"
        reason="Package install failed"
        stderr="$install_failed"
    elif [[ -n "$ldd_missing" ]]; then
        result="FAIL"
        reason="Missing shared libraries"
    fi

    if [[ -z "$check_lines" && -z "$install_failed" && "$result" != "FAIL" ]]; then
        result="FAIL"
        reason="Container failed (no check output captured)"
        stderr="$output"
    fi

    # Count and evaluate checks
    local check_details=""
    while IFS= read -r line; do
        [[ -z "$line" ]] && continue
        local name status detail
        name=$(echo "$line" | cut -d: -f2)
        status=$(echo "$line" | cut -d: -f3)
        detail=$(echo "$line" | cut -d: -f4-)
        check_total=$((check_total + 1))

        case "$status" in
            PASS) check_passed=$((check_passed + 1)) ;;
            FAIL) check_failed=$((check_failed + 1)); result="FAIL" ;;
            WARN) check_warned=$((check_warned + 1)) ;;
        esac

        check_details+="$(printf "  %-26s %-5s %s\n" "$name" "$status" "$detail")"$'\n'
    done <<< "$check_lines"

    while IFS= read -r line; do
        [[ -z "$line" ]] && continue
        check_details+="$(printf "  %-26s %-5s %s\n" "$(echo "$line" | cut -d: -f2)" "INFO" "$(echo "$line" | cut -d: -f3-)")"$'\n'
    done <<< "$info_lines"

    # Print result header
    local summary=""
    if [[ $check_total -gt 0 ]]; then
        summary="($check_passed/$check_total"
        if [[ $check_warned -gt 0 ]]; then
            summary+=", $check_warned warn"
        fi
        summary+=")"
    fi
    if [[ "${INFORMATIONAL:-0}" == 1 ]]; then
        summary+=" [informational, counted as SKIP]"
    fi
    printf "%-26s %-4s %s\n" "$label" "$result" "$summary"

    # Print per-check breakdown
    if [[ -n "$check_details" ]]; then
        echo -n "$check_details"
    fi
    echo ""

    if [[ "${INFORMATIONAL:-0}" == 1 ]]; then
        SKIPPED=$((SKIPPED + 1))
        SKIP_NOTES+="--- $label: informational only, result $result, counted as SKIP ---"$'\n'
        if [[ "$result" == "FAIL" ]]; then
            [[ -n "$reason" ]] && SKIP_NOTES+="Reason: $reason"$'\n'
            SKIP_NOTES+="$(echo "$stderr" | tail -20)"$'\n'
        fi
    elif [[ "$result" == "FAIL" ]]; then
        FAILED=$((FAILED + 1))
        FAIL_DETAILS+="
--- $label ---
$(if [[ -n "$reason" ]]; then echo "Reason: $reason"; fi)
$(echo "$stderr" | tail -20)
"
    else
        PASSED=$((PASSED + 1))
    fi
}

print_summary() {
    echo "─────────────────────────────────────────────────"
    echo "Results: $PASSED passed, $FAILED failed, $SKIPPED skipped"

    if [[ -n "$SKIP_NOTES" ]]; then
        echo ""
        echo "=== Notes ==="
        echo "$SKIP_NOTES"
    fi

    if [[ $FAILED -gt 0 ]]; then
        echo ""
        echo "=== Failure Details ==="
        echo "$FAIL_DETAILS"
        exit 1
    fi
}

# Images from "label|image|..." distro entries.
distro_images() {
    local entry label image
    for entry in "$@"; do
        IFS='|' read -r label image _ <<< "$entry"
        echo "$image"
    done
}
