# macOS port: progress

One Rust engine, native shells, identical data files. This file tracks the plan
step by step and records each phase review. Tick a box only when the step is
done and its checks pass.

Reviews after every phase: GPT (gpt-6.1-sol, xhigh) reviews the finished phase
for correctness and a green build; Claude Fable reviews the design of the next
phase before it starts.

Linux suites run in a disposable Ubuntu 26.04 container with GNOME Shell 50,
because this Mac cannot build the GTK crate.

## Phase 0. Decisions

- [x] Minimum macOS 14
- [x] Developer ID distribution with notarization, no App Sandbox. Until
      there is a Developer ID, releases are signed ad hoc and not notarized
      (the user's call, 2 October 2026); the README says how to open one.
- [x] Universal binary (arm64 and x86_64)
- [x] Hotkeys: Control Option Q queue, Control Option Shift Q quick add,
      Control Option B board, Control Option D complete current
- [x] Deliberate differences: right click pauses, fixed-width popover with
      tooltips, flash on the main display, configurable title width cap

## Phase 1. Lift the engine into the core crate

- [x] 1. Platform-aware data directory, a test per branch
- [x] 2. Elapsed formatters and the flash event in the core
- [x] 3. Core task state (persist, roll back, warn, revision, undo); 11 tests ported
- [x] 4. Core settings store (dirty, backoff, flush, tick); 6 tests ported
- [x] 5. Core reminder (tick, flash now, status); 13 tests ported
- [x] 6. Engine facade; D-Bus handler maps one to one. Added `make test-service`,
      which drives the real binary over D-Bus: it passes on the old handler and
      the new one, and fails on a deliberately broken one
- [x] 7. Full Linux suite green except `make test-extension-shell` (see notes);
      version 0.5.1 committed. Publishing is yours: merge, then `make install`
- [x] Review: GPT phase review green (third pass)
- [x] Review: Fable approves the Phase 2 design (with changes, all taken)

## Phase 2. FFI crate

- [x] 1. `crates/qf-ffi` static library with UniFFI proc macros
- [x] 2. Engine object, records, enums, error enum. Per the design review,
      a time of day is an hour-and-minute record rather than an `HH:MM`
      string, and records are named so they never shadow Swift
- [x] 3. Constructor takes a directory; `tick` returns `TickResult` with the
      flash and every problem to report
- [x] 4. `uniffi.toml` (module `QfCore`) and a bindgen binary, in its own
      `crates/uniffi-bindgen` crate per the design review
- [x] 5. `scripts/build-mac-core.sh` and `make mac-core`: XCFramework and
      generated Swift inside the `macos/QfCore` package
- [x] 6. FFI tests through the exported API (20); `make test-core` and
      `make check-core` on either OS; `make test-mac-core` runs Swift tests
      of the bindings against the real library
- [x] Review: GPT phase review green (third pass)
- [x] Review: Fable approves the Phase 3 design (with changes, all taken)

## Phase 3. App scaffold and menu bar

- [x] 1. `macos/` Xcode project: accessory app, macOS 14, hardened runtime,
      Rust build phase (`RustCore`, rebuilds only on change, one
      architecture in Debug), unit and UI test targets, shared scheme
- [x] 2. Main-actor model owning the engine; 1 Hz tick in every run loop mode
- [x] 3. Launch: unreadable task file alerts and quits; unreadable settings
      warn; a second copy of the app quits; nothing opens at launch
- [x] 4. Status item: tag dot, title cut to a width in points, timer;
      left click popover, right click (or Control-click) pause
- [x] 5. Popover: Now card, view buttons, gear menu, add field (Return,
      Command-Return), Side cards, Done row with Undo, inline messages
- [x] 6. Launch at login toggle (gear menu and Settings)
- [x] 7. Milestone: 20 unit tests and 8 UI tests drive the real status item,
      popover and windows; a universal Release build launches under the
      hardened runtime. Queue, Board and Settings windows hold minimal real
      content until Phase 4
- [x] Review: GPT phase review green (fourth pass)
- [x] Review: Fable approves the Phase 4 design (with changes, all taken)

## Phase 4. Windows

- [x] 1. Queue window: three bands, every task key, tag tint, drags and drops
      (banner, headings, "empty" lines, the Later shelf open or closed)
- [x] 2. Board window: quadrants split three to two, drag and drop with the
      insertion line, Now panel and heading promote and ring, the current
      task can be dragged out of Now
- [x] 3. Settings: Reminder (with Try it and Flash now), Quiet, Appearance,
      Menu bar, Quick add, Keyboard, General
- [x] 4. Quick add panel: floating, non-activating, opened with ⌘N for now;
      Phase 6's global shortcut opens the same panel
- [x] 5. Shared row component with context menu, inline rename and tooltips
      only on cut titles
- [x] Review: GPT phase review green (third pass)
- [x] Review: Fable approves the Phase 5 design (with changes, all taken)

## Phase 5. Flash overlay

- [x] 1. Click-through, non-activating panel above everything on the main screen
- [x] 2. Six styles from the `flash.js` tables
- [x] 3. The card: NOW, capped title, timer
- [x] 4. Reduce Motion: still for 1.5 s
- [x] 5. A new flash replaces a running one; panel released at the end
- [x] 6. Hidden launch argument to render a style; Flash now uses the engine
- [x] Review: GPT phase review green (second pass)
- [x] Review: Fable approves the Phase 6 design (with changes, all taken)

## Phase 6. Hotkeys, notifications, automation

- [x] 1. KeyboardShortcuts with the four actions and a recorder in Settings
- [x] 2. Complete-current notification with Undo; fallback to the popover
- [x] 3. Empty Now reports nothing to complete
- [x] 4. One notification per durability or settings failure
- [x] 5. Optional: URL scheme (add, show) and App Intents
- [x] Review: GPT phase review green (fourth pass)
- [x] Review: Fable approves the Phase 7 design (with changes, all taken)

## Phase 7. Quality

- [x] 1. Swift unit tests against a temporary engine (golden files too)
- [x] 2. Parity tests: status title, truncation, hotkey collisions
- [x] 3. UI tests: popover add, complete, undo; Board drag; settings to file
- [x] 4. README audit and recorded differences (table below)
- [x] 5. Accessibility: VoiceOver labels, Reduce Motion, Increase Contrast
- [ ] 6. Overlay on a second display and over full screen; crowded menu bar:
      hand checks (below), not yet made. A hidden status item still lends
      SwiftUI's window actions to the shortcuts (AppWindowsTests)
- [x] Review: GPT phase review green (sixth pass, with the test runs)
- [x] Review: Fable approves the Phase 8 design (with changes, all taken)

## Phase 8. Release

- [x] 1. `scripts/set-version` also sets the Xcode marketing version
- [x] 2. macOS CI job (and a Linux one: there was none)
- [x] 3. `scripts/release-mac.sh`: archive, sign, notarize, staple, DMG
      (dry run checked here; the real run needs the Developer ID), and an
      unsigned release (`--unsigned`) until there is one
- [x] 4. GitHub Release, unsigned: 0.7.0, the first (0.6.0 was never
      published), with the hand checks of Phase 9 still to make. A Homebrew
      cask from 0.7.1, in michalito/homebrew-tap; Sparkle later
- [x] 5. README macOS section and Source layout
- [x] Review: GPT phase review green (third pass, with the unsigned release)

## Phase 9. After the hand checks

The hand checks on the first 0.6.0 build passed but for three points, which
are answered here before the release.

- [x] 1. A task added while Now is empty is the current one (the engine, so
      both apps)
- [x] 2. The popover points at the status item's right end, the one part
      that stays still when the title changes, and stays put
- [x] 3. The task in the centre of the menu bar, a setting: a label over the
      menu bar, the status item kept as a dot
- [x] 4. An icon of its own, asked for at the hand checks: the GNOME icon's
      three bars as an Icon Composer document, Liquid Glass from macOS 26,
      a flat icon before
- [x] Review: Fable approves the design
- [x] Review: GPT review green (sixth pass, and the icon's own)
- [ ] 5. 0.7.0 built, and the hand checks of what changed since the first
      0.6.0 build

## Notes

Deliberate differences from GNOME, so far:
- Queue and Board are two windows, not two pages of one; `q` and `b` open
  the other and keep this one open. Escape and ⌘W close a window; ⌘Q quits
  the app. ⌘1 and ⌘2 open Queue and Board, ⌘, Settings, ⌘N quick add.
- A task completed from a window can be undone from the popover.
- Settings has a Menu bar section (the title's width in points) where GNOME
  has Top bar; Mac-only settings live in UserDefaults.
- The look is the GNOME app's, as libadwaita 1.5 draws it on Ubuntu 24.04
  (`Support/Adwaita.swift`): its colours, the stylesheet's sizes, header
  bars, cards, chips, switches and segmented choices; the popover is GNOME
  Shell's menu, dark whatever the Mac's appearance. What still differs:
  SF at 14 pt where GNOME has Ubuntu Sans at 11 pt (a line of the same
  length); GNOME's 55% grey text is the readable grey (4.5 to 1); the
  window's own buttons sit at the header bar's start, the title bar made
  taller by an empty compact toolbar to centre them (a full-height one
  takes the header bar's clicks); Queue and Board in the header bar open
  the other window; the task menu is a Mac menu, without key hints (a
  menu button's key equivalents act while it is in the window); the
  popover keeps its arrow. Its columns grow with their titles as GNOME's
  do, up to the screen's width, and only grow while it is open. The
  header bar holds no toolbar items: a toolbar rebuilt with every tick of
  the clock crashed AppKit's layout. The scenes ask for a hidden title
  bar themselves: set only on the window, SwiftUI put its own back at the
  next update.
- The keyboard ring shows once a key has moved it, not after a click, as
  GTK shows focus only to someone using the keys.
- The flash is drawn on the screen with the menu bar, as GNOME draws it on
  the primary monitor; the top bar styles colour the menu bar (or the notch
  row, which is taller). Reduce Motion holds it still for 1.5 s, as GNOME
  does with animations off.
- The global shortcuts are Control-Option with GNOME's letters (Super is
  taken on the Mac); they are changed in Settings, not with
  `queue-focus-setup`.
- A Done notification goes once the queue changes, since its Undo could no
  longer work; GNOME's go with the extension's next action. Banners show
  even while the app is in front. With notifications off, or before the
  user has answered the first request, the popover opens with its Undo row
  instead.
- `queuefocus://add?text=…` (`&now=1`) and `queuefocus://show?view=…`
  (queue, board, add) do what the D-Bus `Add` and `Show` do. There is no
  link to complete a task: any web page can open a link. Shortcuts has Add
  a Task, Complete the Current Task and Get the Current Task.
- `-notifications off` keeps the app from asking for notifications; the UI
  tests pass it, and move the global shortcuts to Control-Option-Shift
  with J, L, K and U through the launch arguments.
- The tag chip's blue is GNOME's next blue down (#1C71D8), not its accent:
  white on the accent is 3.8 to 1, under the 4.5 small text needs. The
  Board's Later rows step back by a grey title, not by fading the whole row,
  which faded the chip below 3 to 1. With Increase Contrast both tag
  colours darken further and the Later titles are not greyed; with Differentiate Without Color the menu bar
  names the tag's letter beside its dot; with Reduce Transparency the flash
  card is solid. The paused timer in the windows carries the `❚❚` glyph, as
  the menu bar's does, rather than a fainter colour alone.
- Settings is a window of its own that scrolls, rather than a page in the
  Queue's window, laid out as GNOME's page; it adds the menu bar title
  width, the global shortcuts, the keys and Launch at login. It is a
  `Window` scene: SwiftUI's `Settings` scene draws its own title bar over
  the header bar.
- The Queue and Board windows have no full-screen mode (SwiftUI gives its
  `Window` scenes none).
- `-displayOptions increaseContrast,reduceTransparency,…` stands in for the
  system's accessibility display settings, for the UI tests and for
  checking by eye; nothing changes the user's System Settings.
- `-flashPreview <style>` (`all` for the six in turn), with
  `-flashIntensity` and `-flashPalette`, draws a flash with a sample task
  two seconds after launch, for checking a style by eye.
- In Debug builds, `-showAtLaunch queue,board,settings,add,popover` opens
  those a second after launch (`-showAtLaunchHeight` makes the windows
  taller), to compare them with GNOME's by eye. With `XDG_DATA_HOME` on a
  folder of its own, which holds a `queue-focus-debug`, it shows a made-up
  queue rather than the one Debug builds keep. Capture a window by its id
  (`screencapture -l`), never the screen.
- A Debug build is an app of its own: identifier, name, defaults, login item,
  link scheme and data folder. Up to 0.7.4 it had the installed app's
  identifier, and after a Homebrew upgrade macOS opened one from
  `target/xcode` in the new version's place.

Known gaps, to close later:
- ⌃⌥D is also Rectangle's default for "First Third", and two apps can hold
  one hot key without either knowing, so both act. Settings says to change
  a shortcut that does nothing.
- ⌘1 and ⌘2 are system shortcuts on the Mac these tests were written on
  (desktop switching, most likely), so ⌘1 never reaches the app there; a
  test reports it, and fails on a build machine if it ever happens on a
  clean Mac. The UI tests go back to the Queue by its button.
- The accessibility audit lets through only what is the system's, each
  matched narrowly: a window's hosting root, the Touch Bar and its items, a
  text field's completions window, a named slider's thumb, a window's title
  bar (its title, and content scrolled under it), text a scroll view cuts
  off (Settings is audited part by part as it scrolls, so each line is
  measured whole), and text outside every window. Grey text in the app uses
  a grey that reads at 4.5 to 1 in either appearance, where the system's
  secondary grey does not. Every issue is printed; on another macOS than
  27 they are reported, not failed.

Hand checks, which a test cannot make here:
- ⌘1 and ⌘2 on a Mac where the system does not hold them.
- The real Done notification and its Undo button, once notifications are
  allowed.
- The flash over a full-screen app, and on a Mac with a second display (it
  is drawn on the screen with the menu bar).
- The status item with a crowded menu bar (macOS hides items that do not
  fit; the title width setting is the defence).
- A paused task's dimmed title with the clock hidden, on a light menu bar
  and a dark one.
- A VoiceOver walk through the popover, the Queue, the Board and Settings,
  and VoiceOver's press on the status item with the popover open, which
  should close it.
- Shortcuts and Spotlight listing Add a Task, Complete the Current Task and
  Get the Current Task.

They were made on 8 October 2026, on the first 0.6.0 build and a Mac with
one display (so not the second display), and passed but for the three
points Phase 9 answers. What Phase 9 adds, to check by eye on its build:
- The title in the centre of the menu bar: its words level with the menu
  bar's own and in its colour, on a light and a dark menu bar, and with the
  app's theme set against the system's.
- That it goes, and the item takes the title, in Mission Control and in a
  full-screen space (with the menu bar brought down by the pointer too),
  and comes back after.
- The popover from the item pointing at its right end, and staying there
  through Done and Undo; from the centre, staying under the title.
- The popover from the item in a full-screen space, with the menu bar
  brought down by the pointer: it hangs on a window of the app's own now.
- The icon in Finder, the Dock's Applications folder, Settings › Login
  Items and a notification, with the system's light, dark, clear and tinted
  icon styles.

### README, section by section

| README section | On the Mac | Covered by |
| --- | --- | --- |
| The four buckets | The same: the shared engine. | QfCore EngineTests, QueueModelTests |
| Top bar | A status item: dot in the tag's colour, the title cut to a width set in Settings, dimmed while paused, and the clock with `❚❚` then. Right-click pauses. A setting draws the title in the centre of the menu bar instead, the item kept as a dot. The popover's columns grow with their titles, as GNOME's menu does, and only grow while it is open; it points at the item's right end, which stays put when the title changes; Done offers Undo for eight seconds; the global shortcut's completion is a notification with Undo, or the popover. Save problems are notifications and the message line. No service to start or quit. | StatusTitleTests, CentreTitleTests, MenuBarUITests, CentreTitleUITests, NoticesTests, HotkeyUITests |
| Queue view | The same three bands; its own window. | WindowUITests, AccessibilityUITests |
| Board view | The same four quadrants, drags, rings and lines; its own window. | WindowUITests, DragStateTests |
| Settings view | Its own window (⌘,), scrolling; adds the menu bar title width, the global shortcuts and Launch at login. | SettingsUITests, HotkeyUITests |
| Quick add window | A floating panel: ⌃⌥⇧Q or ⌘N; Return adds (to Now while Now is empty), ⌘Return adds as current, Escape closes. | QuickAddTests, QuickAddUITests |
| Install, update, uninstall, choose the version | A disk image from the GitHub release, checked with its checksum; signed ad hoc and not notarized until there is a Developer ID, so its first launch is allowed in System Settings (macOS 15) or with Control-click Open (macOS 14); updated by replacing the app; no installer, so no version to choose beyond the release downloaded. Uninstalling turns off Launch at Login and deletes the app, and optionally the data and the defaults domain. | `release-mac.sh` checks, the release dry run, hand checks |
| Global shortcuts | ⌃⌥Q, ⌃⌥⇧Q, ⌃⌥B, ⌃⌥D, changed in Settings rather than with `queue-focus-setup`; no Accessibility permission. | HotkeyTests, HotkeyUITests |
| The flash reminder | The same six styles, envelopes and card, on the screen with the menu bar; the top bar styles colour the menu bar; Reduce Motion holds it still for 1.5 s, as GNOME does with animations off. | FlashPlanTests, FlashStageTests, FlashControllerTests, FlashUITests |
| Add tasks | The same markers, and the same first task into an empty Now: the shared engine. ⌘Return where GNOME has Ctrl+Enter. | QueueModelTests, MenuBarUITests, WindowUITests |
| Keyboard | The same task keys in the Queue and the Board; ⌘1 and ⌘2 where GNOME has Ctrl+1 and Ctrl+2; ⌘, for Settings; Escape and ⌘W close a window, ⌘Q quits. Settings is a window of its own, so `q` and `b` do not lead from it to the Queue and the Board; ⌘1 and ⌘2 do. | PlacementTests, WindowUITests |
| Mouse | The same: double-click promotes, drags and drops, tooltips only on cut titles. | WindowUITests |
| Command line use | No command; `queuefocus://add` and `queuefocus://show` links, and Shortcuts actions (`shortcuts run` for the current task). | AppURLTests, IntentsTests, HotkeyUITests |
| Task data | The same file, format and modes, in `~/Library/Application Support/queue-focus`; a task file that cannot be read is an alert, and the app quits. | golden files, EngineTests |
| Settings data | The same file and keys; the Mac-only settings (title width, shortcuts) live in the app's defaults, the login item with the system. | golden files, QueueModelTests |
| D Bus interface, Debian package | GNOME only. | — |
| Developer commands, Source layout | Already list the Mac's make targets and directories; Phase 8 adds the release target and corrects the Xcode version. | — |
| Common problems | "A shortcut does not work" says what to do on a Mac: another app may hold it, so choose another in Settings; a system shortcut takes ⌘1 and ⌘2 first. | HotkeyTests (the defaults are not the system's) |

- `make test-extension-shell` fails in the container on `main` too: in the
  headless GNOME Shell 50 on arm64 the virtual pointer's x stays at 0, so the
  pill press misses. Phase 1 does not touch `extension/`, and that test runs
  the extension against a JavaScript stand-in, so no Rust change can reach it.
  Run it on a real GNOME machine before publishing.

## Review log

Findings from each review and what was done about them.

### Phase 1, GPT (gpt-6.1-sol, xhigh)

First pass, not green:
1. The first flash's wait was timed before the files loaded. `Engine::open`
   now takes a clock and reads it after loading; a test pins the order
   through the permissions loading repairs.
2. `make test-service` skipped `Show`, `Hide`, `Flash` and
   `DurabilityWarning`. It now calls the windows, waits for a real flash, and
   preloads a library that fails one directory sync. Removing either emission
   fails the test.
3. Real-clock tests could fail across a second boundary. They now bound the
   countdown by the seconds seen to pass.
4. `exec` skipped the test's cleanup trap. Fixed.
5. The docs called the whole core clock-free. Only the reminder is.

Second pass, not green: the failed-save check looked for the rolled-back
task in the wrong bucket. It looks everywhere now, and fails when the
rollback is removed.

Third pass: green, no findings.

### Phase 2 design, Fable

Approved with changes, all taken:
1. Records renamed so they never shadow Swift: `QueueTask`, `QueueSettings`,
   `TaskTag`, `QueueSnapshot`.
2. `TimeOfDay` is a record of hour and minute, not a string, and an invalid
   one is an `InvalidArgument`.
3. `tick` and `flashStatus` refuse an invalid local time instead of assuming
   noon.
4. Durability warnings and settings write failures share one channel: the
   problems `tick` and `flush` return.
5. `rename`, `shift`, `cycle_tag` and `move_before` belong to the core engine,
   and the Board's drop by row moved from the GTK crate into
   `Store::move_before`.
6. A `release-ffi` profile that unwinds panics and keeps symbols.
7. Build plumbing: a separate `uniffi-bindgen` crate, the Swift bindgen
   without `--xcframework`, `module.modulemap`, Swift written into the
   `macos/QfCore` package, `scripts/cargo` usable on macOS.
8. Mac-only presentation settings live in `UserDefaults`, never in the shared
   `settings.json`, which the GNOME app rewrites whole.

### Phase 2, GPT (gpt-6.1-sol, xhigh)

First pass, not green:
1. The build read hardcoded `target/` paths, so a `CARGO_TARGET_DIR` could
   package an older library. It now asks `cargo metadata` where the output
   goes.
2. Recovering a poisoned lock kept a change made in memory but never saved,
   which the next change would save. A poisoned lock now reloads the engine
   from its files; while they cannot be read, changes are refused. The
   overflow GPT used to show it, resuming a clock with an absurd start time,
   now saturates.

Second pass, not green:
1. Recovery took unreadable settings as the defaults, which a later change
   would write over the user's own. That now counts as a failed recovery.
2. `scripts/set-version` knew only two of the four workspace packages. It now
   reads them from the workspace, and its test checks all four.

Third pass: green, no findings. GPT also reverted each fix in a copy and saw
its test fail.

### Phase 3 design, Fable

Approved with changes, all taken. Fable checked each against a scratch
project it built, tested and launched:
1. The generated Swift compiles straight into the app, which links the static
   XCFramework. A framework target would not launch in an ad-hoc signed
   Release build under the hardened runtime.
2. The project file is hand-written with synchronized folders and committed:
   user script sandboxing off, the Rust phase always run, `Info.plist` kept
   out of the resources, a shared scheme, and the version at project level.
3. A fresh checkout runs `make mac-core` before the first Xcode build: Xcode
   lists the generated files before any script runs.
4. Hosted unit tests run inside the app, so the app opens no engine, status
   item or timer when it finds itself under test.
5. No `withObservationTracking`: the model tells the status item after every
   change and tick, and a `.common` mode timer ticks on the main actor.
6. The popover mirrors GNOME's menu exactly (closing after an add, the Now
   card's heading, chip, PAUSED and trailing clock, the empty texts, the Side
   card's actions), and a completion's undo offer is made explicitly.
7. The title cap is in points, measured in the menu bar font; App Nap is off;
   a second copy of the app quits; controls carry accessibility identifiers.

### Phase 3, GPT (gpt-6.1-sol, xhigh)

First pass, not green:
1. A failed Undo dropped the offer, so it could not be tried again. The
   offer now goes only once the undo is done or refused.
2. The build stamp lived per Cargo target directory while every build
   writes one package. It now lives beside the package.
3. Windows could come back through state restoration. They are kept out of
   it. The scenario could not be reproduced here; the fix is defensive and a
   UI test guards it.

Second pass, not green: Xcode copied the XCFramework before the Rust build
ran, so the first universal Release build after a Debug one linked the old
arm64-only library. The app now links the library and its C module from
fixed paths that the Rust phase declares as outputs; Debug and Release
alternated from clean all build first time.

Third pass, not green: the gear menu and Settings kept separate copies of
Launch at Login. One shared, observable state serves both.

Fourth pass: green, no findings.

### Phase 4 design, Fable

Approved with changes, all taken:
1. The Queue window takes drags and drops too: rows, banner, headings, the
   "empty" lines and the Later shelf, open or closed.
2. Focus is never nil: the keys need a focused view to arrive at all.
   Focus comes back to the same task, or to whatever sits where it was, as
   GTK's `Focus` does, and the current task's panel is a focus stop only
   while it holds a task.
3. Drags record the task at pickup, with an item provider that never leaves
   the app; one mark at a time, cleared on exit or drop, under GTK's rules
   for lines and rings.
4. The Board's current task can be dragged out of Now.
5. Tooltips only on titles that were cut.
6. The Queue banner and the Board card are dressed as in GTK.
7. Rename covers the current task, opens the Later shelf, selects the old
   title, survives changes from elsewhere, and saves no blank title.
8. The windows and the quick add panel show the same message line as the
   popover.
9. The Board splits three to two.
10. Quick add is a non-activating panel an AppKit controller owns.
11. Flash now goes through the same path as a scheduled flash.
12. Accessibility identifiers on every row, list, heading and field.

### Phase 4, GPT (gpt-6.1-sol, xhigh)

First pass, not green:
1. Focus recovery could take the add field from someone typing in it: with
   the add field chosen, a task the keyboard had been on before going
   elsewhere sent focus back to the tasks, and the next `d` completed one.
   The rules moved into a pure `FocusKeeper` that tells a chosen add field
   from AppKit's fallback to it.
2. A click in the current task's rename field took focus to the panel and
   ended the rename. The panel's click leaves a rename alone.
3. Closing the Later shelf over a rename there left the rename open and
   focus nowhere. Closing the shelf ends the rename; a task moved to Later
   from the other window while renamed opens the shelf instead, and keeps
   the edit.
4. Settings had no message line, so a setting that could not be saved said
   nothing with only Settings open. It has the shared one.
5. The quiet hours pickers showed today's moment, so on a day the clocks
   change 02:30 showed as 03:00 and could be saved so. They now show the
   time in a zone that never changes its clocks.
6. A drop mark showed in both windows. Marks carry their window.

While fixing these: the app had two View menus (the standard one and its
own); its commands now sit in the standard one. Each fix has a test that
fails without it, checked by undoing the fix; the picker test reads the
screen, since the picker's accessibility value is a moment, not the text.

Second pass, not green:
1. A task moved between lists still shown, or made current, would leave the
   keyboard in the add field if AppKit dropped it there. It does not: SwiftUI
   hands focus to the task's new row. The Queue's key test already moved and
   promoted a task and kept using the keys; a Board test now does the same
   through Side, Later and Now, and checks nothing reached the add field.
   The keeper says why it relies on this rather than guess at intent from
   the mouse, which would take the field from VoiceOver.
2. A rename begun while the add field had the keyboard kept that choice, so
   closing the shelf over it left the keyboard in the add field. Starting a
   rename clears it.

Third pass: green. The answer to the first finding was accepted; no
further findings.

### Phase 5 design, Fable

Approved with changes, all taken. Two scratch AppKit probes backed them: a
borderless non-activating panel at the screen saver's level stays the size
of the screen, never activates the app or takes the keyboard, and sits over
the menu bar; the menu bar here is 30 points while the status bar's
thickness says 22; Core Animation's ease-in-ease-out is not Clutter's quad;
and a transaction's completion fires at once for a panel not yet on screen.
1. The plan follows flash.js exactly: the edges dip to 0.5 (not wash2's
   0.45), the card takes the intensity's scale, every step eases with
   Clutter's quad curve, the soft edges breathe, the beam, glow and timer
   keep flash.js's guards, and the title is bounded as `safeTitle` bounds
   it, by code point.
2. The stage is built where its run ends, put on screen, and only then
   played; the end of a superseded flash does nothing; no animation
   delegate holds the controller.
3. The stage is flipped, so the plan keeps GNOME's coordinates; it sits one
   layer below the view's own, since AppKit sets the flip of a layer a view
   hosts. (The first try hosted it directly; the top bar came out at the
   bottom of the screen, and a test now pins the orientation in the panel.)
4. The menu bar's height comes from the screen, or the notch, or the main
   menu; the status bar's thickness only as a last resort.
5. The panel never hides on deactivation, adds no fade of its own, stays
   out of the Window menu, takes the screen's frame on every flash, and is
   not drawn with no screen at all.
6. The card is SwiftUI, drawn once into a picture at the screen's scale.
7. The Reduce Motion hold is cancelled when a flash replaces it.
8. The preview goes through the normal launch; the flash is an
   accessibility group, `flash-overlay`, labelled with what it says.
9. The layer tree and its animations are tested without a window, and the
   controller with a stand-in surface and clock.

Validation: plan tests ported from the GNOME flash tests case by case;
layer tests that read the animations and render the stage off screen (the
top bar at the top, the beam below it, each glow strip fading inwards, the
card upright and sliding down); a panel test for orientation, accessibility
and level; controller tests for replacing, holding still and clearing; UI
tests that the preview and Flash now draw a flash that goes, and that the
keyboard stays where it was. Each style was looked at by capturing the
flash's own window, never the screen.

### Phase 5, GPT (gpt-6.1-sol, xhigh)

First pass, not green:
1. Where two glow strips overlap, Clutter dims each on its own as the glow
   fades, while Core Animation dimmed the pair as a group, so the corners
   came out darker mid-fade (0.45 against 0.56 at half way). Each part now
   fades on its own and the layer only moves, which also spares an
   offscreen pass. (Turning group opacity off was tried first; the off
   screen renderer ignores that flag, so the test could not see it.)
2. The ease was the usual cubic stand-in for Clutter's quadratic, 1.5%
   off at the middle of each step. Each step is now split at its middle
   into the two quadratics, which cubics draw exactly; the test samples
   every step against Clutter's formula.
3. `safeTitle` folded U+0085, which JavaScript's `\s` leaves alone.

Second pass: green, no findings. It sampled every easing step against
Clutter's formula and checked `safeTitle` against JavaScript's white space
for every Unicode scalar.

### Phase 6 design, Fable

Approved with changes, all taken. Spikes behind them: KeyboardShortcuts
3.1.0 builds for macOS 14 under Swift 6; two processes can register the
same hot key and both are told; the shortcut store can be overridden from
the launch arguments without touching the user's defaults.
1. Completing the current task says whether it was done, Now was empty, or
   the save failed; a failure is a note with the reason, not "Nothing in
   Now".
2. Nothing waits on the permission prompt: the first time, the popover
   offers the undo and the request is for next time.
3. The notification delegate and the Done category with its Undo are set
   up at launch; a Done note from a previous run is withdrawn at launch and
   at quit, since the engine's undo record does not outlive the app.
4. Windows open from AppKit through SwiftUI's own actions, lent by a view
   kept in the status item; a shortcut brings the app in front with
   `activate(ignoringOtherApps:)`, since plain `activate()` only asks.
5. UI tests never ask for notifications and never press the real
   shortcuts; no UI test records a shortcut into the user's defaults.
6. A completion while the popover is open is offered in its row only.
7. A recorder refuses a shortcut another of the four already has.
8. The model reports problems to a closure; notifications stay outside it.
9. Links add and show only.
10. Hosted unit tests never touch the shortcut store or Carbon.
11. Undo from a note clears the popover's offer, and says "Nothing to undo"
    or why it failed.
12. Package versions come from the committed Package.resolved only.

Found while building it:
- A link that starts the app arrives before the queue is open; it was
  dropped, and is now held until the queue opens.
- The quick add field could miss the keyboard the first time the panel
  opened, before SwiftUI had built it. The panel is laid out first and the
  field focused at once, then again once SwiftUI settles. A hosted test
  now types into the panel five times over; with the old code it fails.
- XCTest's function keys never match a hot key, so the test shortcuts use
  letters; XCTest opens every link in a fresh copy of the app, so the link
  test covers a link that starts the app, and the unit tests the rest.

### Phase 6, GPT (gpt-6.1-sol, xhigh)

First pass, not green:
1. A Done note could outlive its undo: the queue could change, or a second
   completion overtake the first, while the permission was looked up. The
   completion's revision is taken before the wait and checked after it;
   tests hold the answer back and change the queue, or answer two
   completions out of order.
2. Undo from a note that could not be saved withdrew the note first, so
   nothing was left to try again with once the popover's eight seconds were
   up. The note now stays, saying why, with its Undo; tests break and then
   repair the task file.
3. A link that could not add said nothing with notifications off; it now
   opens the popover with the reason on its message line.
4. A link's failure was read after the next link had cleared it; the
   reason is taken at once, by a `LinkFollower` the tests drive.
5. A note Notification Center would not take still counted as shown; the
   notifier now says whether it was, and the popover opens if not.
6. The Settings test checked one label; it now reads all four recorders'
   keys, and refusing another action's key is a pure rule with its own
   test.

Each of 1, 2, 3 and 5 has a test that fails with its fix undone. Also: a UI
test that followed one which quits and restarts the app sometimes clicked
the menu bar while it was laying its items out again; tests now wait for
the status item to stay put after launch.

Second pass, not green: six ways for answers that arrive late to mislead,
and one wrong reason.
1. A retry note could be posted after the queue had moved on.
2. An older completion's note, answered last, could replace the newer one
   and then be withdrawn with it.
3. A late Undo on an older note withdrew the newer note.
4. A failed undo with no note to show lost its Undo once the popover's eight
   seconds were up.
5. Two failures answered out of order left the older reason on the message
   line.
6. A failed completion's reason could be cleared by a request in between.
7. Add a Task with blank text gave whatever reason an earlier failure left.
Notices now handles one request at a time, in the order they came, and
whatever waited checks the queue again before it says anything; an Undo
withdraws only its own note; the fallback renews the popover's offer and
shows the reason it kept; the intent says blank text is nothing to add.
Each has a test that fails with its fix undone; the stand-in Notification
Center holds back permission answers and posts to make the races happen.

Third pass, not green: two fallbacks still fell short. A completion whose
permission answer, or refused note, took longer than eight seconds opened
the popover after its offer had run out; it is renewed as the popover
opens. A stale Undo with no note to say so said nothing; it now says so on
the popover's message line. Each has a test that fails without its fix.

Fourth pass: green, no findings.

### Phase 7 design, Fable

Approved with changes, all taken. Spikes behind them: an out-of-process
accessibility dump confirmed SwiftUI drops a group's only element;
`performAccessibilityAudit` ran against SwiftUI on macOS 27 and its noise
was catalogued; the system's symbolic hot keys can be read; SwiftUI's
`Window` scenes have no full-screen mode.
1. Golden task and settings files in the core, read byte for byte by the
   core and through the Swift bindings, instead of a GTK-written fixture
   that would only repeat the shared serializer.
2. The default shortcuts as plain Carbon numbers, so tests never touch the
   user's stored shortcuts; a structural test, and comparisons with the
   system's shortcuts that fail on a build machine and report elsewhere.
3. Each bucket's heading in the bucket's group, so a bucket with one task
   keeps its row.
4. The audit gates on contrast and descriptions only, with the noise named;
   a table checks every icon-only control's label.
5. One `DisplayOptions` seam for Reduce Motion, Increase Contrast, Reduce
   Transparency and Differentiate Without Color, with its launch argument.
6. Full screen and a second display are hand checks.
7. No tests that cannot fail.
8. No hosted test touches the user's defaults.
9. Machine-dependent tests go through `TestEnvironment`; the test plan keeps
   no screenshots or recordings.

Found while building it:
- XCTest kept screen recordings and screenshots of failing UI tests in the
  result bundles, which can show anything else on the screen. The bundles
  were deleted unopened; the committed test plan now keeps none
  (`uiTestingScreenshotsLifetime`, `systemAttachmentLifetime` and
  `userAttachmentLifetime` all `keepNever`), the Makefile runs every test
  through it with `-collect-test-diagnostics never`, and the audit fails the
  test itself rather than letting a failed audit attach pictures. A failing
  UI test was run to prove no media is kept.
- The task menu read "More" to VoiceOver: a SwiftUI menu takes no
  accessibility label, only a title. It is now titled "Task menu" and drawn
  as its symbol.
- The add fields had no names, the sliders none for VoiceOver.
- Settings grew taller than a laptop's screen; it now scrolls.

### Phase 7, GPT (gpt-6.1-sol, xhigh)

First pass, not green:
1. Settings' explanatory lines were let off the contrast audit by
   identifier, though they say things worth reading. They, the flash
   status and the Board's Later titles now use a grey that reads at 4.5 to
   1 in either appearance; the exemption is gone, and Settings is audited
   in light and dark, part by part as it scrolls. That turned up the
   shortcut list: a key such as `l` is one stroke too thin to measure in
   grey or alone, so each line is now one text, the key in semibold.
2. Fading the Board's Later rows faded their tag chips below 3 to 1. Only
   the title steps back now; the audit seeds tagged Later tasks.
3. The audit's filters were broader than their reasons. Each now matches
   only its system piece: the hosting root by its window's frame, the
   completions window by name, a slider's thumb inside a named slider, the
   title bar band, text cut off by a scroll view.
4. The gear menu had the task menu's old problem: titled now. The label
   table covers the popover's gear, a Side card's buttons (shown under the
   pointer; the card also offers both as actions, since hidden buttons are
   hidden from VoiceOver too) and the message line, now one group.
5. The system-shortcut tests called Carbon's reader from parallel tests;
   they run on the main actor.
6. The pause test could fail at a second boundary; its clock starts after
   the engine stamps the task.
7. The display options were read before the hosted tests' early return;
   they are read once the app is past it.
8. Quick add now has the display options in its environment.
9. Two rows of the README table were stale.

Second pass, not green: four smaller things.
1. The title-bar exemption covered popovers and any text in the band; it
   now takes only a window's own title text.
2. Text a scroll view cut off was let through with no promise it would be
   measured: horizontally cut text is no longer let through at all, and
   text cut off at the top or bottom of its own scroll view is set aside,
   with the test failing unless each such line was seen whole, and so
   measured, in some pass.
3. The pause test could still meet a second boundary: the model reads the
   clock it is given on a tick, so it ticks before the first reading.
4. The light Settings audit followed the Mac's appearance; it is now light.

Third pass, not green: set-aside text was matched by its words, so two
chips reading "P" could stand in for each other. A surface audited once
may now set nothing aside, and across Settings' passes a line is matched
by its identifier, or by its words and where they start across the line.

Fourth pass: green, no findings, pending the test runs.

For a while neither the unit nor the UI tests could run: an
authentication prompt on the screen (macOS's coreautha) kept XCTest's
runner from connecting, until the user answered it. Then the unit tests
passed (122, one known issue), and the UI tests all but one (44 of 45):
the light Settings audit, light at last since the second pass, found grey
the dark run never showed.
1. LabeledContent draws its content in the system's secondary grey, 3.9
   to 1 here: the interval's minutes, the title width's points, the "and"
   between the quiet hours and the keyboard lines. They take the readable
   grey.
2. Two wrapped notes were failed by the audit at 5.8 and 6.2 to 1, as
   measured from a picture of the Settings window alone; a wrapped note
   beside them, of the same grey, passed. Text the audit fails is now
   measured from its own pixels, and let through, logged, only at 4.5 to 1
   or more. With the readable grey made too faint (white 0.56), every grey
   line in Settings fails, these two included.
3. The popover's audit once failed reading its own bookkeeping: the clock
   changed between listing a scroll view's text and reading one. Each pass
   now reads the app from one snapshot.

Fifth pass, not green: the re-measure took the commonest colour apart from
the background as the text's, so text in two greys could pass on the
darker one, and a dark frame in the picture could stand in for pale text.
It now answers only for Settings' notes, which the app marks as one Text
in one colour, and only for a picture of one colour of text on one
background, every other pixel a blend of the two and none common enough
to be more text; otherwise the audit's verdict stands. Pictures drawn in
the test hold it to that: one grey measures 5.78 to 1, a faint grey under
4.5, and two greys, or pale text in a dark frame, get no answer. Taking out
the check for strays, or for a second grey, or the notes' mark, fails a
test each time. What it cannot see is a few words in a grey between the
text's and the background's, which would pass for edges: hence notes only.

Sixth pass: green, no findings. With it the unit tests pass (122, one
known issue), and so do all 45 UI tests and the four picture tests.

### Phase 8 design, Fable

Approved with changes, all taken. An ad hoc universal archive of the app,
made in /tmp, showed what the release has to handle: the hardened runtime,
no entitlements, a stripped universal binary, an unsigned resource bundle
for KeyboardShortcuts, the App Intents metadata, and an export that needs a
team to run at all.
1. The app is signed with Developer ID when it is archived, and taken from
   the archive, so the dry run (ad hoc) and the release take one path.
2. The dry run skips only notarizing and stapling, and expects Gatekeeper's
   rejection rather than ignoring it.
3. With `CI` set, the hosted tests fail on a shortcut the system holds
   (`TEST_RUNNER_CI`).
4. macOS CI on Apple silicon and Intel, Xcode 26.6 pinned, Rust with both
   targets, caches, the UI tests by hand only. (Since the end of December
   2026 all of it is by hand only; the README says what to run on a Mac
   before a merge.)
5. `set-version` writes the project's version (prerelease kept, quoted;
   build metadata dropped) and build number (the extension's revision),
   requires both Debug and Release lines, and checks the result with plutil.
6. The script checks everything it can, resolves the identity from the team,
   takes notary credentials from a keychain profile or an API key, and
   leaves the checksum, debug symbols and a build record.
7. A Linux job for what needs no GTK.
8. The README covers Gatekeeper, the first run, sharing data with Linux,
   updating, uninstalling, and the release steps.

Found while building it: the first dry run failed to link the Intel half,
because a Debug build run alongside it in the same worktree rewrote the
engine library for this Mac alone; run on its own, it passed. It also
showed a Swift 6.4 warning in quick add, now gone.


### Phase 8, GPT (gpt-6.1-sol, xhigh)

First pass, not green:
1. The release steps tagged locally and never pushed; `gh release create`
   then makes the tag itself, on the default branch. The steps push the
   commit and the tag and pass `--verify-tag`.
2. Gatekeeper's verdict was piped into `grep -q`, which can close the pipe
   before `spctl` is done; under `pipefail` an accepted app then failed.
   The verdict is now read whole, with its exit code.
3. The tag check matched `v<version>` as a pattern, so its dots matched
   anything; it is literal now. `DEVELOPER_TEAM` must look like a team id.
4. The dry run took any failure of `spctl` for a rejection; it now needs
   exit code 3, which `spctl` keeps for a denial. Checked on this Mac: a
   notarized app gives 0, the ad hoc app 3, bad arguments 2, a missing
   app 1.
5. `bash -n scripts/*.sh` parses only the first file. The Linux job and
   `make check` now check each one, and the extension's JavaScript loop
   stops at the first failure too.
6. `shortcuts run` takes the name of a shortcut, not an action's; the
   README says to make the shortcut first.
7. The release steps used one `<version>` for the tag and for the files,
   which drop any build metadata; they now say which is which.
8. The macOS job cached a directory the engine is not built in; it caches
   the two per-target ones.

Second pass: green, no findings. GPT reran the version tests, the engine
and Swift binding tests and the dry run, and saw Gatekeeper reject the ad
hoc app with exit code 3. Not run: XCTest (see Phase 7), and the real
signing and notarization, which need the Developer ID.

Third pass, on the unsigned release (the user's call: no Developer ID yet)
and version 0.6.0: green, no findings. GPT checked each of the script's
three modes step by step, the README's ways to open an app that is not
notarized against Apple's guidance for macOS 15 and 14, and that the
version is 0.6.0 everywhere, build 11; it reran the version tests and the
dry run.

CI's first macOS run, on the stacked PRs, failed on both runners: Xcode
26.6's Swift 6.3.3 crashed generating code for the Launch at Login toggles,
which passed the method `loginItem.set` as Binding's `@isolated(any)
@Sendable` setter. A closure gives the setter its type; the next run passed
on Apple silicon and Intel, and on Linux. Swift 6.4, here, had compiled it.

### Phase 9 design, Fable

Approved: the new default as built; the popover's anchor and the label in
the centre with changes, all taken but one.
1. The new default. Named for what it is: the rule is inside `Engine::add`
   and the GTK entries call that, where they called the store with a default
   of their own, so there is one way in. The service test asks over D-Bus,
   the extension's only way, that a task with no bucket lands in an empty
   Now. The README says how to keep a task out of an empty Now (`@next`) and
   that a link can now start a task, as `now=1` always could. Not taken: an
   "Added as the current task" from the Shortcuts action, which says "Added"
   and is right.
2. The popover. The test as first written passed on the old code, whose
   popover did not move either: it now asks that the popover still points
   inside the item once the item has shrunk. That the popover would follow
   an item moved by a neighbour was claimed and not so: nothing tells of
   such a move, and the comment says what happens.
3. The label. Suggested: a label that only shows, with every click left to
   the dot. Not taken: the user chose the menu opening under the title. So
   what a label that takes clicks needs was taken: it answers on the way
   down, as a menu bar item does, and a click made before the popover last
   closed, which is the click that closed it, does not open it again; it
   takes a first click; a right click is its own. `.transient` for
   `.stationary`, so that Mission Control hides it; the window's occlusion
   for `isOnActiveSpace` as the test of whether it is in view, which also
   tells at once; the panel's settings as the flash panel's; one screen, the
   main one, since no other could be tried here; the dot's place judged
   from the item's right edge and a fixed width, not from its width now,
   which the answer changes; the UI tests' count of windows leaves the
   panel out; the limits in the README and under the switch.

### Phase 9, GPT (gpt-6.1-sol, xhigh)

First pass, not green: one major finding and eight minor, all taken. It ran
the engine's and the bindings' tests, and saw the engine's fail with the new
default undone; the app's tests it was asked to leave, a UI run being due.
1. Major: the label took the menu bar's appearance whole, a vibrant one,
   whose colours are made to be blended by the material under them; on the
   label's bare panel they are drawn as they are: black at 70% on a light
   menu bar, and for the dot of no tag a grey near black on a dark one. The
   label now takes the menu bar's light or dark and the plain colours of
   that; a test resolves the words, a paused task's and the dot against a
   dark and a light bar, and fails on the vibrant names.
2. The popover's anchor was the last 44 points or the whole of a narrower
   item, so its middle moved as the item narrowed past 44. It is now 16
   points in from the right whatever the width, the dot's own middle.
3. The UI tests took the user's setting for the centre, kept in the defaults
   the app under test shares: every launch now says off, and the title
   width, unless the test says otherwise.
4. The UI test of a full-screen space could not work: the app's windows have
   no full-screen mode. Gone; the handoff it was for is a hosted test (7)
   and a hand check.
5. The popover's UI test skips its telling assertions where a screen edge
   holds the popover, and what is left passed on the old code. A unit test
   now holds the anchor to the right edge at every width, and fails on the
   old one; the UI test tells where there is room, as on this Mac.
6. The hosted test kept its controller for good, through the model's change
   closure: held weakly now.
7. Nothing held the item to the dot only while the label is in view. A
   hosted test puts the label in the real menu bar, moves it off the screen
   and back, and reads the item each time; with `isVisible` for the
   occlusion test it fails.
8. The switch's caption said "where the centre is free", as if other apps'
   menus were seen: it says they are not, and what follows.
9. The README's two entries said Enter adds to Next; they add to the bucket
   chosen in Settings.

Second pass, not green: seven answered, and three points left, all taken.
1. The anchor's rectangle reached outside an item narrower than 32 points.
   It is a sliver two points wide about the point 16 in from the right,
   kept inside an item too narrow for that.
2. The hosted test of the handoff would fail, not pass, on a menu bar with
   no room for the label. As it turned out, a hosted test's items are in no
   menu bar (their window is at the origin, no height), so no icon is in
   the label's way there; where there is no room all the same, the test now
   asks that the item kept its title, and ends.
3. Nothing but a UI test with room to tell held the anchor to the item's
   right end when the item's width changed, and nothing could: no popover
   opens from a hosted test's item, and telling a closed popover where to
   point raises an exception, as a try at it showed. So the code that said
   the anchor again on every new width went, for a sliver of a view in the
   item that keeps its distance from the item's right edge by itself. The
   UI tests then showed that neither would do (below).

Third pass, on that: the three answered, and one minor point, that the test
of the sliver opened a popover and so asked for the app's turn in front.
The sliver and its test are gone (below).

What the UI tests found, once they could run (macOS asks the user's
password to let them drive the pointer, and the night's run timed out
unanswered). Each is a fault no review saw:
1. A popover hung on the status item does not stay where it is when the
   item's width changes. macOS moves the item in two steps, its contents and
   then its window: told of the first (the sliver that moves, or the
   rectangle said again), the popover lands a whole width to the left, 175
   points in the test; told nothing, it drops four points and points where
   the item's right end was. So the popover hangs on a window of the app's
   own, a sliver two points wide put over the item's right end when the
   popover opens (`PopoverAnchorPanel`), as the popover from the label in
   the centre hangs on the label's, which stayed put from the first run.
   It stays through Done and Undo, to the point.
2. With the popover off the item, a second click on the item opened it
   again: macOS had been keeping that click to itself (the cross-phase
   review's point 5), and now hands it on, after the close, and timed when
   it was handed on, 26 and 77 thousandths of a second late, not when it
   was made. The item answers on the way down, as the label does, and a
   click within three tenths of a second of the close is taken for the one
   that closed it.
3. A click between two letters of the label in the centre went to whatever
   was under it: a window that is not opaque lets clicks through where it
   has drawn nothing, unless told outright that it takes them. The test
   with a short title, whose middle is a gap, failed four times running;
   the one with a long title, whose middle is a letter, passed.
4. The label's window had no name for VoiceOver, which the audit asks of
   every window; nor had the popover, once off the item, which had named
   it. Both are named.

The whole UI suite then ran on that: 57 tests passed, the popover's audit
failed for want of the name (4), and the test that reads the quiet hours
off the screen was ended by the system once more, the disk being down to
7 GB free. That test is now skipped, with its reason, where the disk has
under 20 GB. The audit and its neighbours passed when run again.

Fourth pass, on what the UI tests changed, not green: one major finding and
three minor, all taken.
1. Major: a click within three tenths of a second of any close was dropped,
   so a click straight after Escape, or after a task was added, did
   nothing; and the label had the rule too. The rule now goes by what
   closed the popover (`StatusItemController.Closing`). Closed on a click
   itself, that click is the one, by its time. Closed by AppKit on an event
   of its own with the pointer on the item, a click on the item within half
   a second is the one: that is the menu bar handing the click on. Closed
   any other way, the next click opens. Unit tests hold each case, with the
   times measured. The two UI tests were run again with what closed the
   popover logged: from the item, AppKit's event, then the click 33
   thousandths after; from the label, macOS keeps the second click to
   itself and the popover closes as the button comes up, so there the rule
   has nothing to do on macOS 27 (the first of its cases is for a system
   that hands the click straight on, and only the unit test has seen it).
2. A popover opened from a view in no window raises an exception: such a
   view opens nothing.
3. The disk's room was asked for as it would be with the caches emptied,
   which is the trouble itself: as it is, now. The 20 GB is what was seen,
   and says so.
4. The audit let through any unnamed group 13 points inside any window. It
   lets through what a popover holds directly, its hosting root, and no
   other.
And the anchor's window is made when the popover first opens from the item,
not when a popover from the label closes.

Fifth pass, not green: two of the four not wholly answered, both taken.
1. Major: the close was kept after its click was dropped, so every click on
   the item within the half second was dropped, a second one of the user's
   own with it. One close has one click: the close is used up by the click
   that matches it, and by the popover opening. A unit test drops the click
   handed on and lets through the one a fifth of a second after; it fails
   with the close kept.
2. The audit let through any unnamed group with the frame of what a popover
   holds directly, which a group nested in the root and filling it would
   have too. The app names the popover's root, by an identifier, and the
   audit lets through the group so named; an unnamed group is let through
   only with a window's own frame, as before.
On keeping the popover transient, with the reasons given: agreed.

Sixth pass: green, no findings, on condition that the UI suite passes on
the commit, the popover's audit above all, since nothing had yet shown that
the group the audit reports is the view the identifier is on. The four
GNOME suites passed on that commit in the Linux harness.

The icon, asked for after the sixth pass, had a pass of its own: green,
one nit taken. The comments had macOS 14 and 15 drawing AppIcon.icns; the
flat sizes they draw are in Assets.car, and AppIcon.icns holds a few for
tools that cannot read it (actool's manual, `--standalone-icon-behavior`).
The release check now names CFBundleIconFile too. Not checked here, since
this Mac has only Xcode 27: that CI's Xcode 26.6 takes the document, and
that Icon Composer saves it unchanged. The dot is lost at 16 and 32 px,
the bars are not; that is kept, as on GNOME.

One hosted test, of the item keeping the dot only while the label is in
view, failed while this was done: the label was up in the real menu bar and
not in view, the user being at work in front of it. The test takes that for
what it is, the item keeping its title, and goes on only where the label
can be seen.

### Cross-phase review (the user's, after the stack went up)

A review of the whole stack, with the GNOME suites run in the Linux harness
and the core, bindings and app tests run here. Each finding, checked:
1. Xcode 26.6 could not compile the app. Already fixed (Phase 8, above);
   CI was green on the tagged commit before this review was answered.
2. Phase 7's item 6 was ticked for hand checks not yet made: unticked. Its
   worry, that with the status item hidden the view lending SwiftUI's
   window actions might never appear, did not hold: a probe put the view in
   a hidden status item, a window never shown, and no window at all, and it
   appeared in each. `AppWindowsTests` keeps the hidden item's case, and
   `AppWindows` logs a fault if a window is asked for before the actions
   are lent. The crowded menu bar stays a hand check.
3. No CI built the GTK app. The Linux job now runs `make check`, `make
   test`, `make test-ui` and `make test-service` in an Ubuntu 26.04
   container, as a user of its own, since the tests make files unwritable.
4. The quick add test failed on a locked screen, where no window can take
   the keyboard; it now skips there and says why.
5. A click on the status item while the popover is open might close and
   reopen it. It does not: a UI test clicks it twice, and the popover
   closes and stays closed. On macOS 27 that click never reaches the item's
   action: the popover, being transient, closes itself and takes the click
   with it. A probe logged the action for the first click and the third,
   not the second, and the test passes with the action's own `isShown`
   branch taken out; that branch is for a press that does arrive,
   VoiceOver's, or a system that passes the click on. Not checked on
   macOS 14 to 26: CI's UI tests, on macOS 26, can be asked for once the
   workflow is on main.
6. A settings write that failed stayed on the message line after a later
   one worked. The engine's tick now says when an outage ends; the
   bindings carry the settings problem apart from the one-off ones, and
   the model drops it then. Tested at each layer, and each fails without
   the change.
7. With the clock hidden, a pause did not show in the menu bar. A paused
   task's words are dimmed, as GNOME dims its label, clock or no clock.
8. An unknown link was logged whole and public; any web page can send one.
   It is logged as a hash.
9. `readonly INPUTS=$(inputs)` hid a failure, and so did `inputs` itself,
   since `set -e` does not reach into a command substitution (and macOS's
   bash 3.2 cannot be told to). With `shasum` made to fail, the old script
   exited 0 and stamped an empty hash; now each step is checked and it
   stops.
10. The README's "A shortcut does not work" was GNOME's alone, and the
    D-Bus section left out `Stopping`. Both added.
11. UniFFI's version is one workspace dependency. Left as they are, both
    documented: recovery after a panic reloads from the files, dropping a
    settings change not yet written; and while the files cannot be read,
    each call tries again, which is how it recovers when they can.

GPT on these answers, first pass, not green: two of them fell short.
1. The dimmed colour, `labelColor.withAlphaComponent(0.7)`, was fixed when
   made: black at 70%, unreadable on a dark menu bar. It is now worked out
   for the appearance it is drawn in, the menu bar's text colour at 70%;
   a test resolves it in the light, dark and vibrant appearances, and fails
   on the old colour.
2. A reload after an internal error drops the settings change, and with it
   the outage, but nothing said so: the old problem stayed. The next tick
   now says the outage is over, and a new one begun on that tick is still
   told; a test starts the engine over mid-outage, and fails without it.

Second pass: green, no findings. GPT resolved the colour in the light,
dark, vibrant and high-contrast appearances and in a highlighted draw, and
saw both new tests fail without their fixes.

The suites after that, with the screen unlocked: 126 unit tests, the quick
add among them and none skipped; 50 UI tests, 49 in one run and the
fiftieth alone. That one, the quiet hours read off the screen, ended the
full run without failing a check: the disk had 13 GB free of 926, and as
Vision compiled its text model macOS purged the test runner's caches and
ended the runner to do it (`CacheDeleteAppContainerCaches`, in the log).
With 10 GB of old build output deleted, it passed.

### The GNOME look, GPT (gpt-6.1-sol, xhigh)

The windows, Settings, the popover and quick add redrawn to match the GNOME
app on Ubuntu 24.04 (`Support/Adwaita.swift`), compared by eye with GTK
pictures rendered in a 24.04 container and with GNOME Shell 46's own menu.

First pass, not green: four minor findings. The shortcut recorders had lost
their names for VoiceOver; `→ next` (3.2 to 1) and the popover's empty Side
line (4.4 to 1) were too faint; the Now panel's focus ring was half the
accent where the stylesheet has the accent's ink. All fixed.

Second pass, not green: three minor. Settings could be widened past its
content; on a screen narrower than the popover's floors it could not fit;
with a bright system accent (yellow) the untagged task's NOW and clock
read at 3 to 1. Settings sizes to its content; the floors shrink alike past
the screen; the accent's ink now steps from GNOME's mix towards the text
colour until it reads at 4.5 to 1 on the panel (AdwaitaTests).

Third and fourth passes, not green: the same check under the pointer and
pressed. The ink now has to read on the panel at rest and under the hover
wash; the panel's grey (paused clock, untagged chip, empty panel) is
stepped the same way; the timer keeps its hover wash while pressed; the
chosen segment's lift eases off on a header tinted by a bright accent
(SegmentedLiftTests). Found meanwhile by hand: SwiftUI put its title bar
back over the header bar at the next update unless the scene asks for a
hidden one.

Fifth pass, not green: the sliders had lost their steps for VoiceOver and
the keyboard. They are drawn as GNOME's scale now, stepping by the arrow
keys, with AppKit's slider as their accessibility representation.

Sixth pass: green, one nit, that GTK 4.14 mixes premultiplied. Taken.
Seventh pass: green, no findings. 153 unit tests pass; the UI tests wait
for the user.

The UI suite then ran twice. First: 57 of 59 passed, the quiet hours'
screen reading skipped for the disk, and the Board's audit with Increase
Contrast failed two Later titles and a chip whose colours measure 7 to 1
and more; run alone it passed three times. Pictures of the Board taken as
it opens showed why: the first is smaller and paler, the window zooming
and fading in after it exists, so an audit begun then reads text blended
with what is behind. The tests now launch the app with
`-NSAutomaticWindowAnimationsEnabled NO`, under which the first picture is
already the window as it stays. Second run: 57 of 59 again. The audit
passed; the quiet hours' test, with room on the disk at last, read nothing,
its pickers now below the fold of Settings, and scrolls to them first; and
a right click on the centre title once found it not hittable, which it
was in every run before and after (three alone). Both then passed three
times running.
