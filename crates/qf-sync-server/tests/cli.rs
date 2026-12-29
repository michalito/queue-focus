//! The server as its operator runs it.
use qf_core::sync::{ExchangeRequest, ExchangeResponse, Id, PROTOCOL_VERSION};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

const SERVER: &str = env!("CARGO_BIN_EXE_qf-sync-server");

struct Operator {
    directory: PathBuf,
    path: String,
}
impl Operator {
    /// With a queue, and one device that may use it.
    fn new() -> (Self, String, String) {
        let directory = std::env::temp_dir().join(format!("qf-server-cli-{}", Id::new_v4()));
        let path = directory.join("queue.db").to_str().unwrap().to_owned();
        let operator = Self { directory, path };
        operator.done(&["init"]);
        let enrolled = operator.done(&["enroll", "old laptop"]);
        let (device, token) = enrolled
            .trim()
            .strip_prefix("Device: ")
            .and_then(|rest| rest.split_once("\nToken: "))
            .unwrap();
        (operator, device.into(), token.into())
    }
    /// `args` are the command and what follows the database.
    fn run(&self, args: &[&str]) -> Output {
        Command::new(SERVER)
            .args([args[0], &self.path])
            .args(&args[1..])
            .output()
            .unwrap()
    }
    fn done(&self, args: &[&str]) -> String {
        let output = self.run(args);
        let problem = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{args:?}: {problem}");
        String::from_utf8(output.stdout).unwrap()
    }
    fn refused(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{args:?}");
        String::from_utf8(output.stderr).unwrap()
    }
    fn serve(&self) -> Serving {
        let mut process = Command::new(SERVER)
            .args(["serve", &self.path, "127.0.0.1:0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(process.stderr.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let address = line.trim().rsplit(' ').next().unwrap().to_owned();
        Serving { process, address }
    }
}
impl Drop for Operator {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

struct Serving {
    process: Child,
    address: String,
}
impl Serving {
    /// The time told to a device that only asks what is new.
    fn poll(&self, device: &str, token: &str) -> u64 {
        let request = ExchangeRequest {
            version: PROTOCOL_VERSION,
            checkpoint: None,
            command: None,
        };
        let body = serde_json::to_string(&request).unwrap();
        let mut stream = TcpStream::connect(&self.address).unwrap();
        write!(
            stream,
            "POST /v1/exchange HTTP/1.1\r\nhost: queue\r\nconnection: close\r\n\
             content-type: application/json\r\nauthorization: Bearer {token}\r\n\
             x-queue-focus-device: {device}\r\nx-queue-focus-accept: unchanged\r\n\
             content-length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        serde_json::from_str::<ExchangeResponse>(body)
            .unwrap()
            .server_time
    }
}
impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn a_lost_device_is_found_and_shut_out() {
    let (operator, device, _) = Operator::new();
    operator.done(&["enroll", "Ubuntu"]);
    let listed = operator.done(&["devices"]);
    let first = listed.lines().next().unwrap();
    assert_eq!(first, format!("{device}  old laptop"));
    assert_eq!(listed.lines().count(), 2);
    operator.done(&["revoke", &device]);
    let listed = operator.done(&["devices"]);
    let first = listed.lines().next().unwrap();
    assert_eq!(first, format!("{device}  old laptop  (revoked)"));
}

/// It would put every device into recovery, for good.
#[test]
fn a_queue_that_is_served_gets_no_new_generation() {
    let (operator, device, token) = Operator::new();
    let server = operator.serve();
    let refusal = operator.refused(&["restore-generation"]);
    assert!(refusal.contains("stop the service"), "{refusal}");
    server.poll(&device, &token);
    drop(server);
    operator.done(&["restore-generation"]);
    operator.serve().poll(&device, &token);
}

/// Docker kills a server that does not stop, and the time it told last is
/// lost with it.
#[test]
fn a_request_that_never_comes_does_not_keep_the_server_from_stopping() {
    let (operator, device, token) = Operator::new();
    let mut server = operator.serve();
    let first = server.poll(&device, &token);
    let mut stuck = TcpStream::connect(&server.address).unwrap();
    stuck.write_all(b"POST /v1/exchange HTTP/1.1\r\n").unwrap();
    // The first time is saved, as there was none; the next is only told.
    let told = loop {
        sleep(Duration::from_millis(100));
        let time = server.poll(&device, &token);
        if time > first {
            break time;
        }
    };
    let stopped = Instant::now();
    Command::new("kill")
        .arg(server.process.id().to_string())
        .status()
        .unwrap();
    let status = loop {
        if let Some(status) = server.process.try_wait().unwrap() {
            break status;
        }
        assert!(
            stopped.elapsed() < Duration::from_secs(9),
            "Docker waits 10"
        );
        sleep(Duration::from_millis(50));
    };
    assert!(status.success());
    let saved: i64 = rusqlite::Connection::open(&operator.path)
        .unwrap()
        .query_row("SELECT last_time FROM dataset", [], |row| row.get(0))
        .unwrap();
    assert_eq!(saved as u64, told);
}

#[test]
fn what_goes_wrong_names_the_file_and_what_is_mistyped_does_nothing() {
    let (operator, ..) = Operator::new();
    let exists = operator.refused(&["init"]);
    assert!(exists.contains(&operator.path), "{exists}");
    let usage = operator.refused(&["devices", "extra"]);
    assert!(usage.contains("qf-sync-server serve DATABASE"), "{usage}");
    fs::remove_file(&operator.path).unwrap();
    let missing = operator.refused(&["serve"]);
    assert!(missing.contains(&operator.path), "{missing}");
}
