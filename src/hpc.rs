//! Resolve toolchains from the Lmod stack available to the invoking job.
use std::collections::BTreeSet;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

const LOAD: &str = r#"
module_name=$1
kind=$2
shift 2
before=${LOADEDMODULES-}
changes=$("$LMOD_CMD" bash load "$module_name") || exit 1
eval "$changes" || exit 1
IFS=: read -r -a loaded <<< "$before"
for previous in "${loaded[@]}"; do
    [[ ":${LOADEDMODULES-}:" == *":$previous:"* ]] || exit 1
done
[[ ":${LOADEDMODULES-}:" == *":$module_name:"* ]] || exit 1
if [[ "$kind" == CUDA ]]; then
    nvcc --version >/dev/null || exit 1
else
    found=false
    for pc in ompi-c ompi ompi-cxx mpich mpi; do
        if pkg-config --exists "$pc"; then found=true; break; fi
    done
    "$found" || exit 1
fi
if (( $# == 0 )); then exit 0; fi
exec "$@"
"#;

fn shell(script: &str) -> Command {
    let mut command = Command::new("bash");
    command.args(["--noprofile", "--norc", "-c", script, "easypp-module"]);
    command.env_remove("BASH_ENV");
    command
}

fn reexec(command: &mut Command) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|e| format!("cannot locate easypp: {e}"))?;
    let error = command
        .arg(program)
        .args(std::env::args_os().skip(1))
        .exec();
    Err(format!("cannot prepare the HPC environment: {error}"))
}

pub fn resolve(root: &Path) -> Result<(), String> {
    let lmod = std::env::var_os("LMOD_CMD").filter(|p| Path::new(p).is_absolute());
    let Some(lmod) = lmod else {
        return Ok(());
    };
    if crate::project::uses_cuda(root) && !crate::system::in_path("nvcc") {
        return resolve_module(&lmod, "CUDA", &["CUDA"]);
    }
    if !crate::project::uses_mpi(root)
        || ["ompi-c", "ompi", "ompi-cxx", "mpich", "mpi"]
            .into_iter()
            .any(|name| {
                Command::new("pkg-config")
                    .args(["--exists", name])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success())
            })
    {
        return Ok(());
    }

    // The PMIx launch path is validated with Open MPI on Aion. Outside
    // such a job, leave competing MPI implementations ambiguous.
    let packages: &[&str] =
        if std::env::var_os("SLURM_JOB_ID").is_some() && std::env::var_os("PMIX_RANK").is_some() {
            &["OpenMPI"]
        } else {
            &["OpenMPI", "MPICH"]
        };
    resolve_module(&lmod, "MPI", packages)
}

fn resolve_module(
    lmod: &std::ffi::OsStr,
    kind: &str,
    packages: &[&str],
) -> Result<(), String> {
    let mut candidates = BTreeSet::new();
    for &package in packages {
        let output = Command::new(lmod)
            .args(["bash", "-t", "avail", package])
            .output()
            .map_err(|e| format!("cannot list Lmod modules: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "Lmod could not list {package} modules: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        for line in String::from_utf8_lossy(&output.stderr).lines() {
            let name = line.trim();
            if name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"/._+-".contains(&c))
                && name.rsplit_once('/').is_some_and(|(path, version)| {
                    path.rsplit('/').next() == Some(package) && !version.is_empty()
                })
            {
                candidates.insert(name.to_owned());
            }
        }
    }
    let load = |name: &str| {
        let mut command = shell(LOAD);
        command.args([name, kind]);
        command
    };
    let mut compatible = Vec::new();
    for candidate in candidates {
        let status = load(&candidate)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("cannot probe {kind} modules: {e}"))?;
        if status.success() {
            compatible.push(candidate);
        }
    }
    let [module] = compatible.as_slice() else {
        return Err(if compatible.is_empty() {
            format!(
                "No visible {kind} module works with the current stack. Check module spider {}.",
                packages.join(" or module spider ")
            )
        } else {
            format!(
                "Several {kind} modules match the current stack. Load one of {}.",
                compatible.join(", ")
            )
        });
    };
    crate::ui::status("Loading", module);
    reexec(&mut load(module))
}
