//! The command line's grammar: what the words after `queue-focus` ask for.
//!
//! One function reads them, in two places. The short-lived command reads its
//! own words before it does anything, so that what means nothing is refused
//! and what needs no service is answered with none started. The service reads
//! the words it is forwarded, which another version may have sent.

use crate::ui::Page;
use gtk::glib;
use std::ffi::OsString;
use std::fmt;

pub const VERSION: &str = concat!("queue-focus ", env!("CARGO_PKG_VERSION"), "\n");

pub const USAGE: &str = "\
usage: queue-focus [COMMAND]

  toggle          show/hide the queue panel (default)
  queue | show    show the queue panel
  board           show the board
  settings        show the settings page
  add [--wait[=SECS]] [--] [TEXT]
                  add a task (opens quick-add if TEXT omitted)
                  syntax: '!title' -> Now, '#w'/'#p' tag, '@later'/'@side'
                  `--` ends the options: what follows is the task
  done [--wait[=SECS]]
                  complete (delete) the current task
  status          print the current state as JSON
  hide            hide all windows
  service         start in the background only (used by D-Bus activation)
  restart         stop the background service and start it again
  quit            exit the background service until the next request
  version         print the version
  help            print this

A command exits with status 0 when it did what it says, 1 when it could not,
and 2 when it was not understood, in which case nothing was done.

With sync on, a change to Now waits for the server: `add` to Now and `done`
print its id and exit with status 3. With --wait they print the id to stderr
and wait for the server's answer, 30 seconds unless told: status 0 when it is
done, 4 when the server refused it, and 3, with the id, when it is still
waiting or the service stopped before the answer came.
";

/// How long `--wait` waits when not told: long enough for a server that can
/// be reached to answer, after an attempt that timed out and one more.
const WAIT_SECS: u32 = 30;

/// How a command ended, as its exit status says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    Done = 0,
    Failed = 1,
    /// Not understood, and nothing done.
    Usage = 2,
    /// The change was sent, and the sync server has not answered yet, or the
    /// answer was lost.
    Pending = 3,
    /// The command waited, and the server refused the change. Not `Failed`:
    /// the service gone mid-wait ends a command with that, which says nothing
    /// of what the server decided.
    Refused = 4,
    /// Between the service and a command that waits, which ends with `Failed`
    /// for it: the change was refused here, and nothing was sent. GApplication
    /// has `Failed` for an answer that was lost with the service, which leaves
    /// open what became of the change.
    Unsent = 5,
}

impl From<Status> for glib::ExitCode {
    fn from(status: Status) -> Self {
        glib::ExitCode::from(status as u8)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Toggle,
    Show(Page),
    Hide,
    /// Open the quick add window.
    QuickAdd,
    /// Add a task. `wait` is how many seconds to wait for the sync server's
    /// answer, if the change needs one.
    Add {
        text: String,
        wait: Option<u32>,
    },
    /// Complete the current task.
    Done {
        wait: Option<u32>,
    },
    Status,
    Service,
    Restart,
    Quit,
    Version,
    Help,
}

impl Command {
    /// The words that ask for this command, as `parse` reads them. A task is
    /// one word, and marked as no option: GApplication takes a `--` between
    /// two words for one that ends its own options, and drops it.
    pub fn words(&self) -> Vec<String> {
        let (name, wait, text) = match self {
            Command::Toggle => ("toggle", None, None),
            Command::Show(page) => (page.name(), None, None),
            Command::Hide => ("hide", None, None),
            Command::QuickAdd => ("add", None, None),
            Command::Add { text, wait } => ("add", *wait, Some(text)),
            Command::Done { wait } => ("done", *wait, None),
            Command::Status => ("status", None, None),
            Command::Service => ("service", None, None),
            Command::Restart => ("restart", None, None),
            Command::Quit => ("quit", None, None),
            Command::Version => ("version", None, None),
            Command::Help => ("help", None, None),
        };
        let mut words = vec![name.to_string()];
        words.extend(wait.map(|secs| format!("--wait={secs}")));
        if let Some(text) = text {
            words.extend(["--".to_string(), text.clone()]);
        }
        words
    }

    /// Whether the command stays for the sync server's answer.
    pub fn waits(&self) -> bool {
        matches!(
            self,
            Command::Add { wait: Some(_), .. } | Command::Done { wait: Some(_) }
        )
    }
}

/// Words that ask for nothing there is.
#[derive(Debug, PartialEq, Eq)]
pub struct UsageError(String);

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}\nRun `queue-focus help` for the commands.", self.0)
    }
}

/// What `words`, those after the program's name, ask for. A word a command
/// does not take is an error rather than let go: `done 3` is not a request to
/// complete whatever is current.
pub fn parse(words: &[OsString]) -> Result<Command, UsageError> {
    let words = words
        .iter()
        .map(|word| {
            word.to_str()
                .ok_or_else(|| UsageError(format!("not UTF-8: {}", word.to_string_lossy())))
        })
        .collect::<Result<Vec<&str>, _>>()?;
    let Some((&name, rest)) = words.split_first() else {
        return Ok(Command::Toggle);
    };
    let help = matches!(rest.first(), Some(&"-h" | &"--help"));
    let (command, rest) = match name {
        "add" if !help => return add(rest),
        "done" => {
            let (wait, rest) = wait_option(rest)?;
            (Command::Done { wait }, rest)
        }
        "add" => (Command::Help, rest),
        "toggle" => (Command::Toggle, rest),
        "queue" | "show" => (Command::Show(Page::Queue), rest),
        "board" => (Command::Show(Page::Board), rest),
        "settings" => (Command::Show(Page::Settings), rest),
        "hide" => (Command::Hide, rest),
        "status" => (Command::Status, rest),
        "service" => (Command::Service, rest),
        "restart" => (Command::Restart, rest),
        "quit" => (Command::Quit, rest),
        "version" | "--version" => (Command::Version, rest),
        "help" | "-h" | "--help" => (Command::Help, rest),
        _ => return Err(UsageError(format!("unknown command: {name}"))),
    };
    match rest.first() {
        None => Ok(command),
        // Whatever the command, and whatever else is asked of it.
        Some(_) if help => Ok(Command::Help),
        Some(word) => Err(UsageError(format!("`{name}` does not take: {word}"))),
    }
}

/// `add`: the task's words may come as one argument or as several, and past a
/// `--` they are the task's whatever they look like.
fn add(words: &[&str]) -> Result<Command, UsageError> {
    let (wait, words) = wait_option(words)?;
    let words = words.strip_prefix(&["--"]).unwrap_or(words);
    let text = words.join(" ");
    match (text.trim().is_empty(), wait) {
        (false, wait) => Ok(Command::Add { text, wait }),
        (true, None) => Ok(Command::QuickAdd),
        (true, Some(_)) => Err(UsageError("nothing to add, to wait for".into())),
    }
}

/// `--wait` or `--wait=SECS` at the head of `words`: how long to wait for the
/// server's answer, if at all, and the words after it.
fn wait_option<'a>(words: &'a [&'a str]) -> Result<(Option<u32>, &'a [&'a str]), UsageError> {
    let Some((&first, rest)) = words.split_first() else {
        return Ok((None, words));
    };
    if first == "--wait" {
        return Ok((Some(WAIT_SECS), rest));
    }
    match first.strip_prefix("--wait=").map(str::parse) {
        None => Ok((None, words)),
        Some(Ok(secs)) if secs > 0 => Ok((Some(secs), rest)),
        Some(_) => Err(UsageError(format!("not a number of seconds: {first}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    fn read(words: &[&str]) -> Result<Command, UsageError> {
        parse(&words.iter().map(OsString::from).collect::<Vec<_>>())
    }

    fn refused(words: &[&str]) -> String {
        match read(words) {
            Err(UsageError(message)) => message,
            Ok(command) => panic!("{words:?} was taken for {command:?}"),
        }
    }

    fn add(text: &str, wait: Option<u32>) -> Command {
        Command::Add {
            text: text.into(),
            wait,
        }
    }

    /// The words a command is sent on with ask for that command, also where
    /// GApplication has dropped their `--`, which it does before a word that
    /// looks like no option.
    fn assert_said_again(command: &Command) {
        let words = command.words();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        assert_eq!(read(&words).as_ref(), Ok(command), "{words:?}");
        if words.last().is_some_and(|last| !last.starts_with('-')) {
            let kept: Vec<&str> = words.into_iter().filter(|word| *word != "--").collect();
            assert_eq!(read(&kept).as_ref(), Ok(command), "{kept:?}");
        }
    }

    #[test]
    fn every_command_has_its_words() {
        assert_eq!(read(&[]), Ok(Command::Toggle));
        for (word, command) in [
            ("toggle", Command::Toggle),
            ("queue", Command::Show(Page::Queue)),
            ("show", Command::Show(Page::Queue)),
            ("board", Command::Show(Page::Board)),
            ("settings", Command::Show(Page::Settings)),
            ("hide", Command::Hide),
            ("add", Command::QuickAdd),
            ("done", Command::Done { wait: None }),
            ("status", Command::Status),
            ("service", Command::Service),
            ("restart", Command::Restart),
            ("quit", Command::Quit),
            ("version", Command::Version),
            ("--version", Command::Version),
            ("help", Command::Help),
            ("-h", Command::Help),
            ("--help", Command::Help),
        ] {
            assert_eq!(read(&[word]), Ok(command.clone()), "{word}");
            assert_said_again(&command);
            assert_eq!(read(&[word, "--help"]), Ok(Command::Help), "{word} --help");
            assert_eq!(read(&[word, "-h"]), Ok(Command::Help), "{word} -h");
            if !word.starts_with('-') {
                assert!(
                    USAGE.lines().any(|line| {
                        line.starts_with("  ")
                            && line.split([' ', '|']).any(|listed| listed == word)
                    }),
                    "help does not list {word}"
                );
            }
        }
        assert_eq!(read(&["done", "--help", "3"]), Ok(Command::Help));
        assert_eq!(refused(&["bogus"]), "unknown command: bogus");
        assert_eq!(refused(&["bogus", "--help"]), "unknown command: bogus");
        assert_eq!(refused(&[""]), "unknown command: ");
    }

    /// `done 3` once completed whatever was current, and so did a mistyped
    /// `--wait`.
    #[test]
    fn a_word_a_command_does_not_take_is_refused() {
        assert_eq!(refused(&["done", "3"]), "`done` does not take: 3");
        assert_eq!(refused(&["done", "--wiat"]), "`done` does not take: --wiat");
        assert_eq!(refused(&["done", "--wait", "3"]), "`done` does not take: 3");
        // Only a task can look like an option.
        assert_eq!(refused(&["done", "--"]), "`done` does not take: --");
        assert_eq!(refused(&["done", "3", "--help"]), "`done` does not take: 3");
        for word in [
            "toggle", "show", "board", "settings", "hide", "status", "service", "restart", "quit",
            "version", "help",
        ] {
            assert_eq!(
                refused(&[word, "extra"]),
                format!("`{word}` does not take: extra")
            );
        }
    }

    #[test]
    fn a_task_is_every_word_after_the_options() {
        assert_eq!(
            read(&["add", "fix login #w"]),
            Ok(add("fix login #w", None))
        );
        assert_eq!(
            read(&["add", "fix", "login", "#w"]),
            Ok(add("fix login #w", None))
        );
        assert_eq!(read(&["add", "--", "--wait"]), Ok(add("--wait", None)));
        assert_eq!(read(&["add", "--", "--help"]), Ok(add("--help", None)));
        assert_eq!(read(&["add", "a", "--wait"]), Ok(add("a --wait", None)));
        assert_eq!(read(&["add", "a", "--", "b"]), Ok(add("a -- b", None)));
        assert_eq!(read(&["add", "--waiting"]), Ok(add("--waiting", None)));
        for text in [
            "a",
            "a -- b",
            "--",
            "--wait",
            "--wait=5 a",
            "-h",
            "--help",
            " a ",
        ] {
            assert_said_again(&add(text, None));
            assert_said_again(&add(text, Some(5)));
        }
        for nothing in [&["add", ""][..], &["add", " ", " "], &["add", "--"]] {
            assert_eq!(read(nothing), Ok(Command::QuickAdd), "{nothing:?}");
        }
    }

    #[test]
    fn a_command_can_wait_for_the_server() {
        assert_eq!(
            read(&["done", "--wait"]),
            Ok(Command::Done { wait: Some(30) })
        );
        assert_eq!(
            read(&["done", "--wait=5"]),
            Ok(Command::Done { wait: Some(5) })
        );
        assert_eq!(read(&["add", "--wait", "!a"]), Ok(add("!a", Some(30))));
        assert_eq!(
            read(&["add", "--wait=5", "--", "--wait"]),
            Ok(add("--wait", Some(5)))
        );
        for bad in ["--wait=", "--wait=0", "--wait=-1", "--wait=soon"] {
            assert_eq!(
                refused(&["done", bad]),
                format!("not a number of seconds: {bad}")
            );
            assert_eq!(
                refused(&["add", bad, "a"]),
                format!("not a number of seconds: {bad}")
            );
        }
        assert_eq!(refused(&["add", "--wait"]), "nothing to add, to wait for");
        assert_said_again(&Command::Done { wait: Some(5) });
        assert!(read(&["done", "--wait"]).unwrap().waits());
        assert!(read(&["add", "--wait", "a"]).unwrap().waits());
        assert!(!read(&["done"]).unwrap().waits());
        assert!(!read(&["add", "a"]).unwrap().waits());
    }

    #[test]
    fn words_that_are_not_text_are_refused() {
        let latin1 = OsString::from_vec(b"caf\xe9".to_vec());
        assert!(parse(std::slice::from_ref(&latin1)).is_err());
        assert!(parse(&["add".into(), latin1]).is_err());
    }
}
