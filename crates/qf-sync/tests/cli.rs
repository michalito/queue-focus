//! What `qf-sync` says on the terminal, run as the user runs it.
use qf_core::{
    save,
    sync::{save_private, Id},
    Bucket, Store,
};
use std::{fs, net::TcpListener, process::Command};

fn refused(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_qf-sync"))
        .args(args)
        .output()
        .unwrap();
    assert!(!output.status.success());
    String::from_utf8(output.stderr).unwrap()
}

/// It ends where the app would go on trying. So it must not say that anything
/// is tried again, and where setup can be gone on with, it has to say how.
#[test]
fn an_outage_says_how_to_go_on() {
    let root = std::env::temp_dir().join(format!("qf-cli-{}", Id::new_v4()));
    // The app's own directory on a Mac has a space in it.
    let dir = root.join("Application Support/it's a queue");
    let mut store = Store::new();
    store.add("one", Bucket::Next, None);
    save(&dir.join("tasks.json"), &store).unwrap();
    let token = root.join("token.json");
    save_private(&token, &serde_json::json!({ "token": "private" }), 4096).unwrap();
    // Nobody listens at an address just let go of.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);

    let (dir, token) = (dir.to_str().unwrap(), token.to_str().unwrap());
    let device = Id::new_v4().to_string();
    let loopback = "--allow-loopback-http";
    // What does not pass by itself is not to be gone on with as it is.
    let mistaken = refused(&["setup", dir, &origin, &device, token, "initialize"]);
    assert_eq!(mistaken.lines().count(), 1, "{mistaken}");
    let outage = "qf-sync: The sync server could not be reached.\n";
    assert_eq!(
        refused(&["preview", dir, &origin, &device, token, loopback]),
        outage
    );
    for stopped in [
        refused(&[
            "setup",
            dir,
            &origin,
            &device,
            token,
            "initialize",
            loopback,
        ]),
        refused(&["resume", dir]),
    ] {
        let (_, pasted) = stopped
            .strip_prefix(outage)
            .and_then(|rest| rest.split_once("Go on with: qf-sync resume "))
            .unwrap_or_else(|| panic!("{stopped}"));
        let shell = Command::new("sh")
            .args(["-c", &format!("printf %s {pasted}")])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(shell.stdout).unwrap(), dir);
    }
    fs::remove_dir_all(root).unwrap();
}
