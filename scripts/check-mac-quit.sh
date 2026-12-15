#!/usr/bin/env bash
# What only a running copy of the macOS app can show, checked by hand on a Mac
# (`make check-mac-quit`), against the Debug build on data of its own:
#   1. SIGTERM quits through the app's own quit, which writes a settings change
#      the writer had backed off from.
#   2. SIGTERM while the quit alert is up answers it, Quit Anyway, and the
#      quit's last write lands.
#   3. With CHECK_LOGOUT=1: a logout's quit while the quit alert is up goes
#      ahead, writing first. Sending it needs this terminal to be allowed to
#      control other apps (System Settings › Privacy & Security › Automation),
#      which macOS asks for the first time.
#   4. While the installed Queue Focus runs, a second copy it refuses leaves the
#      user's login item alone.
# Each copy it starts is its own child, known by its PID from the start and
# reaped at the end: nothing is looked up by name, path or bundle id, and the
# user's own copy is never signalled. Checks 2 and 3 show the quit's alert for
# a few seconds.
set -u -o pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.." || exit 2
[ "$(uname)" = Darwin ] || { echo "check-mac-quit: macOS only" >&2; exit 2; }

app="$PWD/target/xcode/Build/Products/Debug/Queue Focus.app"
exe="$app/Contents/MacOS/Queue Focus"
installed="/Applications/Queue Focus.app"
[ -x "$exe" ] || { echo "check-mac-quit: build it first: make mac-app" >&2; exit 2; }
work=$(mktemp -d) || exit 2
children=()
pid=
cleanup() {
    local child
    for child in "${children[@]+"${children[@]}"}"; do
        kill -0 "$child" 2>/dev/null && kill -KILL "$child" 2>/dev/null
        wait "$child" 2>/dev/null
    done
    rm -rf "$work"
}
trap cleanup EXIT
failures=0
pass() { echo "PASS: $*"; }
fail() { echo "FAIL: $*"; failures=$((failures + 1)); }
skip() { echo "SKIP: $*"; }

# Start a Debug copy as a child, on data of its own, and set `pid` to it.
start() {
    local name=$1
    shift
    mkdir -p "$work/$name" || return 1
    XDG_DATA_HOME="$work/$name" "$exe" -notifications off "$@" >"$work/$name.log" 2>&1 &
    pid=$!
    children+=("$pid")
}

# Whether child $1 exits within $2 seconds; reaped if it does.
exits_within() {
    local i
    for ((i = 0; i < $2 * 10; i++)); do
        if ! kill -0 "$1" 2>/dev/null; then
            wait "$1" 2>/dev/null
            return 0
        fi
        sleep 0.1
    done
    return 1
}

# Stop child $1 if it is still running, whatever its check made of it.
stop() {
    kill -0 "$1" 2>/dev/null && kill -KILL "$1" 2>/dev/null
    wait "$1" 2>/dev/null
    return 0
}

# Whether child $1 logs a line holding $2 within $3 seconds.
logs_within() {
    local i
    for ((i = 0; i < $3; i++)); do
        if log show --last 3m --style compact --predicate "processID == $1" 2>/dev/null | grep -qF -- "$2"; then
            return 0
        fi
        sleep 1
    done
    return 1
}

show_timer() {
    plutil -extract show_timer raw -o - "$1/settings.json" 2>/dev/null || echo "missing"
}

# A Debug copy with a settings change it cannot write: once its engine has
# read the settings, a folder takes the file's place, then the change is
# made, and the copy's write of it fails. Sets `pid` and `data`.
unwritten_change() {
    start "$1" -allowSecondInstance YES || return 1
    data="$work/$1/queue-focus"
    if ! logs_within "$pid" "SIGUSR1 changes a setting" 30; then
        echo "  the copy did not start"
        return 1
    fi
    if ! mkdir "$data/settings.json"; then
        echo "  could not block the settings file"
        return 1
    fi
    kill -USR1 "$pid"
    if ! logs_within "$pid" "could not save" 15; then
        echo "  its write of the change did not fail"
        return 1
    fi
}

# The user quits child $1 as the Dock would: a quit event to it alone. Then
# wait for the quit to begin and find the settings unsaved: the alert is up.
user_quits() {
    local sent
    sent=$(osascript -l JavaScript "$work/quit.js" "$1" "" 2>&1)
    if [ "$sent" != sent ]; then
        echo "  the quit event was not sent: $sent"
        return 1
    fi
    if ! logs_within "$1" "quitting, asked by user" 10; then
        echo "  the quit did not begin"
        return 1
    fi
    sleep 1
    if ! kill -0 "$1" 2>/dev/null; then
        echo "  it quit without asking about the unsaved settings"
        return 1
    fi
}

cat >"$work/quit.js" <<'JS'
// A quit event to one process: argv[0] its PID, argv[1] a quit reason such as
// "logo" (log out), or "" for none, as a menu or the Dock sends.
ObjC.import('AppKit');
function code(text) {
    return text.split('').reduce((sum, c) => sum * 256 + c.charCodeAt(0), 0);
}
function run(argv) {
    const pid = Number(argv[0]);
    if (!argv[1]) {
        const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(pid);
        return app.terminate ? 'sent' : 'refused';
    }
    const target = $.NSAppleEventDescriptor.descriptorWithProcessIdentifier(pid);
    const event = $.NSAppleEventDescriptor.appleEventWithEventClassEventIDTargetDescriptorReturnIDTransactionID(
        code('aevt'), code('quit'), target, -1, 0);
    event.setAttributeDescriptorForKeyword($.NSAppleEventDescriptor.descriptorWithEnumCode(code(argv[1])), code('why?'));
    // No reply asked for (kAENoReply); a nil descriptor means it was not sent.
    const reply = event.sendEventWithOptionsTimeoutError(1, 10, null);
    return reply.isNil() ? 'failed' : 'sent';
}
JS

# 1. SIGTERM, with the change unwritten and the file writable again before the
# writer's next try: only the quit's own write can save it.
if unwritten_change signal; then
    rmdir "$data/settings.json"
    kill -TERM "$pid"
    if ! exits_within "$pid" 10; then
        fail "SIGTERM: still running 10 s later"
    elif [ "$(show_timer "$data")" != false ]; then
        fail "SIGTERM: the settings file says $(show_timer "$data")"
    elif ! logs_within "$pid" "quitting, asked by signal" 5; then
        fail "SIGTERM: it exited without going through the quit"
    else
        pass "SIGTERM quits through the quit, which writes the settings"
    fi
else
    fail "SIGTERM: could not make a change that cannot be written"
fi
stop "$pid"

# 2. The user quits with the change unwritten, and the alert asks. The file
# comes right, and SIGTERM answers the alert.
if unwritten_change alert && user_quits "$pid"; then
    rmdir "$data/settings.json"
    kill -TERM "$pid"
    if ! exits_within "$pid" 10; then
        fail "SIGTERM during the alert: still running 10 s later"
    elif [ "$(show_timer "$data")" != false ]; then
        fail "SIGTERM during the alert: the settings file says $(show_timer "$data")"
    else
        pass "SIGTERM answers the quit alert, and the last write lands"
    fi
else
    fail "SIGTERM during the alert: could not get the alert up"
fi
stop "$pid"

# 3. A logout's quit while the alert is up goes ahead rather than wait.
if [ "${CHECK_LOGOUT:-}" != 1 ]; then
    skip "a logout during the alert (CHECK_LOGOUT=1 runs it)"
elif unwritten_change logout && user_quits "$pid"; then
    rmdir "$data/settings.json"
    sent=$(osascript -l JavaScript "$work/quit.js" "$pid" logo 2>&1)
    if [ "$sent" != sent ]; then
        fail "a logout during the alert: the quit event was not sent: $sent"
    elif ! exits_within "$pid" 10; then
        fail "a logout during the alert: still running 10 s later"
    elif [ "$(show_timer "$data")" != false ]; then
        fail "a logout during the alert: the settings file says $(show_timer "$data")"
    else
        pass "a logout during the alert goes ahead, writing first"
    fi
else
    fail "a logout during the alert: could not get the alert up"
fi
stop "$pid"

# 4. The login item is read only by the copy that runs. Only while the
# installed copy runs, so the copy started here is refused.
login_item() {
    sfltool dumpbtm 2>/dev/null | grep -A12 "Name: Queue Focus" | grep -E "URL:|Generation:"
}
installed_running=$(ps -axo comm= | grep -cxF "$installed/Contents/MacOS/Queue Focus")
before=$(login_item)
if [ "$installed_running" -eq 0 ]; then
    skip "a refused copy and the login item: the installed Queue Focus is not running"
elif ! grep -q "URL:" <<<"$before"; then
    skip "a refused copy and the login item: sfltool shows no Queue Focus login item"
else
    start second
    if ! exits_within "$pid" 15; then
        fail "a second copy was not refused"
    elif ! logs_within "$pid" "another Queue Focus is already running" 5; then
        fail "a second copy quit, but not as refused"
    elif [ "$(login_item)" = "$before" ]; then
        pass "a refused copy leaves the login item alone"
    else
        fail "a refused copy moved the login item"
        # The installed copy reads it again as it comes forward, which points
        # it back: only while that copy still runs, so as not to start it.
        if [ "$(ps -axo comm= | grep -cxF "$installed/Contents/MacOS/Queue Focus")" -gt 0 ]; then
            open "$installed"
            sleep 3
        fi
        if login_item | grep -qF "URL: $installed"; then
            echo "  restored: the installed copy took it back"
        else
            echo "  NOT restored: open Queue Focus's Queue window once to take it back"
        fi
    fi
    stop "$pid"
fi

[ "$failures" -eq 0 ]
