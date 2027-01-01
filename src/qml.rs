//! Runs programs with QML files and explains which modules they miss.

use easypp_core::{foreground::Foreground, ui};
use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Forward Qt diagnostics as they arrive and explain unresolved runtime imports
/// if the application exits unsuccessfully.
pub fn run(command: &mut Command) -> io::Result<ExitStatus> {
    if std::env::var_os("QT_FORCE_STDERR_LOGGING").is_none() {
        command.env("QT_FORCE_STDERR_LOGGING", "1");
    }
    let foreground = Foreground::start()?;
    let mut child = command.stderr(Stdio::piped()).spawn()?;
    let mut stderr = child.stderr.take().expect("piped stderr");
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut missing = BTreeSet::new();
        let mut line = Vec::new();
        let mut buf = [0; 4096];
        loop {
            let n = match stderr.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            let _ = io::stderr().write_all(&buf[..n]);
            for segment in buf[..n].split_inclusive(|byte| *byte == b'\n') {
                if line.len() < 8192 {
                    line.extend_from_slice(segment);
                }
                if segment.ends_with(b"\n") {
                    if let Some(uri) = missing_import(&String::from_utf8_lossy(&line)) {
                        missing.insert(uri.to_owned());
                    }
                    line.clear();
                }
            }
        }
        if let Some(uri) = missing_import(&String::from_utf8_lossy(&line)) {
            missing.insert(uri.to_owned());
        }
        let _ = send.send(missing);
    });
    let status = foreground.wait(child)?;
    // A subprocess can inherit stderr and keep the pipe open after Qt exits.
    if let Ok(missing) = receive.recv_timeout(Duration::from_millis(100))
        && !status.success()
    {
        for uri in missing {
            ui::warn(&format!(
                "QML module '{uri}' was unavailable at runtime. Install the Qt 6 QML package that provides it, or add its import root to QML_IMPORT_PATH."
            ));
        }
    }
    Ok(status)
}

fn missing_import(line: &str) -> Option<&str> {
    let (_, tail) = line.split_once("module \"")?;
    let (uri, tail) = tail.split_once('"')?;
    let tail = match tail.strip_prefix(" version ") {
        Some(version) => version.trim_start_matches(|ch: char| ch.is_ascii_digit() || ch == '.'),
        None => tail,
    };
    (!uri.is_empty()
        && tail.starts_with(" is not installed")
        && uri
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_')))
    .then_some(uri)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_missing_qml_import_diagnostics() {
        assert_eq!(
            missing_import("qrc:/Main.qml:2:1: module \"QtQuick.Controls\" is not installed"),
            Some("QtQuick.Controls")
        );
        assert_eq!(
            missing_import("module \"QtQuick\" version 999.0 is not installed"),
            Some("QtQuick")
        );
        assert_eq!(
            missing_import("module \"QtQuick\" has no type called Window"),
            None
        );
    }
}
