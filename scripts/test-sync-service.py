#!/usr/bin/env python3
"""Two real GNOME processes on private buses share a real local sync server."""
import json
import os
from pathlib import Path
import re
import select
import signal
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target/debug"
NAME = "org.queuefocus.QueueFocus"
OBJECT = "/org/queuefocus/QueueFocus"
processes = []
PENDING = re.compile(r"Sent, waiting for confirmation \([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\)")


def run(argv, env=None, ok=True):
    result = subprocess.run([str(arg) for arg in argv], env=env, text=True,
                            capture_output=True, timeout=15)
    if ok and result.returncode:
        # Enrollment stdout contains credentials. Never include stdout here.
        raise AssertionError(f"{Path(argv[0]).name} failed: {result.stderr}")
    return result


def wait_for(predicate, label, timeout=18):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.1)
    raise AssertionError(f"Timed out: {label}")


def launch(argv, **kwargs):
    process = subprocess.Popen([str(arg) for arg in argv], **kwargs)
    processes.append(process)
    return process


def first_line(stream, label):
    if not select.select([stream], [], [], 10)[0]:
        raise AssertionError(f"{label} did not start")
    line = stream.readline().strip()
    assert line, f"{label} exited before startup"
    return line


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)


with tempfile.TemporaryDirectory(prefix="qf-sync-native-") as temporary:
    root = Path(temporary)
    logs = []
    succeeded = False
    try:
        database = root / "server/queue.db"
        run([BIN / "qf-sync-server", "init", database])
        # Preloaded into each service: syncing a directory fails while the
        # device's marker exists, so a save commits short of durable storage.
        shim = root / "fail-dir-sync.so"
        run(["cc", "-shared", "-fPIC", "-o", shim, ROOT / "scripts/fail-dir-sync.c", "-ldl"])

        def server_start(address):
            process = launch([BIN / "qf-sync-server", "serve", database, address],
                             stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
            line = first_line(process.stderr, "sync server")
            match = re.search(r"127\.0\.0\.1:\d+", line)
            assert match, "server did not report its loopback address"
            return process, match[0]

        server, address = server_start("127.0.0.1:0")
        devices = []
        for index, mode in enumerate(["initialize", "shared"]):
            directory = root / f"device-{index}"
            directory.mkdir(mode=0o700)
            runtime = directory / "runtime"
            runtime.mkdir(mode=0o700)
            data = directory / "data/queue-focus"
            enrollment = run([BIN / "qf-sync-server", "enroll", database, f"fixture-{index}"]).stdout
            values = dict(line.split(": ", 1) for line in enrollment.splitlines())
            token = directory / "credential.json"
            token.write_text(json.dumps({"token": values["Token"]}))
            token.chmod(0o600)
            run([BIN / "qf-sync", "setup", data, f"http://{address}",
                 values["Device"], token, mode, "--allow-loopback-http"])
            token.unlink()
            config = directory / "bus.conf"
            config.write_text(f"""<busconfig><type>session</type>
<listen>unix:tmpdir={runtime}</listen><auth>EXTERNAL</auth>
<policy context="default"><allow own="*"/><allow send_destination="*"/>
<allow receive_sender="*"/></policy></busconfig>""")
            bus = launch(["dbus-daemon", "--nofork", f"--config-file={config}", "--print-address=1"],
                         stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            bus_address = first_line(bus.stdout, "private bus")
            env = dict(os.environ, DBUS_SESSION_BUS_ADDRESS=bus_address,
                       XDG_DATA_HOME=str(directory / "data"), XDG_RUNTIME_DIR=str(runtime),
                       XDG_CONFIG_HOME=str(directory / "config"), XDG_CACHE_HOME=str(directory / "cache"),
                       GIO_USE_VFS="local", GTK_A11Y="none", GDK_BACKEND="x11",
                       GSK_RENDERER="cairo", GSETTINGS_BACKEND="memory")
            log = (directory / "service.log").open("w+")
            logs.append(log)
            marker = directory / "fail-dir-sync"
            service_env = dict(env, LD_PRELOAD=str(shim), QF_FAIL_DIR_SYNC=str(marker))
            app = launch([BIN / "queue-focus", "service"], env=service_env, stdout=log, stderr=log)
            devices.append({"env": env, "service_env": service_env, "app": app, "data": data,
                            "log": log, "log_path": directory / "service.log", "marker": marker})

        def state(device):
            return json.loads(run([BIN / "queue-focus", "status"], device["env"]).stdout)

        def owner_pid(device):
            """The process that owns the name, asked of the bus itself, which
            starts nothing: the command line would start a service of its own,
            without the preloaded library, if none owned it yet."""
            result = run(["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus",
                          "--object-path", "/org/freedesktop/DBus", "--method",
                          "org.freedesktop.DBus.GetConnectionUnixProcessID", NAME], device["env"], ok=False)
            match = re.search(r"uint32 (\d+)", result.stdout)
            return int(match[1]) if match else None

        def relaunch(device):
            device["app"] = launch([BIN / "queue-focus", "service"], env=device["service_env"],
                                   stdout=device["log"], stderr=device["log"])
            wait_for(lambda: owner_pid(device) == device["app"].pid, "the relaunched service owns the name")

        def call(device, method, *args, pending=False):
            result = run(["gdbus", "call", "--session", "--dest", NAME, "--object-path", OBJECT,
                          "--method", f"{NAME}1.{method}", *args], device["env"], ok=not pending)
            if pending:
                assert result.returncode and "org.queuefocus.Error.Pending:" in result.stderr, result.stderr
                # Clients read the command id back out of the parentheses.
                assert PENDING.search(result.stderr), result.stderr
            return result

        def cli_pending(device, *argv):
            """A CLI change to the shared Now: neither done (0) nor failed (1)."""
            result = run([BIN / "queue-focus", *argv], device["env"], ok=False)
            assert result.returncode == 3, (result.returncode, result.stdout, result.stderr)
            assert PENDING.search(result.stdout), result.stdout

        a, b = devices
        for device in devices:
            wait_for(lambda: owner_pid(device) == device["app"].pid, "the service owns the name")
        wait_for(lambda: all(state(d)["sync"]["state"] == "online" for d in devices), "clients online")
        # The views read these from the service instead of working them out.
        assert all(state(d)["sync"]["summary"] == "Synced"
                   and state(d)["sync"]["focus_available"] is True for d in devices)
        run([BIN / "queue-focus", "add", "Alpha"], a["env"])
        wait_for(lambda: all([t["title"] for t in state(d)["next"]] == ["Alpha"]
                            and state(d)["sync"]["pending"] == 0 for d in devices), "queued capture")
        assert all(state(d)["current"] is None for d in devices), "ordinary add acquired Now"
        call(a, "Promote", str(state(a)["next"][0]["id"]), pending=True)
        wait_for(lambda: all(state(d)["current"] and state(d)["current"]["title"] == "Alpha"
                            and state(d)["sync"]["pending"] == 0 for d in devices), "shared Now")
        call(b, "TogglePause", pending=True)
        wait_for(lambda: all(state(d)["current"]["paused_at"] is not None
                            and state(d)["sync"]["pending"] == 0 for d in devices), "shared pause")
        elapsed = [state(d)["current"]["paused_at"] - state(d)["current"]["started_at"] for d in devices]
        assert abs(elapsed[0] - elapsed[1]) <= 1, elapsed

        stop(server)
        wait_for(lambda: all(state(d)["sync"]["state"] == "offline" for d in devices), "offline status")
        assert all(state(d)["sync"]["focus_available"] is False for d in devices)
        run([BIN / "queue-focus", "add", "Offline capture"], a["env"])
        assert state(a)["sync"]["pending"] == 1
        assert state(a)["sync"]["summary"] == "1 change saved on this device, waiting to sync."
        run([BIN / "queue-focus", "quit"], a["env"])
        a["app"].wait(timeout=5)
        relaunch(a)
        wait_for(lambda: state(a)["sync"]["pending"] == 1, "journal survives app restart")
        refused = run(["gdbus", "call", "--session", "--dest", NAME, "--object-path", OBJECT,
                       "--method", f"{NAME}1.TogglePause"], a["env"], ok=False)
        assert refused.returncode and "wait for sync" in refused.stderr, refused.stderr
        server, _ = server_start(address)
        wait_for(lambda: all(state(d)["sync"]["pending"] == 0
                            and [t["title"] for t in state(d)["next"]] == ["Offline capture"]
                            for d in devices), "offline capture converges without duplication", timeout=40)
        alpha = state(b)["current"]["id"]
        call(b, "CompleteCurrent", pending=True)
        wait_for(lambda: all(state(d)["current"] and state(d)["current"]["title"] == "Offline capture"
                            and state(d)["sync"]["pending"] == 0 for d in devices), "shared completion")
        assert state(b)["sync"]["undo"]["task"] == alpha
        call(b, "UndoComplete", str(alpha), pending=True)
        wait_for(lambda: all(state(d)["current"] and state(d)["current"]["title"] == "Alpha"
                            and state(d)["sync"]["pending"] == 0 for d in devices), "server undo")
        queued = state(a)["next"][0]["id"]
        call(a, "Complete", str(queued))
        assert "false" in call(a, "UndoComplete", str(queued)).stdout, "queued completion offered undo"
        wait_for(lambda: all(not state(d)["next"] and state(d)["sync"]["pending"] == 0
                            for d in devices), "queued deletion")
        cli_pending(a, "add", "!Final")
        wait_for(lambda: all(state(d)["current"] and state(d)["current"]["title"] == "Final"
                            and state(d)["sync"]["pending"] == 0 for d in devices), "CLI add to Now")
        cli_pending(b, "done")
        wait_for(lambda: all(state(d)["current"] and state(d)["current"]["title"] == "Alpha"
                            and state(d)["sync"]["pending"] == 0 for d in devices), "CLI completion")
        for device in devices:
            assert json.loads((device["data"] / "tasks.json").read_text())["tasks"].startswith("Sync is enabled")

        # A save that commits short of durable storage is told once, by
        # whoever was handed it, however often the service retries meanwhile:
        # every request and every second. With no window shown, it goes on the
        # bus too, for the top bar.
        # Watched on the bus itself, whoever owns the name, so a service that
        # restarts cannot slip a signal past before it is watched again.
        signals = root / "signals-a.log"
        launch(["stdbuf", "-oL", "dbus-monitor", "--session",
                f"type=signal,interface={NAME}1,member=DurabilityWarning"],
               env=a["env"], stdout=signals.open("w"), stderr=subprocess.DEVNULL)
        wait_for(lambda: "member=NameLost" in signals.read_text(), "the bus watched")

        def told(device):
            """How many times the service has told of a failed directory sync."""
            return device["log_path"].read_text().count("Input/output error")

        def on_bus():
            return signals.read_text().count("member=DurabilityWarning")

        def outage(device, cause, label, bus=1):
            before, bus_before = told(device), on_bus()
            device["marker"].touch()
            cause()
            wait_for(lambda: state(device)["sync"]["state"] == "durability", f"{label} short of storage")
            # Each request retries, as does each second: none of it is news.
            for _ in range(5):
                call(device, "SetSettings", "'{}'")
            time.sleep(1)
            assert told(device) == before + 1, (label, told(device) - before)
            assert on_bus() == bus_before + bus, (label, "on the bus", on_bus() - bus_before)
            device["marker"].unlink()
            wait_for(lambda: state(device)["sync"]["state"] == "online", f"{label} made crash-safe")
            assert told(device) == before + 1, (label, "told again once cured")

        # A receipt saved short of storage: the exchange that brought it was
        # handed the failure, and tells it.
        def serve_again():
            global server
            server, _ = server_start(address)

        stop(server)
        wait_for(lambda: state(a)["sync"]["state"] == "offline", "offline for the receipt")
        run([BIN / "queue-focus", "add", "Short of storage"], a["env"])
        outage(a, serve_again, "a receipt")
        wait_for(lambda: state(a)["sync"]["pending"] == 0, "the receipt's change synced")
        # A change to Now saved short of storage: its answer says only that
        # it is pending, so the service tells the rest.
        short = next(t["id"] for t in state(a)["next"] if t["title"] == "Short of storage")
        outage(a, lambda: call(a, "Promote", str(short), pending=True), "a change to Now")
        wait_for(lambda: state(a)["current"] and state(a)["current"]["title"] == "Short of storage",
                 "the change to Now applied once crash-safe")
        # With a window shown, it is told there, and not on the bus as well.
        run([BIN / "queue-focus", "show"], a["env"])
        outage(a, lambda: call(a, "TogglePause", pending=True), "a pause with a window shown", bus=0)
        wait_for(lambda: state(a)["current"]["paused_at"] is not None and state(a)["sync"]["pending"] == 0,
                 "the pause applied once crash-safe")
        run([BIN / "queue-focus", "hide"], a["env"])
        # Short of storage when the service starts: nobody was handed it, and
        # the service tells it.
        def restart():
            run([BIN / "queue-focus", "quit"], a["env"])
            a["app"].wait(timeout=5)
            relaunch(a)
        outage(a, restart, "a start")

        # An outage begun by a change made over the bus is told with that
        # change, and not again by the reply to a poll that was on its way.
        bus_before = on_bus()
        server.send_signal(signal.SIGSTOP)
        try:
            # The worker polls every two seconds: well within this, a poll
            # goes out and waits on the held server.
            time.sleep(3.5)
            a["marker"].touch()
            call(a, "Add", "'held reply'", "'later'")
        finally:
            server.send_signal(signal.SIGCONT)
        wait_for(lambda: state(a)["sync"]["state"] == "durability", "the change short of storage")
        for _ in range(5):
            call(a, "SetSettings", "'{}'")
        time.sleep(1)
        assert on_bus() == bus_before + 1, ("a change and a reply", on_bus() - bus_before)
        a["marker"].unlink()
        wait_for(lambda: state(a)["sync"]["state"] == "online", "the change made crash-safe")
        # Told to wait, a command line holds on to the server's answer for a
        # change to Now, and ends on it: done, still waiting, or refused.
        def cli(device, *argv):
            return subprocess.run([str(BIN / "queue-focus"), *argv], env=device["env"],
                                  text=True, capture_output=True, timeout=90)

        def ready(device):
            wait_for(lambda: state(device)["sync"]["focus_available"] is True
                     and state(device)["sync"]["pending"] == 0, "Now can change")

        def in_step():
            """Both devices show the same queue, with nothing left to send:
            a change to Now sent before one has seen the other's last change
            would be refused for it."""
            views = [state(d) for d in devices]
            queues = [{bucket: [t["title"] for t in view[bucket]] for bucket in ("now", "side", "next", "later")}
                      for view in views]
            return queues[0] == queues[1] and all(view["sync"]["pending"] == 0 for view in views)

        wait_for(in_step, "both devices in step")
        ready(b)
        title = state(b)["current"]["title"]
        done = cli(b, "done", "--wait")
        assert (done.returncode, done.stdout) == (0, f"done: {title}\n"), (done.returncode, done.stdout, done.stderr)
        assert PENDING.search(done.stderr), "the id is said while it waits"
        # With the server held still, it has waited as long as it was told.
        ready(b)
        server.send_signal(signal.SIGSTOP)
        try:
            held = cli(b, "add", "--wait=2", "!Held")
        finally:
            server.send_signal(signal.SIGCONT)
        assert held.returncode == 3 and PENDING.search(held.stdout), (held.returncode, held.stdout, held.stderr)
        wait_for(lambda: state(b)["current"] and state(b)["current"]["title"] == "Held"
                 and state(b)["sync"]["pending"] == 0, "the held add applied once the server moves")
        # Held still past a change to Now's lifetime, the server refuses it.
        ready(b)
        server.send_signal(signal.SIGSTOP)
        try:
            late = subprocess.Popen([str(BIN / "queue-focus"), "done", "--wait=60"], env=b["env"],
                                    text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            time.sleep(12)
        finally:
            server.send_signal(signal.SIGCONT)
        out, err = late.communicate(timeout=60)
        assert late.returncode == 4 and "expired" in err and not out, (late.returncode, out, err)
        # A service lost while the command waits leaves the answer unknown,
        # not failed: the change it sent is in its journal, and applied once
        # it is back.
        ready(b)
        before = state(b)["current"]["title"]
        server.send_signal(signal.SIGSTOP)
        try:
            lost = subprocess.Popen([str(BIN / "queue-focus"), "done", "--wait=60"], env=b["env"],
                                    text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            wait_for(lambda: state(b)["sync"]["focus_command"] is not None, "the completion sent")
            b["app"].kill()
            out, err = lost.communicate(timeout=30)
        finally:
            server.send_signal(signal.SIGCONT)
        assert lost.returncode == 3 and PENDING.search(err) and "stopped" in err, (lost.returncode, out, err)
        relaunch(b)
        wait_for(lambda: state(b)["sync"]["pending"] == 0 and state(b)["current"]["title"] != before,
                 "the completion applied once the service is back", timeout=40)
        # A service told to stop while a command waits ends it as waiting.
        ready(b)
        before = state(b)["current"]["title"]
        server.send_signal(signal.SIGSTOP)
        try:
            left = subprocess.Popen([str(BIN / "queue-focus"), "done", "--wait=60"], env=b["env"],
                                    text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            wait_for(lambda: state(b)["sync"]["focus_command"] is not None, "the completion sent")
            run([BIN / "queue-focus", "quit"], b["env"])
            out, err = left.communicate(timeout=30)
        finally:
            server.send_signal(signal.SIGCONT)
        assert left.returncode == 3 and PENDING.search(out), (left.returncode, out, err)
        b["app"].wait(timeout=5)
        relaunch(b)
        wait_for(lambda: state(b)["sync"]["pending"] == 0 and (state(b)["current"] or {}).get("title") != before,
                 "that completion applied once the service is back", timeout=40)
        # Only `--wait` and `--wait=SECS` are options, and `--` ends them.
        added = cli(b, "add", "--", "--waiting")
        assert added.returncode == 0, (added.returncode, added.stdout, added.stderr)
        assert any(t["title"] == "--waiting" for t in state(b)["next"]), "a title that looks like an option"
        nothing = cli(b, "add", "--wait")
        assert (nothing.returncode, nothing.stderr) == (1, "nothing to add\n"), (nothing.returncode, nothing.stderr)
        print("native sync integration passed: two primary services, forwarded CLI, shared Now/pause/undo, offline restart and convergence, durability outages told once, commands that wait for the server's answer")
        succeeded = True
    finally:
        for process in reversed(processes):
            stop(process)
        for log in logs:
            if not succeeded:
                log.seek(0)
                print(log.read()[-6000:])
            log.close()
