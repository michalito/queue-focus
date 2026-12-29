use super::*;
use qf_core::{sync::*, Bucket, Store};
use qf_sync_server::{Caller, Database};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

#[test]
fn host_locks_standalone_and_refuses_partial_sync_directories() {
    let dir = std::env::temp_dir().join(format!("qf-host-{}", Id::new_v4()));
    let (host, mut engine, _) = Host::open(&dir).unwrap();
    assert!(engine.add("standalone", None).unwrap().applied().is_some());
    assert!(Host::open(&dir).is_err());
    assert!(DataLock::acquire(&dir).is_err());
    // Engine recovery can reopen while the same host retains its lock.
    assert_eq!(open_engine(&dir).unwrap().0.store().tasks.len(), 1);
    drop(host);
    for marker in [setup::SETUP_FILE, STATE_FILE, CONFIG_FILE] {
        fs::write(dir.join(marker), b"broken").unwrap();
        assert!(
            Host::open(&dir).is_err(),
            "must not fall back with {marker}"
        );
        fs::remove_file(dir.join(marker)).unwrap();
    }
    assert_eq!(open_engine(&dir).unwrap().0.store().tasks.len(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn live_host_exports_pending_intent_and_unsaved_settings_without_changing_source() {
    let mut server = Server::new();
    let source = server.initialize();
    let (host, mut engine, _) = Host::open(&source).unwrap();
    assert!(engine
        .add("offline capture", None)
        .unwrap()
        .applied()
        .is_some());
    engine.update_settings(|settings| settings.show_timer = false);
    let before = fs::read(source.join(STATE_FILE)).unwrap();
    let destination = server.dir.join("live-export");
    host.export(&engine, &destination).unwrap();
    assert_eq!(
        qf_core::load(&destination.join("tasks.json"))
            .unwrap()
            .tasks[0]
            .title,
        "offline capture"
    );
    assert!(
        !qf_core::load_settings(&destination.join("settings.json"))
            .unwrap()
            .show_timer
    );
    let exported: Envelope = read_private(
        &destination.join("sync-intents-export.json"),
        MAX_ENVELOPE_BYTES,
    )
    .unwrap();
    assert_eq!(exported.pending, engine.sync_envelope().unwrap().pending);
    assert!(!destination.join(CONFIG_FILE).exists());
    assert!(!destination.join(STATE_FILE).exists());
    assert!(!destination.join(setup::SETUP_FILE).exists());
    assert_eq!(fs::read(source.join(STATE_FILE)).unwrap(), before);
    assert!(
        DataLock::acquire(&source).is_err(),
        "host retains source ownership"
    );
    assert!(
        host.export(&engine, &destination).is_err(),
        "never reuse a destination"
    );
    assert!(
        host.export(&engine, &source).is_err(),
        "never downgrade in place"
    );
}

#[test]
fn native_retry_restarts_suspended_transport_with_the_same_pending_command() {
    let mut server = Server::new();
    let directory = server.initialize();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    Config {
        url: format!("http://{}", listener.local_addr().unwrap()),
        ..server.config.clone()
    }
    .save(&directory)
    .unwrap();
    let mut database = Database::open(&server.dir.join("server/queue.db")).unwrap();
    let device = caller(&server.config);
    let peer = thread::spawn(move || {
        let mut requests = vec![];
        for attempt in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            let body = read_request(&mut socket);
            let request: ExchangeRequest = serde_json::from_slice(&body).unwrap();
            let (status, body) = if attempt == 0 {
                (
                    "401 Unauthorized",
                    br#"{"message":"Bad token.","reason":null}"#.to_vec(),
                )
            } else {
                let response = database
                    .exchange(&device, &request, ClockSample::now)
                    .unwrap();
                ("200 OK", serde_json::to_vec(&response).unwrap())
            };
            requests.push(request);
            let body = String::from_utf8(body).unwrap();
            socket.write_all(&http(status, &body)).unwrap();
        }
        requests
    });
    let (mut host, mut engine, _) = Host::open(&directory).unwrap();
    assert!(engine
        .add("survive suspended worker", None)
        .unwrap()
        .applied()
        .is_some());
    let pending = engine.sync_envelope().unwrap().pending.clone();
    let deadline = Instant::now() + Duration::from_secs(5);
    while engine.sync_envelope().unwrap().suspension.is_none() {
        host.pump(&mut engine);
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(engine.sync_envelope().unwrap().pending, pending);
    host.retry_sync(&mut engine).unwrap();
    while engine.sync_status().unwrap().pending != 0 {
        host.pump(&mut engine);
        assert!(
            Instant::now() < deadline,
            "retry must unhalt the existing worker"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let requests = peer.join().unwrap();
    assert_eq!(requests[0].command, requests[1].command);
    assert_eq!(requests[1].command.as_ref(), pending.first());
    assert_eq!(engine.store().tasks.len(), 1);
    engine
        .sync_client_mut()
        .unwrap()
        .suspend("history mismatch", true)
        .unwrap();
    let quarantined = engine.sync_envelope().unwrap().clone();
    assert!(host.retry_sync(&mut engine).is_err());
    assert_eq!(engine.sync_envelope(), Some(&quarantined));
}

#[test]
fn two_native_hosts_share_queue_now_pause_and_settlement() {
    let mut server = Server::new();
    let mac = server.initialize();
    let ubuntu = server.dir.join("ubuntu");
    let config = server.enroll();
    setup::setup(&ubuntu, config, setup::Mode::Shared).unwrap();
    let (mut mac_host, mut mac_engine, _) = Host::open(&mac).unwrap();
    let (mut ubuntu_host, mut ubuntu_engine, _) = Host::open(&ubuntu).unwrap();
    let task = mac_engine
        .add("shared", None)
        .unwrap()
        .applied()
        .expect("a queued add is applied")
        .value;
    fn converge(
        first: (&mut Host, &mut qf_core::Engine),
        second: (&mut Host, &mut qf_core::Engine),
        ready: impl Fn(&qf_core::Engine, &qf_core::Engine) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            first.0.wake();
            second.0.wake();
            assert!(first.0.pump(first.1).warnings.is_empty());
            assert!(second.0.pump(second.1).warnings.is_empty());
            if ready(first.1, second.1) {
                break;
            }
            assert!(Instant::now() < deadline, "hosts did not converge");
            thread::sleep(Duration::from_millis(10));
        }
    }
    converge(
        (&mut mac_host, &mut mac_engine),
        (&mut ubuntu_host, &mut ubuntu_engine),
        |a, b| a.sync_status().unwrap().pending == 0 && b.store().tasks.len() == 1,
    );
    let command = match mac_engine.promote(task) {
        Ok(qf_core::Submitted::Pending(command)) => command,
        other => panic!("expected pending, got {other:?}"),
    };
    assert!(mac_engine.store().current().is_none());
    converge(
        (&mut mac_host, &mut mac_engine),
        (&mut ubuntu_host, &mut ubuntu_engine),
        |a, b| a.store().current().is_some() && b.store().current().is_some(),
    );
    assert_eq!(
        mac_engine
            .sync_status()
            .unwrap()
            .last_focus_settlement
            .as_ref()
            .unwrap()
            .command,
        command
    );
    assert!(matches!(
        ubuntu_engine.toggle_pause(),
        Ok(qf_core::Submitted::Pending(_))
    ));
    converge(
        (&mut mac_host, &mut mac_engine),
        (&mut ubuntu_host, &mut ubuntu_engine),
        |a, b| a.store().current().unwrap().is_paused() && b.store().current().unwrap().is_paused(),
    );
    assert_eq!(
        mac_engine
            .store()
            .current()
            .unwrap()
            .elapsed_secs(qf_core::unix_now()),
        ubuntu_engine
            .store()
            .current()
            .unwrap()
            .elapsed_secs(qf_core::unix_now())
    );
}

/// The device `config` is for, as the server's database is told of it.
pub(crate) fn caller(config: &Config) -> Caller {
    Caller {
        token: config.token.clone(),
        device: config.device,
        takes_unchanged: false,
    }
}

pub(crate) struct Server {
    pub dir: PathBuf,
    pub database: Database,
    pub config: Config,
    served: Served,
}

/// A server on a free local port.
struct Served {
    url: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Served {
    fn start(database: Database) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let thread = thread::spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                    let stopped = async { drop(stopped.await) };
                    qf_sync_server::serve(database, listener, stopped)
                        .await
                        .unwrap();
                });
        });
        Self {
            url,
            stop: Some(stop),
            thread: Some(thread),
        }
    }
    fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

#[test]
fn worker_reopen_discards_old_response_and_retries_durable_head_once() {
    let mut server = Server::new();
    let directory = server.initialize();
    let (mut host, mut engine, _) = Host::open(&directory).unwrap();
    assert!(engine
        .add("survive reopen", None)
        .unwrap()
        .applied()
        .is_some());
    let (word, ready) = std::sync::mpsc::channel();
    let word = std::sync::Mutex::new(word);
    host.on_reply(move || {
        let _ = word.lock().unwrap().send(());
    });
    let reply = || ready.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(host.pump(&mut engine).warnings.is_empty());
    // The owned worker continues its first exchange while the recoverable
    // engine is reconstructed from the journal.
    engine = open_engine(&directory).unwrap().0;
    host.engine_reopened();
    reply();
    assert!(host.pump(&mut engine).warnings.is_empty());
    assert_eq!(
        engine.sync_status().unwrap().pending,
        1,
        "the reply was to the engine before"
    );
    // The same command was sent again at once, and this receipt counts.
    reply();
    assert!(host.pump(&mut engine).warnings.is_empty());
    assert_eq!(engine.sync_status().unwrap().pending, 0);
    assert_eq!(engine.store().tasks.len(), 1);
    let response = Transport::new(server.config.clone())
        .unwrap()
        .exchange(&engine.sync_client_mut().unwrap().request().unwrap())
        .unwrap();
    assert_eq!(
        response.snapshot, None,
        "the server has the one task the engine shows, and no second"
    );
    assert!(engine.sync_status().unwrap().message.is_none());
}
impl Server {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("qf-transport-{}", Id::new_v4()));
        let mut database = Database::create(&dir.join("server/queue.db")).unwrap();
        let enrolled = database.enroll("Mac").unwrap();
        let served = Served::start(Database::open(&dir.join("server/queue.db")).unwrap());
        Self {
            dir,
            database,
            config: Config {
                version: PROTOCOL_VERSION,
                device: enrolled.device,
                token: enrolled.token,
                url: served.url.clone(),
                allow_loopback_http: true,
            },
            served,
        }
    }
    /// Go on from a backup, as an operator does whose server is lost.
    pub fn restore(&mut self) {
        let copy = self.dir.join("server/restored.db");
        self.database.backup(&copy).unwrap();
        self.served.stop();
        Database::open(&copy).unwrap().restore_generation().unwrap();
        self.database = Database::open(&copy).unwrap();
        self.served = Served::start(Database::open(&copy).unwrap());
        self.config.url = self.served.url.clone();
    }
    pub fn enroll(&mut self) -> Config {
        let e = self.database.enroll("Ubuntu").unwrap();
        Config {
            device: e.device,
            token: e.token,
            ..self.config.clone()
        }
    }
    /// Add a task as another device would, so there is something new.
    pub fn add_elsewhere(&mut self, title: &str) {
        let other = caller(&self.enroll());
        let mut exchange = |request| {
            let answer = self.database.exchange(&other, &request, ClockSample::now);
            answer.unwrap()
        };
        let snapshot = exchange(fetch()).snapshot.unwrap();
        let command = Command::new(
            &snapshot,
            Action::Queued {
                action: QueuedAction::Create {
                    task: Id::new_v4(),
                    title: title.into(),
                    tag: None,
                    bucket: Bucket::Next,
                },
            },
        );
        exchange(ExchangeRequest {
            checkpoint: Some(snapshot.checkpoint()),
            command: Some(command),
            ..fetch()
        });
    }
    pub fn initialize(&mut self) -> PathBuf {
        let path = self.dir.join("mac");
        qf_core::save(&path.join("tasks.json"), &Store::new()).unwrap();
        setup::setup(&path, self.config.clone(), setup::Mode::Initialize).unwrap();
        path
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.served.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn origins_require_https_or_explicit_literal_loopback_without_credentials() {
    let server = Server::new();
    for url in [
        "https://sync.example.com",
        "https://sync.example.com:8443/",
        "http://127.0.0.1:1234",
        "http://[::1]:1234",
    ] {
        let c = Config {
            url: url.into(),
            ..server.config.clone()
        };
        assert!(c.endpoint().is_ok());
    }
    for url in [
        "http://sync.example.com",
        "http://localhost",
        "https://user:secret@example.com",
        "https://example.com/?token=x",
        "https://example.com/path",
        "https://example.com/#x",
        "file:///tmp/x",
    ] {
        let c = Config {
            url: url.into(),
            ..server.config.clone()
        };
        assert!(c.endpoint().is_err(), "accepted {url}");
    }
    let c = Config {
        allow_loopback_http: false,
        ..server.config.clone()
    };
    assert!(c.endpoint().is_err());
}

/// Read one request to its end, and give back its body. Closing a socket
/// with some of it unread would lose the answer as well.
fn read_request(socket: &mut TcpStream) -> Vec<u8> {
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut header = vec![];
    while !header.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        socket.read_exact(&mut byte).unwrap();
        header.push(byte[0]);
        assert!(header.len() < 8192);
    }
    let header = String::from_utf8(header).unwrap().to_ascii_lowercase();
    let size: usize = header
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(size < MAX_HTTP_BYTES);
    let mut body = vec![0; size];
    socket.read_exact(&mut body).unwrap();
    body
}

fn fake_response(response: Vec<u8>) -> (Config, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let thread = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        read_request(&mut socket);
        let _ = socket.write_all(&response);
    });
    (
        Config {
            version: 1,
            url: format!("http://{address}"),
            device: Id::new_v4(),
            token: "private".into(),
            allow_loopback_http: true,
        },
        thread,
    )
}
fn fetch() -> ExchangeRequest {
    ExchangeRequest {
        version: 1,
        checkpoint: None,
        command: None,
    }
}

#[test]
fn redirects_are_not_followed_and_oversized_bodies_are_rejected() {
    let (config, thread) = fake_response(b"HTTP/1.1 302 Found\r\nLocation: https://example.com/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec());
    assert!(matches!(
        Transport::new(config).unwrap().exchange(&fetch()),
        Err(Failure::NoUsableAnswer { status: 302 })
    ));
    thread.join().unwrap();
    let (config, thread) = fake_response(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_HTTP_BYTES + 1
        )
        .into_bytes(),
    );
    assert_eq!(
        Transport::new(config).unwrap().exchange(&fetch()),
        Err(Failure::NoUsableAnswer { status: 200 })
    );
    thread.join().unwrap();
}

#[test]
fn worker_settles_without_blocking_and_auth_failure_keeps_exact_head() {
    let mut server = Server::new();
    let directory = server.initialize();
    let mut client = Client::open(&directory.join(STATE_FILE), server.config.device).unwrap();
    let command = client
        .enqueue_queued(QueuedAction::Create {
            task: Id::new_v4(),
            title: "from worker".into(),
            tag: None,
            bucket: Bucket::Next,
        })
        .unwrap()
        .value;
    let mut worker = Worker::start(server.config.clone()).unwrap();
    let start = Instant::now();
    let mut settled = None;
    while settled.is_none() && start.elapsed() < Duration::from_secs(5) {
        settled = worker
            .tick(&mut client, ClockSample::now().unwrap())
            .settlement;
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(settled.unwrap().command, command);
    assert!(client.envelope().pending.is_empty());
    drop(worker);
    client
        .enqueue_queued(QueuedAction::Create {
            task: Id::new_v4(),
            title: "retain through 401".into(),
            tag: None,
            bucket: Bucket::Next,
        })
        .unwrap();
    let pending = client.envelope().pending.clone();
    let mut worker = Worker::start(Config {
        token: "wrong".into(),
        ..server.config.clone()
    })
    .unwrap();
    let start = Instant::now();
    while client.envelope().suspension.is_none() && start.elapsed() < Duration::from_secs(5) {
        worker.tick(&mut client, ClockSample::now().unwrap());
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        client.status(ClockSample::now().unwrap()).state,
        ConnectionState::NeedsAttention
    );
    assert_eq!(client.envelope().pending, pending);
    assert!(!worker.busy());
}

#[test]
fn transport_rejects_wrong_device_and_exposes_history_recovery_without_queue_overwrite() {
    let mut server = Server::new();
    let directory = server.initialize();
    let client = Client::open(&directory.join(STATE_FILE), server.config.device).unwrap();
    let wrong = Config {
        device: Id::new_v4(),
        ..server.config.clone()
    };
    let transport = Transport::new(wrong).unwrap();
    assert!(matches!(
        transport.exchange(&fetch()),
        Err(Failure::Refused { status: 401, .. })
    ));
    let mut request = client.request().unwrap();
    request.command = Some(Command::new(
        &client.envelope().confirmed,
        Action::Queued {
            action: QueuedAction::Create {
                task: Id::new_v4(),
                title: "must not run with wrong device".into(),
                tag: None,
                bucket: Bucket::Next,
            },
        },
    ));
    assert!(matches!(
        transport.exchange(&request),
        Err(Failure::Refused { status: 401, .. })
    ));
    assert!(Transport::new(server.config.clone())
        .unwrap()
        .exchange(&fetch())
        .unwrap()
        .snapshot
        .unwrap()
        .tasks
        .is_empty());
    server.restore();
    let error = Transport::new(server.config.clone())
        .unwrap()
        .exchange(&client.request().unwrap())
        .unwrap_err();
    assert!(error.recovery_required());
    assert!(!error.retryable());
}

/// Tick until `done`, which must come within a few seconds; what was warned
/// of meanwhile.
fn tick_until(
    worker: &mut Worker,
    client: &mut Client,
    mut done: impl FnMut(&Client, &[String]) -> bool,
) -> Vec<String> {
    let mut warnings = Vec::new();
    // Well past the waits of any outage here, for a machine that is busy.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        warnings.extend(worker.tick(client, ClockSample::now().unwrap()).warnings);
        if done(client, &warnings) {
            return warnings;
        }
        assert!(Instant::now() < deadline, "{warnings:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn online(client: &Client) -> bool {
    client.status(ClockSample::now().unwrap()).state == ConnectionState::Online
}

/// A worker whose thread is gone, with a request in hand or without, starts
/// another and goes on. It says so once, however often it happens again
/// before the server is heard from.
#[test]
fn a_worker_that_lost_its_thread_starts_another() {
    let mut server = Server::new();
    let directory = server.initialize();
    for sending in [false, true] {
        let mut client = Client::open(&directory.join(STATE_FILE), server.config.device).unwrap();
        client
            .enqueue_queued(QueuedAction::Create {
                task: Id::new_v4(),
                title: "in hand".into(),
                tag: None,
                bucket: Bucket::Next,
            })
            .unwrap();
        let mut worker = Worker::start(server.config.clone()).unwrap();
        let mut warnings = Vec::new();
        for _ in 0..3 {
            worker.lose_thread(sending);
            worker.wake();
            warnings.extend(
                worker
                    .tick(&mut client, ClockSample::now().unwrap())
                    .warnings,
            );
        }
        warnings.extend(tick_until(&mut worker, &mut client, |client, _| {
            online(client) && client.envelope().pending.is_empty()
        }));
        assert_eq!(warnings, [Failure::Stopped.to_string()], "{sending}");
        assert!(client.envelope().suspension.is_none());
    }
}

/// A server on a fixed port that answers with `replies` in turn, the last
/// of them for as long as it is asked.
pub(crate) fn answers_in_turn(replies: Vec<Vec<u8>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for turn in 0.. {
            let Ok((mut socket, _)) = listener.accept() else {
                return;
            };
            read_request(&mut socket);
            let _ = socket.write_all(&replies[turn.min(replies.len() - 1)]);
        }
    });
    url
}

pub(crate) fn http(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// Only an object with both of the server's own fields is its refusal. Serde
/// would read a list as one too, field by field.
#[test]
fn only_the_server_s_own_json_is_a_refusal() {
    for (body, refused) in [
        (r#"{"message":"Bad token.","reason":null}"#, true),
        (r#"{"message":"x","reason":{"code":"not_known_yet"}}"#, true),
        (r#"{"message":"no Route matched"}"#, false),
        (r#"{"reason":{"code":"history_mismatch"}}"#, false),
        (r#"["other",{"code":"history_mismatch"}]"#, false),
        ("404 page not found", false),
        ("", false),
    ] {
        let (config, thread) = fake_response(http("409 Conflict", body));
        let failure = Transport::new(config)
            .unwrap()
            .exchange(&fetch())
            .unwrap_err();
        thread.join().unwrap();
        let wanted = if refused {
            Failure::Refused {
                status: 409,
                reason: None,
            }
        } else {
            Failure::NoUsableAnswer { status: 409 }
        };
        assert_eq!(failure, wanted, "{body}");
        assert_eq!(failure.retryable(), !refused, "{body}");
    }
}

/// While the server is being replaced, the proxy in front of it answers in
/// its place: this is what Traefik says until the new one is healthy. The
/// device waits, says what is going on, and is back by itself.
#[test]
fn a_proxy_that_answers_for_the_server_does_not_stop_sync() {
    let mut server = Server::new();
    let directory = server.initialize();
    let mut client = Client::open(&directory.join(STATE_FILE), server.config.device).unwrap();
    let request = client.request().unwrap();
    let back = Transport::new(server.config.clone())
        .unwrap()
        .exchange(&request)
        .unwrap();
    let mut replies = vec![
        http("502 Bad Gateway", "Bad Gateway"),
        http("404 Not Found", "404 page not found\n"),
        http("200 OK", "<html>Back soon</html>"),
        http("403 Forbidden", r#"{"message":"no Route matched"}"#),
    ];
    replies.push(http("200 OK", &serde_json::to_string(&back).unwrap()));
    let mut worker = Worker::start(Config {
        url: answers_in_turn(replies),
        ..server.config.clone()
    })
    .unwrap();
    let mut said = Vec::new();
    let warnings = tick_until(&mut worker, &mut client, |client, _| {
        let status = client.status(ClockSample::now().unwrap());
        assert_ne!(status.state, ConnectionState::NeedsAttention);
        if status.message.is_some() && said.last() != Some(&status.summary) {
            said.push(status.summary);
        }
        status.state == ConnectionState::Online
    });
    assert!(warnings.is_empty(), "nothing to do about it: {warnings:?}");
    let answered = |status: u16| Failure::NoUsableAnswer { status }.to_string();
    assert_eq!(said, [answered(404), answered(200), answered(403)]);
    assert!(client.status(ClockSample::now().unwrap()).message.is_none());
}

/// One request lost among many is tried again at once, and not shown.
#[test]
fn a_single_lost_request_does_not_show() {
    let mut server = Server::new();
    let directory = server.initialize();
    let mut client = Client::open(&directory.join(STATE_FILE), server.config.device).unwrap();
    let back = Transport::new(server.config.clone())
        .unwrap()
        .exchange(&client.request().unwrap())
        .unwrap();
    let ok = http("200 OK", &serde_json::to_string(&back).unwrap());
    let mut worker = Worker::start(Config {
        url: answers_in_turn(vec![ok.clone(), vec![], ok]),
        ..server.config.clone()
    })
    .unwrap();
    tick_until(&mut worker, &mut client, |client, _| online(client));
    let until = Instant::now() + Duration::from_secs(5);
    tick_until(&mut worker, &mut client, |client, _| {
        assert!(online(client));
        Instant::now() > until
    });
}

/// A poll with nothing to save says nothing about a disk that would not take
/// the last save: the outage goes on, and is not told again.
#[test]
fn a_poll_with_nothing_to_save_does_not_end_a_write_outage() {
    let mut server = Server::new();
    let directory = server.initialize();
    let state = directory.join(STATE_FILE);
    let mut client = Client::open(&state, server.config.device).unwrap();
    let nothing_new = Transport::new(server.config.clone())
        .unwrap()
        .exchange(&client.request().unwrap())
        .unwrap();
    // A clock this far out is something to save.
    let new_time = ExchangeResponse {
        server_time: nothing_new.server_time + 1000,
        ..nothing_new.clone()
    };
    let reply =
        |response: &ExchangeResponse| http("200 OK", &serde_json::to_string(response).unwrap());
    let turns = [&new_time, &nothing_new, &new_time, &nothing_new, &new_time];
    let mut worker = Worker::start(Config {
        url: answers_in_turn(turns.map(reply).to_vec()),
        ..server.config.clone()
    })
    .unwrap();
    fs::remove_file(&state).unwrap();
    fs::create_dir(&state).unwrap();
    let start = Instant::now();
    let warnings = tick_until(&mut worker, &mut client, |_, _| {
        start.elapsed() > Duration::from_secs(6)
    });
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(client.failed_saves() > 1);
    fs::remove_dir(&state).unwrap();
}

/// An outage of the disk is one, whatever meets it: a reply, a refusal, or a
/// change made here. It ends when any of them can be saved, and is told again
/// only once it has.
#[test]
fn a_write_outage_is_told_once_whatever_meets_it() {
    let mut server = Server::new();
    let directory = server.initialize();
    let state = directory.join(STATE_FILE);
    let mut client = Client::open(&state, server.config.device).unwrap();
    let block = || {
        fs::remove_file(&state).unwrap();
        fs::create_dir(&state).unwrap();
    };
    let create = |title: &str| QueuedAction::Create {
        task: Id::new_v4(),
        title: title.into(),
        tag: None,
        bucket: Bucket::Next,
    };
    let mut worker = Worker::start(server.config.clone()).unwrap();
    server.add_elsewhere("first");
    block();
    let told = tick_until(&mut worker, &mut client, |_, told| !told.is_empty());
    assert_eq!(told.len(), 1, "{told:?}");

    // A change made here is saved, and with that the outage is over.
    fs::remove_dir(&state).unwrap();
    client.enqueue_queued(create("saved here")).unwrap();
    assert_eq!(
        client.failed_saves(),
        0,
        "and with it the waits it had grown"
    );
    block();
    worker.wake();
    let told = tick_until(&mut worker, &mut client, |_, told| !told.is_empty());
    assert_eq!(told.len(), 1, "a new outage: {told:?}");

    // The server refuses this device, which cannot be saved either.
    server.database.revoke(server.config.device).unwrap();
    worker.wake();
    let told = tick_until(&mut worker, &mut client, |client, _| {
        client.status(ClockSample::now().unwrap()).state == ConnectionState::NeedsAttention
    });
    assert_eq!(told.len(), 1, "only the refusal: {told:?}");
    assert!(told[0].contains("credentials"), "{told:?}");

    // Asked for again once the disk takes it, it is saved after all.
    fs::remove_dir(&state).unwrap();
    let message = client.envelope().suspension.clone().unwrap().message;
    client.suspend(&message, false).unwrap();
    let saved = Client::open(&state, server.config.device).unwrap();
    assert_eq!(
        saved.envelope().suspension.as_ref().unwrap().message,
        message
    );
    assert_eq!(saved.envelope().pending.len(), 1);
}

/// An outage is waited out for longer and longer, but not once someone comes
/// to look: `wake` asks at once.
#[test]
fn a_wake_does_not_sit_out_an_outage() {
    let mut server = Server::new();
    let directory = server.initialize();
    let mut client = Client::open(&directory.join(STATE_FILE), server.config.device).unwrap();
    let back = Transport::new(server.config.clone())
        .unwrap()
        .exchange(&client.request().unwrap())
        .unwrap();
    // Asked at 0, 0, 1 and 3 seconds, and next at 7.
    let mut replies = vec![vec![]; 4];
    replies.push(http("200 OK", &serde_json::to_string(&back).unwrap()));
    let mut worker = Worker::start(Config {
        url: answers_in_turn(replies),
        ..server.config.clone()
    })
    .unwrap();
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let count = asked.clone();
    worker.on_reply(move || {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    tick_until(&mut worker, &mut client, |client, _| {
        assert!(!online(client));
        asked.load(std::sync::atomic::Ordering::SeqCst) == 4
    });
    worker.wake();
    let woken = Instant::now();
    tick_until(&mut worker, &mut client, |client, _| online(client));
    assert!(woken.elapsed() < Duration::from_secs(3));
}

/// Only what the server itself says no to stops sync, and for good only
/// while the app runs: the next start asks again.
#[test]
fn a_refusal_stops_sync_until_the_next_start() {
    let mut server = Server::new();
    let directory = server.initialize();
    let good = server.config.clone();
    Config {
        token: "wrong".into(),
        ..good.clone()
    }
    .save(&directory)
    .unwrap();
    let state = |engine: &qf_core::Engine| engine.sync_status().unwrap().state;
    let pump_to = |host: &mut Host, engine: &mut qf_core::Engine, wanted| {
        let mut warnings = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while state(engine) != wanted {
            warnings.extend(host.pump(engine).warnings);
            assert!(Instant::now() < deadline, "{:?}", state(engine));
            thread::sleep(Duration::from_millis(10));
        }
        warnings
    };
    for _ in 0..2 {
        let (mut host, mut engine, _) = Host::open(&directory).unwrap();
        assert_eq!(state(&engine), ConnectionState::Offline, "a fresh start");
        let warnings = pump_to(&mut host, &mut engine, ConnectionState::NeedsAttention);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(engine.sync_envelope().unwrap().suspension.is_some());
    }
    good.save(&directory).unwrap();
    let (mut host, mut engine, _) = Host::open(&directory).unwrap();
    assert!(pump_to(&mut host, &mut engine, ConnectionState::Online).is_empty());
    // A history that differs is not something a start could mend.
    engine
        .sync_client_mut()
        .unwrap()
        .suspend("history mismatch", true)
        .unwrap();
    drop((host, engine));
    let (_host, engine, _) = Host::open(&directory).unwrap();
    assert_eq!(state(&engine), ConnectionState::Recovery);
}

/// A reply is announced as it comes, so it can be taken in at once: with
/// nobody waiting for a tick, a journal is sent as fast as the server
/// answers.
#[test]
fn replies_are_announced_and_a_journal_goes_out_without_waiting() {
    let mut server = Server::new();
    let directory = server.initialize();
    let (mut host, mut engine, _) = Host::open(&directory).unwrap();
    for n in 0..40 {
        assert!(engine
            .add(&format!("edit {n}"), None)
            .unwrap()
            .applied()
            .is_some());
    }
    let (word, ready) = std::sync::mpsc::channel();
    let word = std::sync::Mutex::new(word);
    host.on_reply(move || word.lock().unwrap().send(()).unwrap());
    let start = Instant::now();
    host.pump(&mut engine);
    while engine.sync_status().unwrap().pending > 0 {
        ready
            .recv_timeout(Duration::from_secs(5))
            .expect("a reply is announced");
        host.pump(&mut engine);
    }
    assert!(start.elapsed() < Duration::from_secs(20), "one a second");
    assert_eq!(engine.store().tasks.len(), 40);
}

/// A journal that cannot be written for news from the server is told once,
/// and tried again less and less often, until a write works; it is told
/// again if it fails again.
#[test]
fn a_journal_that_cannot_be_written_is_told_once() {
    let mut server = Server::new();
    let directory = server.initialize();
    let state = directory.join(STATE_FILE);
    let mut client = Client::open(&state, server.config.device).unwrap();
    let mut worker = Worker::start(server.config.clone()).unwrap();
    let pump = |worker: &mut Worker, client: &mut Client, secs: u64| {
        let mut warnings = Vec::new();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(secs) {
            warnings.extend(worker.tick(client, ClockSample::now().unwrap()).warnings);
            thread::sleep(Duration::from_millis(10));
        }
        warnings
    };
    // A directory where the journal belongs makes every write of it fail.
    fs::remove_file(&state).unwrap();
    fs::create_dir(&state).unwrap();
    server.add_elsewhere("first");
    let blocked = pump(&mut worker, &mut client, 4);
    assert_eq!(blocked.len(), 1, "{blocked:?}");
    fs::remove_dir(&state).unwrap();
    worker.wake();
    let written = pump(&mut worker, &mut client, 1);
    assert!(written.is_empty(), "{written:?}");
    assert!(state.is_file(), "a write worked");
    assert_eq!(client.envelope().confirmed.tasks.len(), 1);
    fs::remove_file(&state).unwrap();
    fs::create_dir(&state).unwrap();
    server.add_elsewhere("second");
    worker.wake();
    let again = pump(&mut worker, &mut client, 1);
    assert_eq!(again.len(), 1, "told again: {again:?}");
    fs::remove_dir(&state).unwrap();
}
