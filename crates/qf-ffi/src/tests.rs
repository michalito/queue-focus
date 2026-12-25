//! The engine driven the way Swift drives it: only through what is exported.

use super::*;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(name: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("qf-ffi-{name}-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn open(dir: &Path) -> Arc<QueueEngine> {
    let engine = QueueEngine::new(dir.to_string_lossy().into_owned()).unwrap();
    assert_eq!(engine.open_warning(), None);
    engine
}

fn noon() -> TimeOfDay {
    TimeOfDay {
        hour: 12,
        minute: 0,
    }
}

fn ids(tasks: &[QueueTask]) -> Vec<u64> {
    tasks.iter().map(|t| t.id).collect()
}

fn invalid_message<T: fmt::Debug>(result: Result<T, QfError>) -> String {
    match result {
        Err(QfError::InvalidArgument { message }) => message,
        other => panic!("expected an invalid argument, got {other:?}"),
    }
}

/// An address with no server.
const NOBODY: &str = "http://127.0.0.1:0";

/// A directory set up for sync with the server at `url`, and that server's
/// queue as this device has confirmed it, with one task in Next.
fn synced_dir(name: &str, url: &str) -> (PathBuf, qf_core::sync::ServerState) {
    use qf_core::sync::*;
    let dir = temp_dir(name);
    let clock = ClockSample::now().unwrap();
    let mut server = ServerState::new(Id::new_v4(), Id::new_v4()).unwrap();
    server
        .apply(
            &Command::new(
                &server.snapshot,
                Action::Initialize {
                    tasks: vec![SeedTask {
                        id: Id::new_v4(),
                        title: "there already".into(),
                        tag: None,
                        bucket: qf_core::Bucket::Next,
                        created_at: 0,
                    }],
                    timer: None,
                },
            ),
            clock.wall,
        )
        .unwrap();
    let envelope = Envelope::new(
        Id::new_v4(),
        server.snapshot.clone(),
        clock.wall,
        clock.wall,
    )
    .unwrap();
    save_private(&dir.join(STATE_FILE), &envelope, MAX_ENVELOPE_BYTES).unwrap();
    qf_sync::Config {
        version: PROTOCOL_VERSION,
        url: url.into(),
        device: envelope.device,
        token: "fixture".into(),
        allow_loopback_http: true,
    }
    .save(&dir)
    .unwrap();
    (dir, server)
}

/// Answer exchanges on `listener` from `server`'s queue, as a sync server
/// would, until the test ends.
fn serve(listener: std::net::TcpListener, mut server: qf_core::sync::ServerState, device: String) {
    use qf_core::sync::*;
    use std::io::{Read, Write};
    std::thread::spawn(move || {
        while let Ok((mut socket, _)) = listener.accept() {
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                if socket.read_exact(&mut byte).is_err() {
                    return;
                }
                header.push(byte[0]);
            }
            let header = String::from_utf8(header).unwrap().to_ascii_lowercase();
            let size = header
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .unwrap();
            let mut body = vec![0; size.trim().parse().unwrap()];
            socket.read_exact(&mut body).unwrap();
            let request: ExchangeRequest = serde_json::from_slice(&body).unwrap();
            let now = qf_core::unix_now();
            let receipt = request.command.map(|command| Receipt {
                command: command.id,
                outcome: match server.apply(&command, now) {
                    Ok(()) => ReceiptOutcome::Applied {
                        revision: server.snapshot.revision,
                    },
                    Err(reason) => ReceiptOutcome::Rejected { reason },
                },
            });
            let body = serde_json::to_string(&ExchangeResponse {
                version: PROTOCOL_VERSION,
                device: device.parse().unwrap(),
                server_time: now,
                snapshot: Some(server.snapshot.clone()),
                receipt,
            })
            .unwrap();
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
}

/// Edits made offline go out faster than the clock ticks, so many can be
/// settled between two ticks. Each is handed over once and in its turn,
/// however many came before it: a refusal is told from its settlement alone.
#[test]
fn every_settlement_is_handed_over_however_many_come_at_once() {
    use qf_core::sync::{Action, Command, QueuedAction};
    const EDITS: usize = 40;
    for taken_by_the_tick in [false, true] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (dir, mut server) = synced_dir("settlements", &url);
        let engine = open(&dir);
        // Another device has renamed the task since this one last heard, so
        // the rename made here, after all the rest, comes too late.
        let task = &server.snapshot.tasks[0];
        let elsewhere = QueuedAction::Rename {
            task: task.id,
            expected: task.versions.title,
            title: "renamed elsewhere".into(),
        };
        let elsewhere = Command::new(&server.snapshot, Action::Queued { action: elsewhere });
        server.apply(&elsewhere, qf_core::unix_now()).unwrap();

        // All made before the first is sent, as they are offline.
        let task = engine.snapshot().next[0].id;
        for n in 1..EDITS {
            let added = engine.lock().engine.add(&format!("edit {n}"), None);
            assert!(added.unwrap().applied().is_some());
        }
        let renamed = engine.lock().engine.rename(task, "too late");
        assert!(renamed.unwrap().applied().is_some());
        let (device, sent) = {
            let state = engine.lock();
            let envelope = state.engine.sync_envelope().unwrap();
            let sent: Vec<String> = envelope.pending.iter().map(|c| c.id.to_string()).collect();
            (envelope.device.to_string(), sent)
        };
        assert_eq!(sent.len(), EDITS);
        serve(listener, server, device);

        let mut settled = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while engine.snapshot().sync.unwrap().pending > 0 {
            assert!(std::time::Instant::now() < deadline);
            if taken_by_the_tick {
                // Taken in by other requests, and only handed over at the end.
                engine.pump(&mut engine.lock(), false);
            } else {
                settled.extend(engine.take_sync_reply());
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        settled.extend(engine.tick(0, noon(), 0).unwrap().settlements);
        let heard: Vec<String> = settled.iter().map(|s| s.command_id.clone()).collect();
        assert_eq!(heard, sent);
        let (last, rest) = settled.split_last().unwrap();
        assert!(!last.applied && last.message.is_some());
        assert!(rest.iter().all(|settlement| settlement.applied));
        assert!(engine.take_sync_reply().is_empty());
        drop(engine);
        fs::remove_dir_all(dir).unwrap();
    }
}

/// The word that a reply is ready crosses to a listener outside, from the
/// worker's thread, and the reply is taken in without a tick.
#[test]
fn a_reply_is_announced_to_the_listener_and_taken_without_a_tick() {
    struct Word(Mutex<std::sync::mpsc::Sender<std::thread::ThreadId>>);
    impl SyncReplyListener for Word {
        fn reply_ready(&self) {
            let _ = self.0.lock().unwrap().send(std::thread::current().id());
        }
    }
    let (dir, _) = synced_dir("sync-replies", NOBODY);
    let engine = open(&dir);
    let (word, ready) = std::sync::mpsc::channel();
    engine.listen_for_sync_replies(Arc::new(Word(Mutex::new(word))));
    // Nothing listens at the address, which is as good an answer as any.
    // The first failure is tried again at once: with no tick between them,
    // taking one reply in is what sends the next request.
    engine.take_sync_reply();
    for _ in 0..2 {
        let thread = ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the listener is told");
        assert_ne!(thread, std::thread::current().id());
        engine.take_sync_reply();
    }
    assert!(ready.try_recv().is_err(), "then it waits");
    engine.ask_server_soon();
    engine.tick(0, noon(), 0).unwrap();
    ready
        .recv_timeout(std::time::Duration::from_millis(900))
        .expect("asked before the wait was over");
    drop(engine);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sync_pending_crosses_ffi_and_panic_recovery_keeps_the_host_lock() {
    use qf_core::sync::*;
    let (dir, server) = synced_dir("sync-pending", NOBODY);
    let clock = ClockSample::now().unwrap();
    let engine = open(&dir);
    assert!(QueueEngine::new(dir.to_string_lossy().into_owned()).is_err());
    {
        let mut state = engine.lock();
        let client = state.engine.sync_client_mut().unwrap();
        let request = client.request().unwrap();
        client
            .accept(
                &request,
                ExchangeResponse {
                    version: PROTOCOL_VERSION,
                    device: client.envelope().device,
                    server_time: clock.wall,
                    snapshot: Some(server.snapshot.clone()),
                    receipt: None,
                },
                clock,
            )
            .unwrap();
        state.engine.refresh_sync(clock);
    }
    let command_id = match engine.add("!pending draft".into(), None) {
        Err(QfError::Pending {
            command_id,
            message,
        }) => {
            assert_eq!(
                message,
                format!("Sent, waiting for confirmation ({command_id})")
            );
            command_id
        }
        other => panic!("expected typed Pending, got {other:?}"),
    };
    assert!(engine.snapshot().current.is_none());
    let sync = engine.snapshot().sync.unwrap();
    assert_eq!(sync.focus_command.as_deref(), Some(command_id.as_str()));
    assert_eq!(sync.state, SyncState::Online);
    assert!(!sync.focus_available, "one change to Now at a time");
    assert_eq!(sync.summary, "Sent, waiting for confirmation…");
    let worker = &engine;
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _state = worker.state.lock().unwrap();
        panic!("fixture engine panic");
    }));
    let snapshot = engine.snapshot();
    assert!(snapshot.current.is_none());
    assert_eq!(
        snapshot.sync.unwrap().focus_command.as_deref(),
        Some(command_id.as_str())
    );
    assert!(
        DataLock::acquire(&dir).is_err(),
        "recovery retains process lock"
    );
    drop(engine);
    let _lock = DataLock::acquire(&dir).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_fresh_directory_opens_empty_and_only_creates_its_lock() {
    let dir = temp_dir("fresh");
    let engine = open(&dir);
    let snapshot = engine.snapshot();
    assert_eq!(snapshot.current, None);
    assert!(snapshot.side.is_empty() && snapshot.next.is_empty() && snapshot.later.is_empty());
    assert_eq!(snapshot.revision, 0);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert!(dir.join(".queue-focus.lock").is_file());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unreadable_task_file_refuses_to_open_and_is_left_alone() {
    let dir = temp_dir("bad-tasks");
    fs::write(dir.join("tasks.json"), b"{ broken").unwrap();
    match QueueEngine::new(dir.to_string_lossy().into_owned()) {
        Err(QfError::Persistence { message }) => {
            assert!(message.contains("tasks.json"), "{message}")
        }
        Err(other) => panic!("expected a persistence error, got {other:?}"),
        Ok(_) => panic!("opened over a malformed task file"),
    }
    assert_eq!(fs::read(dir.join("tasks.json")).unwrap(), b"{ broken");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unreadable_settings_file_opens_with_the_defaults_and_a_warning() {
    let dir = temp_dir("bad-settings");
    fs::write(dir.join("settings.json"), b"[]").unwrap();
    let engine = QueueEngine::new(dir.to_string_lossy().into_owned()).unwrap();
    let warning = engine.open_warning().unwrap();
    assert!(warning.contains("settings.json"), "{warning}");
    assert_eq!(
        engine.settings(),
        QueueSettings::from(&qf_core::Settings::default())
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_snapshot_groups_the_queue_and_counts_saved_changes() {
    let dir = temp_dir("snapshot");
    let engine = open(&dir);
    let next = engine.add("fix login #w".into(), None).unwrap();
    let side = engine
        .add("wait for CI".into(), Some(Bucket::Side))
        .unwrap();
    let later = engine.add("call mum #p @later".into(), None).unwrap();
    let current = engine.add("ship it".into(), Some(Bucket::Now)).unwrap();

    let snapshot = engine.snapshot();
    let task = snapshot.current.clone().unwrap();
    assert_eq!((task.id, task.title.as_str()), (current, "ship it"));
    assert_eq!(task.bucket, Bucket::Now);
    assert!(task.started_at.is_some() && task.paused_at.is_none());
    assert_eq!(ids(&snapshot.side), [side]);
    assert_eq!(ids(&snapshot.next), [next]);
    assert_eq!(snapshot.next[0].tag, Some(TaskTag::Work));
    assert_eq!(ids(&snapshot.later), [later]);
    assert_eq!(snapshot.later[0].tag, Some(TaskTag::Personal));
    assert_eq!(snapshot.later[0].title, "call mum");
    assert_eq!(snapshot.revision, 4);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn completing_undoing_and_pausing_go_through_the_engine() {
    let dir = temp_dir("complete");
    let engine = open(&dir);
    let a = engine.add("a".into(), Some(Bucket::Now)).unwrap();
    let b = engine.add("b".into(), None).unwrap();

    assert!(engine.toggle_pause().unwrap());
    assert!(engine.snapshot().current.unwrap().paused_at.is_some());
    assert!(engine.toggle_pause().unwrap());

    let done = engine.complete_current().unwrap().unwrap();
    assert_eq!(done.id, a);
    assert_eq!(engine.snapshot().current.unwrap().id, b);
    assert!(!engine.undo_complete(b).unwrap(), "not the last completion");
    assert!(engine.undo_complete(a).unwrap());
    assert_eq!(engine.snapshot().current.unwrap().id, a);
    assert_eq!(ids(&engine.snapshot().next), [b]);

    engine.complete(b).unwrap();
    assert!(engine.snapshot().next.is_empty());
    engine.remove(a).unwrap();
    assert!(!engine.undo_complete(b).unwrap(), "stale after a remove");
    assert_eq!(engine.complete_current().unwrap(), None);
    assert!(!engine.toggle_pause().unwrap());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn moving_tagging_and_renaming_go_through_the_engine() {
    let dir = temp_dir("move");
    let engine = open(&dir);
    let a = engine.add("a".into(), Some(Bucket::Next)).unwrap();
    let b = engine.add("b".into(), Some(Bucket::Next)).unwrap();
    let c = engine.add("c".into(), Some(Bucket::Later)).unwrap();

    engine.move_task(c, Bucket::Next, Some(0)).unwrap();
    assert_eq!(ids(&engine.snapshot().next), [c, a, b]);
    engine.move_task(c, Bucket::Next, None).unwrap();
    assert_eq!(ids(&engine.snapshot().next), [a, b, c]);
    assert!(engine.shift(c, -1).unwrap());
    assert_eq!(ids(&engine.snapshot().next), [a, c, b]);
    assert!(!engine.shift(a, -1).unwrap(), "already first");

    assert!(engine.move_before(b, Bucket::Next, Some(a)).unwrap());
    assert_eq!(ids(&engine.snapshot().next), [b, a, c]);
    assert!(engine.move_before(a, Bucket::Side, None).unwrap());
    assert!(
        !engine.move_before(c, Bucket::Next, Some(a)).unwrap(),
        "a has left Next since the row was drawn"
    );
    assert_eq!(ids(&engine.snapshot().next), [b, c]);

    engine.promote(c).unwrap();
    assert_eq!(engine.snapshot().current.unwrap().id, c);

    engine.set_tag(b, Some(TaskTag::Personal)).unwrap();
    engine.cycle_tag(b).unwrap();
    assert_eq!(engine.snapshot().next[0].tag, None);
    engine.cycle_tag(b).unwrap();
    assert_eq!(engine.snapshot().next[0].tag, Some(TaskTag::Work));
    engine.set_tag(b, None).unwrap();
    assert_eq!(engine.snapshot().next[0].tag, None);
    engine.rename(b, " renamed ".into()).unwrap();
    assert_eq!(engine.snapshot().next[0].title, "renamed");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn refusals_are_invalid_arguments_and_change_nothing() {
    let dir = temp_dir("refusals");
    let engine = open(&dir);
    let a = engine.add("a".into(), Some(Bucket::Next)).unwrap();
    let revision = engine.snapshot().revision;
    assert_eq!(
        invalid_message(engine.add(" #w ".into(), None)),
        "empty title"
    );
    assert_eq!(
        invalid_message(engine.rename(a, "  ".into())),
        "empty title"
    );
    for message in [
        invalid_message(engine.complete(99)),
        invalid_message(engine.promote(99)),
        invalid_message(engine.remove(99)),
        invalid_message(engine.move_task(99, Bucket::Side, None)),
        invalid_message(engine.move_before(99, Bucket::Side, None)),
        invalid_message(engine.shift(99, 1)),
        invalid_message(engine.set_tag(99, None)),
        invalid_message(engine.cycle_tag(99)),
        invalid_message(engine.rename(99, "x".into())),
    ] {
        assert_eq!(message, "no such task");
    }
    assert_eq!(engine.snapshot().revision, revision);
    assert_eq!(engine.snapshot().next[0].title, "a");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_change_that_cannot_be_saved_is_a_persistence_error_and_rolled_back() {
    let dir = temp_dir("unsaveable");
    let engine = open(&dir);
    // A directory where the file belongs makes the atomic rename fail.
    fs::create_dir_all(dir.join("tasks.json")).unwrap();
    match engine.add("lost".into(), None) {
        Err(QfError::Persistence { message }) => {
            assert!(message.contains("could not save"), "{message}")
        }
        other => panic!("expected a persistence error, got {other:?}"),
    }
    assert!(engine.snapshot().next.is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn settings_round_trip_through_the_record_and_the_file() {
    let dir = temp_dir("settings");
    let engine = open(&dir);
    let mut settings = engine.settings();
    assert_eq!(settings.interval_min, 15);
    assert_eq!(settings.quiet_from, TimeOfDay { hour: 9, minute: 0 });
    settings.interval_min = 25;
    settings.intensity = Intensity::Strong;
    settings.color = FlashColor::Orange;
    settings.quiet_hours = true;
    settings.quiet_from = TimeOfDay {
        hour: 22,
        minute: 30,
    };
    settings.quiet_to = TimeOfDay { hour: 6, minute: 5 };
    settings.theme = Theme::Dark;
    settings.default_bucket = Bucket::Side;
    assert!(engine.set_settings(settings.clone()).unwrap());
    assert!(!engine.set_settings(settings.clone()).unwrap(), "no change");
    assert_eq!(engine.settings(), settings);
    assert!(engine.flush().is_empty());

    let json = fs::read_to_string(dir.join("settings.json")).unwrap();
    assert!(json.contains("\"quiet_from\": \"22:30\""), "{json}");
    assert!(json.contains("\"quiet_to\": \"06:05\""), "{json}");
    drop(engine);
    let engine = open(&dir);
    assert_eq!(engine.settings(), settings);

    // An unmarked task goes to the chosen bucket, but for the first, which
    // is the one to do.
    let first = engine.add("first".into(), None).unwrap();
    assert_eq!(engine.snapshot().current.map(|t| t.id), Some(first));
    let id = engine.add("beside".into(), None).unwrap();
    assert_eq!(ids(&engine.snapshot().side), [id]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_interval_out_of_range_is_pulled_into_range() {
    let dir = temp_dir("interval");
    let engine = open(&dir);
    let bounds = interval_bounds();
    for (asked, kept) in [(0, bounds.min), (9_000, bounds.max)] {
        let mut settings = engine.settings();
        settings.interval_min = asked;
        engine.set_settings(settings).unwrap();
        assert_eq!(engine.settings().interval_min, kept);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_time_that_is_not_on_the_clock_is_refused() {
    let dir = temp_dir("time");
    let engine = open(&dir);
    let before = engine.settings();
    for (hour, minute) in [(24, 0), (9, 60)] {
        let mut settings = before.clone();
        settings.quiet_to = TimeOfDay { hour, minute };
        let message = invalid_message(engine.set_settings(settings));
        assert!(message.contains("is not a time of day"), "{message}");
        assert_eq!(engine.settings(), before);

        let time = TimeOfDay { hour, minute };
        invalid_message(engine.tick(0, time, 0));
        invalid_message(engine.flash_status(0, time));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_flash_status_says_when_or_why_not() {
    let dir = temp_dir("status");
    let engine = open(&dir);
    let now = qf_core::unix_now();
    assert_eq!(
        engine.flash_status(now, noon()).unwrap(),
        FlashStatus::Held {
            reason: HoldReason::NoCurrentTask
        }
    );
    engine.add("!focus".into(), None).unwrap();
    assert!(engine.flash_now(now, 0).is_some());
    assert_eq!(
        engine.flash_status(now, noon()).unwrap(),
        FlashStatus::Scheduled {
            remaining_secs: 15 * 60
        }
    );
    engine.toggle_pause().unwrap();
    assert_eq!(
        engine.flash_status(now, noon()).unwrap(),
        FlashStatus::Held {
            reason: HoldReason::Paused
        }
    );
    let mut settings = engine.settings();
    settings.quiet_paused = false;
    settings.quiet_hours = true;
    engine.set_settings(settings).unwrap();
    let night = TimeOfDay {
        hour: 23,
        minute: 0,
    };
    assert_eq!(
        engine.flash_status(now, night).unwrap(),
        FlashStatus::Held {
            reason: HoldReason::OutsideHours
        }
    );
    assert_eq!(hold_reason_text(HoldReason::Paused), "the timer is paused");
    assert_eq!(
        hold_reason_text(HoldReason::NoCurrentTask),
        "nothing in Now"
    );
    assert_eq!(
        hold_reason_text(HoldReason::OutsideHours),
        "outside the chosen hours"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_tick_delivers_a_due_flash_and_the_settings_write() {
    let dir = temp_dir("tick");
    let engine = open(&dir);
    engine.add("focus #p".into(), Some(Bucket::Now)).unwrap();
    let mut settings = engine.settings();
    settings.interval_min = 1;
    settings.vary = false;
    engine.set_settings(settings).unwrap();

    let now = qf_core::unix_now();
    let first = engine.tick(now, noon(), 0).unwrap();
    assert_eq!(first.flash, None);
    assert!(first.problems.is_empty());
    assert!(
        dir.join("settings.json").exists(),
        "the tick wrote the settings"
    );

    let flash = engine.tick(now + 60, noon(), 0).unwrap().flash.unwrap();
    assert_eq!(flash.title, "focus");
    assert_eq!(flash.style, FlashStyle::Edges);
    assert_eq!(flash.palette, Palette::Orange);
    assert_eq!(flash.intensity, Intensity::Normal);
    assert_eq!(flash.timer, "1m");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_settings_write_failure_is_one_problem_per_outage() {
    let dir = temp_dir("settings-failure");
    let engine = open(&dir);
    fs::create_dir_all(dir.join("settings.json")).unwrap();
    let mut settings = engine.settings();
    settings.vary = false;
    engine.set_settings(settings).unwrap();

    let tick = engine.tick(0, noon(), 0).unwrap();
    assert!(
        tick.problems.is_empty(),
        "the outage is not one of the one-off problems"
    );
    let problem = tick.settings_problem.unwrap();
    assert!(problem.contains("settings.json"), "{problem}");
    for second in 1..=40 {
        let tick = engine.tick(second, noon(), 0).unwrap();
        assert!(tick.problems.is_empty() && tick.settings_problem.is_none());
        assert!(!tick.settings_outage_ended);
    }
    assert!(engine.flush().is_empty(), "one outage, one complaint");

    // The file can be written again: the next attempt works, and says so.
    fs::remove_dir_all(dir.join("settings.json")).unwrap();
    let ended: Vec<u64> = (41..=80)
        .filter(|&second| {
            engine
                .tick(second, noon(), 0)
                .unwrap()
                .settings_outage_ended
        })
        .collect();
    assert_eq!(ended.len(), 1, "{ended:?}");
    fs::remove_dir_all(dir).unwrap();
}

/// A change saved without being made crash-safe still succeeds, and its
/// warning comes back with the next tick, once.
#[test]
fn a_durability_warning_waits_for_the_next_tick() {
    let dir = temp_dir("durability");
    let engine = open(&dir);
    let warning = qf_core::DurabilityWarning::new(dir.join("tasks.json"), "injected".into());
    let value = engine
        .lock()
        .settle(Ok(Outcome {
            value: 7,
            warning: Some(warning.clone()),
        }))
        .unwrap();
    assert_eq!(value, 7);
    assert_eq!(
        engine.tick(0, noon(), 0).unwrap().problems,
        [warning.to_string()]
    );
    assert!(engine.tick(1, noon(), 0).unwrap().problems.is_empty());

    engine.lock().report("before quitting".into());
    assert_eq!(engine.flush(), ["before quitting"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn problems_that_pile_up_keep_the_first_ones() {
    let dir = temp_dir("pile-up");
    let engine = open(&dir);
    for n in 0..MAX_PENDING_PROBLEMS + 5 {
        engine.lock().report(format!("problem {n}"));
    }
    let problems = engine.flush();
    assert_eq!(problems.len(), MAX_PENDING_PROBLEMS);
    assert_eq!(problems[0], "problem 0");
    fs::remove_dir_all(dir).unwrap();
}

/// Make a change in memory, then panic before it can be saved, the way an
/// overflow or a bug in the core would.
fn panic_mid_change(engine: &Arc<QueueEngine>) {
    let held = engine.clone();
    let panicked = std::thread::spawn(move || {
        let _ = held.change(|e| {
            e.update(|s| {
                s.tasks[0].title = "half made".into();
                panic!("injected after a change in memory");
            })
            .map(Submitted::Applied)
        });
    })
    .join();
    assert!(panicked.is_err());
    assert!(engine.state.is_poisoned());
}

fn titles(engine: &QueueEngine) -> Vec<String> {
    engine
        .snapshot()
        .next
        .into_iter()
        .map(|t| t.title)
        .collect()
}

/// A panic must not lock the app out of its queue, nor leave the half-made
/// change in memory for the next change to save.
#[test]
fn a_panic_mid_change_starts_again_from_the_files() {
    let dir = temp_dir("panic");
    let engine = open(&dir);
    engine.add("kept".into(), Some(Bucket::Next)).unwrap();
    panic_mid_change(&engine);

    assert_eq!(titles(&engine), ["kept"], "the half-made change is gone");
    assert!(!engine.state.is_poisoned());
    engine.add("after".into(), Some(Bucket::Next)).unwrap();
    let stored = fs::read_to_string(dir.join("tasks.json")).unwrap();
    assert!(!stored.contains("half made"), "{stored}");
    assert!(stored.contains("after"), "{stored}");

    let problems = engine.tick(0, noon(), 0).unwrap().problems;
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("reloaded the queue"), "{problems:?}");
    fs::remove_dir_all(dir).unwrap();
}

/// When the files cannot be read to start again, nothing is saved on top of
/// the half-made change; the app can still show what it had, and recovers
/// once the files read again.
#[test]
fn a_panic_with_unreadable_files_refuses_changes_until_they_read_again() {
    let dir = temp_dir("panic-unreadable");
    let engine = open(&dir);
    engine.add("kept".into(), Some(Bucket::Next)).unwrap();
    let good = fs::read(dir.join("tasks.json")).unwrap();
    fs::write(dir.join("tasks.json"), b"{ broken").unwrap();
    panic_mid_change(&engine);

    match engine.add("refused".into(), Some(Bucket::Next)) {
        Err(QfError::Persistence { message }) => {
            assert!(message.contains("cannot reload the queue"), "{message}")
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    let mut settings = engine.settings();
    settings.vary = !settings.vary;
    assert!(engine.set_settings(settings).is_err());
    assert_eq!(engine.flash_now(0, 0), None);
    assert_eq!(fs::read(dir.join("tasks.json")).unwrap(), b"{ broken");
    let first = engine.tick(0, noon(), 0).unwrap();
    assert_eq!(first.flash, None);
    assert_eq!(first.problems.len(), 1, "told once: {:?}", first.problems);
    assert!(engine.tick(1, noon(), 0).unwrap().problems.is_empty());
    assert!(engine.flush().is_empty());

    fs::write(dir.join("tasks.json"), &good).unwrap();
    assert_eq!(titles(&engine), ["kept"]);
    engine.add("after".into(), Some(Bucket::Next)).unwrap();
    assert_eq!(titles(&engine), ["kept", "after"]);
    let problems = engine.tick(2, noon(), 0).unwrap().problems;
    assert!(problems[0].contains("reloaded the queue"), "{problems:?}");
    fs::remove_dir_all(dir).unwrap();
}

/// Starting again from the files drops a settings change not yet written, and
/// with it the outage that kept it from the file: the next tick says so,
/// even when a new outage begins on that tick.
#[test]
fn a_reload_ends_a_settings_outage() {
    let dir = temp_dir("panic-outage");
    let engine = open(&dir);
    engine.add("kept".into(), Some(Bucket::Next)).unwrap();
    let blocker = dir.join("settings.json");
    let change = |engine: &QueueEngine| {
        let mut settings = engine.settings();
        settings.vary = !settings.vary;
        engine.set_settings(settings).unwrap();
    };
    fs::create_dir_all(&blocker).unwrap();
    change(&engine);
    assert!(engine
        .tick(0, noon(), 0)
        .unwrap()
        .settings_problem
        .is_some());

    // The settings read again, and the engine starts over before its retry.
    fs::remove_dir_all(&blocker).unwrap();
    panic_mid_change(&engine);
    let tick = engine.tick(1, noon(), 0).unwrap();
    assert!(tick.settings_outage_ended, "the old outage is over");
    assert!(tick.settings_problem.is_none());
    assert!(
        !engine.tick(2, noon(), 0).unwrap().settings_outage_ended,
        "and said once"
    );

    // Started over, then blocked again before the tick: both, on one tick.
    panic_mid_change(&engine);
    let _ = engine.settings();
    fs::create_dir_all(&blocker).unwrap();
    change(&engine);
    let tick = engine.tick(3, noon(), 0).unwrap();
    assert!(tick.settings_outage_ended);
    assert!(tick.settings_problem.is_some(), "the new outage is told");
    fs::remove_dir_all(dir).unwrap();
}

/// What quitting would lose: settings a write could not put in their file,
/// with why, until a write lands. An engine that could not start over
/// writes nothing, so it has nothing to try again.
#[test]
fn unsaved_settings_say_why_until_a_write_lands() {
    let dir = temp_dir("unsaved");
    let engine = open(&dir);
    engine.add("kept".into(), Some(Bucket::Next)).unwrap();
    assert_eq!(engine.settings_unsaved_problem(), None);
    let blocker = dir.join("settings.json");
    fs::create_dir_all(&blocker).unwrap();
    let mut settings = engine.settings();
    settings.vary = !settings.vary;
    engine.set_settings(settings).unwrap();
    assert_eq!(engine.settings_unsaved_problem(), None, "not tried yet");

    let told = engine.flush();
    let problem = engine.settings_unsaved_problem().expect("unsaved");
    assert!(problem.contains("could not save"), "{problem}");
    assert_eq!(told, std::slice::from_ref(&problem), "the words told");
    assert!(engine.flush().is_empty(), "told once");
    assert_eq!(
        engine.settings_unsaved_problem(),
        Some(problem),
        "but still known"
    );

    fs::remove_dir_all(&blocker).unwrap();
    assert!(engine.flush().is_empty());
    assert_eq!(engine.settings_unsaved_problem(), None, "saved");

    // Unsaved again, then the engine cannot start over: settings.json
    // cannot be read.
    fs::remove_file(&blocker).unwrap();
    fs::create_dir_all(&blocker).unwrap();
    let mut settings = engine.settings();
    settings.vary = !settings.vary;
    engine.set_settings(settings).unwrap();
    engine.flush();
    assert!(engine.settings_unsaved_problem().is_some());
    panic_mid_change(&engine);
    let _ = engine.settings();
    assert_eq!(
        engine.settings_unsaved_problem(),
        None,
        "nothing to try again"
    );
    fs::remove_dir_all(dir).unwrap();
}

/// Settings that cannot be read at recovery would come back as the defaults
/// and be written over the user's own, so they count as a failed recovery.
#[test]
fn a_panic_with_unreadable_settings_refuses_changes_until_they_read_again() {
    let dir = temp_dir("panic-settings");
    let engine = open(&dir);
    engine.add("kept".into(), Some(Bucket::Next)).unwrap();
    let mut settings = engine.settings();
    settings.interval_min = 42;
    engine.set_settings(settings).unwrap();
    assert!(engine.flush().is_empty());
    let good = fs::read(dir.join("settings.json")).unwrap();
    fs::write(dir.join("settings.json"), b"[]").unwrap();
    panic_mid_change(&engine);

    let message = match engine.add("refused".into(), Some(Bucket::Next)) {
        Err(QfError::Persistence { message }) => message,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert!(message.contains("settings.json"), "{message}");
    assert_eq!(engine.tick(0, noon(), 0).unwrap().problems.len(), 1);
    assert_eq!(fs::read(dir.join("settings.json")).unwrap(), b"[]");

    fs::write(dir.join("settings.json"), &good).unwrap();
    assert_eq!(
        engine.settings().interval_min,
        42,
        "the user's own came back"
    );
    engine.add("after".into(), Some(Bucket::Next)).unwrap();
    assert_eq!(titles(&engine), ["kept", "after"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_clocks_read_like_the_core() {
    assert_eq!(short_elapsed(62 * 60, false), "1h02");
    assert_eq!(short_elapsed(12 * 60, true), "12m ⏸");
    assert_eq!(long_elapsed(3725), "1:02:05");

    let mut task = QueueTask {
        id: 1,
        title: "t".into(),
        bucket: Bucket::Now,
        tag: None,
        created_at: 0,
        started_at: Some(100),
        paused_at: None,
    };
    assert_eq!(elapsed_secs(task.clone(), 160), Some(60));
    task.paused_at = Some(130);
    assert_eq!(
        elapsed_secs(task.clone(), 1_000),
        Some(30),
        "frozen while paused"
    );
    task.started_at = None;
    assert_eq!(elapsed_secs(task, 1_000), None);
}

#[test]
fn the_limits_are_the_core_s() {
    assert_eq!(
        interval_bounds(),
        IntervalBounds {
            min: qf_core::INTERVAL_MIN,
            max: qf_core::INTERVAL_MAX
        }
    );
    assert_eq!(max_title_chars() as usize, qf_core::MAX_TITLE_CHARS);
    assert!(default_data_dir().ends_with("queue-focus"));
}

/// Every variant crosses both ways unchanged.
#[test]
fn every_enum_value_crosses_and_comes_back() {
    for bucket in qf_core::Bucket::ALL {
        assert_eq!(qf_core::Bucket::from(Bucket::from(bucket)), bucket);
    }
    for tag in [qf_core::Tag::Work, qf_core::Tag::Personal] {
        assert_eq!(qf_core::Tag::from(TaskTag::from(tag)), tag);
    }
    for intensity in qf_core::Intensity::ALL {
        assert_eq!(
            qf_core::Intensity::from(Intensity::from(intensity)),
            intensity
        );
    }
    for color in qf_core::FlashColor::ALL {
        assert_eq!(qf_core::FlashColor::from(FlashColor::from(color)), color);
    }
    for palette in [qf_core::Palette::Blue, qf_core::Palette::Orange] {
        assert_eq!(qf_core::Palette::from(Palette::from(palette)), palette);
    }
    for style in qf_core::FlashStyle::ALL {
        assert_eq!(qf_core::FlashStyle::from(FlashStyle::from(style)), style);
    }
    for theme in qf_core::Theme::ALL {
        assert_eq!(qf_core::Theme::from(Theme::from(theme)), theme);
    }
    for (hold, reason) in [
        (qf_core::Hold::NoCurrentTask, HoldReason::NoCurrentTask),
        (qf_core::Hold::Paused, HoldReason::Paused),
        (qf_core::Hold::OutsideHours, HoldReason::OutsideHours),
    ] {
        assert_eq!(qf_core::Hold::from(reason), hold);
        assert_eq!(
            FlashStatus::from(qf_core::FlashStatus {
                hold,
                remaining: None
            }),
            FlashStatus::Held { reason }
        );
    }
}
