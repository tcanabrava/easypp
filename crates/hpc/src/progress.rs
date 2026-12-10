//! Report slow cluster commands without putting a deadline on them.

use std::io::{self, Read, Seek};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

pub(super) const INTERVAL: Duration = Duration::from_secs(10);

pub(super) fn report(context: &str, elapsed: Duration) {
    eprintln!(
        "HPC: still waiting for {context} ({} s elapsed). Shared storage can slow cluster commands.",
        elapsed.as_secs()
    );
}

pub(super) fn wait(
    child: &mut Child,
    interval: Duration,
    mut progress: impl FnMut(Duration),
) -> io::Result<ExitStatus> {
    let start = Instant::now();
    let mut next = interval;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        let elapsed = start.elapsed();
        if elapsed >= next {
            progress(elapsed);
            next = elapsed + interval;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn output(command: &mut Command, context: &str) -> io::Result<Output> {
    // Files keep both output streams separate and avoid filling a pipe while
    // the parent waits. The default capture still works if no temp file is available.
    let (Ok(mut stdout), Ok(mut stderr)) = (tempfile::tempfile(), tempfile::tempfile()) else {
        return command.output();
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .spawn()?;
    let status = wait(&mut child, INTERVAL, |elapsed| report(context, elapsed))?;
    let mut output = Output {
        status,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    stdout.rewind()?;
    stderr.rewind()?;
    stdout.read_to_end(&mut output.stdout)?;
    stderr.read_to_end(&mut output.stderr)?;
    Ok(output)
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
