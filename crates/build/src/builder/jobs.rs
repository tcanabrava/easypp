//! Run compiler and generator processes and collect their diagnostics.

use super::{record_outputs, run_command};
use crate::{hints, project::Project};
use easypp_core::{options::Options, parallel, ui};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A compilation or code generator with one primary output.
pub(super) struct Job {
    pub(super) verb: &'static str,
    pub(super) label: String,
    pub(super) output: PathBuf,
    pub(super) additional_outputs: Vec<PathBuf>,
    pub(super) cmd: Vec<String>,
    /// Compiler jobs get colour diagnostics.
    pub(super) compiler: bool,
}

pub(super) fn run_jobs(jobs: Vec<Job>, opts: &Options, project: &Project) -> Result<(), String> {
    let Some(first) = jobs.first() else {
        return Ok(());
    };
    let compiling = first.compiler;
    let runner = JobRunner::new(opts);
    parallel::for_each_while(
        jobs.into_iter(),
        opts.jobs,
        || runner.ok(),
        |job| {
            runner.run(job);
        },
    );
    runner.finish(project, compiling)
}

pub(super) struct JobRunner<'a> {
    opts: &'a Options,
    failures: AtomicUsize,
    job_error: Mutex<Option<String>>,
    failed_output: Mutex<String>,
}

impl<'a> JobRunner<'a> {
    pub(super) fn new(opts: &'a Options) -> Self {
        Self {
            opts,
            failures: AtomicUsize::new(0),
            job_error: Mutex::new(None),
            failed_output: Mutex::new(String::new()),
        }
    }

    pub(super) fn ok(&self) -> bool {
        self.failures.load(Ordering::Relaxed) == 0
    }

    pub(super) fn run(&self, job: Job) -> bool {
        ui::status(job.verb, &job.label);
        match self.execute(job) {
            Ok(true) => true,
            Ok(false) => false,
            Err(error) => {
                self.failures.fetch_add(1, Ordering::Relaxed);
                self.job_error.lock().unwrap().get_or_insert(error);
                false
            }
        }
    }

    fn execute(&self, job: Job) -> Result<bool, String> {
        let out = run_command(
            &job.output,
            &job.additional_outputs,
            &job.cmd,
            self.opts,
            job.compiler,
        )?;
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(&out.stdout);
        let _ = err.write_all(&out.stderr);
        drop(err);
        if !out.status.success() {
            self.failures.fetch_add(1, Ordering::Relaxed);
            self.failed_output
                .lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&out.stderr));
            return Ok(false);
        }
        record_outputs(&job.output, &job.additional_outputs, &job.cmd)?;
        Ok(true)
    }

    pub(super) fn finish(self, project: &Project, compiling: bool) -> Result<(), String> {
        if let Some(error) = self.job_error.into_inner().unwrap() {
            return Err(error);
        }
        if compiling {
            let diagnostics = self.failed_output.into_inner().unwrap();
            if project.cuda.is_some()
                && let Some(hint) = crate::cuda::host_compiler_hint(&diagnostics)
            {
                ui::help(hint);
            }
            for hint in hints::compile(project, &diagnostics) {
                ui::help(&hint);
            }
        }
        let what = if compiling { "compile" } else { "be generated" };
        match self.failures.into_inner() {
            0 => Ok(()),
            1 => Err(format!("a file failed to {what}; fix the errors above")),
            n => Err(format!("{n} files failed to {what}; fix the errors above")),
        }
    }
}
