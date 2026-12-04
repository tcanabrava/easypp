//! Launch native programs inside an existing Slurm allocation.
use easypp_core::{generated, source, ui};
use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, ExitStatus};

const LAUNCHER: &str = "run.slurm";
const SCRIPT: &str = include_str!("run.slurm");

pub fn run(root: &Path) -> Result<Option<ExitStatus>, String> {
    let Some(job) = std::env::var_os("SLURM_JOB_ID").filter(|job| !job.is_empty()) else {
        return Ok(None);
    };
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

    // A numeric step ID identifies an srun step. The batch shell may
    // instead have a special step ID and can still launch the program.
    let in_step = std::env::var("SLURM_STEP_ID")
        .is_ok_and(|step| !step.is_empty() && step.bytes().all(|c| c.is_ascii_digit()))
        || std::env::var_os("PMIX_RANK").is_some()
        || std::env::var_os("PMI_RANK").is_some()
        || std::env::var_os("EASYPP_SLURM_LAUNCHED").as_ref() == Some(&job);
    if in_step {
        return Ok(None);
    }

    let program = std::env::current_exe().map_err(|e| format!("cannot locate easypp: {e}"))?;
    let mode = if source::uses_mpi(root) {
        "mpi"
    } else {
        "single"
    };
    ui::status("Launching", &format!("Slurm job {}", job.to_string_lossy()));
    Command::new("bash")
        .env_remove("BASH_ENV")
        .env("EASYPP_SLURM_LAUNCHED", job)
        .arg(&path)
        .arg(mode)
        .arg(program)
        .args(std::env::args_os().skip(1))
        .status()
        .map(Some)
        .map_err(|e| format!("cannot run {}: {e}", path.display()))
}
