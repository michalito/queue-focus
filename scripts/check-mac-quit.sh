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
#   4. A second copy, started while another runs, is refused and exits.
# Each copy it starts is a background job of this script, signalled only while
# bash still lists it as running; nothing is looked up by name or path. Bash
# could reap a copy between listing it and signalling it, and macOS hand its
# process id to another process, the user's own copy among them, in that
# instant; nothing here guards against that. Checks 2 and 3 show the quit's
# alert for a few seconds.
set -u -o pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.." || exit 2
[ "$(uname)" = Darwin ] || { echo "check-mac-quit: macOS only" >&2; exit 2; }

app="$PWD/target/xcode/Build/Products/Debug/Queue Focus.app"
exe="$app/Contents/MacOS/Queue Focus"
[ -x "$exe" ] || { echo "check-mac-quit: build it first: make mac-app" >&2; exit 2; }
work=$(mktemp -d) || exit 2
pid=
changed_at=0
status=
cleanup() {
    local job
    for job in $(jobs -pr); do
        kill -KILL "$job" 2>/dev/null
    done
    wait 2>/dev/null
    rm -rf "$work"
}
trap cleanup EXIT
failures=0
pass() { echo "PASS: $*"; }
fail() { echo "FAIL: $*"; failures=$((failures + 1)); }
skip() { echo "SKIP: $*"; }

# Whether $1 is one of this script's jobs, still running.
running() {
    jobs -pr | grep -x -- "$1" >/dev/null
}

# Start a Debug copy as a job, on data of its own, and set `pid` to it. A
# build the tests left measuring coverage writes its profile with the rest.
start() {
    local name=$1
    shift
    mkdir -p "$work/$name" || return 1
    XDG_DATA_HOME="$work/$name" LLVM_PROFILE_FILE="$work/$name.profraw" \
        "$exe" -notifications off -skipHotkeys YES "$@" >"$work/$name.log" 2>&1 &
    pid=$!
}

# Whether job $1 ends within $2 seconds; if it does, `status` is its exit status.
exits_within() {
    local deadline=$((SECONDS + $2))
    while running "$1"; do
        [ "$SECONDS" -lt "$deadline" ] || return 1
        sleep 0.1
    done
    wait "$1" 2>/dev/null
    status=$?
    return 0
}

# Send signal $1 to job $2, only while it still runs.
signal() {
    running "$2" && kill "-$1" "$2"
}

# Stop job $1 if it still runs, whatever its check made of it.
stop() {
    if [ -n "$1" ] && running "$1"; then
        kill -KILL "$1" 2>/dev/null
        wait "$1" 2>/dev/null
    fi
    return 0
}

# Whether process $1 logs a line holding $2 within $3 seconds. grep reads all
# the log, so `log` is not cut off mid-write and taken for a failure.
logs_within() {
    local deadline=$((SECONDS + $3))
    while :; do
        if log show --last 3m --style compact --predicate "processID == $1" 2>/dev/null | grep -F -- "$2" >/dev/null; then
            return 0
        fi
        [ "$SECONDS" -lt "$deadline" ] || return 1
        sleep 1
    done
}

show_timer() {
    plutil -extract show_timer raw -o - "$1/settings.json" 2>/dev/null || echo "missing"
}

cat >"$work/quit.js" <<'JS'
// A quit event to one process: argv[0] its PID, argv[1] a quit reason such as
// "rlgo" (log out), or "" for none, as a menu or the Dock sends.
ObjC.import('AppKit');
function code(text) {
    return text.split('').reduce((sum, c) => sum * 256 + c.charCodeAt(0), 0);
}
function run(argv) {
    const pid = Number(argv[0]);
    if (!argv[1]) {
        const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(pid);
        return !app.isNil() && app.terminate ? 'sent' : 'refused';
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
send_quit() { osascript -l JavaScript "$work/quit.js" "$@" 2>&1; }

# A Debug copy with a settings change it cannot write: once its engine has
# read the settings, a folder takes the file's place, then the change is
# made, and the copy's write of it fails. Sets `pid`, `data`, and
# `changed_at`, the time just before the change was asked for: the write
# failed after it, and the writer's next try comes at least 29 seconds after
# the failure.
unwritten_change() {
    start "$1" -allowSecondInstance YES || return 1
    data="$work/$1/queue-focus-debug"
    if ! logs_within "$pid" "SIGUSR1 changes a setting" 30; then
        echo "  the copy did not start"
        return 1
    fi
    if ! mkdir "$data/settings.json"; then
        echo "  could not block the settings file"
        return 1
    fi
    changed_at=$SECONDS
    signal USR1 "$pid" || return 1
    if ! logs_within "$pid" "could not save" 15; then
        echo "  its write of the change did not fail"
        return 1
    fi
}

# Make the settings file writable again for a quit to write it, while the
# writer still sits out its backoff, so that only the quit can write it.
writable_for_the_quit() {
    if [ $((SECONDS - changed_at)) -ge 20 ]; then
        echo "  too slow: the writer could have tried again by now"
        return 1
    fi
    rmdir "$data/settings.json" || return 1
    if [ -e "$data/settings.json" ]; then
        echo "  written before the quit"
        return 1
    fi
}

# Called once the copy has exited: it was gone, its quit's write and all,
# before the writer's next try could come. Whole seconds, so 28 leaves a
# second either side. (Seconds of the wall clock: a clock set back during the
# check could hide a stall.)
quit_in_time() {
    [ $((SECONDS - changed_at)) -lt 28 ]
}

# The user quits job $1 as the Dock would, a quit event to it alone, and it
# asks about the unsaved settings: the alert is up.
user_quits() {
    local sent
    running "$1" || return 1
    sent=$(send_quit "$1" "")
    if [ "$sent" != sent ]; then
        echo "  the quit event was not sent: $sent"
        return 1
    fi
    if ! logs_within "$1" "asking about the unsaved settings" 10; then
        echo "  the quit did not ask about the unsaved settings"
        return 1
    fi
}

# 1. SIGTERM, with the change unwritten and the file writable again before the
# writer's next try: only the quit's own write can save it.
if unwritten_change signal && writable_for_the_quit && signal TERM "$pid"; then
    if ! exits_within "$pid" 10; then
        fail "SIGTERM: still running 10 s later"
    elif ! quit_in_time; then
        fail "SIGTERM: exited too late to show that the quit wrote"
    elif [ "$status" -ne 0 ]; then
        fail "SIGTERM: it exited with status $status"
    elif ! logs_within "$pid" "quitting, asked by signal" 5; then
        fail "SIGTERM: it exited without going through the quit"
    elif [ "$(show_timer "$data")" != false ]; then
        fail "SIGTERM: the settings file says $(show_timer "$data")"
    else
        pass "SIGTERM quits through the quit, which writes the settings"
    fi
else
    fail "SIGTERM: could not make a change that only the quit can write"
fi
stop "$pid"

# 2. The user quits with the change unwritten, and the alert asks. The file
# comes right, and SIGTERM answers the alert.
if unwritten_change alert && user_quits "$pid" && writable_for_the_quit && signal TERM "$pid"; then
    if ! exits_within "$pid" 10; then
        fail "SIGTERM during the alert: still running 10 s later"
    elif ! quit_in_time; then
        fail "SIGTERM during the alert: exited too late to show that the quit wrote"
    elif [ "$status" -ne 0 ]; then
        fail "SIGTERM during the alert: it exited with status $status"
    elif ! logs_within "$pid" "a signal answers the quit alert" 5; then
        fail "SIGTERM during the alert: the signal did not answer the alert"
    elif [ "$(show_timer "$data")" != false ]; then
        fail "SIGTERM during the alert: the settings file says $(show_timer "$data")"
    else
        pass "SIGTERM answers the quit alert, and the last write lands"
    fi
else
    fail "SIGTERM during the alert: could not get the alert up in time"
fi
stop "$pid"

# 3. A logout's quit while the alert is up goes ahead rather than wait.
if [ "${CHECK_LOGOUT:-}" != 1 ]; then
    skip "a logout during the alert (CHECK_LOGOUT=1 runs it)"
elif unwritten_change logout && user_quits "$pid" && writable_for_the_quit && running "$pid"; then
    sent=$(send_quit "$pid" rlgo)
    if [ "$sent" != sent ]; then
        fail "a logout during the alert: the quit event was not sent: $sent"
    elif ! exits_within "$pid" 10; then
        fail "a logout during the alert: still running 10 s later"
    elif ! quit_in_time; then
        fail "a logout during the alert: exited too late to show that the quit wrote"
    elif [ "$status" -ne 0 ]; then
        fail "a logout during the alert: it exited with status $status"
    elif ! logs_within "$pid" "the system's quit goes ahead while asking" 5; then
        fail "a logout during the alert: it did not arrive while the alert was up"
    elif [ "$(show_timer "$data")" != false ]; then
        fail "a logout during the alert: the settings file says $(show_timer "$data")"
    else
        pass "a logout during the alert goes ahead, writing first"
    fi
else
    fail "a logout during the alert: could not get the alert up in time"
fi
stop "$pid"

# 4. Two copies must not run by accident: the second finds the first, and
# quits before it opens a queue. The first is told it may run beside another,
# so that a Debug copy open in Xcode does not stop the check.
first=
if start first -allowSecondInstance YES && first=$pid && logs_within "$first" "SIGUSR1 changes a setting" 30; then
    if ! start second; then
        fail "a second copy: it could not be started"
    elif ! exits_within "$pid" 15; then
        fail "a second copy: still running 15 s later"
    elif [ "$status" -ne 0 ]; then
        fail "a second copy: it exited with status $status"
    elif ! logs_within "$pid" "another Queue Focus is already running" 5; then
        fail "a second copy: it exited without saying why"
    elif [ -e "$work/second/queue-focus-debug" ]; then
        fail "a second copy: it opened a queue before it quit"
    elif ! running "$first"; then
        fail "a second copy: the first did not stay for it to find"
    else
        pass "a second copy is refused"
    fi
    [ "$pid" = "$first" ] || stop "$pid"
else
    fail "a second copy: the first did not start"
fi
stop "$first"

[ "$failures" -eq 0 ]
