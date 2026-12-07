//! Resolve toolchains from the Lmod stack available to the invoking job.
use crate::environment::Environment;
use easypp_core::{generated, source, ui};
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{fs, io};

const CONFIG: &str = "hpc.conf";

#[derive(Default)]
pub(super) struct Config {
    modules: Vec<String>,
    recipes: Vec<String>,
    pub slurm: Option<crate::slurm::Profile>,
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
    pub fn read(root: &Path) -> Result<Option<Self>, String> {
        match fs::read_to_string(root.join(CONFIG)) {
            Ok(text) => Self::parse(&text).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("cannot read {CONFIG}: {error}")),
        }
    }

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
            if line == "[slurm]" {
                config.slurm.get_or_insert_with(Default::default);
                section = line;
                continue;
            }
            if section == "[slurm]" {
                config
                    .slurm
                    .as_mut()
                    .unwrap()
                    .entry(line)
                    .map_err(|error| format!("{CONFIG}:{}: {error}", index + 1))?;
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
        if let Some(profile) = &config.slurm {
            profile.tasks()?;
        }
        Ok(config)
    }

    fn replay(&self, environment: &mut Environment) -> Result<(), String> {
        if self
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
        if !self.recipes.is_empty() {
            let prefix = prepared
                .get("EASYBUILD_PREFIX")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    prepared
                        .get("HOME")
                        .filter(|p| !p.is_empty())
                        .map(|home| Path::new(home).join(".local/easybuild"))
                })
                .filter(|prefix| prefix.is_absolute())
                .ok_or("set EASYBUILD_PREFIX or HOME to an absolute path for hpc.conf recipes")?;
            let module_root = prefix.join("modules");
            let all = module_root.join("all");
            if all.is_dir() {
                prepared = prepared.apply(&lmod, ["use".as_ref(), all.as_os_str()], false)?;
            }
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
                options.extend(self.recipes.iter().map(OsString::from));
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
        for name in &self.modules {
            if !env.loaded().any(|item| item == name) {
                if !quiet {
                    ui::status("Loading", name);
                }
                env = env.apply(lmod, ["load", name], quiet)?;
            }
        }
        if let Some(name) = self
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
        modules,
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
    let content = format!("[lmod]\n{}\n\n[easybuild]\n", modules.replace(':', "\n"));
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

    #[test]
    fn parses_slurm_resources_alongside_module_choices() {
        let config =
            Config::parse("[slurm]\nnodes = 2\ntasks_per_node = 3\n[lmod]\nmpi/OpenMPI/4.1.6\n")
                .unwrap();
        assert_eq!(config.slurm.unwrap().tasks().unwrap(), 6);
        assert_eq!(config.modules, ["mpi/OpenMPI/4.1.6"]);
    }

    #[test]
    fn rejects_invalid_slurm_resources() {
        for setting in ["nodes = 0", "tasks_per_node = -1", "unknown = 2"] {
            let error = Config::parse(&format!("[slurm]\n{setting}")).err().unwrap();
            assert!(
                error.starts_with("hpc.conf:2: invalid [slurm] entry"),
                "{error}"
            );
        }
        let error = Config::parse("[slurm]\nnodes = 4294967295\ntasks_per_node = 2")
            .err()
            .unwrap();
        assert!(error.contains("exceeds the task count limit"), "{error}");
    }
}
