//! Queue Focus for GNOME: one program that is both the service holding the
//! queue and its windows, and the command that asks things of it.

mod app;
mod cli;
mod client;
mod commands;
mod dbus;
mod service;
mod ui;
mod wait;

use cli::{Command, Status};
use gtk::glib;
use std::ffi::OsString;
use std::io::Write;

pub const APP_ID: &str = "org.queuefocus.QueueFocus";

fn main() -> glib::ExitCode {
    let words: Vec<OsString> = std::env::args_os().skip(1).collect();
    match cli::parse(&words) {
        Ok(Command::Help) => print(cli::USAGE),
        Ok(Command::Version) => print(cli::VERSION),
        Ok(Command::Service) => app::serve(),
        Ok(command) => client::run(&command),
        Err(error) => {
            complain(error);
            Status::Usage.into()
        }
    }
}

/// Say on stderr what went wrong, if anyone is there to hear it. A terminal
/// that has closed is no reason to end, as `eprintln!` would by a panic.
fn complain(what: impl std::fmt::Display) {
    let _ = writeln!(std::io::stderr(), "queue-focus: {what}");
}

/// Whoever reads this may have read enough, and closed the pipe.
fn print(text: &str) -> glib::ExitCode {
    let _ = std::io::stdout().write_all(text.as_bytes());
    Status::Done.into()
}
