#!/usr/bin/env bash
# What only a running copy of the macOS app can show, checked by hand on a Mac
# (`make check-mac-quit`):
#   1. SIGTERM quits through the app's own quit, so a settings change not yet
#      written reaches its file.
#   2. SIGTERM while the quit alert is up answers it, Quit Anyway, and the
#      quit's last write still lands.
#   3. A second copy refused because the user's own copy is running leaves the
#      user's login item where it was.
# It runs the Debug build on data of its own, so the user's tasks and settings
# are not touched. Check 2's alert shows for a few seconds. Check 3 runs only
# while an installed Queue Focus is running; otherwise the copy it starts
# would not be refused.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
[ "$(uname)" = Darwin ] || { echo "check-mac-quit: macOS only" >&2; exit 2; }

app="$PWD/target/xcode/Build/Products/Debug/Queue Focus.app"
[ -d "$app" ] || { echo "check-mac-quit: build it first: make mac-app" >&2; exit 2; }
work=$(mktemp -d)
pid=
cleanup() {
    # Only the Debug copy this script started, by its PID: never the user's.
    if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then kill -KILL "$pid"; fi
    rm -rf "$work"
}
trap cleanup EXIT
failures=0
pass() { echo "PASS: $*"; }
fail() { echo "FAIL: $*"; failures=$((failures + 1)); }

# Start the Debug copy on data of its own and set `pid` to it.
launch() {
    local data=$1
    shift
    open -n -g --env XDG_DATA_HOME="$data" "$app" --args -notifications off "$@"
    for _ in $(seq 100); do
        pid=$(pgrep -f "$app/Contents/MacOS/" | head -1 || true)
        [ -n "$pid" ] && return 0
        sleep 0.1
    done
    echo "check-mac-quit: the Debug copy did not start" >&2
    exit 1
}

gone_within() {
    for _ in $(seq $(($2 * 10))); do
        kill -0 "$1" 2>/dev/null || return 0
        sleep 0.1
    done
    return 1
}

# A data folder whose settings cannot be written: a folder where the file goes.
blocked() {
    mkdir -p "$work/$1/queue-focus/settings.json"
    echo "$work/$1"
}

unblock() {
    rmdir "$1/queue-focus/settings.json"
}

show_timer() {
    plutil -extract show_timer raw -o - "$1/queue-focus/settings.json" 2>/dev/null || echo missing
}

# 1. The change (show_timer, true by default, turned off) cannot be written
# when made; the writer backs off; the file comes right; SIGTERM arrives
# before the writer tries again. Only the quit's own write can save it.
data=$(blocked signal)
launch "$data" -allowSecondInstance YES -changeSettingsAtLaunch YES
sleep 3
unblock "$data"
kill -TERM "$pid"
if gone_within "$pid" 10 && [ "$(show_timer "$data")" = false ]; then
    pass "SIGTERM quits through the quit, which writes the settings"
else
    fail "SIGTERM: settings on disk say $(show_timer "$data")"
fi

# 2. The user quits while the change cannot be written: the alert asks. The
# file comes right, and SIGTERM answers the alert.
data=$(blocked alert)
launch "$data" -allowSecondInstance YES -changeSettingsAtLaunch YES
sleep 3
# A quit event to this copy alone, as the Dock sends: the user's quit.
osascript -l JavaScript -e "ObjC.import('AppKit'); \$.NSRunningApplication.runningApplicationWithProcessIdentifier($pid).terminate" >/dev/null
sleep 2
if ! kill -0 "$pid" 2>/dev/null; then
    fail "the quit did not ask about the unsaved settings"
else
    unblock "$data"
    kill -TERM "$pid"
    if gone_within "$pid" 10 && [ "$(show_timer "$data")" = false ]; then
        pass "SIGTERM answers the quit alert, and the last write lands"
    else
        fail "SIGTERM during the alert: settings on disk say $(show_timer "$data")"
    fi
fi

# 3. The login item is read only by the copy that runs.
installed=$(pgrep -f "^/Applications/Queue Focus.app/Contents/MacOS/" | head -1 || true)
if [ -z "$installed" ]; then
    echo "SKIP: no installed Queue Focus is running, so a second copy would not be refused"
else
    login_item() {
        sfltool dumpbtm 2>/dev/null | grep -A12 "Name: Queue Focus" | grep -E "URL:|Generation:" || true
    }
    before=$(login_item)
    # A refused copy quits at once: `open -W` returns when it has.
    open -W -n -g --env XDG_DATA_HOME="$work/second" "$app" --args -notifications off &
    opener=$!
    if ! gone_within "$opener" 15; then
        fail "a second copy was not refused"
        pid=$(pgrep -f "$app/Contents/MacOS/" | head -1 || true)
    elif [ "$(login_item)" = "$before" ]; then
        pass "a refused second copy leaves the login item alone"
    else
        fail "a refused second copy moved the login item; bringing the installed copy forward to move it back"
        open "/Applications/Queue Focus.app"
    fi
fi

[ "$failures" -eq 0 ]
