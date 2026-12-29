use super::{database::Now, *};
use qf_core::{sync::*, Bucket};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

mod http;

/// What the machine's clocks say `time` seconds after both began.
fn at(time: u64) -> impl Now {
    set_to(time, time)
}
/// The same, once its wall clock was set to `wall`.
fn set_to(wall: u64, time: u64) -> impl Now {
    let boot = time * 1_000_000_000;
    move || Ok(ClockSample { wall, boot })
}

struct Fixture {
    directory: PathBuf,
    database: Database,
    device: Enrollment,
}
impl Fixture {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!("qf-server-test-{}", Id::new_v4()));
        let mut database = Database::create_at(&directory.join("queue.db"), at(100)).unwrap();
        let device = database.enroll("test Mac").unwrap();
        Self {
            directory,
            database,
            device,
        }
    }
    fn discover(&mut self) -> Snapshot {
        queue(
            self.database
                .exchange(&caller(&self.device), &fetch(None), at(100)),
        )
    }
    fn send(&mut self, snapshot: &Snapshot, command: Command, time: u64) -> Answer {
        self.send_at(snapshot, command, at(time))
    }
    fn send_at(&mut self, snapshot: &Snapshot, command: Command, now: impl Now) -> Answer {
        let response = self
            .database
            .exchange(&caller(&self.device), &request(snapshot, command), now)
            .unwrap();
        Answer {
            device: response.device,
            snapshot: response.snapshot.expect("a command is answered in full"),
            receipt: response.receipt,
        }
    }
    /// Start another server on the same file, and stop the first.
    fn restart(&mut self, now: impl Now) {
        self.database = Database::open_at(&self.directory.join("queue.db"), now).unwrap();
    }
    /// The time told to a device that only asks what is new.
    fn poll(&mut self, snapshot: &Snapshot, now: impl Now) -> u64 {
        self.database
            .exchange(
                &up_to_date_caller(&self.device),
                &fetch(Some(snapshot)),
                now,
            )
            .unwrap()
            .server_time
    }
    /// A second connection to the same file, as an operator's would be.
    fn aside(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.directory.join("queue.db")).unwrap()
    }
    fn initialize(&mut self) -> Snapshot {
        let snapshot = self.discover();
        let command = Command::new(
            &snapshot,
            Action::Initialize {
                tasks: vec![],
                timer: None,
            },
        );
        self.send(&snapshot, command, 100).snapshot
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}
/// What a command came back with.
struct Answer {
    device: Id,
    snapshot: Snapshot,
    receipt: Option<Receipt>,
}
/// A device from before the answer could leave the queue out.
fn caller(device: &Enrollment) -> Caller {
    Caller {
        token: device.token.clone(),
        device: device.device,
        takes_unchanged: false,
    }
}
fn up_to_date_caller(device: &Enrollment) -> Caller {
    Caller {
        takes_unchanged: true,
        ..caller(device)
    }
}
fn queue(response: Result<ExchangeResponse, Error>) -> Snapshot {
    response.unwrap().snapshot.expect("the queue was sent")
}
fn fetch(snapshot: Option<&Snapshot>) -> ExchangeRequest {
    ExchangeRequest {
        version: PROTOCOL_VERSION,
        checkpoint: snapshot.map(Snapshot::checkpoint),
        command: None,
    }
}
fn request(snapshot: &Snapshot, command: Command) -> ExchangeRequest {
    ExchangeRequest {
        command: Some(command),
        ..fetch(Some(snapshot))
    }
}
fn create(snapshot: &Snapshot, title: &str) -> Command {
    Command::new(
        snapshot,
        Action::Queued {
            action: QueuedAction::Create {
                task: Id::new_v4(),
                title: title.into(),
                tag: None,
                bucket: Bucket::Next,
            },
        },
    )
}
fn focus(snapshot: &Snapshot, action: FocusAction, time: u64) -> Command {
    Command::new(
        snapshot,
        Action::Focus {
            guard: FocusGuard::observed(snapshot, time),
            action,
        },
    )
}
fn saved_time(connection: &rusqlite::Connection) -> u64 {
    let time: i64 = connection
        .query_row("SELECT last_time FROM dataset", [], |row| row.get(0))
        .unwrap();
    time as u64
}
fn rejection(response: &Answer) -> &Rejection {
    match &response.receipt.as_ref().unwrap().outcome {
        ReceiptOutcome::Rejected { reason } => reason,
        _ => panic!("expected rejection"),
    }
}

#[test]
fn lost_ack_retry_survives_reopen_and_does_not_duplicate() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let command = create(&snapshot, "created once");
    let first = f.send(&snapshot, command.clone(), 101);
    f.restart(at(150));
    let second = f.send(&snapshot, command, 200);
    assert_eq!(first.receipt, second.receipt);
    assert_eq!(first.snapshot, second.snapshot);
    assert_eq!(second.snapshot.tasks.len(), 1);
    assert_eq!(second.device, f.device.device);
}

#[test]
fn focus_retry_reads_receipt_before_expiry_and_keeps_current_state() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let snapshot = f.send(&snapshot, create(&snapshot, "one"), 100).snapshot;
    let snapshot = f
        .send(
            &snapshot,
            focus(
                &snapshot,
                FocusAction::Promote {
                    task: snapshot.tasks[0].id,
                },
                100,
            ),
            100,
        )
        .snapshot;
    let complete = focus(&snapshot, FocusAction::Complete, 100);
    let first = f.send(&snapshot, complete.clone(), 101);
    let newer = f
        .send(&first.snapshot, create(&first.snapshot, "two"), 200)
        .snapshot;
    let retry = f.send(&snapshot, complete, 300);
    assert_eq!(first.receipt, retry.receipt);
    assert_eq!(retry.snapshot, newer);
    assert_eq!(retry.snapshot.tasks[0].title, "two");
}

#[test]
fn rejected_receipt_is_stable_after_prerequisites_change() {
    let mut f = Fixture::new();
    let initial = f.discover();
    let command = create(&initial, "not initialized");
    let rejected = f.send(&initial, command.clone(), 100);
    assert_eq!(rejection(&rejected), &Rejection::NotInitialized);
    f.initialize();
    let retried = f.send(&initial, command, 110);
    assert_eq!(rejected.receipt, retried.receipt);
    assert!(retried.snapshot.tasks.is_empty());
}

#[test]
fn receipts_are_bound_to_content_and_device() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let command = create(&snapshot, "one");
    f.send(&snapshot, command.clone(), 100);
    let mut different = create(&snapshot, "two");
    different.id = command.id;
    assert!(matches!(
        f.database
            .exchange(&caller(&f.device), &request(&snapshot, different), at(101)),
        Err(Error::ReceiptMismatch)
    ));
    let other = f.database.enroll("Ubuntu").unwrap();
    assert!(matches!(
        f.database
            .exchange(&caller(&other), &request(&snapshot, command), at(101)),
        Err(Error::ReceiptMismatch)
    ));
}

#[test]
fn revocation_and_rotation_preserve_receipt_owner() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let command = create(&snapshot, "once");
    let original = f.send(&snapshot, command.clone(), 100);
    f.database.revoke(f.device.device).unwrap();
    assert!(matches!(
        f.database
            .exchange(&caller(&f.device), &fetch(None), at(101)),
        Err(Error::Unauthorized)
    ));
    let rotated = f.database.rotate(f.device.device).unwrap();
    assert!(matches!(
        f.database
            .exchange(&caller(&f.device), &fetch(None), at(101)),
        Err(Error::Unauthorized)
    ));
    let retry = f
        .database
        .exchange(&caller(&rotated), &request(&snapshot, command), at(102))
        .unwrap();
    assert_eq!(retry.device, f.device.device);
    assert_eq!(retry.receipt, original.receipt);
}

/// It stood still up to 0.7.3 until the machine's clock had caught up, and
/// every running timer with it.
#[test]
fn time_goes_on_when_the_machine_s_clock_is_set_back() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    assert_eq!(f.poll(&snapshot, at(110)), 110);
    assert_eq!(f.poll(&snapshot, set_to(20, 120)), 120);
    let command = request(&snapshot, create(&snapshot, "one"));
    let answer = f
        .database
        .exchange(&caller(&f.device), &command, set_to(25, 125))
        .unwrap();
    assert_eq!(answer.server_time, 125);
    f.restart(set_to(26, 126));
    let after = f
        .database
        .exchange(&caller(&f.device), &command, set_to(36, 136))
        .unwrap();
    assert_eq!(after.server_time, 135, "the time it was away is not known");
}

/// As one server takes over from another, which may be ahead of the machine's
/// clock, each goes on from the later time the other saved, whatever it is
/// asked first. A device stops syncing at a time before its timer's start.
#[test]
fn two_servers_on_one_file_go_by_the_later_time() {
    for first in ["poll", "poll of an older device", "command"] {
        let mut f = Fixture::new();
        let snapshot = f.initialize();
        let path = f.directory.join("queue.db");
        let mut next = Database::open_at(&path, at(101)).unwrap();
        let ahead = next
            .exchange(&caller(&f.device), &fetch(None), set_to(500, 102))
            .unwrap();
        assert_eq!(ahead.server_time, 500);
        let (caller, request) = match first {
            "poll" => (up_to_date_caller(&f.device), fetch(Some(&snapshot))),
            "command" => (
                caller(&f.device),
                request(&snapshot, create(&snapshot, "one")),
            ),
            _ => (caller(&f.device), fetch(Some(&snapshot))),
        };
        for (time, told) in [(102, 500), (104, 502)] {
            let answer = f.database.exchange(&caller, &request, at(time)).unwrap();
            assert_eq!(answer.server_time, told, "{first}");
        }
    }
}

/// A time nobody was told is not gone on from.
#[test]
fn a_poll_that_cannot_save_the_time_does_not_move_it() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let sabotage = f.aside();
    sabotage.execute_batch("CREATE TRIGGER fail_time BEFORE UPDATE ON dataset BEGIN SELECT RAISE(ABORT, 'test failure'); END;").unwrap();
    let failed = f
        .database
        .exchange(&caller(&f.device), &fetch(None), set_to(3700, 101));
    assert!(matches!(failed, Err(Error::Storage(_))));
    sabotage.execute_batch("DROP TRIGGER fail_time").unwrap();
    assert_eq!(f.poll(&snapshot, at(102)), 102);
}

/// The time last saved may have to be waited for. Counted from a reading of
/// the machine's clock before that, the time would run ahead.
#[test]
fn the_machine_s_clock_is_read_after_the_saved_time() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let aside = f.aside();
    aside.busy_timeout(std::time::Duration::ZERO).unwrap();
    let save = |time: i64| aside.execute("UPDATE dataset SET last_time=?1", [time]);
    // Another server saves a later time just as the clock is read.
    let told = f.poll(&snapshot, || {
        save(900).unwrap();
        at(101)()
    });
    assert_eq!(told, 101);
    let path = f.directory.join("queue.db");
    save(101).unwrap();
    let mut next = Database::open_at(&path, || {
        save(900).unwrap();
        at(102)()
    })
    .unwrap();
    save(101).unwrap();
    let answer = next.exchange(&caller(&f.device), &fetch(None), at(103));
    assert_eq!(answer.unwrap().server_time, 103);
    // A command has the file to itself by then.
    f.send_at(&snapshot, create(&snapshot, "one"), || {
        assert!(save(900).is_err());
        at(104)()
    });
}

/// What expired is not good again after a restart with the clock set back: a
/// completion nobody waits for any more would complete what is Now, and an
/// undo would take back what was final.
#[test]
fn what_expired_stays_expired_across_a_restart_with_the_clock_set_back() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let snapshot = f.send(&snapshot, create(&snapshot, "one"), 100).snapshot;
    let task = snapshot.tasks[0].id;
    let promote = focus(&snapshot, FocusAction::Promote { task }, 100);
    let snapshot = f.send(&snapshot, promote, 101).snapshot;
    let undelivered = focus(&snapshot, FocusAction::Complete, 101);
    f.poll(&snapshot, at(112));
    f.restart(set_to(50, 113));
    let refused = f.send_at(&snapshot, undelivered, set_to(51, 114));
    assert_eq!(rejection(&refused), &Rejection::Expired);

    let now = f.poll(&snapshot, set_to(52, 115));
    let complete = focus(&snapshot, FocusAction::Complete, now);
    let completion = complete.id;
    let snapshot = f.send_at(&snapshot, complete, set_to(52, 115)).snapshot;
    assert!(snapshot.undo.is_some());
    f.poll(&snapshot, set_to(61, 124));
    f.restart(set_to(50, 125));
    let now = f.poll(&snapshot, set_to(50, 125));
    let undo = focus(&snapshot, FocusAction::Undo { completion }, now);
    let refused = f.send_at(&snapshot, undo, set_to(50, 125));
    assert_eq!(rejection(&refused), &Rejection::Expired);
}

#[test]
fn simultaneous_completions_only_advance_once() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let snapshot = f.send(&snapshot, create(&snapshot, "one"), 100).snapshot;
    let snapshot = f.send(&snapshot, create(&snapshot, "two"), 100).snapshot;
    let snapshot = f
        .send(
            &snapshot,
            focus(
                &snapshot,
                FocusAction::Promote {
                    task: snapshot.tasks[0].id,
                },
                100,
            ),
            100,
        )
        .snapshot;
    let second = focus(&snapshot, FocusAction::Complete, 100);
    let first = f.send(&snapshot, focus(&snapshot, FocusAction::Complete, 100), 101);
    let mut other_connection = Database::open_at(&f.directory.join("queue.db"), at(101)).unwrap();
    let loser = other_connection
        .exchange(&caller(&f.device), &request(&snapshot, second), at(101))
        .unwrap();
    let loser = Answer {
        device: loser.device,
        snapshot: loser.snapshot.unwrap(),
        receipt: loser.receipt,
    };
    assert_eq!(rejection(&loser), &Rejection::Conflict);
    assert_eq!(first.snapshot, loser.snapshot);
    assert_eq!(loser.snapshot.current().unwrap().title, "two");
}

#[test]
fn transaction_rolls_back_state_if_receipt_write_fails() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let sabotage = f.aside();
    sabotage.execute_batch("CREATE TRIGGER fail_receipt BEFORE INSERT ON receipts BEGIN SELECT RAISE(ABORT, 'test failure'); END;").unwrap();
    let command = create(&snapshot, "must be atomic");
    assert!(matches!(
        f.database.exchange(
            &caller(&f.device),
            &request(&snapshot, command.clone()),
            set_to(3700, 100)
        ),
        Err(Error::Storage(_))
    ));
    assert_eq!(f.poll(&snapshot, at(100)), 100, "nor is that time told");
    assert_eq!(f.discover(), snapshot);
    sabotage.execute_batch("DROP TRIGGER fail_receipt").unwrap();
    let committed = f.send(&snapshot, command, 100);
    assert_eq!(committed.snapshot.revision, snapshot.revision + 1);
    assert_eq!(committed.snapshot.tasks.len(), 1);
}

#[test]
fn raw_restored_fork_is_detected_even_after_passing_client_revision() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let backup = f.directory.join("backup.db");
    f.database.backup(&backup).unwrap();
    let command = create(&snapshot, "same command different result time");
    let original = f.send(&snapshot, command.clone(), 101).snapshot;
    let mut restored = Database::open_at(&backup, at(101)).unwrap();
    let fork = queue(restored.exchange(&caller(&f.device), &request(&snapshot, command), at(102)));
    assert_ne!(original.history, fork.history);
    restored
        .exchange(
            &caller(&f.device),
            &request(&fork, create(&fork, "past client")),
            at(103),
        )
        .unwrap();
    for req in [
        fetch(Some(&original)),
        request(&original, create(&original, "must not execute")),
    ] {
        assert!(matches!(
            restored.exchange(&caller(&f.device), &req, at(104)),
            Err(Error::Protocol(Rejection::HistoryMismatch))
        ));
    }
    assert_eq!(
        queue(restored.exchange(&caller(&f.device), &fetch(None), at(105)))
            .tasks
            .len(),
        2
    );
}

#[test]
fn backup_is_standalone_and_restore_rotates_generation() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let snapshot = f.send(&snapshot, create(&snapshot, "one"), 100).snapshot;
    let snapshot = f
        .send(
            &snapshot,
            focus(
                &snapshot,
                FocusAction::Promote {
                    task: snapshot.tasks[0].id,
                },
                100,
            ),
            100,
        )
        .snapshot;
    let backup = f.directory.join("backup.db");
    f.database.backup(&backup).unwrap();
    let saved = fs::read(&backup).unwrap();
    assert!(f.database.backup(&backup).is_err());
    assert_eq!(fs::read(&backup).unwrap(), saved);
    assert!(!f.directory.join("backup.db-wal").exists());
    let mut restored = Database::open_at(&backup, at(101)).unwrap();
    assert_eq!(
        queue(restored.exchange(&caller(&f.device), &fetch(Some(&snapshot)), at(101))),
        snapshot
    );
    restored.restore_generation().unwrap();
    let mut restored = Database::open_at(&backup, at(101)).unwrap();
    assert!(matches!(
        restored.exchange(&caller(&f.device), &fetch(Some(&snapshot)), at(101)),
        Err(Error::Protocol(Rejection::WrongDataset))
    ));
    let fresh = queue(restored.exchange(&caller(&f.device), &fetch(None), at(101)));
    assert_eq!(snapshot.revision, fresh.revision);
    assert_ne!(snapshot.generation, fresh.generation);
    assert_ne!(
        snapshot.focus.session.as_ref().unwrap().id,
        fresh.focus.session.as_ref().unwrap().id
    );
    assert_eq!(
        snapshot.focus.session.as_ref().unwrap().elapsed_at(105),
        fresh.focus.session.as_ref().unwrap().elapsed_at(105)
    );
    assert_ne!(snapshot.tasks[0].versions, fresh.tasks[0].versions);
}

#[test]
fn startup_never_creates_or_overwrites_and_storage_is_private() {
    let f = Fixture::new();
    assert!(Database::open(&f.directory.join("missing.db")).is_err());
    let no_clock = || Err(std::io::Error::other("no clock"));
    assert!(Database::create_at(&f.directory.join("missing.db"), no_clock).is_err());
    assert!(!f.directory.join("missing.db").exists());
    assert!(Database::create(&f.directory.join("queue.db")).is_err());
    assert_eq!(
        fs::metadata(&f.directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
    for file in ["queue.db", "queue.db-wal", "queue.db-shm"] {
        assert_eq!(
            fs::metadata(f.directory.join(file))
                .unwrap()
                .permissions()
                .mode()
                & 0o077,
            0
        );
    }
    std::os::unix::fs::symlink(f.directory.join("queue.db"), f.directory.join("link.db")).unwrap();
    assert!(Database::open(&f.directory.join("link.db")).is_err());
    let connection = rusqlite::Connection::open(f.directory.join("queue.db")).unwrap();
    let token_hash: String = connection
        .query_row("SELECT token_hash FROM devices", [], |r| r.get(0))
        .unwrap();
    assert_ne!(token_hash, f.device.token);
}

/// Every device asks what is new every few seconds, for as long as it is on.
/// While nothing is, that writes nothing, and the answer is short.
#[test]
fn a_device_that_is_up_to_date_costs_no_write_and_is_not_sent_the_queue() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let aside = f.aside();
    let written = || -> i64 {
        aside
            .pragma_query_value(None, "data_version", |row| row.get(0))
            .unwrap()
    };
    let before = written();
    for time in 100..150 {
        let answer = f
            .database
            .exchange(
                &up_to_date_caller(&f.device),
                &fetch(Some(&snapshot)),
                at(time),
            )
            .unwrap();
        assert_eq!(answer.snapshot, None);
        assert_eq!((answer.device, answer.server_time), (f.device.device, time));
        assert!(serde_json::to_vec(&answer).unwrap().len() < 200);
    }
    assert_eq!(written(), before);
}

/// Versions up to 0.7.2 stop syncing, and stay stopped, at a time before the
/// last they were told. So what they are told is saved first, for a server
/// that is killed and starts again with its clock set back.
#[test]
fn an_older_device_is_never_told_a_time_that_could_go_back() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let aside = f.aside();
    let mut time = 100;
    for request in [fetch(None), fetch(Some(&snapshot))] {
        for _ in 0..3 {
            time += 10;
            // A newer device may have been told the same time, unsaved.
            assert_eq!(f.poll(&snapshot, at(time)), time);
            assert!(saved_time(&aside) < time);
            let told = f
                .database
                .exchange(&caller(&f.device), &request, at(time))
                .unwrap();
            assert_eq!(told.server_time, time);
            assert_eq!(saved_time(&aside), time);
        }
    }
}

/// The short answer is only for a device that has the queue as it is now,
/// by its hash, and may ask.
#[test]
fn the_queue_is_left_out_only_where_it_is_the_same() {
    let mut f = Fixture::new();
    let old = f.initialize();
    let new = f.send(&old, create(&old, "one"), 100).snapshot;
    let device = up_to_date_caller(&f.device);
    let mut ask = |request: &ExchangeRequest| f.database.exchange(&device, request, at(101));
    assert_eq!(queue(ask(&fetch(None))), new);
    assert_eq!(queue(ask(&fetch(Some(&old)))), new);
    assert_eq!(ask(&fetch(Some(&new))).unwrap().snapshot, None);

    let command = create(&new, "two");
    let newest = queue(ask(&request(&new, command)));
    assert_eq!(newest.tasks.len(), 2, "a receipt comes with the queue");

    for elsewhere in [
        |c: &mut Checkpoint| c.dataset = Id::new_v4(),
        |c: &mut Checkpoint| c.generation = Id::new_v4(),
    ] {
        let mut request = fetch(Some(&newest));
        elsewhere(request.checkpoint.as_mut().unwrap());
        assert!(matches!(
            ask(&request),
            Err(Error::Protocol(Rejection::WrongDataset))
        ));
    }
    let mut forked = fetch(Some(&newest));
    forked.checkpoint.as_mut().unwrap().history = old.history.clone();
    assert!(matches!(
        ask(&forked),
        Err(Error::Protocol(Rejection::HistoryMismatch))
    ));
    f.database.revoke(f.device.device).unwrap();
    assert!(matches!(
        f.database.exchange(&device, &fetch(Some(&newest)), at(102)),
        Err(Error::Unauthorized)
    ));
    let other = f.database.enroll("Ubuntu").unwrap();
    let mistaken = Caller {
        device: f.device.device,
        ..up_to_date_caller(&other)
    };
    assert!(matches!(
        f.database
            .exchange(&mistaken, &fetch(Some(&newest)), at(102)),
        Err(Error::Unauthorized)
    ));
}

/// While devices only ask, the clock is saved once a minute, for a server
/// that is killed, and as it stops.
#[test]
fn the_clock_is_saved_now_and_then_and_as_the_server_stops() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let aside = f.aside();
    assert_eq!(saved_time(&aside), 100);
    f.poll(&snapshot, at(159));
    assert_eq!(saved_time(&aside), 100);
    f.poll(&snapshot, at(160));
    assert_eq!(saved_time(&aside), 160);
    f.poll(&snapshot, at(190));
    assert_eq!(saved_time(&aside), 160);
    f.restart(at(191));
    assert_eq!(saved_time(&aside), 190);
    assert_eq!(f.poll(&snapshot, at(191)), 191);
}

/// The file is held to the rules a request is. What it fails of them is not
/// the device's doing: told so, it would stop until its user acts, or go into
/// recovery for good, and what is wrong is only the server's to put right.
/// Nor is the log to quote it.
#[test]
fn what_is_damaged_in_the_file_is_not_held_against_the_device() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let command = request(&snapshot, create(&snapshot, "secret"));
    let caller = caller(&f.device);
    f.database.exchange(&caller, &command, at(100)).unwrap();
    let damaged = |result: Result<(), Error>, damage: &str| match result {
        Err(Error::Storage(problem)) => {
            assert!(problem.contains("damaged"), "{damage}: {problem}");
            assert!(!problem.contains("secret"), "{damage}: {problem}");
        }
        other => panic!("{damage}: {other:?}"),
    };
    let mut copies = 0;
    // A server on a copy of the file, which is damaged under it.
    let mut served = |damage: &str| {
        copies += 1;
        let path = f.directory.join(format!("{copies}.db"));
        f.database.backup(&path).unwrap();
        let database = Database::open_at(&path, at(100)).unwrap();
        let aside = rusqlite::Connection::open(&path).unwrap();
        aside.execute_batch(damage).unwrap();
        (database, path)
    };
    for damage in [
        "UPDATE dataset SET state='{'",
        r#"UPDATE dataset SET state='{"snapshot":"secret"}'"#,
        // The first fits the format, but not the rules: a task that is there
        // was never made. Nor does the second: a queue before its first change
        // is empty.
        "UPDATE dataset SET state=json_set(state, '$.used_ids', json('[]'))",
        "UPDATE dataset SET state=json_set(state, '$.snapshot.revision', 0)",
        "UPDATE dataset SET last_time=-1",
        "UPDATE history SET fingerprint='secret'",
        // The device's queue is an earlier one that the history lacks.
        "DELETE FROM history WHERE revision>0",
    ] {
        let (mut database, path) = served(damage);
        let answer = database.exchange(&caller, &command, at(101));
        damaged(answer.map(|_| ()), damage);
        damaged(Database::open_at(&path, at(101)).map(|_| ()), damage);
    }
    // What only the command that is sent again finds. The device would refuse
    // a receipt of a change the queue has not seen.
    for damage in [
        r#"UPDATE receipts SET outcome='{"status":"secret"}'"#,
        r#"UPDATE receipts SET outcome='{"status":"applied","revision":900}'"#,
        "UPDATE receipts SET fingerprint='secret'",
    ] {
        let answer = served(damage).0.exchange(&caller, &command, at(101));
        damaged(answer.map(|_| ()), damage);
    }
    // The queue is one change behind its history.
    let ahead =
        "INSERT INTO history SELECT revision + 1, fingerprint FROM history WHERE revision=2";
    let (_, path) = served(ahead);
    damaged(Database::open_at(&path, at(101)).map(|_| ()), ahead);

    let (mut database, _) = served(&format!("UPDATE dataset SET last_time={}", i64::MAX));
    database.exchange(&caller, &command, at(101)).unwrap();
    let beyond = database.exchange(&caller, &command, at(102));
    assert!(matches!(beyond, Err(Error::Storage(_))));
}

/// The operator's commands run beside the server, a backup every day.
#[test]
fn a_queue_that_changes_meanwhile_is_not_taken_for_damaged() {
    let mut f = Fixture::new();
    let mut snapshot = f.initialize();
    let path = f.directory.join("queue.db");
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        let opening = scope.spawn(|| {
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                Database::open_at(&path, at(100)).unwrap();
            }
        });
        for number in 0..300 {
            let command = create(&snapshot, &format!("task {number}"));
            snapshot = f.send(&snapshot, command, 100).snapshot;
        }
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        opening.join().unwrap();
    });
}

/// What SQLite says is not repeated, as it can be anything.
#[test]
fn what_sqlite_says_is_told_by_its_code() {
    let mut f = Fixture::new();
    f.initialize();
    f.aside()
        .execute_batch(
            "CREATE TRIGGER telling BEFORE INSERT ON devices \
             BEGIN SELECT RAISE(ABORT, 'secret'); END;",
        )
        .unwrap();
    match f.database.enroll("Ubuntu").map(|_| ()) {
        Err(Error::Storage(problem)) => {
            assert!(!problem.contains("secret"), "{problem}");
            assert!(problem.contains("1811"), "{problem}");
        }
        other => panic!("{other:?}"),
    }
}

/// One that is lost took its UUID with it: it is found by its label.
#[test]
fn a_device_is_found_by_its_label_to_be_revoked() {
    let mut f = Fixture::new();
    f.database.enroll("Ubuntu").unwrap();
    let list = |database: &Database| -> Vec<(String, bool)> {
        let devices = database.devices().unwrap().into_iter();
        devices.map(|d| (d.label, d.revoked)).collect()
    };
    let device = |label: &str, revoked| (label.to_owned(), revoked);
    assert_eq!(
        list(&f.database),
        [device("test Mac", false), device("Ubuntu", false)]
    );
    let lost = f.database.devices().unwrap().remove(0).id;
    assert_eq!(lost, f.device.device);
    f.database.revoke(lost).unwrap();
    assert_eq!(
        list(&f.database),
        [device("test Mac", true), device("Ubuntu", false)]
    );
    f.database.rotate(lost).unwrap();
    assert_eq!(list(&f.database)[0], device("test Mac", false));
    for label in ["", " ", "two\nlines", "\u{1b}[2J", &"x".repeat(129)] {
        assert!(matches!(f.database.enroll(label), Err(Error::Invalid(_))));
    }
}

/// Nor may a server start while a new generation is made.
#[test]
fn a_file_held_alone_is_free_of_others_and_kept_so() {
    let mut f = Fixture::new();
    let path = f.directory.join("queue.db");
    let copy = f.directory.join("copy.db");
    f.database.backup(&copy).unwrap();
    let other = Database::open_at(&path, at(101)).unwrap();
    assert!(matches!(other.hold_alone(), Err(Error::Invalid(_))));
    drop(other);
    f.discover();

    let alone = Database::open_at(&copy, at(101)).unwrap();
    alone.hold_alone().unwrap();
    let late = Database::open_at(&copy, at(101)).map(|_| ());
    assert!(matches!(late, Err(Error::Storage(_))), "{late:?}");
    drop(alone);
    Database::open_at(&copy, at(101)).unwrap();
}
