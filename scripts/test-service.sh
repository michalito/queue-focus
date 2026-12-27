#!/usr/bin/env bash
# Drive the real service binary over D-Bus and from the command line, on a
# private bus, display and data directory. Never touches the user's queue.
#
# It waits for one real flash on a one-minute interval, so it takes a little
# over a minute.
set -euo pipefail

readonly ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if [ "${QF_SERVICE_TEST_INNER:-}" != 1 ]; then
  for tool in xvfb-run dbus-run-session dbus-monitor gdbus gjs python3 cc; do
    command -v "$tool" >/dev/null || { echo "missing test dependency: $tool" >&2; exit 1; }
  done
  scripts/cargo build -p queue-focus
  TEST_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/qf-service-test.XXXXXX")
  trap 'rm -rf -- "$TEST_ROOT"' EXIT
  mkdir -p "$TEST_ROOT/runtime" && chmod 0700 "$TEST_ROOT/runtime"
  # Its own directory of services, empty until the test puts one in: this
  # bus cannot start an installed service.
  cat >"$TEST_ROOT/bus.conf" <<EOF
<busconfig><type>session</type><listen>unix:tmpdir=$TEST_ROOT/runtime</listen>
<auth>EXTERNAL</auth><servicedir>$TEST_ROOT/services</servicedir><policy context="default">
<allow own="*"/><allow send_destination="*"/><allow receive_sender="*"/>
</policy></busconfig>
EOF
  # Fails fsync on a directory while the named file exists, so the service
  # commits a change it cannot make crash-safe.
  cc -shared -fPIC -o "$TEST_ROOT/fail-dir-sync.so" "$ROOT/scripts/fail-dir-sync.c" -ldl
  export QF_SERVICE_TEST_INNER=1 TEST_ROOT
  export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
  export HOME="$TEST_ROOT/home" XDG_DATA_HOME="$TEST_ROOT/data"
  export XDG_CONFIG_HOME="$TEST_ROOT/config" XDG_CACHE_HOME="$TEST_ROOT/cache"
  export XDG_RUNTIME_DIR="$TEST_ROOT/runtime"
  export GIO_USE_VFS=local GTK_A11Y=none GDK_BACKEND=x11 GSK_RENDERER=cairo
  export GSETTINGS_BACKEND=memory
  mkdir -p "$HOME"
  # Not exec: the cleanup trap above has to run once the inner run is over.
  status=0
  xvfb-run -a dbus-run-session --config-file="$TEST_ROOT/bus.conf" -- "$0" || status=$?
  exit "$status"
fi

readonly BIN="$ROOT/target/debug/queue-focus"
readonly DATA="$XDG_DATA_HOME/queue-focus"
readonly NAME=org.queuefocus.QueueFocus
readonly OBJECT=/org/queuefocus/QueueFocus
readonly IFACE=org.queuefocus.QueueFocus1
readonly SIGNALS="$TEST_ROOT/signals.log"
readonly FAIL_DIR_SYNC="$TEST_ROOT/fail-dir-sync"

fail() {
  echo "service test: $*" >&2
  exit 1
}

call() {
  gdbus call --session --dest "$NAME" --object-path "$OBJECT" --method "$IFACE.$1" "${@:2}"
}

# `expect_reply METHOD EXPECTED ARGS...`: the call succeeds with this reply.
expect_reply() {
  local method=$1 expected=$2 got
  got=$(call "$method" "${@:3}" 2>&1) || fail "$method ${*:3} failed: $got"
  [ "$got" = "$expected" ] || fail "$method ${*:3}: expected $expected, got $got"
}

# `expect_error METHOD ERROR MESSAGE ARGS...`: the call fails with this error.
expect_error() {
  local method=$1 name=$2 message=$3 got
  if got=$(call "$method" "${@:4}" 2>&1); then
    fail "$method ${*:4} should have failed, replied $got"
  fi
  case $got in
    *"GDBus.Error:$name: $message"*) ;;
    *) fail "$method ${*:4}: expected $name: $message, got $got" ;;
  esac
}

# `state EXPRESSION`: evaluate a Python expression over GetState's JSON `s`.
state() {
  local json
  json=$(call GetState | python3 -c 'import ast, sys; print(ast.literal_eval(sys.stdin.read())[0])')
  python3 -c 'import json, sys; s = json.loads(sys.argv[1]); print(eval(sys.argv[2]))' "$json" "$1"
}

expect_state() {
  local got
  got=$(state "$1")
  [ "$got" = "$2" ] || fail "state $1: expected $2, got $got"
}

# `wait_for SECONDS DESCRIPTION COMMAND...`: poll until the command succeeds.
wait_for() {
  local tries=$(($1 * 10)) description=$2
  shift 2
  for _ in $(seq "$tries"); do
    "$@" && return 0
    sleep 0.1
  done
  fail "timed out: $description"
}

service_running() {
  gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
    --method org.freedesktop.DBus.NameHasOwner "$NAME" 2>/dev/null | grep -q true
}

owner() {
  gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
    --method org.freedesktop.DBus.GetNameOwner "$NAME"
}

# The service started last has ended.
ended() {
  ! kill -0 "$service_pid" 2>/dev/null
}

service_gone() {
  ! service_running
}

signal_count() {
  grep -c "$IFACE.$1 " "$SIGNALS" || true
}

signal_seen() {
  [ "$(signal_count "$1")" -gt 0 ]
}

# `expect_cli STATUS STDOUT STDERR ARGS...`: the command ends with this status
# and says this. A `*` in what it says stands for anything.
expect_cli() {
  local want=$1 out=$2 err=$3 got=0
  shift 3
  timeout 30 "$BIN" "$@" >"$TEST_ROOT/out" 2>"$TEST_ROOT/err" || got=$?
  [ "$got" -eq "$want" ] ||
    fail "queue-focus $*: status $got, not $want: $(cat "$TEST_ROOT/out" "$TEST_ROOT/err")"
  # shellcheck disable=SC2053 # both are patterns
  [[ $(cat "$TEST_ROOT/out") == $out ]] || fail "queue-focus $* printed $(cat "$TEST_ROOT/out")"
  # shellcheck disable=SC2053
  [[ $(cat "$TEST_ROOT/err") == $err ]] || fail "queue-focus $* said $(cat "$TEST_ROOT/err")"
}

# ---- commands that need no service start none -----------------------------------

expect_cli 0 'usage: queue-focus*' '' --help
expect_cli 0 'usage: queue-focus*' '' done --help
expect_cli 0 'queue-focus [0-9]*' '' version
expect_cli 0 '' '' hide
expect_cli 0 '' '' quit
expect_cli 2 '' 'queue-focus: unknown command: bogus*' bogus
expect_cli 2 '' 'queue-focus: `done` does not take: 3*' done 3
# Not through `timeout`: the one Ubuntu 26.04 has takes no such word itself.
status=0
"$BIN" add $'caf\xe9' 2>"$TEST_ROOT/err" || status=$?
[ "$status" -eq 2 ] && grep -q '^queue-focus: not UTF-8: ' "$TEST_ROOT/err" ||
  fail "a word that is not UTF-8: status $status, $(cat "$TEST_ROOT/err")"
service_running && fail "a command that needs no service started one"
[ ! -e "$DATA" ] || fail "a command that needs no service made the data directory"
# Without a session bus there is no service to reach, and a command does not
# take its place, which would hold on to the terminal.
DBUS_SESSION_BUS_ADDRESS="unix:path=$TEST_ROOT/none" \
  expect_cli 1 '' 'queue-focus: no session bus: *' add 'nowhere to go'

# ---- the service refuses a task file it cannot read --------------------------

mkdir -p "$DATA"
printf '{ not a queue' >"$DATA/tasks.json"
if output=$("$BIN" service 2>&1); then
  fail "the service started over a malformed task file"
fi
case $output in
  *"refusing to start to protect the task file"*) ;;
  *) fail "unexpected refusal: $output" ;;
esac
[ "$(cat "$DATA/tasks.json")" = '{ not a queue' ] || fail "the malformed task file was changed"
# A command says why too, though the service it started had nobody to print it
# to. One that would wait for the server's answer fails as plainly: with no
# service to take it, nothing was sent that could still be applied.
unreadable="queue-focus: the service is not ready: could not read $DATA/tasks.json: *"
for command in status restart 'add lost' 'done --wait'; do
  # shellcheck disable=SC2086 # a command and its words
  expect_cli 1 '' "$unreadable" $command
  wait_for 10 "the service that command started has gone" service_gone
done
rm "$DATA/tasks.json"

# ---- start it, with a settings file it cannot read ---------------------------

printf '[]' >"$DATA/settings.json"
LD_PRELOAD="$TEST_ROOT/fail-dir-sync.so" QF_FAIL_DIR_SYNC="$FAIL_DIR_SYNC" \
  "$BIN" service >"$TEST_ROOT/service.log" 2>&1 &
service_pid=$!
trap 'kill "$service_pid" 2>/dev/null || true' EXIT
wait_for 10 "the service owns its name" service_running
# Name acquisition precedes primary-instance startup. The exported object
# queues early calls while the engine opens; wait for startup's diagnostic too.
wait_for 10 "an unreadable settings file is reported" \
  grep -q "using the default settings" "$TEST_ROOT/service.log"
gdbus monitor --session --dest "$NAME" --object-path "$OBJECT" >"$SIGNALS" 2>&1 &
monitor_pid=$!
trap 'kill "$service_pid" "$monitor_pid" 2>/dev/null || true' EXIT
sleep 0.5

expect_state 's["current"]' None

# ---- the windows ------------------------------------------------------------------

for view in queue board settings add toggle nonsense; do
  expect_reply Show '()' "$view"
done
expect_reply Hide '()'

# ---- adding -------------------------------------------------------------------

expect_reply Add '(uint64 1,)' 'fix login #w' ''
# Nothing was being done, so the task with no bucket is the one to do.
expect_state 's["current"]["id"]' 1
expect_reply Add '(uint64 2,)' '!ship it' ''
expect_reply Add '(uint64 3,)' 'call mum' 'later'
expect_reply Add '(uint64 4,)' 'marker wins @side' 'later'
expect_error Add org.queuefocus.Error.InvalidArgs 'empty title' '#w @next' ''
expect_error Add org.queuefocus.Error.InvalidArgs 'task text is too long' \
  "$(python3 -c 'print("x" * 4097)')" ''
expect_state '[t["id"] for t in s["next"]]' '[1]'
expect_state 's["next"][0]["tag"]' 'work'
expect_state 's["current"]["title"]' 'ship it'
expect_state '[t["id"] for t in s["later"]]' '[3]'
expect_state '[t["id"] for t in s["side"]]' '[4]'
wait_for 10 "Changed is broadcast" signal_seen Changed

# ---- completing and undoing ---------------------------------------------------

expect_reply CompleteCurrent "(uint64 2, 'ship it')"
expect_state 's["current"]["id"]' 1
expect_reply UndoComplete '(false,)' 'uint64 1'
expect_reply UndoComplete '(true,)' 'uint64 2'
expect_state 's["current"]["id"]' 2
expect_state '[t["id"] for t in s["next"]]' '[1]'
expect_reply UndoComplete '(false,)' 'uint64 2'
expect_reply Complete '()' 'uint64 4'
expect_error Complete org.queuefocus.Error.InvalidArgs 'no such task' 'uint64 99'
expect_reply UndoComplete '(true,)' 'uint64 4'
expect_state '[t["id"] for t in s["side"]]' '[4]'

# ---- moving, tagging, pausing -------------------------------------------------

expect_reply Move '()' 'uint64 1' 'later' 'int32 -1'
expect_state '[t["id"] for t in s["later"]]' '[3, 1]'
expect_reply Move '()' 'uint64 1' 'l' 'int32 0'
expect_state '[t["id"] for t in s["later"]]' '[1, 3]'
expect_error Move org.queuefocus.Error.InvalidArgs 'bad bucket' 'uint64 1' 'bogus' 'int32 0'
expect_error Move org.queuefocus.Error.InvalidArgs 'no such task' 'uint64 99' 'next' 'int32 0'
expect_reply Promote '()' 'uint64 3'
expect_state 's["current"]["id"]' 3
expect_state '[t["id"] for t in s["next"]]' '[2]'
expect_error Promote org.queuefocus.Error.InvalidArgs 'no such task' 'uint64 99'
expect_reply SetTag '()' 'uint64 3' 'p'
expect_state 's["current"]["tag"]' 'personal'
expect_reply SetTag '()' 'uint64 3' ''
expect_state 's["current"]["tag"]' None
expect_error SetTag org.queuefocus.Error.InvalidArgs 'bad tag' 'uint64 3' 'x'
expect_reply TogglePause '(true,)'
expect_state 's["current"]["paused_at"] is not None' True
expect_reply TogglePause '(true,)'
expect_state 's["current"]["paused_at"]' None
expect_reply Remove '()' 'uint64 4'
expect_error Remove org.queuefocus.Error.InvalidArgs 'no such task' 'uint64 4'

# ---- settings -----------------------------------------------------------------

# A one-minute interval: the first flash is due a minute from here.
settings=$(call SetSettings '{"interval_min": 1, "default_bucket": "side"}')
case $settings in
  *'"interval_min":1'*'"default_bucket":"side"'*) ;;
  *) fail "SetSettings replied $settings" ;;
esac
expect_error SetSettings org.queuefocus.Error.InvalidArgs 'unknown setting: nope' '{"nope": 1}'
expect_error SetSettings org.queuefocus.Error.InvalidArgs 'settings patch is too long' \
  "$(python3 -c 'print("{" + " " * 4096 + "}")')"
case $(call GetSettings) in
  *'"interval_min":1'*) ;;
  *) fail "GetSettings lost the change" ;;
esac
wait_for 10 "SettingsChanged is broadcast" signal_seen SettingsChanged
settings_written() {
  python3 -c 'import json, sys; sys.exit(json.load(open(sys.argv[1]))["interval_min"] != 1)' \
    "$DATA/settings.json" 2>/dev/null
}
wait_for 10 "the settings reach the file" settings_written
# A settings write that lands but cannot be made crash-safe is saved, and
# says so, rather than that the change was lost. Its directory is synced
# again half a minute on, well before the service is stopped below.
touch "$FAIL_DIR_SYNC"
call SetSettings '{"show_timer": false}' >/dev/null
wait_for 10 "the settings write lands short of crash-safe" \
  grep -q "saved [^ ]*settings.json but could not make it crash-safe" "$TEST_ROOT/service.log"
rm "$FAIL_DIR_SYNC"
python3 -c 'import json, sys; sys.exit(json.load(open(sys.argv[1]))["show_timer"] is not False)' \
  "$DATA/settings.json" || fail "the settings that landed are not in the file"
# The chosen bucket is where an unmarked task goes.
expect_reply Add '(uint64 5,)' 'beside it' ''
expect_state '[t["id"] for t in s["side"]]' '[5]'

# ---- the command line -----------------------------------------------------------

expect_cli 0 'added #6' '' add 'from the cli @next'
expect_cli 1 '' 'queue-focus: empty title' add '#w'
expect_cli 0 'done: call mum' '' done
expect_state 's["current"]["id"]' 2
expect_cli 0 'the service is already running' '' service
# The service reads the words it is sent for itself: a command of an older
# version sends whatever it was given, and must not be taken for `done`.
forwarded=$(gdbus call --session --dest "$NAME" --object-path "$OBJECT" \
  --method org.gtk.Application.CommandLine / "[b'queue-focus', b'done', b'3']" '{}')
[ "$forwarded" = '(2,)' ] || fail "a forwarded \`done 3\` ended with $forwarded"
expect_state 's["current"]["id"]' 2
status=$("$BIN" status)
python3 -c 'import json, sys; assert json.loads(sys.argv[1])["current"]["id"] == 2' "$status" ||
  fail "queue-focus status printed $status"

# ---- a change that commits but may not survive a crash --------------------------

changed=$(signal_count Changed)
touch "$FAIL_DIR_SYNC"
expect_reply Add '(uint64 7,)' 'not yet crash-safe' 'later'
rm "$FAIL_DIR_SYNC"
wait_for 10 "DurabilityWarning is broadcast" signal_seen DurabilityWarning
grep "$IFACE.DurabilityWarning " "$SIGNALS" | grep -q "could not make the change crash-safe" ||
  fail "the durability warning does not say what happened"
# A client that was not listening yet can still read it back, and the
# settings the service could not read when it started, which it told before
# anyone could have been listening.
problems=$(call GetProblems)
grep -q '"message":"saved [^"]* could not make the change crash-safe' <<<"$problems" ||
  fail "GetProblems does not keep the durability warning: $problems"
grep -q '"message":"could not read [^"]*settings.json' <<<"$problems" ||
  fail "GetProblems does not keep what was found at start: $problems"
[ "$(signal_count Changed)" -gt "$changed" ] || fail "a committed change was not broadcast"
expect_state '[t["id"] for t in s["later"]]' '[1, 7]'

# ---- a change that cannot be saved ----------------------------------------------

mv "$DATA/tasks.json" "$TEST_ROOT/tasks.json.saved"
mkdir "$DATA/tasks.json"
expect_error Add org.queuefocus.Error.Persistence 'could not save' 'lost' ''
expect_state 'any(t and t["title"] == "lost" for t in [s["current"], *s["side"], *s["next"], *s["later"]])' False
rmdir "$DATA/tasks.json"
mv "$TEST_ROOT/tasks.json.saved" "$DATA/tasks.json"

# ---- words that look like options ------------------------------------------------

# A task's words arrive as they were given, whatever they look like.
for words in 'a -- b' '-- --' '-- --help' '-- --wait=5 c' '--wait -- d -- e'; do
  # shellcheck disable=SC2086 # each a word
  expect_cli 0 'added #*' '' add $words
done
expect_state '[t["title"] for t in s["side"]][-5:]' "['a -- b', '--', '--help', '--wait=5 c', 'd -- e']"
expect_cli 1 '' 'queue-focus: empty title' add --wait '#w'

# ---- the reminder -----------------------------------------------------------------

wait_for 75 "a flash is broadcast" signal_seen Flash
flash=$(grep "$IFACE.Flash " "$SIGNALS" | head -n 1)
python3 - "$flash" <<'PY' || fail "unexpected flash: $flash"
import ast, json, re, sys
line = sys.argv[1]
payload = json.loads(ast.literal_eval(line[line.index("("):])[0])
assert set(payload) == {"style", "intensity", "palette", "title", "timer"}, payload
assert payload["style"] in {"wash", "wash2", "edges", "edgesSoft", "topbar", "topbarBeam"}, payload
assert payload["intensity"] == "normal", payload
assert payload["palette"] == "blue", payload
assert payload["title"] == "ship it", payload
assert re.fullmatch(r"\d+m", payload["timer"]), payload
PY

# ---- stopping -------------------------------------------------------------------

# Settings that cannot be written as the service stops are told to whoever
# stopped it, and on the bus, rather than in a window about to close.
"$BIN" settings
mv "$DATA/settings.json" "$TEST_ROOT/settings.json.saved"
mkdir "$DATA/settings.json"
call SetSettings '{"interval_min": 2}' >/dev/null
# The writer fails first, and tells the window; quitting tells it again.
wait_for 10 "the settings write fails" grep -q "could not save .*settings.json" "$TEST_ROOT/service.log"
quit_err=$("$BIN" quit 2>&1 >/dev/null) || fail "quit failed: $quit_err"
grep -q "queue-focus: warning: the settings could not be saved" <<<"$quit_err" ||
  fail "quit did not say the settings were not saved: $quit_err"
service_gone || fail "quit returned before the service had let go of its name"
wait_for 10 "the service exits" ended
signal_seen Stopping || fail "Stopping was not broadcast"
grep "$IFACE.DurabilityWarning " "$SIGNALS" | grep -q "the settings could not be saved" ||
  fail "the settings left unsaved at quit were not told on the bus"
python3 - "$DATA/tasks.json" <<'PY' || fail "the task file does not hold the queue"
import json, sys
stored = json.load(open(sys.argv[1]))
titles = sorted(t["title"] for t in stored["tasks"] if "--" not in t["title"])
assert titles == ["beside it", "fix login", "from the cli", "not yet crash-safe", "ship it"], titles
PY

# ---- stopped by a signal ----------------------------------------------------------

# Start the service as something a signal can stop: a script's background jobs
# ignore SIGINT.
start_service() {
  python3 -c 'import os, signal, sys
signal.signal(signal.SIGINT, signal.SIG_DFL)
os.execv(sys.argv[1], sys.argv[1:])' "$BIN" service >"$TEST_ROOT/service.log" 2>&1 &
  service_pid=$!
  stopping=$(signal_count Stopping)
  # Not `wait_for`, which would sleep through the moment it owns its name.
  local deadline=$((SECONDS + 10))
  until service_running; do
    [ "$SECONDS" -lt "$deadline" ] && kill -0 "$service_pid" 2>/dev/null ||
      fail "the service did not start: $(cat "$TEST_ROOT/service.log")"
  done
}

# `expect_stopped WHAT`: it ended as if asked to, and said so once.
expect_stopped() {
  local status=0
  wait_for 10 "the service ends on $1" ended
  wait "$service_pid" || status=$?
  [ "$status" -eq 0 ] || fail "$1 ended the service with $status: $(cat "$TEST_ROOT/service.log")"
  told_stopping() { [ "$(signal_count Stopping)" -gt "$stopping" ]; }
  wait_for 10 "Stopping is broadcast on $1" told_stopping
  [ "$(signal_count Stopping)" -eq $((stopping + 1)) ] || fail "$1 stopped the service twice"
}

expect_interval() {
  python3 -c 'import json, sys; sys.exit(json.load(open(sys.argv[1]))["interval_min"] != int(sys.argv[2]))' \
    "$DATA/settings.json" "$1" || fail "$2: the interval is not $1: $(cat "$DATA/settings.json")"
}

# A signal to end is a request to stop, as `quit` is: what the settings
# writer had not written yet is written, and the top bar is told not to take
# it for a crash.
rmdir "$DATA/settings.json"
interval=20
for signal in TERM INT HUP; do
  interval=$((interval + 1))
  start_service
  call SetSettings "{\"interval_min\": $interval}" >/dev/null
  kill -s "$signal" "$service_pid"
  expect_stopped "SIG$signal"
  expect_interval "$interval" "SIG$signal"
done
# From the moment it owns its name, open queue or not.
start_service
kill -s TERM "$service_pid"
expect_stopped "SIGTERM at the start"
# Held still, so that all of it is there at once when it goes on: two signals
# stop it once.
start_service
call GetState >/dev/null
kill -s STOP "$service_pid"
kill -s TERM "$service_pid"
kill -s HUP "$service_pid"
kill -s CONT "$service_pid"
expect_stopped "SIGTERM and SIGHUP"
# And a change that comes behind a request to stop is not taken and lost: it
# is in the file, or whoever sent it is not told that it was made. Both go
# out in order on one connection, and are there before the service goes on.
cat >"$TEST_ROOT/late-change.js" <<'EOF'
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
const [name, path, patch] = ARGV;
const loop = new GLib.MainLoop(null, false);
const send = (iface, method, args, answered) => Gio.DBus.session.call(
    name, path, iface, method, args, null, Gio.DBusCallFlags.NONE, 10000, null, (bus, result) => {
        try {
            bus.call_finish(result);
            answered(null);
        } catch (error) {
            answered(error);
        }
    });
const words = ['queue-focus', 'quit'].map(word => new TextEncoder().encode(`${word}\0`));
send('org.gtk.Application', 'CommandLine', new GLib.Variant('(oaaya{sv})', ['/', words, {}]), () => {});
send(`${name}1`, 'SetSettings', new GLib.Variant('(s)', [patch]), error => {
    print(error ? `refused: ${error.message}` : 'taken');
    loop.quit();
});
Gio.DBus.session.flush_sync(null);
print('sent');
loop.run();
EOF
start_service
call GetState >/dev/null
kill -s STOP "$service_pid"
gjs -m "$TEST_ROOT/late-change.js" "$NAME" "$OBJECT" '{"interval_min": 33}' >"$TEST_ROOT/late" &
late_pid=$!
wait_for 10 "both requests are sent" grep -q sent "$TEST_ROOT/late"
kill -s CONT "$service_pid"
wait "$late_pid" || fail "the late change was not answered"
expect_stopped "a quit with a change behind it"
if grep -q taken "$TEST_ROOT/late"; then
  expect_interval 33 "a change taken as the service stopped"
else
  expect_interval "$interval" "a change refused as the service stopped"
fi
# A service that does not answer is not waited for without end.
start_service
call GetState >/dev/null
kill -s STOP "$service_pid"
expect_cli 1 '' 'queue-focus: the running service did not stop' quit
# Nor for whoever reads what it says, who may not be reading.
status=0
timeout 30 "$BIN" quit 2>/dev/full || status=$?
[ "$status" -eq 1 ] || fail "quit that could not say why ended with $status, not 1"
kill -s CONT "$service_pid"
expect_cli 0 '' '' quit
expect_stopped "a quit it could answer"

# ---- started by the bus -------------------------------------------------------------

# With a service file, as installed. The bus is told of it only here: above,
# a call to a service that has stopped must not start one.
mkdir "$TEST_ROOT/services"
printf '[D-BUS Service]\nName=%s\nExec="%s" service\n' "$NAME" "$BIN" \
  >"$TEST_ROOT/services/$NAME.service"
gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
  --method org.freedesktop.DBus.ReloadConfig >/dev/null
expect_cli 0 '{"current":*' '' status
first=$(owner)
# A command goes to the process it found, by the name nobody else ever has. To
# the service's own name, the bus could start one for it that `hide` or `quit`
# had no use for, as the one it found went.
dbus-monitor --session type=method_call >"$TEST_ROOT/calls.log" 2>/dev/null &
calls_pid=$!
wait_for 10 "the bus is watched" grep -q NameLost "$TEST_ROOT/calls.log"
expect_cli 0 '' '' hide
command_sent() { grep -q 'member=CommandLine' "$TEST_ROOT/calls.log"; }
wait_for 10 "the command is seen on the bus" command_sent
kill "$calls_pid"
if grep "destination=$NAME" "$TEST_ROOT/calls.log" >&2; then
  fail "a command was sent to whoever has the service's name"
fi
expect_cli 0 '' '' quit
# A stand-in for a service that goes at a moment of its choosing: once the
# command has `reached` it and before it is told what to do, or once it is
# `told`, without an answer. The command is held still while it goes. One that
# is `closing` is off the bus when it is told, and lets go of its name after.
cat >"$TEST_ROOT/leaving-service.js" <<'EOF'
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
const [name, path, moment] = ARGV;
const loop = new GLib.MainLoop(null, false);
const bus = Gio.DBus.session;
bus.exit_on_close = false;
const daemon = (method, args) => bus.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus',
    'org.freedesktop.DBus', method, args, null, Gio.DBusCallFlags.NONE, -1, null).deepUnpack();
const leave = (invocation, answer) => {
    const [pid] = daemon('GetConnectionUnixProcessID', new GLib.Variant('(s)', [invocation.get_sender()]));
    const signal = which => GLib.spawn_command_line_sync(`sh -c "kill -s ${which} ${pid}"`);
    signal('STOP');
    answer();
    bus.flush_sync(null);
    bus.close_sync(null);
    GLib.usleep(300000);
    signal('CONT');
    loop.quit();
};
// What GDBus answers for an object that has gone, while its name has not.
const close = invocation => {
    invocation.return_dbus_error('org.freedesktop.DBus.Error.UnknownMethod', 'Object does not exist');
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, 300, () => loop.quit());
};
const offer = (iface, methods) =>
    Gio.DBusExportedObject.wrapJSObject(`<node><interface name="${iface.name}">${iface.xml}</interface></node>`, methods)
        .export(bus, path);
offer({name: `${name}1`, xml: '<method name="GetState"><arg type="s" direction="out"/></method>'},
    {GetState: () => '{}'});
offer({name: 'org.gtk.Actions', xml: '<method name="DescribeAll"><arg type="a{s(bgav)}" direction="out"/></method>'}, {
    DescribeAllAsync(_args, invocation) {
        const answer = () => invocation.return_value(new GLib.Variant('(a{s(bgav)})', [{}]));
        if (moment === 'reached') leave(invocation, answer);
        else answer();
    },
});
offer({name: 'org.gtk.Application', xml: `<method name="CommandLine"><arg type="o" direction="in"/>
    <arg type="aay" direction="in"/><arg type="a{sv}" direction="in"/><arg type="i" direction="out"/></method>`},
    {CommandLineAsync: (_args, invocation) => moment === 'closing' ? close(invocation) : leave(invocation, () => {})});
daemon('RequestName', new GLib.Variant('(su)', [name, 4]));
loop.run();
EOF
# `expect_left MOMENT STATUS ARGS...`: what the command comes to with that
# service. None is started for it that nobody asked for.
expect_left() {
  gjs -m "$TEST_ROOT/leaving-service.js" "$NAME" "$OBJECT" "$1" &
  local leaving_pid=$!
  wait_for 10 "the service that will leave owns its name" service_running
  expect_cli "$2" '' '*' "${@:3}"
  wait "$leaving_pid" || fail "the service that was to leave did not"
  service_running && fail "queue-focus ${*:3} started a service, as the one it found went once $1"
  return 0
}
# Gone before it was told, it left nothing to hide or to stop, and nothing was
# sent. Gone without an answer, what it did is not known.
expect_left reached 0 hide
expect_left reached 0 quit
expect_left reached 1 done --wait
grep -q "may still be applied" "$TEST_ROOT/err" && fail "a command that was not sent may still be applied"
expect_left closing 0 hide
grep -q UnknownMethod "$TEST_ROOT/err" || fail "hide was not told by a service that was closing"
expect_left closing 0 quit
grep -q UnknownMethod "$TEST_ROOT/err" || fail "quit was not told by a service that was closing"
expect_left closing 1 done --wait
grep -q UnknownMethod "$TEST_ROOT/err" || fail "done was not told by a service that was closing"
grep -q "may still be applied" "$TEST_ROOT/err" && fail "a command nobody took may still be applied"
expect_left told 0 hide
expect_left told 1 quit
expect_left told 3 done --wait
expect_cli 0 '{"current":*' '' status
first=$(owner)
expect_cli 0 '' '' restart
[ "$(owner)" != "$first" ] || fail "restart left the same service running"
mv "$DATA/tasks.json" "$TEST_ROOT/tasks.json.saved"
printf '{ not a queue' >"$DATA/tasks.json"
expect_cli 1 '' "$unreadable" restart
# One that cannot open the queue stops when asked to, like any other, and the
# top bar gives up trying it.
# It is there for a second only, which a busy machine can be too slow for.
stopping=$(signal_count Stopping)
quit_failed_start() {
  "$BIN" restart 2>/dev/null
  "$BIN" quit
  sleep 0.2
  [ "$(signal_count Stopping)" -gt "$stopping" ]
}
wait_for 5 "a service that could not start stops when asked to" quit_failed_start
# It owns its name before it opens the queue, so whoever started it reaches it
# before it knows that it cannot, and is told why rather than cut off.
expect_error GetState org.queuefocus.Error.Persistence "could not read $DATA/tasks.json"
wait_for 10 "the service that could not start has gone" service_gone
# That comes before anything that is wrong with the call.
expect_error Move org.queuefocus.Error.Persistence "could not read $DATA/tasks.json" 'uint64 1' 'bogus' 'int32 0'
wait_for 10 "the service that could not start has gone" service_gone
mv "$TEST_ROOT/tasks.json.saved" "$DATA/tasks.json"
expect_cli 0 '' '' restart
expect_cli 0 '' '' quit

echo "service integration passed: every D-Bus method, its errors and signals, the windows," \
  "a flash, the command line, a durability warning, a failed save, a failed start," \
  "and shutdown, asked for and by signal"
