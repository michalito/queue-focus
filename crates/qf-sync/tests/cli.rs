//! What `qf-sync` says on the terminal, run as the user runs it.
use qf_core::{
    save,
    sync::{save_private, Id},
    Bucket, Store,
};
use std::{fs, net::TcpListener, path::Path, process::Command, thread};

fn refused(directory: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_qf-sync"))
        .current_dir(directory)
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
    let root = fs::canonicalize(root).unwrap();
    save_private(
        &root.join("token.json"),
        &serde_json::json!({ "token": "private" }),
        4096,
    )
    .unwrap();
    // It hangs up on whoever connects.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || listener.incoming().for_each(drop));

    let dir = "Application Support/it's a queue";
    let device = Id::new_v4().to_string();
    let [preview, setup] =
        [("preview", None), ("setup", Some("initialize"))].map(|(verb, mode)| {
            let mut args = vec![verb, dir, &origin, &device, "token.json"];
            args.extend(mode);
            args
        });
    let local = |args: &[&str]| refused(&root, &[args, &["--allow-loopback-http"]].concat());
    // What does not pass by itself is not to be gone on with as it is.
    let mistaken = refused(&root, &setup);
    assert_eq!(mistaken.lines().count(), 1, "{mistaken}");
    let outage = "qf-sync: The sync server could not be reached.\n";
    assert_eq!(local(&preview), outage);
    for stopped in [local(&setup), refused(&root, &["resume", dir])] {
        let (_, pasted) = stopped
            .strip_prefix(outage)
            .and_then(|rest| rest.split_once("Go on with: qf-sync resume "))
            .unwrap_or_else(|| panic!("{stopped}"));
        // From wherever it is pasted.
        let shell = Command::new("sh")
            .args(["-c", &format!("printf %s {pasted}")])
            .output()
            .unwrap();
        let named = String::from_utf8(shell.stdout).unwrap();
        assert_eq!(Path::new(&named), root.join(dir));
    }
    fs::remove_dir_all(root).unwrap();
}
