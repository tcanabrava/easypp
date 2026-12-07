//! Resolve toolchains from the Lmod stack available to the invoking job.
use crate::config::{CONFIG, Config, Lmod, valid_name};
use crate::environment::Environment;
use easypp_core::{generated, source, ui};
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

impl Config {
    fn replay(&self, environment: &mut Environment) -> Result<(), String> {
        if self
            .lmod
            .modules
            .iter()
            .all(|name| environment.loaded().any(|item| item == name))
        {
            return Ok(());
        }
        let lmod = environment
            .lmod()
            .ok_or("the HPC module stack requires an initialized Lmod environment")?;
        let mut prepared = environment.clone();
        let prefix = easybuild_prefix(&prepared);
        if let Some(path) = prefix
            .as_ref()
            .map(|prefix| prefix.join("modules/all"))
            .filter(|path| path.is_dir())
        {
            prepared = prepared.apply(&lmod, [OsStr::new("use"), path.as_os_str()], false)?;
        }
        if !self.easybuild.recipes.is_empty() {
            let prefix = prefix
                .ok_or("set EASYBUILD_PREFIX or HOME to an absolute path for hpc.conf recipes")?;
            let module_root = prefix.join("modules");
            let all = module_root.join("all");
            if self.load(&lmod, prepared.clone(), true).is_err() {
                let mut options = vec![OsString::from("--robot")];
                for (flag, path) in [
                    ("--prefix=", &prefix),
                    ("--installpath-modules=", &module_root),
                ] {
                    let mut option = OsString::from(flag);
                    option.push(path);
                    options.push(option);
                }
                options.push("--suffix-modules-path=all".into());
                options.extend(self.easybuild.recipes.iter().map(OsString::from));
                ui::status("Provisioning", &self.easybuild.recipes.join(", "));
                for dry_run in [true, false] {
                    let mut command = prepared.command("eb");
                    if dry_run {
                        command.arg("--dry-run");
                    }
                    let status = command
                        .args(&options)
                        .status()
                        .map_err(|e| format!("cannot run EasyBuild for hpc.conf recipes: {e}"))?;
                    if !status.success() {
                        return Err(format!("EasyBuild exited with {status}"));
                    }
                }
                prepared = prepared.apply(&lmod, ["use".as_ref(), all.as_os_str()], false)?;
            }
        }
        *environment = self.load(&lmod, prepared, false)?;
        Ok(())
    }

    fn load(&self, lmod: &OsStr, mut env: Environment, quiet: bool) -> Result<Environment, String> {
        for name in &self.lmod.modules {
            if !env.loaded().any(|item| item == name) {
                if !quiet {
                    ui::status("Loading", name);
                }
                env = env.apply(lmod, ["load", name], quiet)?;
            }
        }
        if let Some(name) = self
            .lmod
            .modules
            .iter()
            .find(|name| !env.loaded().any(|item| item == *name))
        {
            return Err(format!(
                "{name} is not active after loading the HPC module stack"
            ));
        }
        Ok(env)
    }
}

pub(super) fn easybuild_prefix(environment: &Environment) -> Option<PathBuf> {
    environment
        .get("EASYBUILD_PREFIX")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            environment
                .get("HOME")
                .filter(|path| !path.is_empty())
                .map(|home| Path::new(home).join(".local/easybuild"))
        })
        .filter(|prefix| prefix.is_absolute())
}

pub(super) fn replay_stack(modules: Vec<String>, path: Option<&str>) -> Result<(), String> {
    if modules.iter().any(|name| !valid_name(name)) {
        return Err("invalid module name in the Slurm launch plan".into());
    }
    let initial = Environment::current();
    if modules
        .iter()
        .all(|name| initial.loaded().any(|item| item == name))
    {
        return Ok(());
    }
    let mut environment = initial.clone();
    if let Some(path) = path {
        environment.set("MODULEPATH", path);
    }
    Config {
        lmod: Lmod { modules },
        ..Config::default()
    }
    .replay(&mut environment)?;
    environment.reexec()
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
    let content = toml::to_string_pretty(&Config {
        lmod: Lmod {
            modules: modules.split(':').map(str::to_owned).collect(),
        },
        ..Config::default()
    })
    .map_err(|error| format!("cannot serialize {CONFIG}: {error}"))?;
    match generated::publish(&root.join(CONFIG), &content, false) {
        Ok(()) => ui::status("Wrote", CONFIG),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(format!("cannot write {CONFIG}: {error}")),
    }
    Ok(())
}

pub fn resolve(root: &Path) -> Result<(), String> {
    let initial = Environment::current();
    let mut environment = initial.clone();
    if let Some(prefix) = crate::slurm::easybuild_prefix(root)? {
        environment.set("EASYBUILD_PREFIX", prefix);
    }
    if let Some(config) = Config::read(root)? {
        config.replay(&mut environment)?;
    }
    if let Some(lmod) = environment.lmod() {
        let before = environment.clone();
        if source::uses_cuda(root) && !tool_works(environment.command("nvcc").arg("--version")) {
            environment = resolve_module(&environment, &lmod, "CUDA", &["CUDA"], |env| {
                tool_works(env.command("nvcc").arg("--version"))
            })?;
        }
        if source::uses_mpi(root) && !has_mpi(&environment) {
            // PMIx launches use Open MPI on Aion. Outside such a job,
            // leave competing implementations ambiguous.
            let packages: &[&str] = if crate::slurm::uses_pmix() {
                &["OpenMPI"]
            } else {
                &["OpenMPI", "MPICH"]
            };
            environment = resolve_module(&environment, &lmod, "MPI", packages, has_mpi)?;
        }
        environment = crate::discovery::resolve(root, &lmod, environment)?;
        if environment != before {
            let mut modules = Vec::new();
            if before.get("EASYPP_HPC_PROJECT") == Some(root.as_os_str()) {
                modules.extend(
                    before
                        .text("EASYPP_HPC_MODULES")
                        .split(':')
                        .filter(|name| !name.is_empty()),
                );
            }
            modules.extend(
                environment
                    .loaded()
                    .filter(|name| !before.loaded().any(|old| old == *name)),
            );
            let modules = modules.join(":");
            environment.set("EASYPP_HPC_PROJECT", root);
            environment.set("EASYPP_HPC_MODULES", modules);
        }
    }
    if environment != initial {
        environment.reexec()?;
    }
    Ok(())
}

fn tool_works(command: &mut Command) -> bool {
    command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn has_mpi(environment: &Environment) -> bool {
    source::MPI_PACKAGES
        .iter()
        .any(|name| tool_works(environment.command("pkg-config").args(["--exists", name])))
}

fn resolve_module(
    environment: &Environment,
    lmod: &OsStr,
    kind: &str,
    packages: &[&str],
    works: impl Fn(&Environment) -> bool,
) -> Result<Environment, String> {
    let mut candidates = BTreeSet::new();
    for &package in packages {
        let output = environment
            .command(lmod)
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
    let compatible: Vec<_> = candidates
        .into_iter()
        .filter_map(|name| {
            let proposed = environment.apply(lmod, ["load", &name], true).ok()?;
            (proposed.loaded().any(|item| item == name)
                && environment
                    .loaded()
                    .all(|old| proposed.loaded().any(|item| item == old))
                && works(&proposed))
            .then_some((name, proposed))
        })
        .collect();
    let [(module, _)] = compatible.as_slice() else {
        return Err(if compatible.is_empty() {
            format!(
                "No visible {kind} module works with the current stack. Check module spider {}.",
                packages.join(" or module spider ")
            )
        } else {
            format!(
                "Several {kind} modules match the current stack. Load one of {}.",
                compatible
                    .iter()
                    .map(|(name, _)| name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        });
    };
    ui::status("Loading", module);
    Ok(compatible.into_iter().next().unwrap().1)
}
