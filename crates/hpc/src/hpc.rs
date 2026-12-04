//! Resolve toolchains from the Lmod stack available to the invoking job.
use easypp_core::{generated, process, source, ui};
use std::collections::BTreeSet;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::{fs, io};

const CONFIG: &str = "hpc.conf";

const REPLAY: &str = r#"
lmod() {
    local changes
    changes=$("$LMOD_CMD" bash "$@") && eval "$changes"
}
load_modules() {
    local name
    for name in "${modules[@]}"; do
        if [[ ":${LOADEDMODULES-}:" != *":$name:"* ]]; then
            printf '     Loading %s (hpc.conf)\n' "$name" >&2
            lmod load "$name" || return 1
        fi
    done
    for name in "${modules[@]}"; do
        if [[ ":${LOADEDMODULES-}:" != *":$name:"* ]]; then
            printf 'error: %s from hpc.conf is not active after loading the stack\n' "$name" >&2
            return 1
        fi
    done
}
modules=()
recipes=()
while [[ $1 != -- ]]; do modules+=("$1"); shift; done
shift
while [[ $1 != -- ]]; do recipes+=("$1"); shift; done
shift
if (( ${#recipes[@]} )); then
    prefix=${EASYBUILD_PREFIX:-${HOME:+$HOME/.local/easybuild}}
    if [[ $prefix != /* ]]; then
        echo 'error: set EASYBUILD_PREFIX or HOME to an absolute path for hpc.conf recipes' >&2
        exit 1
    fi
    module_root=$prefix/modules
    if [[ -d $module_root/all ]]; then lmod use "$module_root/all" || exit 1; fi
    if ! (load_modules) >/dev/null 2>&1; then
        if ! command -v eb >/dev/null; then
            echo 'error: load EasyBuild to provision the recipes listed in hpc.conf' >&2
            exit 1
        fi
        eb --robot --dry-run --prefix="$prefix" --installpath-modules="$module_root" --suffix-modules-path=all "${recipes[@]}" || exit 1
        eb --robot --prefix="$prefix" --installpath-modules="$module_root" --suffix-modules-path=all "${recipes[@]}" || exit 1
        lmod use "$module_root/all" || exit 1
    fi
fi
load_modules || { echo 'error: cannot apply the module stack in hpc.conf' >&2; exit 1; }
exec "$@"
"#;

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
project_root=$1
shift
if [[ ${EASYPP_HPC_PROJECT-} != "$project_root" ]]; then
    export EASYPP_HPC_PROJECT=$project_root
    unset EASYPP_HPC_MODULES
fi
IFS=: read -r -a loaded <<< "${LOADEDMODULES-}"
for current in "${loaded[@]}"; do
    if [[ ":$before:" != *":$current:"* ]]; then
        EASYPP_HPC_MODULES=${EASYPP_HPC_MODULES:+$EASYPP_HPC_MODULES:}$current
    fi
done
export EASYPP_HPC_MODULES
exec "$@"
"#;

#[derive(Default)]
struct Config {
    modules: Vec<String>,
    recipes: Vec<String>,
}

fn valid_name(name: &str) -> bool {
    name.split('/').all(|part| {
        part.as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
    })
}

impl Config {
    fn parse(text: &str) -> Result<Self, String> {
        let mut config = Self::default();
        let mut section = "";
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if matches!(line, "[lmod]" | "[easybuild]") {
                section = line;
                continue;
            }
            let entries = match section {
                "[lmod]" if valid_name(line) && line.contains('/') => &mut config.modules,
                "[easybuild]"
                    if valid_name(line) && !line.contains('/') && line.ends_with(".eb") =>
                {
                    &mut config.recipes
                }
                _ => return Err(format!("{CONFIG}:{}: invalid entry {line:?}", index + 1)),
            };
            if !entries.iter().any(|entry| entry == line) {
                entries.push(line.to_owned());
            }
        }
        if !config.recipes.is_empty() && config.modules.is_empty() {
            return Err(format!(
                "{CONFIG} needs the modules produced by its recipes in [lmod]"
            ));
        }
        Ok(config)
    }

    fn replay(&self, lmod: Option<&std::ffi::OsStr>) -> Result<(), String> {
        let loaded = std::env::var("LOADEDMODULES").unwrap_or_default();
        if self
            .modules
            .iter()
            .all(|name| loaded.split(':').any(|item| item == name))
        {
            return Ok(());
        }
        if lmod.is_none() {
            return Err(format!("{CONFIG} requires an initialized Lmod environment"));
        }
        let mut command = shell(REPLAY);
        command
            .args(&self.modules)
            .arg("--")
            .args(&self.recipes)
            .arg("--");
        reexec(&mut command)
    }
}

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

pub fn record(root: &Path) -> Result<(), String> {
    if std::env::var_os("EASYPP_HPC_PROJECT").as_deref() != Some(root.as_os_str()) {
        return Ok(());
    }
    let modules = std::env::var("EASYPP_HPC_MODULES").unwrap_or_default();
    if modules.is_empty()
        || !modules
            .split(':')
            .all(|name| valid_name(name) && name.contains('/'))
    {
        return Ok(());
    }
    let content = format!("[lmod]\n{}\n\n[easybuild]\n", modules.replace(':', "\n"));
    match generated::publish(&root.join(CONFIG), &content, false) {
        Ok(()) => ui::status("Wrote", CONFIG),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(format!("cannot write {CONFIG}: {error}")),
    }
    Ok(())
}

pub fn resolve(root: &Path) -> Result<(), String> {
    let lmod = std::env::var_os("LMOD_CMD").filter(|p| Path::new(p).is_absolute());
    match fs::read_to_string(root.join(CONFIG)) {
        Ok(text) => return Config::parse(&text)?.replay(lmod.as_deref()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(format!("cannot read {CONFIG}: {error}")),
    }
    let Some(lmod) = lmod else {
        return Ok(());
    };
    if source::uses_cuda(root) && !process::in_path("nvcc") {
        return resolve_module(root, &lmod, "CUDA", &["CUDA"]);
    }
    if !source::uses_mpi(root)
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
    resolve_module(root, &lmod, "MPI", packages)
}

fn resolve_module(
    root: &Path,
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
    ui::status("Loading", module);
    reexec(load(module).arg(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_module_and_recipe_order_while_removing_duplicates() {
        let text = "
            # site compiler first
            [lmod]
            toolchain/gompi/2023b
            mpi/OpenMPI/4.1.6-GCC-13.2.0
            toolchain/gompi/2023b

            [easybuild]
            OpenMPI-4.1.6-GCC-13.2.0.eb
            OpenMPI-4.1.6-GCC-13.2.0.eb

            [lmod]
            system/CUDA/12.6.0
        ";
        let config = Config::parse(text).unwrap();
        assert_eq!(
            config.modules,
            [
                "toolchain/gompi/2023b",
                "mpi/OpenMPI/4.1.6-GCC-13.2.0",
                "system/CUDA/12.6.0",
            ]
        );
        assert_eq!(config.recipes, ["OpenMPI-4.1.6-GCC-13.2.0.eb"]);
    }

    #[test]
    fn reports_the_line_for_invalid_entries() {
        for (text, line) in [
            ("mpi/OpenMPI/4.1.6\n", 1),
            ("[lmod]\nOpenMPI\n", 2),
            ("[lmod]\n\nmpi//4.1.6\n", 3),
            (
                "[lmod]\nmpi/OpenMPI/4.1.6\n[easybuild]\npath/OpenMPI.eb\n",
                4,
            ),
            ("[easybuild]\nOpenMPI.txt\n", 2),
        ] {
            let error = Config::parse(text).err().unwrap();
            assert!(
                error.starts_with(&format!("hpc.conf:{line}: invalid entry")),
                "{error}"
            );
        }
    }

    #[test]
    fn requires_the_modules_that_explicit_recipes_produce() {
        let error = Config::parse("[easybuild]\nOpenMPI-4.1.6.eb\n")
            .err()
            .unwrap();
        assert_eq!(
            error,
            "hpc.conf needs the modules produced by its recipes in [lmod]"
        );
    }
}
