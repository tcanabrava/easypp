//! Find Lmod modules that can supply unresolved project headers.

use crate::config::valid_name;
use crate::environment::Environment;
use easypp_core::{source, ui};
use easypp_deps::system::System;
use std::collections::BTreeSet;
use std::env;
use std::ffi::OsStr;
use std::path::Path;

pub fn probe_headers(headers: &[String], link: bool) -> Result<Vec<&str>, String> {
    let system = System::detect(None);
    let scratch = link
        .then(tempfile::tempdir)
        .transpose()
        .map_err(|error| format!("cannot create HPC probe directory: {error}"))?;
    Ok(headers
        .iter()
        .map(String::as_str)
        .filter(|header| {
            system.has_header(header)
                && scratch
                    .as_ref()
                    .is_none_or(|dir| system.links_header(header, dir.path()))
        })
        .collect())
}

pub(super) fn resolve(
    root: &Path,
    lmod: &OsStr,
    environment: Environment,
) -> Result<Environment, String> {
    let mut missing = source::project_includes(root);
    missing.remove("mpi.h");
    missing.remove("");
    missing.remove("cuda_runtime.h");
    missing.remove("cuda_runtime_api.h");
    if missing.is_empty() {
        return Ok(environment);
    }
    let program = env::current_exe().map_err(|error| format!("cannot locate easypp: {error}"))?;
    let probe = |environment: &Environment, headers: &BTreeSet<String>, link: bool| {
        let mut command = environment.command(&program);
        command.current_dir(root).arg("hpc-probe");
        if link {
            command.arg("--link");
        }
        let output = command
            .arg("--")
            .args(headers)
            .output()
            .map_err(|error| format!("cannot probe HPC headers: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "cannot probe HPC headers: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        serde_json::from_slice::<BTreeSet<String>>(&output.stdout)
            .map_err(|error| format!("cannot read HPC header probe: {error}"))
    };
    let available = probe(&environment, &missing, false)?;
    missing.retain(|header| !available.contains(header));
    if missing.is_empty() {
        return Ok(environment);
    }

    let mut active = environment.clone();
    if let Some(path) = crate::hpc::easybuild_prefix(&active)
        .map(|prefix| prefix.join("modules/all"))
        .filter(|path| path.is_dir())
    {
        active = active.apply(lmod, [OsStr::new("use"), path.as_os_str()], false)?;
    }
    let mut adopted = false;
    let mut modules = catalog(&active, lmod)?;
    while !missing.is_empty() {
        let mut ambiguity = None;
        let mut selected = None;
        for header in &missing {
            let compatible = modules
                .iter()
                .filter(|module| matches_header(module, header))
                .filter_map(|module| {
                    let proposed = active.apply(lmod, ["load", module], true).ok()?;
                    if !proposed.loaded().any(|name| name == module)
                        || !active
                            .loaded()
                            .all(|old| proposed.loaded().any(|name| name == old))
                    {
                        return None;
                    }
                    Some((module, proposed))
                });
            let mut candidates = Vec::new();
            for (module, proposed) in compatible {
                let found = probe(&proposed, &missing, true)?;
                if found.contains(header) {
                    candidates.push((module, proposed, found));
                }
            }
            if candidates.len() == 1 {
                selected = candidates.pop();
                break;
            }
            if candidates.len() > 1 {
                let names: Vec<_> = candidates
                    .iter()
                    .map(|(name, _, _)| name.as_str())
                    .collect();
                ambiguity = Some(format!(
                    "Several Lmod modules supply <{header}>. Load one of {} or list it in hpc.conf.",
                    names.join(", ")
                ));
            }
        }
        let Some((module, proposed, found)) = selected else {
            if let Some(message) = ambiguity {
                return Err(message);
            }
            break;
        };
        ui::status("Loading", module);
        let paths_changed = active.get("MODULEPATH") != proposed.get("MODULEPATH");
        active = proposed;
        adopted = true;
        missing.retain(|header| !found.contains(header));
        if paths_changed && !missing.is_empty() {
            modules = catalog(&active, lmod)?;
        }
    }
    Ok(if adopted { active } else { environment })
}

fn catalog(environment: &Environment, lmod: &OsStr) -> Result<BTreeSet<String>, String> {
    let output = environment
        .command(lmod)
        .args(["bash", "-t", "avail"])
        .output()
        .map_err(|error| format!("cannot list Lmod modules: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cannot list Lmod modules: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(str::trim)
        .filter(|name| valid_name(name) && name.contains('/'))
        .map(str::to_owned)
        .collect())
}

fn matches_header(module: &str, header: &str) -> bool {
    let Some((family, _)) = module.rsplit_once('/') else {
        return false;
    };
    let family = family.rsplit('/').next().unwrap_or(family);
    let normalize = |name: &str| {
        name.bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|byte| byte.to_ascii_lowercase() as char)
            .collect::<String>()
    };
    let family = normalize(family);
    let path = Path::new(header);
    let names = path
        .components()
        .next()
        .and_then(|component| component.as_os_str().to_str())
        .filter(|_| header.contains('/'))
        .into_iter()
        .chain(path.file_stem().and_then(OsStr::to_str));
    names.map(normalize).any(|name| {
        let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
        name == family || (stem.len() >= 3 && stem == family)
    })
}
