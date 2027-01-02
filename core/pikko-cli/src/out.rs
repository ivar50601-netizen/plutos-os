//! Printing that doesn't panic. `println!` panics when it can't write, which
//! shows a person a Rust backtrace for `pikko tiers | head -1` or a full disk.

use std::io::{self, ErrorKind, Write};
use std::sync::atomic::{AtomicBool, Ordering};

/// Set once the reader has gone away. The rest of the output is dropped, but
/// the command carries on to the exit code it would have given: with
/// `set -o pipefail`, `pikko do X | head -1` must still say 3.
static READER_GONE: AtomicBool = AtomicBool::new(false);

/// What to do about a failed write to the terminal or a pipe.
#[derive(Debug, PartialEq, Eq)]
pub enum WriteFailure {
    /// The reader went away on purpose (`| head`): stop without a word.
    Quiet,
    /// Say this on stderr and exit 1.
    Say(&'static str),
}

pub fn classify(kind: ErrorKind) -> WriteFailure {
    match kind {
        ErrorKind::BrokenPipe => WriteFailure::Quiet,
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
            WriteFailure::Say("I couldn't print the answer: there is no space left.")
        }
        _ => WriteFailure::Say("I couldn't print the answer."),
    }
}

/// Writes `args` and a newline to standard output. A closed pipe drops the
/// output quietly; any other failure ends the program (see `classify`).
pub fn line(args: std::fmt::Arguments<'_>) {
    if READER_GONE.load(Ordering::Relaxed) {
        return;
    }
    let mut out = io::stdout().lock();
    if let Err(e) = out.write_fmt(args).and_then(|()| out.write_all(b"\n")) {
        fail(&e);
    }
}

/// Writes raw bytes to standard output.
pub fn bytes(data: &[u8]) {
    if READER_GONE.load(Ordering::Relaxed) {
        return;
    }
    let mut out = io::stdout().lock();
    if let Err(e) = out.write_all(data).and_then(|()| out.flush()) {
        fail(&e);
    }
}

fn fail(e: &io::Error) {
    match classify(e.kind()) {
        WriteFailure::Quiet => READER_GONE.store(true, Ordering::Relaxed),
        WriteFailure::Say(words) => {
            let _ = writeln!(io::stderr(), "{words}");
            std::process::exit(1)
        }
    }
}

/// Like `eprintln!`, without the panic: a closed or full standard error is
/// not worth stopping for.
macro_rules! esay {
    ($($arg:tt)*) => {{
        let mut err = std::io::stderr().lock();
        let _ = std::io::Write::write_fmt(&mut err, format_args!($($arg)*))
            .and_then(|()| std::io::Write::write_all(&mut err, b"\n"));
    }};
}
pub(crate) use esay;

/// Like `println!`, without the panic.
macro_rules! say {
    () => { $crate::out::line(format_args!("")) };
    ($($arg:tt)*) => { $crate::out::line(format_args!($($arg)*)) };
}
pub(crate) use say;

#[cfg(test)]
mod tests {
    use super::{WriteFailure, classify};
    use std::io::ErrorKind;

    #[test]
    fn a_closed_pipe_is_quiet_and_a_full_disk_is_said() {
        assert_eq!(classify(ErrorKind::BrokenPipe), WriteFailure::Quiet);
        let WriteFailure::Say(words) = classify(ErrorKind::StorageFull) else {
            panic!("a full disk must be said");
        };
        assert!(words.contains("no space left"), "{words}");
        assert!(matches!(classify(ErrorKind::Other), WriteFailure::Say(_)));
    }
}
