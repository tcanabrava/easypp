//! Dependencies whose module names differ from the headers or tools they provide.

use easypp_core::inactive::{self, Unit};
use easypp_core::layout::{ExecutableSelection, GENERATOR_SCRIPT, THIRDPARTY_DIR};
use easypp_core::options::Options;
use easypp_core::source::{self, OPENMP_PRAGMA, ProjectDependencies};
use easypp_core::{project_config, toolchain};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub enum Probe {
    Header(String),
    Executable(&'static str),
}

pub struct Requirement {
    pub probe: Probe,
    /// Explicit provider families, or an empty slice to infer them from the header.
    pub families: &'static [&'static str],
    /// The package that an option takes the header from.
    pub package: Option<String>,
}

impl Requirement {
    pub fn label(&self) -> String {
        match &self.probe {
            Probe::Header(header) => match &self.package {
                Some(package) => format!("<{header}> from {package}"),
                None => format!("<{header}>"),
            },
            Probe::Executable(tool) => tool.to_string(),
        }
    }
}

pub fn for_project(
    root: &Path,
    executables: &ExecutableSelection,
    opts: &Options,
) -> Result<Vec<Requirement>, String> {
    let mut config = project_config::read_with_libraries(root, true)?;
    // The generator can depend on the modules, so it has not run yet.
    let generated = (!root.join(GENERATOR_SCRIPT).is_file()).then(BTreeMap::new);
    config.apply_options(root, opts, Some(executables), generated.as_ref())?;
    let dependencies = source::project_dependencies(root, executables, &config, opts);
    let inactive = inactive_headers(root, &config, &dependencies, opts);
    let ProjectDependencies {
        mut headers,
        mut uses_cuda,
        mut uses_hip,
        ..
    } = dependencies;
    headers.retain(|header| !inactive.contains(header));
    for header in source::HIP_RUNTIME_HEADERS {
        uses_hip |= headers.remove(header);
    }
    for header in source::CUDA_RUNTIME_HEADERS {
        uses_cuda |= headers.remove(header);
    }
    uses_cuda |= headers.contains(source::NCCL_HEADER);
    headers.remove("");
    let mut requirements = Vec::new();
    if uses_hip {
        requirements.push(Requirement {
            probe: Probe::Executable("hipcc"),
            families: &["ROCm", "HIP"],
            package: None,
        });
    }
    if uses_cuda {
        requirements.push(Requirement {
            probe: Probe::Executable("nvcc"),
            families: &["CUDA"],
            package: None,
        });
    }
    for header in headers {
        let families: &[_] = match header.as_str() {
            "mpi.h" => &["OpenMPI", "MPICH"],
            _ => &[],
        };
        let pin = opts.header_pins().get(&header);
        requirements.push(Requirement {
            package: pin.map(|pin| pin.package.clone()),
            probe: Probe::Header(header),
            families,
        });
    }
    Ok(requirements)
}

/// Headers in `#if` blocks that are off in this build, such as those of
/// `HAVE_CUDA`. They must not load a module, or fail when there is none.
fn inactive_headers(
    root: &Path,
    config: &project_config::Configuration,
    dependencies: &ProjectDependencies,
    opts: &Options,
) -> BTreeSet<String> {
    // The generator can write the header that defines these macros, and it
    // runs only after the modules are loaded.
    if root.join(GENERATOR_SCRIPT).is_file() || toolchain::validate_flags(opts).is_err() {
        return BTreeSet::new();
    }
    let project_path = |path: &Path| path.strip_prefix(root).unwrap_or(path).to_owned();
    let options = |path: &Path| {
        project_config::compile_options(&config.compile, &project_path(path))
            .cloned()
            .collect::<Vec<_>>()
    };
    let compiler = toolchain::CompilerIncludes::new(opts);
    let units: Vec<_> = dependencies
        .files
        .iter()
        .map(|path| {
            let dirs = compiler.for_language(opts.language(path));
            let mut include_dirs: Vec<_> = dirs.driver.iter().map(|dir| root.join(dir)).collect();
            include_dirs.extend_from_slice(&dependencies.include_dirs);
            let rules = toolchain::include_dirs(&options(path));
            include_dirs.extend(dirs.flags.iter().chain(&rules).map(|dir| root.join(dir)));
            Unit {
                path: path.clone(),
                component: PathBuf::new(),
                include_dirs,
            }
        })
        .collect();
    // Headers that need no module do not need an answer. An installed NCCL
    // still needs the CUDA Toolkit.
    let search: Vec<PathBuf> = ["CPATH", "C_INCLUDE_PATH", "CPLUS_INCLUDE_PATH"]
        .iter()
        .filter_map(std::env::var_os)
        .flat_map(|value| std::env::split_paths(&value).collect::<Vec<_>>())
        .chain(["/usr/local/include".into(), "/usr/include".into()])
        .collect();
    let needs_module = |header: &str| {
        dependencies.headers.contains(header)
            && (header == source::NCCL_HEADER
                || !search.iter().any(|dir| dir.join(header).is_file()))
    };
    inactive::headers(&units, opts, needs_module, |unit, headers| {
        let lang = opts.language(&unit.path).expect("only sources are probed");
        let third_party = unit.path.starts_with(root.join(THIRDPARTY_DIR));
        inactive::command(
            opts,
            lang,
            third_party,
            headers.contains("omp.h") || headers.contains(OPENMP_PRAGMA),
            &dependencies.include_dirs,
            options(&unit.path),
        )
    })
}
