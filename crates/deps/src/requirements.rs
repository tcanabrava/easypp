//! Dependencies whose module names differ from the headers or tools they provide.

use easypp_core::inactive::{self, Unit};
use easypp_core::layout::{ExecutableSelection, GENERATOR_SCRIPT, THIRDPARTY_DIR};
use easypp_core::options::Options;
use easypp_core::source::{self, Lang, OPENMP_PRAGMA, ProjectDependencies};
use easypp_core::{project_config, toolchain};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub enum Probe {
    Header(String),
    Executable(&'static str),
}

pub struct Requirement {
    pub probe: Probe,
    /// Explicit provider families, or an empty slice to infer them from the header.
    pub families: &'static [&'static str],
}

impl Requirement {
    pub fn label(&self) -> String {
        match &self.probe {
            Probe::Header(header) => format!("<{header}>"),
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
    config.define_options(opts.known())?;
    let dependencies = source::project_dependencies(root, executables, &config, opts.known());
    let inactive = inactive_headers(root, &config, &dependencies, opts);
    let ProjectDependencies {
        mut headers,
        mut uses_cuda,
        ..
    } = dependencies;
    headers.retain(|header| !inactive.contains(header));
    for header in source::CUDA_RUNTIME_HEADERS {
        uses_cuda |= headers.remove(header);
    }
    uses_cuda |= headers.contains(source::NCCL_HEADER);
    headers.remove("");
    let mut requirements = Vec::new();
    if uses_cuda {
        requirements.push(Requirement {
            probe: Probe::Executable("nvcc"),
            families: &["CUDA"],
        });
    }
    for header in headers {
        let families: &[_] = match header.as_str() {
            "mpi.h" => &["OpenMPI", "MPICH"],
            _ => &[],
        };
        requirements.push(Requirement {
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
            let dirs = compiler.for_language(Lang::of(path));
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
        let lang = Lang::of(&unit.path).expect("only sources are probed");
        let third_party = unit.path.starts_with(root.join(THIRDPARTY_DIR));
        let mut args = toolchain::driver(opts, lang).argv();
        args.push(match (lang, third_party) {
            (Lang::C, false) => toolchain::C_STD.into(),
            (Lang::C, true) => "-std=gnu2x".into(),
            (_, false) => toolchain::CPP_STD.into(),
            (_, true) => "-std=gnu++2b".into(),
        });
        if let Some(target) = &opts.cross {
            args.extend(target.flags(lang));
        }
        if headers.contains("omp.h") || headers.contains(OPENMP_PRAGMA) {
            args.push("-fopenmp".into());
        }
        args.extend(
            dependencies
                .include_dirs
                .iter()
                .map(|dir| format!("-I{}", dir.display())),
        );
        if opts.cross.is_none() {
            args.extend(toolchain::compile_flags(lang).cloned());
        }
        args.extend(options(&unit.path));
        args
    })
}
