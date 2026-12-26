use super::{database::Now, *};
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use qf_core::{sync::*, Bucket};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
use tower::ServiceExt;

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

#[tokio::test]
async fn http_auth_limits_bootstrap_and_round_trip() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let app = router(Database::open(&f.directory.join("queue.db")).unwrap());
    let send = |token: Option<&str>, bytes: Vec<u8>| {
        let mut request = Request::post("/v1/exchange")
            .header("content-type", "application/json")
            .header("x-queue-focus-device", f.device.device.to_string());
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        app.clone()
            .oneshot(request.body(Body::from(bytes)).unwrap())
    };
    let bytes = serde_json::to_vec(&fetch(None)).unwrap();
    assert_eq!(
        send(None, bytes.clone()).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(Some("invalid"), bytes.clone()).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let response = send(Some(&f.device.token), bytes).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let data = to_bytes(response.into_body(), MAX_HTTP_BYTES)
        .await
        .unwrap();
    let response: ExchangeResponse = serde_json::from_slice(&data).unwrap();
    assert_eq!(response.snapshot, Some(snapshot.clone()));
    let mut req = fetch(None);
    req.command = Some(create(&snapshot, "no checkpoint"));
    assert_eq!(
        send(Some(&f.device.token), serde_json::to_vec(&req).unwrap())
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send(Some(&f.device.token), vec![b' '; MAX_HTTP_BYTES + 1])
            .await
            .unwrap()
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        app.oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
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

/// A server does not wait for the machine's clock to catch up with a time
/// told before that was set back, and counts from its start on.
#[tokio::test]
async fn a_server_ahead_of_the_machine_s_clock_does_not_wait_for_it() {
    let f = Fixture::new();
    let ahead = qf_core::unix_now() + 3600;
    f.aside()
        .execute("UPDATE dataset SET last_time=?1", [ahead as i64])
        .unwrap();
    let app = router(Database::open(&f.directory.join("queue.db")).unwrap());
    let time = || {
        let poll = Request::post("/v1/exchange")
            .header("content-type", "application/json")
            .header("x-queue-focus-device", f.device.device.to_string())
            .header("authorization", format!("Bearer {}", f.device.token))
            .body(Body::from(serde_json::to_vec(&fetch(None)).unwrap()));
        let answer = app.clone().oneshot(poll.unwrap());
        async {
            let body = answer.await.unwrap().into_body();
            let data = to_bytes(body, MAX_HTTP_BYTES).await.unwrap();
            serde_json::from_slice::<ExchangeResponse>(&data)
                .unwrap()
                .server_time
        }
    };
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let first = time().await;
    assert!(first > ahead);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let later = time().await;
    assert!(later > first);
}

/// Devices and servers are not upgraded together, and version 0.7.2 refuses a
/// body with a field it does not know. It is answered as it always was.
#[tokio::test]
async fn a_device_that_does_not_say_it_can_is_answered_as_before() {
    let mut f = Fixture::new();
    let snapshot = f.initialize();
    let app = router(Database::open(&f.directory.join("queue.db")).unwrap());
    let ask = |accepts: Option<&'static str>, body: String| {
        let mut request = Request::post("/v1/exchange")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", f.device.token))
            .header("x-queue-focus-device", f.device.device.to_string());
        if let Some(accepts) = accepts {
            request = request.header("x-queue-focus-accept", accepts);
        }
        let sent = app.clone().oneshot(request.body(Body::from(body)).unwrap());
        async {
            let response = sent.await.unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), MAX_HTTP_BYTES)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let mut fields: Vec<String> = body.as_object().unwrap().keys().cloned().collect();
            fields.sort();
            (status, fields)
        }
    };
    let up_to_date = serde_json::to_string(&fetch(Some(&snapshot))).unwrap();
    let full = ["device", "receipt", "server_time", "snapshot", "version"];
    let (status, fields) = ask(None, up_to_date.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fields, full);
    let (_, fields) = ask(Some("something-newer"), up_to_date.clone()).await;
    assert_eq!(fields, full);
    let (_, fields) = ask(Some("something-newer, unchanged"), up_to_date).await;
    assert_eq!(fields, ["device", "receipt", "server_time", "version"]);

    // What the server refuses, it refuses in words of its own.
    let (status, fields) = ask(None, "{}".into()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(fields, ["message", "reason"]);
}
