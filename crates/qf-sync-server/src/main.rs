use qf_sync_server::{Database, Enrollment};
use std::{error::Error, path::Path, process::ExitCode};
use tokio::signal::unix::{signal, SignalKind};

const USAGE: &str = "\
qf-sync-server init DATABASE
qf-sync-server serve DATABASE [ADDRESS]       (default 127.0.0.1:8787)
qf-sync-server enroll DATABASE DEVICE_LABEL   (prints the new token once)
qf-sync-server devices DATABASE               (every device, with its UUID)
qf-sync-server rotate DATABASE DEVICE_UUID    (same device; new token)
qf-sync-server revoke DATABASE DEVICE_UUID    (until its token is rotated)
qf-sync-server backup DATABASE NEW_BACKUP_FILE
qf-sync-server restore-generation DATABASE    (service must be stopped)

Use a dedicated private data directory. init never overwrites an existing DB.
Serve behind HTTPS. A restored backup must receive a new generation before use.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("qf-sync-server: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[&str]) -> Result<(), Box<dyn Error>> {
    match *args {
        [] | ["help" | "--help" | "-h", ..] => println!("{USAGE}"),
        ["init", path] => {
            Database::create(Path::new(path)).map_err(|error| format!("{path}: {error}"))?;
            println!("Created an empty sync database. Enroll a device to initialize its queue.");
        }
        ["serve", path] => serve(path, "127.0.0.1:8787")?,
        ["serve", path, address] => serve(path, address)?,
        ["enroll", path, label] => print(open(path)?.enroll(label)?),
        ["devices", path] => {
            for device in open(path)?.devices()? {
                let state = if device.revoked { "revoked" } else { "active " };
                // One line each, also where an older version took a label of two.
                let label = device.label.replace(char::is_control, " ");
                println!("{}  {state}  {label}", device.id);
            }
        }
        ["rotate", path, device] => print(open(path)?.rotate(device.parse()?)?),
        ["revoke", path, device] => {
            open(path)?.revoke(device.parse()?)?;
            println!("Device revoked.");
        }
        ["backup", path, destination] => {
            open(path)?.backup(Path::new(destination))?;
            println!("Consistent backup completed.");
        }
        ["restore-generation", path] => {
            open(path)?.restore_generation()?;
            println!("Restored history has a new generation. Clients will enter recovery.");
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn open(path: &str) -> Result<Database, String> {
    Database::open(Path::new(path)).map_err(|error| format!("{path}: {error}"))
}

fn print(enrollment: Enrollment) {
    println!("Device: {}\nToken: {}", enrollment.device, enrollment.token);
}

/// The runtime ends with this, and with it whatever still has the database,
/// which saves its clock as it is let go.
fn serve(path: &str, address: &str) -> Result<(), Box<dyn Error>> {
    let database = open(path)?;
    tokio::runtime::Runtime::new()?.block_on(async {
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        let listener = tokio::net::TcpListener::bind(address)
            .await
            .map_err(|error| format!("{address}: {error}"))?;
        eprintln!("queue sync listening on {}", listener.local_addr()?);
        let stop = async move {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
        };
        Ok(qf_sync_server::serve(database, listener, stop).await?)
    })
}
