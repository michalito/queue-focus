use super::*;
use crate::http::{router, SLOTS};
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::{Duration, Instant},
};
use tower::ServiceExt;

/// Serve the fixture's file on a real port, for what a request does while it
/// is still on its way.
async fn listen(f: &Fixture) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let database = Database::open(&f.directory.join("queue.db")).unwrap();
    tokio::spawn(serve(database, listener, std::future::pending()));
    address
}

/// Send a request whose body is said to be `length` long, and `body` of it.
fn begin(address: SocketAddr, token: &str, device: Id, length: usize, body: &[u8]) -> TcpStream {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        stream,
        "POST /v1/exchange HTTP/1.1\r\nhost: queue\r\nconnection: close\r\n\
         content-type: application/json\r\nauthorization: Bearer {token}\r\n\
         x-queue-focus-device: {device}\r\ncontent-length: {length}\r\n\r\n"
    )
    .unwrap();
    stream.write_all(body).unwrap();
    stream
}

/// The status and body of the answer, which has to come in time.
fn answer(mut stream: TcpStream) -> (u16, String) {
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (
        head.split(' ').nth(1).unwrap().parse().unwrap(),
        body.into(),
    )
}

fn poll(address: SocketAddr, device: &Enrollment) -> u16 {
    let body = serde_json::to_vec(&fetch(None)).unwrap();
    answer(begin(
        address,
        &device.token,
        device.device,
        body.len(),
        &body,
    ))
    .0
}

fn health(address: SocketAddr) -> u16 {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        stream,
        "GET /health HTTP/1.1\r\nhost: queue\r\nconnection: close\r\n\r\n"
    )
    .unwrap();
    answer(stream).0
}

/// Up to 0.7.4 eight of them, with a body that never came, shut out every
/// device for as long as they liked, and the server was taken for ill.
#[tokio::test(flavor = "multi_thread")]
async fn strangers_who_send_slowly_keep_no_device_out() {
    let mut f = Fixture::new();
    f.initialize();
    let address = listen(&f).await;
    let other = f.database.enroll("Ubuntu").unwrap();
    let strangers = [
        ("nobody", f.device.device),
        (&f.device.token, other.device),
        ("", f.device.device),
    ];
    let mut open = Vec::new();
    for (token, device) in strangers.into_iter().cycle().take(3 * SLOTS) {
        open.push(begin(address, token, device, MAX_HTTP_BYTES, b"{"));
    }
    assert_eq!(poll(address, &f.device), 200);
    assert_eq!(health(address), 200);
    for stranger in open {
        let (status, body) = answer(stranger);
        assert_eq!(status, 401, "without waiting for all of it");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(body["message"].is_string() && body["reason"].is_null());
    }
}

/// A device that is told nothing goes on asking, where it should stop. Closing
/// the connection on one that is still sending can cost it the answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_reaches_a_device_that_has_much_to_send() {
    let f = Fixture::new();
    let address = listen(&f).await;
    let body = vec![b' '; 3_000_000];
    for _ in 0..40 {
        let stream = begin(address, "revoked", f.device.device, body.len(), &body);
        assert_eq!(answer(stream).0, 401);
    }
}

/// The slots are the devices' own, and bound the bodies held in memory. A
/// server whose slots are taken is busy, not ill.
#[tokio::test(flavor = "multi_thread")]
async fn devices_that_send_slowly_make_the_server_busy_until_they_leave() {
    let mut f = Fixture::new();
    f.initialize();
    let address = listen(&f).await;
    // None of them ever finishes, so those beyond the slots are refused, and
    // no others.
    let slow: Vec<_> = (0..SLOTS + 2)
        .map(|_| begin(address, &f.device.token, f.device.device, 1000, b"{"))
        .collect();
    let refused = || {
        let answered = |stream: &&TcpStream| {
            let wait = Some(Duration::from_millis(20));
            stream.set_read_timeout(wait).unwrap();
            stream.peek(&mut [0]).is_ok()
        };
        slow.iter().filter(answered).count()
    };
    eventually(|| refused() == 2);
    assert_eq!(poll(address, &f.device), 503);
    let much = vec![b' '; 3_000_000];
    let busy = begin(address, &f.device.token, f.device.device, much.len(), &much);
    assert_eq!(answer(busy).0, 503);
    assert_eq!(health(address), 200);
    assert_eq!(refused(), 2);
    drop(slow);
    eventually(|| poll(address, &f.device) == 200);
}

fn eventually(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "it never came to that");
    }
}

/// A device waits out a 500, where a 400 stops it until its user acts.
#[tokio::test]
async fn a_damaged_queue_is_a_failure_of_the_server_s() {
    let mut f = Fixture::new();
    f.initialize();
    let app = router(Database::open(&f.directory.join("queue.db")).unwrap());
    f.aside()
        .execute(
            "UPDATE dataset SET state=json_set(state, '$.snapshot.revision', 0)",
            [],
        )
        .unwrap();
    let poll = Request::post("/v1/exchange")
        .header("content-type", "application/json")
        .header("x-queue-focus-device", f.device.device.to_string())
        .header("authorization", format!("Bearer {}", f.device.token))
        .body(Body::from(serde_json::to_vec(&fetch(None)).unwrap()));
    let response = app.oneshot(poll.unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = to_bytes(response.into_body(), MAX_HTTP_BYTES)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert!(body["message"].is_string() && body["reason"].is_null());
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
