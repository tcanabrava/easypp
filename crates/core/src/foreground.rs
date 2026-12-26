//! Wait for a program that owns the terminal, such as the user's program or a
//! debugger.
//!
//! Ctrl+C reaches both easypp and the program. The program decides what it
//! means: it can save its work, and a debugger only pauses. Easypp stays until
//! the program ends, so that it can remove the temporary files it uses.

use std::io;
use std::process::{Child, Command, ExitStatus};

/// Like `Command::status`, for a program that owns the terminal.
pub fn status(command: &mut Command) -> io::Result<ExitStatus> {
    let foreground = Foreground::start()?;
    foreground.wait(command.spawn()?)
}

/// Create this before starting the program, so that no signal is missed.
pub struct Foreground(());

#[cfg(windows)]
impl Foreground {
    pub fn start() -> io::Result<Self> {
        // The console tells the program too. Without a handler easypp would end.
        ctrlc::set_handler(|| {}).map_err(io::Error::other)?;
        Ok(Self(()))
    }

    pub fn wait(self, mut child: Child) -> io::Result<ExitStatus> {
        child.wait()
    }
}

#[cfg(windows)]
pub fn repeat_signal() {}

#[cfg(unix)]
pub use unix::repeat_signal;

#[cfg(unix)]
mod unix {
    use super::*;
    use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process, waitid};
    use std::os::unix::process::ExitStatusExt;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};

    static PROGRAM: AtomicI32 = AtomicI32::new(0);
    static RECEIVED: AtomicI32 = AtomicI32::new(0);
    static FORWARDED: AtomicBool = AtomicBool::new(false);
    static ENDED_BY: AtomicI32 = AtomicI32::new(0);

    /// Only once: the sender may have signalled the whole process group, and
    /// a program can treat a repeated signal as a request to stop at once.
    fn forward(signal: i32) {
        if let Some(program) = Pid::from_raw(PROGRAM.load(SeqCst))
            && let Some(signal) = Signal::from_named_raw(signal)
            && !FORWARDED.swap(true, SeqCst)
        {
            let _ = kill_process(program, signal);
        }
    }

    extern "C" fn receive(signal: i32, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
        RECEIVED.store(signal, SeqCst);
        // The terminal signals the program as well and has no process ID.
        // SAFETY: the kernel passes a valid siginfo_t to an SA_SIGINFO handler.
        if unsafe { (*info).si_pid() } != 0 {
            forward(signal);
        }
    }

    fn handle(signal: i32) -> io::Result<()> {
        // SAFETY: zeroed is a valid sigaction. The handler only uses atomics
        // and kill, which are safe inside a signal handler.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(signal, std::ptr::null(), &mut action) != 0 {
                return Err(io::Error::last_os_error());
            }
            // Programs inherit an ignored signal, for example from nohup, but
            // not a handler.
            if action.sa_sigaction == libc::SIG_IGN {
                return Ok(());
            }
            action.sa_sigaction = receive as *const () as usize;
            action.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    impl Foreground {
        pub fn start() -> io::Result<Self> {
            for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                handle(signal)?;
            }
            Ok(Self(()))
        }

        pub fn wait(self, mut child: Child) -> io::Result<ExitStatus> {
            let program = Pid::from_child(&child);
            PROGRAM.store(program.as_raw_nonzero().get(), SeqCst);
            // The signal can arrive while the program is still being started.
            match RECEIVED.load(SeqCst) {
                0 => {}
                signal => forward(signal),
            }
            // Stop forwarding while the process ID still belongs to the program.
            let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
            while let Err(rustix::io::Errno::INTR) = waitid(WaitId::Pid(program), options) {}
            PROGRAM.store(0, SeqCst);
            let status = child.wait()?;
            if let Some(signal) = status.signal()
                && signal == RECEIVED.load(SeqCst)
            {
                ENDED_BY.store(signal, SeqCst);
            }
            Ok(status)
        }
    }

    /// End easypp with the signal that ended the program, once everything is
    /// cleaned up. Shells stop a script only if a command ends this way.
    pub fn repeat_signal() {
        let signal = ENDED_BY.load(SeqCst);
        if signal != 0 {
            // SAFETY: restores the default action and signals this process.
            unsafe {
                libc::signal(signal, libc::SIG_DFL);
                libc::raise(signal);
            }
        }
    }
}
