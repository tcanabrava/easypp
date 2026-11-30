//! Select a compiler launcher from PATH for compilation jobs.

use crate::system::{executable_in_path, find_in_path};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct CompilerCaches {
    ccache: Option<Launcher>,
    sccache: Option<Launcher>,
}

impl CompilerCaches {
    pub(crate) fn detect() -> Self {
        let ccache = Launcher::detect("ccache");
        let sccache = Launcher::detect("sccache");
        if ccache.is_none() && sccache.is_none() {
            eprintln!("Missing cached build, building from scratch");
        }
        Self { ccache, sccache }
    }

    pub(crate) fn launcher(&self, cmd: &[String]) -> Option<&Launcher> {
        // ccache does not support standard C++ modules. sccache can cache
        // Clang modules and defers to the compiler for unsupported options.
        let modules = cmd[1..].iter().any(|arg| {
            arg == "--precompile"
                || arg.starts_with("-fmodule-file=")
                || arg.starts_with("-fmodule-output=")
        });
        let launcher = if modules {
            self.sccache.as_ref()
        } else {
            self.ccache.as_ref().or(self.sccache.as_ref())
        }?;
        if launcher.failed.load(Ordering::Relaxed) {
            return None;
        }
        // Some distributions ship compiler names that already point to a cache.
        if let Some(driver) = find_in_path(&cmd[0])
            && self
                .ccache
                .iter()
                .chain(&self.sccache)
                .any(|cache| cache.executable == driver)
        {
            return None;
        }
        Some(launcher)
    }
}

pub(crate) struct Launcher {
    pub(crate) path: PathBuf,
    executable: PathBuf,
    name: &'static str,
    failed: AtomicBool,
}

impl Launcher {
    fn detect(name: &'static str) -> Option<Self> {
        let path = executable_in_path(name)?;
        let executable = path.canonicalize().unwrap_or_else(|_| path.clone());
        Some(Self {
            path,
            executable,
            name,
            failed: AtomicBool::new(false),
        })
    }

    pub(crate) fn report_error(&self, stderr: &[u8]) -> bool {
        let diagnostics = String::from_utf8_lossy(stderr);
        let error = diagnostics.lines().find_map(|line| {
            line.strip_prefix(self.name)
                .and_then(|line| line.strip_prefix(": error:"))
        });
        if let Some(error) = error {
            self.disable(error.trim_start());
        }
        error.is_some()
    }

    pub(crate) fn disable(&self, error: &str) {
        if !self.failed.swap(true, Ordering::Relaxed) {
            crate::ui::warn(&format!(
                "{} failed ({error}). Compiling directly.",
                self.name
            ));
        }
    }
}
