//! Build options and the process state shared by one invocation.

use crate::compiler_cache::{CompilerCaches, Launcher};
use crate::cond::{Known, Platform};
use crate::cross;
use crate::layout::{self, BUILD_DIR};
use crate::project_config::{self, HeaderPin, Selected, Setting, SourcePattern, SwitchedOff};
use crate::source::Lang;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::File;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

pub struct Options {
    pub environment: Option<String>,
    pub release: bool,
    pub jobs: usize,
    pub verbose: bool,
    pub explain: bool,
    /// Use `build/easypp.db` to skip re-detection and re-scanning.
    pub cache: bool,
    /// Allow easypp to install missing dependencies.
    pub provision: bool,
    /// AddressSanitizer + UndefinedBehaviorSanitizer in debug builds.
    pub sanitize: bool,
    pub shared: bool,
    pub cross: Option<cross::Target>,
    pub kernel_build: Option<PathBuf>,
    pub board: Option<String>,
    /// `--with` and `--without`, as given.
    pub with: Vec<String>,
    pub without: Vec<String>,
    known: OnceLock<Known>,
    selected: Selected,
    source_root: PathBuf,
    project_lock: Option<Arc<layout::ProjectLock>>,
    compiler_caches: OnceLock<CompilerCaches>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            environment: None,
            release: false,
            jobs: std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get),
            verbose: false,
            explain: false,
            cache: cfg!(unix),
            provision: true,
            sanitize: cfg!(target_os = "linux"),
            shared: false,
            cross: None,
            kernel_build: None,
            board: None,
            with: Vec::new(),
            without: Vec::new(),
            known: OnceLock::new(),
            selected: Selected::default(),
            source_root: PathBuf::new(),
            project_lock: None,
            compiler_caches: OnceLock::new(),
        }
    }
}

impl Options {
    pub fn explain_rebuild(&self, output: &Path, reason: impl std::fmt::Display) {
        if self.explain {
            crate::ui::status("Rebuilding", &format!("{} ({reason})", output.display()));
        }
    }

    pub fn lock_project(&mut self, root: &Path) -> Result<(), String> {
        self.project_lock = Some(Arc::new(layout::lock_project(root)?));
        Ok(())
    }

    pub fn project_lock(&self) -> Option<&File> {
        self.project_lock.as_ref().map(|lock| &lock.file)
    }

    pub fn release_project(&mut self) {
        self.project_lock = None;
    }

    pub fn compiler_launcher(&self, command: &[impl AsRef<OsStr>]) -> Option<&Launcher> {
        self.compiler_caches
            .get_or_init(CompilerCaches::detect)
            .launcher(command)
    }

    /// A writer must hold the project lock until it exits, even if easypp dies.
    pub fn build_command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        let Some(lock) = &self.project_lock else {
            return command;
        };
        command.env(layout::LOCKED_PROJECTS, &lock.ancestors);
        #[cfg(unix)]
        {
            let lock = Arc::clone(lock);
            // SAFETY: The child only calls fcntl on the live lock descriptor.
            // Changing its close-on-exec flag here leaves the parent's flag intact.
            unsafe {
                command.pre_exec(move || {
                    rustix::io::fcntl_setfd(&lock.file, rustix::io::FdFlags::empty())
                        .map_err(Into::into)
                });
            }
        }
        command
    }

    pub fn sanitizers(&self) -> bool {
        !self.release && self.sanitize && self.cross.is_none()
    }

    pub fn profile(&self) -> &'static str {
        if self.release { "release" } else { "debug" }
    }

    pub fn dir(&self) -> PathBuf {
        self.cache_dir().join(self.profile())
    }

    pub fn named_environment(&self) -> Option<&str> {
        self.environment.as_deref().filter(|name| *name != "local")
    }

    pub fn environment_dir(&self) -> PathBuf {
        layout::environment_dir(self.environment.as_deref())
    }

    /// The system that this build's programs are for.
    pub fn platform(&self) -> Platform {
        match &self.cross {
            Some(target) => Platform::named_in(&target.triple).unwrap_or_default(),
            None => crate::toolchain::host_platform(),
        }
    }

    /// Reads the options that the project declares and applies the requested choices.
    pub fn select_options(&mut self, root: &Path) -> Result<(), String> {
        let directory = self.environment_dir();
        let selected = project_config::select_for(root, &directory, &self.with, &self.without)?;
        self.known = OnceLock::from(Known {
            platform: self.platform(),
            options: selected.macros.clone(),
        });
        self.selected = selected;
        self.source_root = root.to_owned();
        Ok(())
    }

    /// HPC probes use absolute paths before entering the project directory.
    pub fn language(&self, source: &Path) -> Option<Lang> {
        let path = source.strip_prefix(&self.source_root).unwrap_or(source);
        Lang::classify(path, &self.selected.cuda_sources)
    }

    /// Adds the options of source dependencies, which are only known once
    /// their sources are there.
    pub fn select_dependencies(&mut self, root: &Path) -> Result<(), String> {
        let configuration = project_config::read_with_libraries(root, true)?;
        project_config::select_dependencies(&mut self.selected, &configuration)?;
        self.known = OnceLock::from(Known {
            platform: self.platform(),
            options: self.selected.macros.clone(),
        });
        Ok(())
    }

    /// The files of options that are off in this build.
    pub fn switched_off(&self) -> &[SwitchedOff] {
        &self.selected.off
    }

    /// The options that differ from their defaults, for messages.
    pub fn changed_options(&self) -> &[String] {
        &self.selected.changed
    }

    /// The selection, with the reason for each value.
    pub fn selected(&self) -> &Selected {
        &self.selected
    }

    /// The packages that the selected choices take headers from.
    pub fn header_pins(&self) -> &BTreeMap<String, HeaderPin> {
        &self.selected.headers
    }

    /// The state of each declared option, by its name in `easypp.conf`.
    pub fn settings(&self) -> &BTreeMap<String, Setting> {
        &self.selected.settings
    }

    /// The words that the macros of the options can stand for.
    pub(crate) fn option_words(&self) -> &BTreeSet<String> {
        &self.selected.words
    }

    /// What `exclude` and the options that are off leave out.
    pub fn exclusions(&self, root: &Path) -> Result<Vec<SourcePattern>, String> {
        let mut rules = project_config::read_exclusions(root)?;
        rules.extend(self.selected.off.iter().map(|off| off.path.clone()));
        Ok(rules)
    }

    /// What the include scan can assume about macros in this build.
    pub fn known(&self) -> &Known {
        self.known.get_or_init(|| self.platform().into())
    }

    pub fn cache_dir(&self) -> PathBuf {
        let mut dir = self.environment_dir();
        if self.shared {
            dir.push("shared");
        }
        if let Some(target) = &self.cross {
            dir.push(target.build_dir().strip_prefix(BUILD_DIR).unwrap());
        }
        dir
    }
}
