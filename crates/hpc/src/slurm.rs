//! Build on one compute task, then launch the chosen program with Slurm.
use crate::hpc::{Config, replay_stack};
use easypp_core::{generated, ui};
use serde::{Deserialize, Serialize};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

const LAUNCHER: &str = "run.slurm";
const SCRIPT: &str = include_str!("run.slurm");
const PLAN_DIR: &str = ".easypp-slurm-";
const PLAN_FILE: &str = "plan.json";
const PLAN: &str = "EASYPP_SLURM_PLAN";
const PHASE: &str = "EASYPP_SLURM_PHASE";
const JOB: &str = "EASYPP_SLURM_LAUNCHED";
const ALLOCATING: &str = "EASYPP_SLURM_ALLOCATING";
const MPI_TYPE: &str = "EASYPP_SLURM_MPI_TYPE";

pub(super) struct Profile {
    nodes: u32,
    tasks_per_node: u32,
    cpus_per_task: u32,
    gpus_per_node: u32,
    partition: Option<String>,
    qos: Option<String>,
    constraint: Option<String>,
    time: Option<String>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            nodes: 1,
            tasks_per_node: 1,
            cpus_per_task: 1,
            gpus_per_node: 0,
            partition: None,
            qos: None,
            constraint: None,
            time: None,
        }
    }
}

impl Profile {
    pub(super) fn entry(&mut self, line: &str) -> Result<(), String> {
        let invalid = || format!("invalid [slurm] entry {line:?}");
        let (key, value) = line.split_once('=').ok_or_else(invalid)?;
        let value = value.trim();
        let positive = || {
            value
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(invalid)
        };
        let text = || {
            (!value.is_empty() && !value.contains('\0'))
                .then(|| value.to_owned())
                .ok_or_else(invalid)
        };
        match key.trim() {
            "nodes" => self.nodes = positive()?,
            "tasks_per_node" => self.tasks_per_node = positive()?,
            "cpus_per_task" => self.cpus_per_task = positive()?,
            "gpus_per_node" => self.gpus_per_node = value.parse().map_err(|_| invalid())?,
            "partition" => self.partition = Some(text()?),
            "qos" => self.qos = Some(text()?),
            "constraint" => self.constraint = Some(text()?),
            "time" => self.time = Some(text()?),
            _ => return Err(invalid()),
        }
        Ok(())
    }

    pub(super) fn tasks(&self) -> Result<u32, String> {
        self.nodes.checked_mul(self.tasks_per_node).ok_or_else(|| {
            "hpc.conf: [slurm] nodes times tasks_per_node exceeds the task count limit".into()
        })
    }

    fn allocate(&self, program: &Path) -> Result<ExitStatus, String> {
        let mut command = Command::new("salloc");
        command
            .env(ALLOCATING, "1")
            .arg(format!("--nodes={}", self.nodes))
            .arg(format!("--ntasks={}", self.tasks()?))
            .arg(format!("--ntasks-per-node={}", self.tasks_per_node))
            .arg(format!("--cpus-per-task={}", self.cpus_per_task));
        if self.gpus_per_node != 0 {
            command.arg(format!("--gres=gpu:{}", self.gpus_per_node));
        }
        for (flag, value) in [
            ("partition", &self.partition),
            ("qos", &self.qos),
            ("constraint", &self.constraint),
            ("time", &self.time),
        ] {
            if let Some(value) = value {
                command.arg(format!("--{flag}={value}"));
            }
        }
        ui::status("Allocating", "Slurm resources from hpc.conf");
        command
            .arg(program)
            .args(env::args_os().skip(1))
            .status()
            .map_err(|e| format!("cannot request a Slurm allocation with salloc: {e}"))
    }
}

#[derive(Deserialize, Serialize)]
pub struct Prepared {
    pub executable: PathBuf,
    pub qml: bool,
    mpi: bool,
    modules: Vec<String>,
    module_path: Option<String>,
}

impl Prepared {
    fn read(path: &Path) -> Result<Self, String> {
        let data = fs::read(path).map_err(|e| format!("cannot read the Slurm launch plan: {e}"))?;
        serde_json::from_slice(&data).map_err(|e| format!("invalid Slurm launch plan: {e}"))
    }
}

pub fn save(root: &Path, executable: &Path, mpi: bool, qml: bool) -> Result<bool, String> {
    let Some(path) = plan_path(root, "prepare")? else {
        return Ok(false);
    };
    let plan = Prepared {
        executable: executable.to_owned(),
        qml,
        mpi,
        modules: env::var("LOADEDMODULES")
            .unwrap_or_default()
            .split(':')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
        module_path: env::var("MODULEPATH").ok(),
    };
    let data = serde_json::to_vec(&plan).map_err(|e| e.to_string())?;
    fs::write(path, data).map_err(|e| format!("cannot write the Slurm launch plan: {e}"))?;
    Ok(true)
}

pub fn prepared(root: &Path) -> Result<Option<Prepared>, String> {
    let Some(path) = plan_path(root, "launch")? else {
        return Ok(None);
    };
    let mut plan = Prepared::read(&path)?;
    replay_stack(
        std::mem::take(&mut plan.modules),
        plan.module_path.as_deref(),
    )?;
    Ok(Some(plan))
}

pub fn clear_launch_environment(command: &mut Command) {
    for name in [PLAN, PHASE, JOB, ALLOCATING, MPI_TYPE] {
        command.env_remove(name);
    }
}

fn job_id() -> Option<std::ffi::OsString> {
    env::var_os("SLURM_JOB_ID").filter(|job| !job.is_empty())
}

fn plan_path(root: &Path, phase: &str) -> Result<Option<PathBuf>, String> {
    if env::var_os(PHASE).as_deref() != Some(OsStr::new(phase))
        || job_id().is_none_or(|job| env::var_os(JOB).as_ref() != Some(&job))
    {
        return Ok(None);
    }
    let path = env::var_os(PLAN).map(PathBuf::from).filter(|path| {
        path.file_name() == Some(OsStr::new(PLAN_FILE))
            && path.parent().is_some_and(|dir| {
                dir.parent() == Some(root)
                    && dir.file_name().is_some_and(|name| {
                        name.as_encoded_bytes().starts_with(PLAN_DIR.as_bytes())
                    })
            })
    });
    path.map(Some)
        .ok_or_else(|| "missing or invalid Slurm launch plan path".into())
}

pub(super) fn uses_pmix() -> bool {
    job_id().is_some()
        && (env::var_os("PMIX_RANK").is_some()
            || (env::var_os(PHASE).as_deref() == Some(OsStr::new("prepare"))
                && env::var(MPI_TYPE).is_ok_and(|value| value.starts_with("pmix"))))
}

pub fn run(root: &Path) -> Result<Option<ExitStatus>, String> {
    let Some(job) = job_id() else {
        if env::var_os(ALLOCATING).is_some() {
            return Err("salloc started easypp without a Slurm job ID".into());
        }
        if let Some(profile) = Config::read(root)?.and_then(|config| config.slurm) {
            return profile.allocate(&current_program()?).map(Some);
        }
        return Ok(None);
    };

    // Batch shells can still start a job step. Numeric step IDs belong to srun.
    let in_step = env::var("SLURM_STEP_ID")
        .is_ok_and(|step| !step.is_empty() && step.bytes().all(|c| c.is_ascii_digit()))
        || env::var_os("PMIX_RANK").is_some()
        || env::var_os("PMI_RANK").is_some()
        || env::var_os(JOB).as_ref() == Some(&job);
    if in_step {
        return Ok(None);
    }

    let program = current_program()?;
    let staging = tempfile::Builder::new()
        .prefix(PLAN_DIR)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(root)
        .map_err(|e| format!("cannot create the Slurm launch plan directory: {e}"))?;
    let plan_path = staging.path().join(PLAN_FILE);
    let cpus = env::var("SLURM_CPUS_PER_TASK").unwrap_or_else(|_| "1".into());
    let mpi_type = env::var("SLURM_MPI_TYPE").unwrap_or_else(|_| "pmix".into());
    ui::status("Preparing", &format!("Slurm job {}", job.to_string_lossy()));
    let mut prepare = Command::new("srun");
    prepare
        .args([
            "--export=ALL",
            "--nodes=1",
            "--ntasks=1",
            "--ntasks-per-node=1",
            "--mpi=none",
        ])
        .arg(format!("--cpus-per-task={cpus}"))
        .env(JOB, &job)
        .env(PLAN, &plan_path)
        .env(PHASE, "prepare")
        .env(MPI_TYPE, mpi_type)
        .env_remove("BASH_ENV");
    if env::var_os("LMOD_CMD").is_none_or(|value| value.is_empty()) {
        prepare.args(["bash", "--login", "-c", "exec \"$@\"", "easypp-slurm"]);
    }
    let status = prepare
        .arg(&program)
        .args(env::args_os().skip(1))
        .status()
        .map_err(|e| format!("cannot start a Slurm build task with srun: {e}"))?;
    if !status.success() {
        return Ok(Some(status));
    }
    let plan = Prepared::read(&plan_path)?;

    let path = launcher(root)?;
    let mode = if plan.mpi { "mpi" } else { "single" };
    ui::status("Launching", &format!("Slurm job {}", job.to_string_lossy()));
    Command::new("bash")
        .env_remove("BASH_ENV")
        .env(JOB, job)
        .env(PLAN, plan_path)
        .env(PHASE, "launch")
        .env("SLURM_EXPORT_ENV", "ALL")
        .env("SRUN_EXPORT_ENV", "ALL")
        .arg(&path)
        .arg(mode)
        .arg(program)
        .args(env::args_os().skip(1))
        .status()
        .map(Some)
        .map_err(|e| format!("cannot run {}: {e}", path.display()))
}

fn current_program() -> Result<PathBuf, String> {
    env::current_exe().map_err(|e| format!("cannot locate easypp: {e}"))
}

fn launcher(root: &Path) -> Result<PathBuf, String> {
    let path = root.join(LAUNCHER);
    match fs::symlink_metadata(&path) {
        Ok(_) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            match generated::publish(&path, SCRIPT, false) {
                Ok(()) => ui::status("Wrote", LAUNCHER),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(format!("cannot write {}: {e}", path.display())),
            }
        }
        Err(e) => return Err(format!("cannot inspect {}: {e}", path.display())),
    }
    Ok(path)
}
