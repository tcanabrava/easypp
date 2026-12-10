//! Report slow cluster commands without putting a deadline on them.

use std::io;
use std::process::{Command, Output};
use std::time::Duration;

pub(super) use easypp_core::process::{PROGRESS_INTERVAL as INTERVAL, wait_with_progress as wait};

pub(super) fn report(context: &str, elapsed: Duration) {
    eprintln!(
        "HPC: still waiting for {context} ({} s elapsed). Shared storage can slow cluster commands.",
        elapsed.as_secs()
    );
}

pub(super) fn output(command: &mut Command, context: &str) -> io::Result<Output> {
    easypp_core::process::output_with_progress(command, |elapsed| report(context, elapsed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg_attr(miri, ignore = "spawns external commands")]
    fn keeps_stdout_and_stderr_separate() {
        let result = output(
            Command::new("sh").args(["-c", "printf stdout; printf stderr >&2; exit 3"]),
            "test command",
        )
        .unwrap();
        assert_eq!(result.status.code(), Some(3));
        assert_eq!(result.stdout, b"stdout");
        assert_eq!(result.stderr, b"stderr");
    }
}
