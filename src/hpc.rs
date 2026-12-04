//! Resolve MPI from the Lmod stack available to the invoking job.
use std::collections::BTreeSet;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

const LOAD: &str = r#"
module_name=$1
shift
before=${LOADEDMODULES-}
changes=$("$LMOD_CMD" bash load "$module_name") || exit 1
eval "$changes" || exit 1
IFS=: read -r -a loaded <<< "$before"
for previous in "${loaded[@]}"; do
    [[ ":${LOADEDMODULES-}:" == *":$previous:"* ]] || exit 1
done
[[ ":${LOADEDMODULES-}:" == *":$module_name:"* ]] || exit 1
for pc in ompi-c ompi ompi-cxx mpich mpi; do
    if pkg-config --exists "$pc"; then
        if (( $# == 0 )); then exit 0; fi
        export EASYPP_MPI_MODULE_RESOLVED=1
        exec "$@"
    fi
done
exit 1
"#;

pub fn resolve_mpi(root: &Path) -> Result<(), String> {
    let Some(lmod) = std::env::var_os("LMOD_CMD").filter(|p| Path::new(p).is_absolute()) else {
        return Ok(());
    };
    if std::env::var_os("EASYPP_MPI_MODULE_RESOLVED").is_some()
        || !crate::project::uses_mpi(root)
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

    let mut candidates = BTreeSet::new();
    // The PMIx launch path is validated with Open MPI on Aion. Outside
    // such a job, leave competing MPI implementations ambiguous.
    let packages: &[&str] =
        if std::env::var_os("SLURM_JOB_ID").is_some() && std::env::var_os("PMIX_RANK").is_some() {
            &["OpenMPI"]
        } else {
            &["OpenMPI", "MPICH"]
        };
    for &package in packages {
        let output = Command::new(&lmod)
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
        let mut command = Command::new("bash");
        command.args(["--noprofile", "--norc", "-c", LOAD, "easypp-module", name]);
        command
    };
    let mut compatible = Vec::new();
    for candidate in candidates {
        let status = load(&candidate)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("cannot probe MPI modules: {e}"))?;
        if status.success() {
            compatible.push(candidate);
        }
    }
    let [module] = compatible.as_slice() else {
        return Err(if compatible.is_empty() {
            "No visible MPI module supplies pkg-config metadata for mpi.h with the current stack. Check module spider OpenMPI or module spider MPICH.".into()
        } else {
            format!(
                "Several MPI modules match the current stack. Load one of {}.",
                compatible.join(", ")
            )
        });
    };
    let program = std::env::current_exe().map_err(|e| format!("cannot locate easypp: {e}"))?;
    crate::ui::status("Loading", module);
    let error: io::Error = load(module)
        .arg(program)
        .args(std::env::args_os().skip(1))
        .exec();
    Err(format!("cannot run easypp with {module}: {error}"))
}
