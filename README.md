# Queue Focus

Queue Focus is a task queue for GNOME. It keeps one task visible in the top bar and stores the rest in four ordered buckets.

A task has a title, a bucket, and an optional `work` or `personal` tag. There are no projects, dates, priorities, or completion history. Marking a task done deletes it. A completion made from the top bar can be undone for a few seconds.

Every so often the screen flashes the current task across the desktop. The reminder is described under [The flash reminder](#the-flash-reminder) and is configured in the Settings view.

Queue Focus supports GNOME Shell 46, 48, 49, and 50, including Ubuntu 24.04. It also runs on macOS 14 or newer as an app in the menu bar, using the same task format; see [macOS](#macos).

## The four buckets

1. Now holds one task: the current task, the one you are doing. It appears in the top bar and has a timer you can pause. Now never holds more than one task.

2. Side contains work that can continue beside the current task. A build, download, or request waiting for a reply can go here.

3. Next is an ordered queue. Completing the current task moves the first task in Next to Now.

4. Later is the backlog.

Promoting a task puts it in Now. The task that was there steps back to the front of Next, so completing the new one brings it straight back. This happens however a task reaches Now: promoting it, dropping it on the current task, moving it with `1`, or adding it with `!`. A task starts a new timer whenever it becomes current, and any pause is cleared.

Moving or deleting the current task leaves Now empty. Only completing a task pulls the next one in. A task added while Now is empty becomes the current task, unless a marker sends it elsewhere.

## What you can open

### Top bar

The GNOME Shell extension sits beside the Activities button and shows the current title in full, with its elapsed time as a pill. The title is never wrapped, and the button grows to the right to fit it. The clock stays in the middle of the panel whatever the title does: the panel gives its left side only the room up to the clock, so a title long enough to reach it is cut short there with an ellipsis. Click the pill to pause the timer, and again to resume it. While the timer is paused the time stops, the pill turns orange, and a `❚❚` leads it. The dot uses the tag of the current task: blue for work, orange for personal, and grey when untagged.

The app window also changes its accent to match the tag of the current task.

The top bar menu has two columns. On the left, the current task sits in a card with its tag, its timer, a Done button, and a Pause or Resume button. Below the card are buttons for the Queue and Board views and a gear that opens Settings. On the right is the add entry, then Side as cards. Each Side task shows a promote button and a done button while the pointer or keyboard focus is on it. Next and Later are left to the Queue and Board views.

Every title in the menu is one line, shown whole. The two columns start at a fixed width and grow sideways with the titles in them, so the menu is as wide as its longest titles need. It stops at the edges of the screen, and only a title wider than that is cut short.

While the menu stays open it only grows. When a task leaves, the menu keeps its width until you close it, so the buttons stay where the pointer left them. For the same reason the `Done · title` row is the one line that fits the column it is in and never widens it: it appears right under a pointer that has just pressed Done.

Marking a task done from the menu puts a `Done · title` row with an Undo button in the menu for a few seconds. Completing the current task with the shortcut shows a GNOME notification with an Undo button instead. Undo puts the task back where it was, with its timer intact when it was current, and returns any task that was pulled from Next. Only the most recent completion can be undone, and only while nothing else in the queue has changed.

The extension starts the app service when needed and restarts it if it crashes. After `queue-focus quit` the top bar reads `queue-focus` until the next request starts the service again. Save warnings and failed requests appear as GNOME notifications. With sync on, a change to Now made from the top bar waits for the server; with the menu closed, a notification says it was sent, and if the server refuses the change, a notification says why. If a connection is lost during a task change, the extension refreshes the queue without automatically repeating the change. An interrupted quick-add keeps its draft; check the queue before submitting it again.

### Queue view

The Queue view is a narrow window in three fixed bands.

1. The current task sits at the top in its own banner: the `Now` heading, its tag, a timer, the title, a done button, and a menu. When Now is empty the banner reads `empty — promote one ↑`.

2. Below it, one scrolling card holds Side and then Next.

3. Later is a shelf pinned to the bottom of the window. It starts collapsed and scrolls once open. Its rows can be promoted or moved to Next directly.

### Board view

The Board view shows the same tasks in four quadrants. Use it when you need to move several tasks.

1. Now takes the wide top left as a panel: the tag, the timer, the title in full (scrollable when long), a done button, and a menu. It shows the one task you are doing. Dropping a task on it, or on the `Now` heading above it, makes that task current. When Now is empty it reads `empty — drop a task here`.

2. Side takes the narrow top right, one card per task, and grows to a point before it scrolls.

3. Next takes the wide bottom left and fills the rest of the window.

4. Later takes the narrow bottom right, one dim line per task. It is never collapsed here.

While you drag, a line shows where the task would land and the row it came from fades. Dropping on the Now panel or its heading rings the panel first.

### Settings view

The gear button in the header bar opens Settings in the same window. `Ctrl+,` does the same, and either one goes back to the view you came from. Settings covers the flash reminder, the rules that keep it quiet, the window theme, the top bar clock, and where Enter puts a new task. Every change applies at once and is saved a moment later.

### Quick add window

The quick add window is a small entry that opens without the main window. Use `Super+Shift+Q` from the GNOME desktop or overview. Press Enter to add to the bucket chosen in Settings, which starts as Next, or to Now while Now is empty. Press `Ctrl+Enter` to add the task as the current one. Press `Escape` to close it.

All views use the same service and task file. A change in one view appears in the others.

## Install for the current user

Run this from the repository root:

```sh
make install
```

The command asks for the app version. Press Enter to keep the version shown in brackets. The installer then builds the latest code in the current working tree and installs it for the current user.

Do not use `sudo` with `make install`.

The install contains these files:

1. `~/.local/bin/queue-focus`

2. `~/.local/bin/queue-focus-setup`

3. The GNOME Shell extension under `$XDG_DATA_HOME/gnome-shell/extensions`

4. The D Bus service under `$XDG_DATA_HOME/dbus-1/services`

5. The desktop entry under `$XDG_DATA_HOME/applications`

6. The app icons under `$XDG_DATA_HOME/icons`

If `XDG_DATA_HOME` is not an absolute path, the installer uses `~/.local/share`.

The installed app does not refer back to the repository. You can move the repository or run `make clean` after installation.

The installer builds and checks staged files before replacing an installed extension. It validates the GNOME schema and extension metadata. It also checks the JavaScript when Node.js is available. Existing extension files are restored if replacement fails.

On Wayland, log out and back in after the first install or after extension code changes. App binary updates do not need a logout. The installer restarts the service, and the extension reconnects when the new service appears.

If `~/.local/bin` is not in `PATH`, GNOME can still open the app. Add that directory to `PATH` if you want to use `queue-focus` and `queue-focus-setup` in a terminal.

### Requirements

The local install needs:

1. GNOME Shell 46, 48, 49, or 50

2. Rust and Cargo 1.92 or newer

3. GTK 4.14 or newer, libadwaita 1.5 or newer, and GLib 2.80 or newer at runtime

4. `make`, Bash, Python 3.11 or newer, a C compiler, and common Unix file tools

5. `glib-compile-schemas`, `gsettings`, and `gnome-extensions`

6. Internet access when Cargo needs to download a dependency

Install Rust from [rustup.rs](https://rustup.rs/) if it is not present.

On Ubuntu 24.04, install `build-essential` for `make` and a C compiler. The
distribution's default Rust package may be too old; use Rustup for Rust 1.92 or
newer. The installer reads the Rust minimum from the workspace manifest and
checks the native library and supported Shell versions before building.

GTK development packages are optional. `scripts/cargo` uses them through `pkg-config` when they are installed. Otherwise it links against the GTK and libadwaita runtime libraries on the system. Use `scripts/cargo` or the Make targets so this choice is made for you.

For development on Ubuntu 24.04, `pkg-config`, `libgtk-4-dev`, and
`libadwaita-1-dev` provide the normal development setup. Both build paths check
the actual native library versions. Builds and tests use `Cargo.lock`.

GTK 4.14/libadwaita 1.5 use a compatible color stylesheet with the same layout,
task accents, and theme handling. Newer runtimes use the modern stylesheet.
Selected-button colors have a fallback for libadwaita versions before 1.7.

Node.js is optional for installation and required by `make check`.

## Update and uninstall

To pull the current branch and install it:

```sh
make update
```

If an `origin` remote exists, the pull uses fast forward mode. If the branch has diverged or local changes block the pull, resolve the Git state and run the command again. If there is no `origin` remote, the command installs the current working tree.

To reinstall the current working tree without pulling:

```sh
make install
```

To remove the current user install:

```sh
make uninstall
```

Uninstall removes the app, extension, desktop entry, service file, and icons. It keeps the task file.

## Choose the version

Queue Focus has two version numbers.

The app version is a semantic version such as `0.2.0`. Cargo, the binary, and the Debian package use it.

The GNOME extension revision is a positive integer. GNOME uses it to tell extension builds apart.

### Interactive use

These commands ask for the app version when `VERSION` is not given:

```sh
make version
make install
make update
```

The prompt looks like this:

```text
Queue Focus version [0.1.0]:
```

Press Enter to keep the current version. Invalid input is rejected and the prompt is shown again.

### Explicit use

Pass the version on the Make command line when no prompt is wanted:

```sh
make version VERSION=0.2.0
make install VERSION=0.2.0
make update VERSION=0.2.0
```

Ambient environment variables named `VERSION` or `EXTENSION_VERSION` are ignored. This prevents an unrelated shell setting from changing project files. Put each value after the Make target as shown above.

In a noninteractive job such as CI, pass `VERSION` explicitly. The command stops with an error if it cannot read an answer.

Pre release and build information are supported:

```sh
make version VERSION=0.2.0-rc.1+build.5
```

When the app version changes, the GNOME extension revision increases by one. Set it yourself when needed:

```sh
make version VERSION=0.2.0 EXTENSION_VERSION=4
```

The extension revision must be from 1 through 2147483647. It must increase when the app version changes. It cannot go backwards when the app version stays the same.

The version command updates `Cargo.toml`, the local workspace entries in `Cargo.lock`, and the extension `metadata.json` as one operation. If one replacement fails, it restores the old files. It does not change dependency versions, create a Git tag, or create a commit.

Check the installed binary version with:

```sh
queue-focus version
```

## macOS

On a Mac, Queue Focus is an app in the menu bar. It runs on macOS 14 or newer, on Apple silicon and Intel alike, and keeps its tasks and settings in the same files, in the same format, as on GNOME: the two share one engine.

### Install on macOS

With [Homebrew](https://brew.sh):

```sh
brew install --cask michalito/tap/queue-focus
```

The cask puts Queue Focus in Applications and `qf-sync` on the PATH. If Queue Focus is already in Applications, installed by hand, quit it and add `--force` to replace it; your tasks and settings are kept apart from the app and stay. `brew upgrade --cask queue-focus` updates it, quitting the app for the update; open it again if Homebrew does not. To uninstall, see [Uninstall on macOS](#uninstall-on-macos).

The app is still not signed with a Developer ID or notarized. Homebrew checks the download against the checksum the cask records, which shows the file is the one published, not who published it, and the cask clears the quarantine flag, so macOS opens the app without asking.

By hand:

1. Download `QueueFocus-<version>.dmg` and `QueueFocus-<version>.dmg.sha256` from the GitHub release.

2. Check the download:

   ```sh
   shasum -a 256 -c QueueFocus-<version>.dmg.sha256
   ```

3. Open the disk image and drag Queue Focus to Applications.

4. Open Queue Focus from Applications. The first time, macOS will not open it; see below.

The app is not yet signed with a Developer ID or notarized by Apple, so macOS cannot vouch for it and blocks its first launch. Open it only if step 2 printed `OK`. The checksum shows that the file is the one published; it cannot show who published it. Then:

- On macOS 15 or newer, after that first try, open System Settings › Privacy & Security. Under Security it says Queue Focus was blocked; click Open Anyway, and confirm.
- On macOS 14, Control-click Queue Focus in Applications, choose Open, and click Open.

macOS asks again for each new download. If it says the app is damaged, do not work around it: download it again and check the checksum.

There is no automatic update yet. To update by hand, quit Queue Focus and replace the app in Applications with the new one.

### First run on macOS

Nothing opens. The current task appears in the menu bar with its clock. Click it to open the menu, which holds the current task, the add field, Side, and buttons for the Queue and Board windows. Right-click it, or Control-click it, to pause or resume the timer. While the timer is paused the title is dimmed, the time stops, and a `❚❚` leads the clock. The menu points at the right end of the title, the end that stays where it is when the title changes, so the menu does not move while it is open. The gear in the menu opens Settings, turns on Launch at Login, and quits.

The windows look as they do on GNOME: a header bar tinted by the current task's tag, with Queue and Board in the middle and the gear and `?` at the end, the add field under it, and the same cards, chips and colours. Choosing Queue or Board in the header bar opens that window. The menu is dark, as GNOME Shell's menus are, whatever the Mac's appearance.

macOS may ask you to allow Launch at Login in System Settings › General › Login Items. Queue Focus asks to show notifications the first time it has one to show; without them, the menu opens instead. It needs no Accessibility permission.

### The task in the centre of the menu bar

macOS decides where a menu bar item sits: among the other icons, at the right. On a wide display that can be a long way from where you look. Turn on Task in the centre of the menu bar in Settings, and the title and its clock are drawn in the middle of the menu bar instead, where they stay still however long the title is. Click the title for the menu, which opens under it, and right-click it to pause, as with the item. The item stays among the icons as a dot in the tag's colour, and still opens the menu.

The task goes back to the item wherever the centre cannot be used: on a display with a notch, in a full-screen space, in Mission Control, when the menu bar hides itself, and when the title would reach the dot. With more than one display the title is centred on the main one.

Queue Focus cannot see other apps' menus or icons, so on a narrow or crowded menu bar the title can cover them. Keep the dot at the left end of the icons (Command-drag it there) and the title gives way before it reaches an icon. It cannot make way for an app with a long row of menus; where that happens, turn the setting off.

### Shortcuts and automation on macOS

Four shortcuts work whatever app is in front:

1. `Control+Option+Q` shows or hides the Queue window.
2. `Control+Option+Shift+Q` opens quick add.
3. `Control+Option+B` opens the Board window.
4. `Control+Option+D` completes the current task. A notification offers to undo it.

Change them in Settings, under Global shortcuts. If a shortcut does nothing, another app may hold it: Rectangle, for one, uses `Control+Option+D`.

In the Queue and Board windows the task keys are those of the GNOME app. `Command+1` and `Command+2` open the Queue and the Board, `Command+N` opens quick add, `Command+,` opens Settings, `Escape` and `Command+W` close a window, and `Command+Q` quits.

There is no command line command. Links do what `queue-focus add` and `queue-focus show` do:

```sh
open "queuefocus://add?text=fix%20login%20%23w"
open "queuefocus://add?text=ship%200.6&now=1"
open "queuefocus://show?view=board"
```

`view` is `queue`, `board`, or `add`. No link completes a task, since any web page can open a link. A link can add one, and a task added while Now is empty becomes the current task, as with `now=1`. The Shortcuts app has Add a Task, Complete the Current Task, and Get the Current Task; to print the current task in a terminal, make a shortcut in Shortcuts with the Get the Current Task action, name it, say, What Now, and run `shortcuts run "What Now"`.

### Data on macOS

Tasks and settings are stored at:

```text
~/Library/Application Support/queue-focus/tasks.json
~/Library/Application Support/queue-focus/settings.json
```

They are the files described under [Task data](#task-data) and [Settings data](#settings-data). The settings only a Mac has, the menu bar title's width and place and the global shortcuts, are kept in the defaults domain `org.queuefocus.QueueFocus`.

Settings are written a moment after they change. If they cannot be written when you quit, Queue Focus says why and offers to try again, to quit anyway and lose the changes, or to stay. Logging out, restarting or shutting down does not wait for an answer, and neither does a quit sent with `kill`; the changes are lost, and the log says so.

For **standalone installations only**, quit Queue Focus on both machines before
copying these two files. Never copy a sync installation's `tasks.json`, credentials
or journal onto another device, and never point running apps at a shared folder.

### Sync between macOS and Ubuntu

Both apps can share queues, **Now and its timer** through a private service on
Dokploy or another Docker host. Install sync-capable builds on both machines,
deploy the [sync server](docs/sync-server.md), enroll each device separately,
then follow [setup and recovery](docs/sync-client.md). Setup previews the shared
queue and retains a local backup. The first device initializes Now and the
timer; importing the second device appends its tasks, moving its old Now to Next.

Queue edits can be captured offline. Now, pause/resume and shared undo need a
connection and show confirmation status. Settings includes rejected changes,
copy/export controls and explicit dismissal. Appearance and reminder settings
stay local. Linux installs the `qf-sync` setup utility; macOS bundles it at
`Queue Focus.app/Contents/Helpers/qf-sync`.

### Differences from GNOME

1. The menu bar shows the title cut to a width you choose in Settings, since macOS hides menu bar items that do not fit. A right click pauses the timer. Settings can put the task in the centre of the menu bar instead.
2. The menu is a fixed width; titles cut short show the whole title in a tooltip.
3. The Queue, the Board, and Settings are separate windows, not views of one.
4. The flash is drawn on the screen with the menu bar. With Reduce Motion it holds still for a second and a half.
5. The display follows Increase Contrast, Reduce Transparency, and Differentiate Without Color.
6. Completing from the shortcut shows a notification with Undo, or the menu when notifications are off.

`docs/macos-port.md` lists every difference, section by section.

### Uninstall on macOS

1. Turn off Launch at Login in the menu's gear.
2. Quit Queue Focus from the same gear.
3. Delete Queue Focus from Applications.
4. To remove your tasks and settings too, delete `~/Library/Application Support/queue-focus` and run `defaults delete org.queuefocus.QueueFocus`.

Installed with Homebrew, turn off Launch at Login, then run `brew uninstall --cask queue-focus`, which quits the app first; `--zap` deletes your tasks and settings too.

## Global shortcuts

The GNOME extension owns four global shortcuts.

1. `Super+Q` shows or hides the Queue view.

2. `Super+Shift+Q` opens the quick add window.

3. `Super+Alt+Q` opens the Board view.

4. `Super+Ctrl+Q` completes the current task. GNOME shows a notification with an Undo button.

Show the current shortcut values with:

```sh
queue-focus-setup keys
```

Change one shortcut with:

```sh
queue-focus-setup key toggle-queue '<Super>space'
queue-focus-setup key quick-add '<Super><Shift>space'
queue-focus-setup key show-board '<Super><Alt>space'
queue-focus-setup key complete-current '<Super><Control>space'
```

The valid names are `toggle-queue`, `quick-add`, `show-board`, and `complete-current`.

Disable the extension with:

```sh
queue-focus-setup disable
```

Enable it again with:

```sh
queue-focus-setup enable
```

GNOME has a global safety switch that can disable every user extension. Queue Focus does not clear it without an explicit command. Review the extensions enabled for your account, then run this if you want to clear the switch:

```sh
queue-focus-setup enable --allow-user-extensions
```

## The flash reminder

Every so often the whole screen flashes the task you are meant to be doing. The GNOME Shell extension draws it, so the reminder needs the extension enabled; the app service decides when it happens.

A flash lasts under two seconds, dismisses itself, and never takes the pointer or the keyboard. A card sits in the middle of the screen with the heading `NOW`, the task title, and the time on its clock.

There are six styles in three families.

1. Wash tints the whole screen in the accent colour, either as one fade or as two beats.

2. Edges lights the border of the screen and glows inward, either pulsing twice or as one slow breath.

3. Top bar turns the GNOME panel the accent colour, either on its own or with a beam dropping from the panel to the card.

Settings controls the reminder.

1. Flash every, from 1 to 90 minutes.

2. Vary the flash picks one of the six styles at random each time, never the same one twice in a row. Turn it off and every flash is the edges style.

3. Intensity is subtle, normal, or strong. It sets how much of the screen the flash covers and how loud it is.

4. Color follows the current task's tag by default: blue for work or no tag, orange for personal. Choose blue or orange to fix it.

5. Flash now shows one immediately. Beside it is the time until the next one, or the reason there will not be one.

The reminder holds back in three cases. It never flashes while Now is empty, because there is nothing to be reminded of. It holds back while the current task's timer is paused, unless you turn that off. It holds back outside the hours you choose, if you turn those on; a range whose end is before its start runs past midnight, and a range with the same start and end is the whole day.

Whenever the reminder is held back the wait starts over, so a flash never arrives the moment you promote a task.

The flash is drawn on the primary monitor, the one with the top bar.

If you use GNOME with animations turned off, the flash is shown still for about a second and a half instead of fading in and out.

New extension code is only loaded when GNOME Shell starts. On Wayland that means logging out and back in.

## Add tasks

An entry adds to Next by default, or to the bucket chosen in Settings. While Now is empty it adds to Now instead, so the first task is the one you are doing. Use markers anywhere in the text to set a tag or bucket; a bucket marker wins over both.

Task titles are limited to 256 characters. Longer titles and titles in older hand-edited task files are truncated to that limit; excessively large quick-add requests are rejected before parsing.

```text
fix the login bug #w
!ship version 0.2.0
call mum #p @later
wait for CI @side
```

The accepted tag markers are:

1. `#w` and `#work` select work.

2. `#p` and `#personal` select personal.

The accepted bucket markers are `@now`, `@next`, `@later`, and `@side`. Their short forms are `@n`, `@x`, `@l`, and `@s`.

Recognised markers are removed from the title. Text that is not a valid marker stays in the title, so `#123` is kept. If more than one `#` or `@` marker is present, the last recognised marker of that kind wins. `!now` and a bare `!` select Now wherever they appear, and a leading `!` on the title does the same. A task added to Now becomes the current task. To keep a task out of an empty Now, give it a bucket, such as `@next`.

In the main window, Enter adds to the bucket chosen in Settings, which starts as Next, or to Now while Now is empty, and `Ctrl+Enter` adds the task as the current one. `Escape` clears a nonempty entry. Press it again to return focus to the task list. The entry's placeholder shows the marker syntax rather than the `Ctrl+Enter` shortcut, which still works.

## Use the app window

### Keyboard

Task keys work when an entry is not being edited.

The task keys act on the focused task. In the Queue view the current task's banner is the first focus stop; on the Board the Now panel is first, so with nothing else focused these keys act on the current task.

1. `j` and `k` move focus down and up across visible sections.

2. `J` and `K` move the focused task down and up within its bucket.

3. `Enter` makes the focused task current. The current task is already current, so its banner ignores it.

4. `d`, `x`, and `Delete` mark the focused task done. A task that is not current is deleted. Completing the current task also pulls the first task in Next into Now.

5. `1`, `2`, `3`, and `4` move the task to Now, Next, Later, and Side. Moving a task to Now makes it current, exactly as `Enter` does.

6. `t` cycles the tag through no tag, work, personal, and no tag.

7. `p` pauses or resumes the current task's timer. The stored time is kept, so resuming continues where it stopped.

8. `r` and `F2` rename the task in place. The title becomes an entry. Enter saves the new title. Escape or moving focus away cancels it. An empty title is not saved.

9. `l` expands or collapses the Later shelf in the Queue view.

10. `n`, `/`, and `a` focus the add entry.

11. `?` opens the keyboard shortcut list in the header bar.

12. `q` and `b` open the Queue and Board views.

13. `Ctrl+1` and `Ctrl+2` open the Queue and Board views.

14. `Ctrl+,` opens Settings, and opens it again to go back.

15. `Escape`, `Ctrl+W`, and `Ctrl+Q` hide the window.

The Settings view has no tasks on it, so the task keys do nothing there. `q` and `b` leave it for the Queue and Board views.

### Mouse

Double click a task to make it current. Drag a task to a new position or bucket. Drop it on a bucket heading to place it at the end of that bucket. This also works with an empty bucket or the collapsed Later shelf. The Board's `Now` heading is the exception: it makes the task current. On the Board the space under a bucket's last row does the same. Drop a task on the current task's banner, or on the Board's Now panel, to make it current.

Queue rows carry a button that makes the task current and a menu button. Later rows add a `→ next` button. Board rows have the menu alone because the quadrants are narrower. Every row's menu can make the task current, cycle its tag, mark it done, move it to Side, Next, or Later, rename it, or delete it.

The current task's banner and the Board's Now panel have their own done button and menu. Click the tag to cycle it, and click the timer to pause or resume. On the Board the tag is a button even when there is no tag yet, and reads `–` until there is.

A title the window has cut short shows the whole of it in a tooltip. That is the Queue view's rows and banner, and the Board's Next, Side, and Later. A title that fits shows no tooltip.

Closing an app window hides it. The service continues running so the top bar and global shortcuts keep working.

## Command line use

Most commands start the D Bus service when it is not running. `hide`, `quit`, `version` and `help` do not: with no service there is nothing to hide or stop.

A command exits with status 0 when it did what it says, 1 when it could not, and 2 when it was not understood. Words a command does not take are refused rather than ignored, so `queue-focus done 3` completes nothing. If the service cannot open the queue, the command says why.

```sh
queue-focus
queue-focus toggle
queue-focus queue
queue-focus show
queue-focus board
queue-focus settings
queue-focus add
queue-focus add "fix login #w @next"
queue-focus done
queue-focus status
queue-focus hide
queue-focus service
queue-focus restart
queue-focus quit
queue-focus version
queue-focus --version
queue-focus help
queue-focus -h
queue-focus --help
```

`queue-focus` with no command and `queue-focus toggle` both show or hide the Queue view.

`queue-focus queue` and `queue-focus show` open the Queue view. `queue-focus board` opens the Board view. `queue-focus settings` opens the Settings view.

`queue-focus add` opens the quick add window. When text follows `add`, the task is added without opening a window. The same marker syntax is accepted.

`queue-focus done` completes the current task. It prints the deleted title, or `nothing in Now`. With [sync](#sync-between-macos-and-ubuntu) on, a change to Now waits for the server: `done`, and `add` with `!`, print `Sent, waiting for confirmation (<id>)` and exit with status 3 instead of 0. Given `--wait` straight after the command, as in `queue-focus done --wait` or `queue-focus add --wait=10 '!Call back'`, they print the id to standard error and wait for the server's answer instead: 30 seconds unless told how many. They exit with status 0 and print what was done when it was applied, with status 4 and the server's reason when it was refused, and with status 3 and the id when they have waited as long as they were told or the service stopped before the answer came; the change may still be applied then. `qf-sync status DIR`, where `DIR` is the Queue Focus data directory (`~/.local/share/queue-focus`), shows a command still pending, or refused and kept for review, later. `--` ends the options of `add`, for a task that starts with `--wait` or is `--help`.

`queue-focus status` prints a compact JSON snapshot with `current`, `now`, `side`, `next`, and `later` fields. `now` lists the Now bucket like the other three, so it holds the current task and nothing else, or is empty. Each task in the snapshot carries its id, title, tag, start time, and pause time. This is a view of the current state, not the storage file format.

`queue-focus hide` hides every app window. `queue-focus quit` stops the service, and returns once it has let go of its name on the bus; the next app or extension request starts it again. `queue-focus restart` stops the service and starts it again, for example after replacing the binary, and returns once the new one has opened the queue. A `SIGTERM`, `SIGINT` or `SIGHUP`, as from `kill`, `Ctrl+C` or a session logging out, stops the service as `quit` does: settings not written yet are written, and the extension does not take it for a crash.

`queue-focus service` starts the service without opening a window. It is mainly used by D Bus activation and `make run`.

## Task data

Tasks are stored at:

```text
$XDG_DATA_HOME/queue-focus/tasks.json
```

The default path is:

```text
~/.local/share/queue-focus/tasks.json
```

The file is readable JSON. It contains the next task id and an ordered list of tasks. Each task has an id, title, bucket, creation time, optional tag, optional start time, and optional pause time. A file written by an older version loads as it is, with one exception: earlier versions let tasks queue up in Now behind the current one. On load the first task in Now stays current with its timer, and the rest move to the front of Next in the order they had. Each task needs an id of its own: where a file edited by hand gives two tasks the same one, the first keeps it and the other gets a new one, and a next task id that is already taken is moved on. The file itself is rewritten at the next task change.

The app creates the data directory with mode `0700` and the file with mode `0600`. It sets those modes when it loads an older file. It rejects a task file that is a symbolic link.

Each save writes and syncs a temporary file, replaces the task file atomically, and syncs its directory. A failure before replacement rolls the change back in memory. A directory sync failure after replacement keeps the committed change and reports a warning. The app shows the warning in a dialog, the extension shows a GNOME notification, and a command line change writes it to standard error.

Malformed JSON is not replaced with an empty queue. The service refuses to start and prints an error so the file can be repaired. Whatever asked for the service, such as a D-Bus call or a command, is told the same.

Stop the service before editing or syncing the task file:

```sh
queue-focus quit
```

The next Queue Focus command reloads the file. Editing or replacing it while the service is running can be overwritten by the next task change.

## Settings data

Settings are stored beside the tasks:

```text
$XDG_DATA_HOME/queue-focus/settings.json
```

The file is readable JSON with one key per setting: `interval_min`, `vary`, `intensity`, `color`, `quiet_paused`, `quiet_hours`, `quiet_from`, `quiet_to`, `theme`, `show_timer`, and `default_bucket`. The two quiet hours are clock faces such as `"09:00"`. It is written with the same modes and the same atomic replacement as the task file.

Settings you change are held in memory at once and written a second later, so dragging the interval slider does not write the file on every pixel. They are also written when the service stops.

A missing file means the defaults. Unlike the task file, a settings file that cannot be read is not fatal: the service reports it, starts with the defaults, and leaves the old file alone until you change a setting.

## D Bus interface

Queue Focus is a session D Bus service.

```text
Bus name: org.queuefocus.QueueFocus
Object path: /org/queuefocus/QueueFocus
Interface: org.queuefocus.QueueFocus1
```

The service exports these methods:

1. `GetState()` returns the same JSON snapshot as `queue-focus status`.

2. `Add(text, bucket)` parses the add markers, creates a task, and returns its id. Valid bucket values are `now`, `next`, `later`, and `side`, with the short forms `n`, `x`, `l`, and `s`. An unknown or empty value uses Now while Now is empty, and otherwise the bucket chosen in Settings, which starts as Next. A bucket marker in the text takes precedence. A task added to `now` becomes the current task, as with `Promote`.

3. `CompleteCurrent()` deletes the current task and returns its id and title. When Now is empty it returns `0` and an empty string.

4. `Complete(id)` marks a task done. The current task is completed as by `CompleteCurrent`; any other task is deleted.

5. `UndoComplete(id)` reverses the most recent completion and returns whether it did. It refuses when the completed task was not `id`, or when anything else has changed since.

6. `TogglePause()` pauses or resumes the current task's timer and returns whether there was one.

7. `Promote(id)` makes a task the current one. The task it replaces moves to the front of Next.

8. `Remove(id)` deletes a task. Unlike `Complete`, it cannot be undone.

9. `Move(id, bucket, index)` moves a task to a zero based position. It accepts the same bucket values as `Add`. A negative index or an index past the bucket length places it at the end. Now holds one task, so a move to `now` ignores the index and does what `Promote` does.

10. `SetTag(id, tag)` accepts `work`, `personal`, `w`, or `p`. An empty string clears the tag.

11. `Show(view)` accepts `queue`, `board`, `settings`, `add`, or `toggle`. Any other value opens the Queue view.

12. `Hide()` hides all app windows.

13. `GetSettings()` returns the settings as JSON, with the keys listed under [Settings data](#settings-data).

14. `SetSettings(json)` takes a JSON object holding only the settings to change and returns them all. An unknown key or a value that cannot be used changes nothing and returns an error, so a rejected call never leaves half a change behind.

15. `GetProblems()` returns the problems the service told lately, as JSON: `{"problems": [{"id": 1, "message": "..."}]}`, oldest first. Each is kept for a minute, and at most the sixteen newest are kept. A client tells each problem once by remembering the ids it has told. The last id alone is not enough: a signal can bring a newer problem before a read brings an older one the client missed. A client that was not listening yet when a problem was told reads it here: one that started the service, or one that came back to it. Ids, and whether the method can be asked at all, belong to the process that owns the bus name: a client starts afresh when the name changes owner.

The `Changed(json)` signal is emitted after a saved task change. The `SettingsChanged(json)` signal is emitted after a settings change, with the same JSON as `GetSettings`. The `DurabilityWarning(message)` signal is emitted when a change was saved but its directory could not be synced, so it is not crash-safe yet. It is also emitted when the service has a problem to tell, such as sync storage that is still not crash-safe or settings it cannot write, and no window is showing to tell it in. A window shown later still shows the problem. Each problem also goes out as the `Problem(json)` signal, with the same `id` and `message` that `GetProblems` returns; a client that knows it tells problems from that and `GetProblems`, and leaves `DurabilityWarning` to older clients. A client can miss a signal, so a problem can also be read back with `GetProblems`. The `Stopping` signal is emitted just before the service quits because it was asked to, so the shell extension does not take the lost bus name for a crash and start it again.

The `Flash(json)` signal asks the shell extension to draw one flash. Its JSON carries `style`, `intensity`, `palette`, `title`, and `timer`. The service resolves all five, so a shell that has only just connected still draws the right thing. `style` is one of `wash`, `wash2`, `edges`, `edgesSoft`, `topbar`, and `topbarBeam`; `palette` is `blue` or `orange`.

Invalid arguments use `org.queuefocus.Error.InvalidArgs`. Save failures use `org.queuefocus.Error.Persistence`. So does every call to a service that could not open the queue, which stays for a second to say why, or that is stopping: nothing was done. One that reaches it only as the process ends is answered by D-Bus itself, with `NoReply`.

With sync on, `GetState` and `Changed` carry a `sync` object. Its `summary` is the line to show for sync, and `focus_available` says whether Now and its timer can change; controls that would change them should be disabled while it is false. A method that changes Now does not change it at once: it answers `org.queuefocus.Error.Pending` with `Sent, waiting for confirmation (<id>)`. That is not a failure, and the call must not be repeated. The `CommandSettled(json)` signal, and `sync.last_focus_settlement`, report the server's answer for that id; `SyncStatusChanged(json)` carries the `sync` object whenever it changes.

The service is activated on demand through its D Bus service file. A client does not need to start it first.

## Developer commands

Run these commands from the repository root.

```sh
make help
make build
make run
make check
make test
make test-install
make test-version
make test-extension
make test-extension-dbus
make test-extension-shell
make test-ui
make test-service
make test-core
make check-core
make mac-core
make test-mac-core
make mac-app
make test-mac-app
make test-mac-ui
make release-mac-dry-run
make release-mac-unsigned
make release-mac
make deb
make clean
```

`make help` lists the Make targets.

`make build` compiles the GNOME schema and builds the release binary at `target/release/queue-focus`.

`make run` builds the app and runs the service in the foreground. Stop an installed service first so the development process can own the D Bus name:

```sh
queue-focus quit
make run
```

`make check` checks Rust formatting, runs Clippy for all targets with warnings denied, checks every extension JavaScript module with Node.js, checks the version script, and checks shell files with the `.sh` suffix.

`make test` runs the Rust workspace tests, native prerequisite tests, extension tests, local installer integration tests, and version integration tests. The integration tests use temporary homes and project copies. They do not install into the developer account.

`make test-ui` checks CSS parsing, rendered work/personal/untagged colors, light/dark theme changes, selected-button fallbacks, Queue/Board rendering, drop controllers, focus recovery, drag feedback, task menus, and how sync receipts settle what a window sent in a real GTK window on an isolated X display, using temporary task and settings files. It also drives the window against a real sync server run in process: a drop into Now and an add to it wait for the server's answer. One drag is made with the real pointer, through XTest, to see what the drag itself is offered. It needs `Xvfb`, `xvfb-run`, `dbus-run-session`, `python3` and `libXtst`. The regular Rust tests cover placement and anchored movement across all bucket pairs.

`make test-install` runs only the installer tests. `make test-version` runs only the version tests. `make test-extension` runs only the extension tests.

The extension tests need Node.js. Connection tests drive owner changes, delayed replies, retries, and interrupted requests with a deterministic D-Bus and timer stand-in. Focus-command tests check that each change to Now sent from the top bar is settled by the first receipt for it, from the event or the status, and that one the service lost across a restart is let go. View tests check what the top bar shows for each state the service can send, an older service's included, and undo tests how long a completion is offered. Retry delays increase from 1.5 seconds to a 60-second cap and reset only once task state, settings, and the problems told lately are all read again. The fast flash-overlay tests stub the GNOME toolkit and load the extension's own module through it. The tests check what the overlay builds: the layers each style needs, where they land on the screen, and that every path takes the flash back down again. They do not check how it looks.

`make test-service` builds the app and runs its service on a private D-Bus and X display, with temporary task and settings files. It calls every D-Bus method and checks the replies, the error names and the signals, then drives `add`, `done`, `status` and `quit` from the command line. It also checks that the service refuses a malformed task file without changing it, starts with defaults over an unreadable settings file, reports a change it cannot save without keeping it, and writes the queue and the settings before it stops, asked to or by a signal. A small preloaded library makes one directory sync fail, so the test also sees a change that commits with a durability warning. It waits for one real flash on a one-minute interval, so it takes a little over a minute. It then runs two services that share a real sync server on loopback, and drives the shared Now, the timer, undo, the command line, and an offline restart. With the same library it holds sync storage short of crash-safe through a receipt, a change to Now, and a start. It checks that each is told once, on the bus while no window shows and in the window while one does, however often the service retries. It needs `Xvfb`, `xvfb-run`, `dbus-run-session`, `dbus-monitor`, `gdbus`, `gjs`, `stdbuf`, and a C compiler.

`make test-extension-dbus` additionally exercises the real GNOME D-Bus adapter on a private bus, without connecting to the desktop session. It needs `gjs` and `dbus-run-session`.

`make test-extension-shell` runs the shipped extension in a disposable headless GNOME Shell with a fixture queue, private D-Bus, and temporary settings. The test plays the service on one side and the user on the other: it finds things by what is drawn, clicks with a virtual pointer, and presses the global shortcut. It checks the quick-add entry through disconnect, a late reply, successful retry, and disable/re-enable, and that the selection in it and key focus stay where they are while the queue changes. A press on the clock pill pauses the timer without opening the menu, the menu shows the focus card and the Side cards, done and undo work from the menu, promoting withdraws the undo offer, and the gear opens Settings. For a shared queue it checks that a change the server refuses is told once, also when the screen was locked meanwhile, and that the server's offer to undo is shown for as long as it stands. It checks the widths with short, long, and impossibly long titles: long titles are whole and on one line in the panel and the menu, the menu grows with them, and at the limit the clock is still in the middle, Activities and the system menu keep their widths, and the menu stays on the monitor. An open menu keeps its width when its longest task is marked done, the next done button does not move, and closing the menu lets the width go. The run also fails if the shell logs an error from the extension, or an inconsistent size request, which is the kind of layout mistake that can end a session. Set `QF_SHELL_TEST_SHOTS` to a directory to keep PNG pictures of the menu from the run, and the shell's own log beside them. It needs a supported GNOME Shell with headless Wayland support and a working renderer. It does not load the installed extension or read your tasks.

`make test-core` runs the tests of the engine and of `qf-ffi`, the layer the macOS app reaches it through. `make check-core` checks formatting and runs Clippy with warnings denied for those crates. Both work on Linux and on macOS, where the GTK app cannot be built.

`make mac-core` builds the engine for the macOS app, on macOS: a universal static library for Apple silicon and Intel wrapped in an XCFramework, and the `QfCore` Swift module generated from that library, both inside the `macos/QfCore` Swift package. Neither is checked in, so run it again after a change to the Rust code. `make test-mac-core` builds them and runs the package's Swift tests, which drive the engine through the generated bindings. Both need Rust installed with rustup, with the `aarch64-apple-darwin` and `x86_64-apple-darwin` targets, and Xcode 26 or newer.

`make mac-app` builds the macOS app in Debug for this Mac's architecture, into `target/xcode/Build/Products/Debug/Queue Focus.app`. A Debug build is an app of its own to macOS, so it can run beside the installed one and is never opened in its place: it is named Queue Focus Debug where macOS lists apps, its identifier is `org.queuefocus.QueueFocus.Debug`, its links are `queuefocus-debug://`, and its tasks and settings are in `~/Library/Application Support/queue-focus-debug`. The global shortcuts are the same, and act in both while both run. `make test-mac-app` runs its unit tests, which drive the app's model against engines in temporary directories. `make test-mac-ui` runs its UI tests, which launch the app on a temporary data directory and click the real menu bar item and popover; they take over the pointer and the keyboard for a few minutes. `make check-mac-quit` checks what only a running copy can show: that `kill` quits through the app's own quit, so a settings change not yet written reaches its file; that a `kill` while the quit asks about unsaved settings answers it and the last write still lands; and that a second copy is refused while one runs. With `CHECK_LOGOUT=1` it also checks that a logout's quit goes ahead while the quit is asking, which needs the terminal to be allowed to control other apps. It runs the Debug build on data of its own, knows each copy it starts by its process id, and never signals any other; the quit's alert shows for a few seconds. To work in Xcode, open `macos/QueueFocus.xcodeproj` after `make mac-app` or `make mac-core` has run once: Xcode lists the generated engine files before its own build of them can run. After that, Xcode rebuilds the engine whenever the Rust changes. The tests run through `macos/QueueFocus.xctestplan`, which keeps no screenshots or screen recordings, since those would show whatever else is on the screen.

`make release-mac` makes a release of the macOS app in `dist/`: a universal app signed with a Developer ID, notarized and stapled, in a signed, notarized and stapled disk image, with its checksum, its debug symbols, and a record of how it was built. It checks every step: the hardened runtime, the timestamp, the team, no entitlements, both architectures, the version, and Gatekeeper's verdict. It needs a clean tree tagged `v<version>`, the Developer ID Application certificate in the login keychain, `DEVELOPER_TEAM` set to its team id, and notary credentials: a profile saved with `xcrun notarytool store-credentials` in `NOTARY_PROFILE`, or an App Store Connect API key in `NOTARY_KEY`, `NOTARY_KEY_ID`, and `NOTARY_ISSUER`. It publishes nothing. Without a Developer ID, `make release-mac-unsigned` takes the same steps with an ad hoc signature and no notarization, from a clean tree at its tag as well; Gatekeeper rejects what it makes, and it checks that it does, and macOS blocks the app's first launch until it is allowed, as [Install on macOS](#install-on-macos) says. `make release-mac-dry-run` does the same from any tree, so it can run anywhere, and its files are not for publishing.

A release goes:

1. `make version`, then commit and tag `v<version>`. The tag carries the whole version; the files in `dist/` are named by the version without any `+` build metadata, the one Finder shows.
2. `DEVELOPER_TEAM=<team id> NOTARY_PROFILE=<profile> make release-mac`, or, without a Developer ID, `make release-mac-unsigned`. An unsigned release says in its notes how to open the app.
3. The checks a machine cannot make: open the disk image on another Mac or account and start the app from Applications; start it once on an Intel Mac or under Rosetta; try the four shortcuts, a notification and its Undo, Launch at Login, and the Shortcuts actions; see that Get Info shows the version.
4. Push the commit and the tag, then `gh release create v<version> --verify-tag dist/QueueFocus-<app version>.dmg dist/QueueFocus-<app version>.dmg.sha256 dist/QueueFocus-<app version>.dSYM.zip`, with the names `ls dist` shows. `--verify-tag` stops `gh` from making its own tag on another commit when the tag is not on GitHub.
5. In michalito/homebrew-tap, set `version` and `sha256` in `Casks/queue-focus.rb` to the release's: the version the files in `dist/` are named by, and the checksum from the `.dmg.sha256` file. The cask's `url` builds both the tag and the file name from `version`, so a tag with `+` build metadata needs the tag written out in it.

On GitHub, a pull request that is not a draft and a push to main run `make check`, `make test`, `make test-ui`, and `make test-service` on Linux, in an Ubuntu 26.04 container for GTK 4.16 and libadwaita 1.6. `make test-extension-dbus` and `make test-extension-shell` run in a container of a distribution with each GNOME Shell version the extension supports. A change to documentation alone runs nothing.

The macOS tests do not run there by themselves: nothing on GitHub shows that the macOS app still builds. Before merging a change to `macos/`, `qf-core`, `qf-sync`, or `qf-ffi`, run them on a Mac, on the commit to be merged:

```sh
make check-core test-core test-mac-core test-mac-app
```

They test the app for that Mac's own architecture. A default shortcut that macOS itself holds there is reported as a known issue; with `CI=1` it fails, as on a clean Mac. The macOS workflow, started by hand, runs the same on Apple silicon and on Intel, with a release dry run and, if asked, the UI tests.

`make clean` removes Cargo build output and the compiled GNOME schema in the source tree.

For a direct Cargo command, use the repository wrapper:

```sh
scripts/cargo test --workspace
scripts/cargo build --release -p queue-focus
```

### Source layout

```text
crates/qf-core
crates/qf-ffi
crates/queue-focus
crates/uniffi-bindgen
macos/QfCore
macos/QueueFocus
macos/QueueFocusTests
macos/QueueFocusUITests
macos/QueueFocus.xctestplan
extension/queue-focus@queuefocus.org
extension/test
data
scripts
Makefile
```

`crates/qf-core` contains the task model, add parser, settings, the reminder's schedule, the JSON store, and the engine that ties them together and saves every change. The engine's methods are the D Bus interface's. The core has no GTK dependency. The reminder has no clock or randomness of its own: the caller supplies the time, the local time of day, and a random number, so its decisions are ordinary functions with ordinary tests.

`crates/queue-focus` contains the GTK and libadwaita app, D Bus service, command line commands, and app styles. One engine serves the whole process. The app tells the windows and the bus what each request changed, and ticks the engine once a second with GLib's clock and randomness, which writes changed settings and sends any flash that is due. The settings view reads the hold reason and countdown together.

`crates/qf-ffi` exposes the engine to Swift through UniFFI. It only converts types and holds the problems the app reports, so each request is one engine method.

`crates/uniffi-bindgen` builds the UniFFI Swift generator at the version `qf-ffi` uses, so it needs no separate install.

`macos/QfCore` is the Swift package holding the engine for Swift. `make mac-core` fills in its XCFramework and its generated Swift; its tests are checked in.

`macos/QueueFocus` is the macOS app: a menu bar item with the current task, its popover, and the windows. It compiles the engine's generated Swift into itself and links the engine's static library, which `make mac-core` also leaves in `macos/QfCore/lib` with its C module in `macos/QfCore/include`. `macos/QueueFocus.xcodeproj` builds it; `macos/QueueFocusTests` and `macos/QueueFocusUITests` are its unit and UI tests. Its icon, `AppIcon.icon`, is the GNOME icon's three bars as an Icon Composer document: Xcode makes from it the Liquid Glass icon of macOS 26 and later and a flat one for earlier versions.

`extension/queue-focus@queuefocus.org` contains the GNOME Shell extension, the flash overlay it draws, its GSettings schema, metadata, and styles.

`extension/queue-focus@queuefocus.org/connection.js` owns connection recovery and request lifetimes; `dbus.js` supplies its GNOME D-Bus adapter. `view.js` works out what the top bar shows from the state the service sent. `indicator.js` is the panel button: it draws that, asks the service for what the user wants, and tells how it went. `menu.js` is its menu, built once and changed in place. `focus.js` holds the changes to a shared Now that wait for the server, `undo.js` the offer to undo a completion, and `notices.js` the notifications. `extension.js` turns it all on and off and binds the shortcuts.

`extension/test` contains the extension tests and the stubbed GNOME Shell the fast ones run against; `extension/test/shell` is the extension that tests it inside a real one. Neither is installed.

`data` contains the desktop entry, system D Bus service file, and icons.

`scripts` contains the Cargo wrapper, local installer, setup helper, version command, macOS core build, macOS release, and integration tests.

`.github/workflows` holds the Linux and macOS workflows.

`Makefile` provides the supported build, test, version, install, and package commands.

## Debian package

Install `cargo-deb`, build the package, and install it:

```sh
cargo install cargo-deb
make deb
sudo apt install ./target/debian/queue-focus_*.deb
queue-focus-setup
```

The package is written to `target/debian`. It installs the binary and integration files under `/usr`.

Run `queue-focus-setup` once for each user who wants the extension and shortcuts. Build and install a package with a newer app version to upgrade it. Removing the package does not remove task files from user home directories.

## Common problems

### The command is not found

Add `~/.local/bin` to `PATH`, then open a new terminal. The installer prints this warning when needed.

### The extension is installed but not visible

Log out and back in. GNOME Shell on Wayland does not load new extension code into the current session. Check its state with:

```sh
gnome-extensions info queue-focus@queuefocus.org
```

### GNOME says user extensions are disabled

Review the enabled extensions, then run:

```sh
queue-focus-setup enable --allow-user-extensions
```

### A shortcut does not work

Check the stored value and look for a conflict with another GNOME shortcut:

```sh
queue-focus-setup keys
```

Set a different key with `queue-focus-setup key`.

On a Mac, another app may hold the shortcut: Rectangle, for one, uses `Control+Option+D`. Choose another in Queue Focus's Settings, under Global shortcuts. `Command+1` and `Command+2` in the Queue and Board windows are taken first by any system shortcut set to them in System Settings › Keyboard › Keyboard Shortcuts.

### The service refuses to start

Run the service in a terminal to see the error:

```sh
queue-focus service
```

If the task file contains malformed JSON, back it up and repair it. Queue Focus will not overwrite it.

### The app cannot load GTK or libadwaita

Confirm that GTK 4.16 or newer and libadwaita 1.6 or newer are installed. The installer tests the built binary before copying it.
