//! Dependency paths from Makefile-style compiler depfiles.

use std::path::PathBuf;

pub fn paths(text: &str) -> Vec<PathBuf> {
    let text = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    let flush = |current: &mut String, out: &mut Vec<PathBuf>| {
        // Tokens ending in ':' are rule targets, not inputs.
        if !current.is_empty() && !current.ends_with(':') {
            out.push(PathBuf::from(current.as_str()));
        }
        current.clear();
    };
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&' ') => {
                current.push(' ');
                chars.next();
            }
            c if c.is_whitespace() => flush(&mut current, &mut out),
            c => current.push(c),
        }
    }
    flush(&mut current, &mut out);
    out
}
