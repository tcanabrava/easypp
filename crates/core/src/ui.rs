//! Terminal output helpers (cargo-style status lines).

use std::io::IsTerminal;
use std::sync::OnceLock;

pub fn color() -> bool {
    static COLOR: OnceLock<bool> = OnceLock::new();
    *COLOR.get_or_init(|| std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none())
}

fn paint(code: &str, text: &str) -> String {
    if color() {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

/// Prints a right-aligned green verb followed by a message, e.g. `   Compiling src/foo.cpp`.
pub fn status(verb: &str, msg: &str) {
    eprintln!("{} {msg}", paint("1;32", &format!("{verb:>12}")));
}

/// A plain-language hint after an error, cargo-style.
pub fn help(msg: &str) {
    eprintln!("{} {msg}", paint("1;36", "help:"));
}

pub fn warn(msg: &str) {
    eprintln!("{} {msg}", paint("1;33", "warning:"));
}

pub fn error(msg: &str) {
    eprintln!("{} {msg}", paint("1;31", "error:"));
}

pub fn red(text: &str) -> String {
    paint("1;31", text)
}

pub fn green(text: &str) -> String {
    paint("1;32", text)
}

/// A byte count for people, e.g. `4.4 GiB`.
pub fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value < 1024.0 {
            return format!("{value:.1} {unit}");
        }
        value /= 1024.0;
    }
    format!("{value:.1} PiB")
}
