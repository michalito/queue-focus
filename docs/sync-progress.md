# Sync implementation progress

The protocol and scope are in [sync-design.md](sync-design.md). Implementation
starts after the Sol and Opus design reviews are green. Each code checkpoint
requires local validation and Sol review until no blocking findings remain.

## Design reviews

- Sol round 1: two blockers. Preserve installed state and command IDs after a
  post-rename directory-fsync failure; validate reorder anchor placement
  tokens, including moves within a bucket and away/back. Both addressed.
- Sol round 2: green.
- Opus round 1: two blockers. Detect forked server history even after a raw
  restore catches up past the client's revision; define explicit native
  pending/settled results so drafts and undo are handled honestly. Both
  addressed in the revised design.
- Sol round 3: green on the Opus amendments and the additional clock,
  recovery, migration and observation rules.
- Opus round 2: green. Carry forward explicit bootstrap checkpoint rules,
  clear pending messages for old extensions, and queued-undo refusal tests.

Decisions retained after critical review: an HTTP failure without a receipt
does not prove a command was never applied; keep its identity and offer
repair/export. Recreating a completed queued task under a new ID is not the
same undo operation, so queued completion undo remains deferred in sync mode.
Two-second polling remains the first implementation because the current task
is visible even when the app's windows are closed.

## Checkpoints

- [x] Protocol and deterministic reducer, tests, Sol green.
- [x] SQLite server, HTTP and operator tools, tests, Sol green.
- [x] Client journal, transport and migration utility, tests, Sol green.
- [x] Shared engine, native apps, recovery and packaging, tests, Sol green.
- [x] Required Linux/macOS checks and end-to-end verification; optional macOS UI automation blocked as noted below.

Checkpoint one: 23 new sync tests; all 157 core/golden/FFI tests and
`make check-core` passed. Sol code review round 1 returned green and
independently reran all 157 tests. Full Linux checks, tests, GTK widget and
D-Bus service integration passed. The initial installer fixture failed due
to macOS archive metadata files; removing those files fixed the test.

Checkpoint two: 12 server tests and one additional core restore test. All
170 core/golden/FFI/server tests and targeted Clippy checks passed. Sol code
review round 1 returned green and independently ran the server and core
restore tests. The deployment image built using Rust 1.92. Compose validation
and a container smoke test passed: non-root read-only operation, initialization,
authentication, command retry after restart, consistent backup, generation
rotation and SIGTERM shutdown. No VPS deployment has been performed.

Checkpoint 3a (client journal/projection) is green after two Sol rounds.
Round one found that malformed persisted command bodies were not rejected
at open. Pure command syntax validation now checks pending and recovery
intents without rejecting valid conflicts or expired requests. Eighteen
client tests cover journal replay, stable handles, acknowledgement/save
failure boundaries, focus/undo guards, timer continuity, locking, bounds and
corrupt files. Clippy and the existing core/FFI/server suites passed on macOS;
Linux also passed, including the final syntax-validation amendment.

Checkpoint 3b (HTTP worker and resumable setup/recovery utility) is green.
Eleven transport/migration tests cover HTTPS/redirect/body limits, credential
identity, worker acknowledgement and auth suspension, first/second-device
migration, lost acknowledgements, interrupted activation, changed local
source, backups and recovery exports. All 199 targeted core/golden/FFI/client/
server tests and Clippy passed on macOS and Linux. Rust 1.92 compilation of
the client and server passed. Sol found one nonblocking CLI argument panic;
the guard was fixed and re-reviewed green, with no outstanding findings.

The server now checks the client's persisted device UUID against its token
before any mutation, preventing a mistakenly copied credential from attributing
work to the other installation. The API and design docs include this header.

Checkpoint 4a (shared engine command boundary and host lifetime) is green
after Sol review and amendments. Native intents now produce durable queued
edits or Pending focus commands, with persisted settlement status. Queue and
status revisions are separate. The host locks the directory for its lifetime
and refuses partial setup without falling back to standalone mode. Eight new
tests include two native hosts sharing queue, Now and pause over HTTP.
All 207 targeted tests and Clippy passed on macOS and Linux.

Checkpoint 4b (macOS host and pending UI) is green after Sol review. The FFI
owns one worker outside recoverable engine state; reopening discards a stale
in-flight response and retries the durable journal. Swift receives typed sync
status and settlements, keeps pending drafts, uses server undo eligibility,
and reports pending shortcut results truthfully. The existing standalone
stale-undo test caught a regression that was fixed and re-reviewed.
All 209 targeted Rust tests and Clippy pass; the macOS app builds, 145 app
unit tests pass (one existing system-shortcut known issue), and all seven
Swift binding tests pass.

Checkpoint 4c (GNOME service, GTK and Shell) is green after Sol review.
Only the primary application opens the locked host. GTK and Shell show shared
status, retain pending drafts until a receipt, and use server undo. A two-device
native D-Bus/HTTP test verifies convergence, Now/pause, offline capture through
restart, reconnect without duplication and queued-undo refusal. The real GJS
adapter and headless GNOME 50 Shell tests pass, including durable status fallback
when the settlement event is missed. The headless fixture waits for the actual
virtual pointer position and enables animations despite software rendering so
both animation preferences are exercised.

Checkpoint 5 (native recovery and packaging) is green after two Sol rounds.
Rejected intent is readable/copyable in Settings, with explicit confirmed
dismissal and export into a new private directory. Live export retains the
source lock, pending commands and unflushed settings, and excludes credentials.
The Linux installer and Debian package include qf-sync; the Mac app bundles a
signed helper built for both architectures. Sol found that clearing suspension
did not reset the halted worker, and that GTK cached dismissal sensitivity
across quarantine transitions. Both were fixed and re-reviewed green. A new
HTTP test verifies retry after 401 without app restart, preserving command
identity, and refuses retry for quarantined history.

Final validation: 226 Linux Rust tests plus the isolated GTK widget test,
Python/JavaScript/installer/version checks, both native D-Bus service suites,
real GJS adapter and headless GNOME 50 Shell suites pass. macOS required checks,
core/FFI tests, seven Swift binding tests and 145 app unit tests pass (one existing
system-shortcut known issue). Rust 1.92 checks pass. The universal macOS release
dry run passes, including the signed helper; the Debian package builds and both
packaged executables run. The non-root, read-only server container passes health,
authentication, initialization, mutation retry after restart, backup and generation
rotation checks.

The optional macOS UI suite could not initialize: XCTest timed out enabling
automation mode before running tests. It remains unverified on this machine;
no permissions or system settings were changed to work around it. This does
not affect the required CI suite, where UI automation is an opt-in dispatch.

Nothing has been activated in the user's app data or deployed to the VPS.

## The sync loop, December 2026

A pass over what lies between a change on a device and the server's answer,
and over what a connected device costs while nothing happens. The design is
in [sync-design.md](sync-design.md), under "Idle polls" and "HTTP and server
persistence". Astra reviewed each checkpoint and Fable advised on the design.

| | 0.7.2 | now |
|---|---|---|
| Idle device, journal written per minute | 22 times, 0.6 to 2 MB | not at all |
| Idle device, synced server writes per minute | one per poll, about 25 | at most 1 |
| The 1,000th edit made offline | 1.1 s | 3 to 7 ms |
| A change to Now confirmed, median | 735 ms | 65 ms |
| Thirty offline edits sent, Now free again | 29 s | 0.3 s |
| The server redeployed behind Traefik | every device stops until Retry | offline until it is back |

Measured on one machine with the server on loopback: the two about Now with
the GNOME service and its command line, those above them with the real client
and server and 60 to 200 tasks. The last row is what a real Traefik answers
while a container is recreated, played back to both services: 0.7.2 still
stood still 40 seconds after the server was back, this version was in step
after three.

Decided, and why:

- Long polling waits. It would hold the one worker while an edit wants to go
  out, and with idle polls this cheap it would save little.
- One command per exchange stays: with replies taken in as they come, the
  journal goes out as fast as the server answers.
- Peers up to 0.7.2 work with this version in any mix. Such a device still
  costs the server a write with each poll, as it stops for good at a server
  time that went back.
- Where the machine's clock is set back, the server's time goes on. Up to 0.7.3
  it stood still until the clock had caught up, and every running timer with
  it. A clock that takes the time of day only at its start was tried and
  dropped: two servers that overlap, or one before and after a restart, then
  disagree about the time though the machine's clock is right.
- A quarantine that could not be saved is not carried over a panic of the
  engine on macOS. The server says so again at the next exchange, which
  names the queue and so cannot do harm.

## The sync server, December 2026

A pass over the server itself: who it lets in, what it says when something
goes wrong, and what its operator can do. Nothing changes on the wire or in the
file, so 0.7.4 can take the server's place again at any time. Astra reviewed
each checkpoint and Fable advised on the design.

| | 0.7.4 | now |
|---|---|---|
| Eight strangers who send slowly | every device and `/health` get 503, for 30 s | nobody notices |
| Something in the file is damaged | devices are refused and stop, the log is empty | devices wait, the log says what |
| Told to stop, with half a request open | never; Docker kills it after 10 s | 3 s, and its clock is saved |
| A device is lost | its UUID, which revokes it, is lost with it | `devices` lists them all |
| `restore-generation` on the queue being served | done, and every device in recovery | refused |

Decided, and why:

- The IDs of deleted tasks stay in the state that every command writes again;
  [sync-design.md](sync-design.md) has what that costs, and when to move them.
- `restore-generation` asks SQLite for the file to itself rather than a lock
  file of the server's own. That sees a server of any version, and leaves
  nothing in the directory.
- `/health` does not look into the queue. A proxy takes a server that is
  not healthy out of service, and its 404 tells a device less than a 500.
