//! A record of a successful user-space build for comparing build environments.

use easypp_build::project::{Project, Target};
use easypp_core::{cross, generated, options::Options, process, source::Lang, toolchain, ui};
use easypp_deps::{
    conan, kde,
    system::{self, SysDep},
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

pub fn write(project: &Project, opts: &Options, targets: &[&Target]) -> Result<(), String> {
    let labels =
        |dependencies: &[SysDep]| dependencies.iter().map(SysDep::label).collect::<Vec<_>>();
    let libraries: Vec<_> = project
        .libs
        .values()
        .map(|library| {
            json!({
                "name": library.name,
                "project_libraries": library.closure,
                "dependencies": library.system.iter().map(SysDep::label).collect::<Vec<_>>(),
                "compile_flags": library.cflags,
                "link_flags": library.link_flags,
            })
        })
        .collect();
    let programs: Vec<_> = targets
        .iter()
        .map(|target| {
            json!({
                "name": target.name,
                "project_libraries": target.libs,
                "dependencies": labels(&target.system),
                "compile_flags": target.cflags,
                "link_flags": target.link_flags,
            })
        })
        .collect();
    let dependencies: BTreeSet<_> = project
        .libs
        .values()
        .flat_map(|library| &library.system)
        .chain(targets.iter().flat_map(|target| &target.system))
        .collect();
    let modules = std::env::var("LOADEDMODULES").unwrap_or_default();
    let report = json!({
        "schema_version": 1,
        "easypp_version": env!("CARGO_PKG_VERSION"),
        "profile": opts.profile(),
        "linkage": if opts.shared { "shared" } else { "static" },
        "sanitizers": opts.sanitizers(),
        "target": opts.cross.as_ref().map_or_else(|| format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS), |_| cross::TRIPLE.to_owned()),
        "sysroot": opts.cross.as_ref().map(|target| target.sysroot.to_string_lossy()),
        "compilers": {
            "c": compiler(Path::new(toolchain::driver(opts, Lang::C))),
            "cpp": compiler(Path::new(toolchain::driver(opts, Lang::Cpp))),
            "cuda": project.cuda.as_ref().map(|cuda| compiler(&cuda.nvcc)),
        },
        "cuda_architecture": project.cuda.as_ref().and_then(|cuda| cuda.architecture()),
        "toolchain_flags": opts.cross.is_none().then(|| json!({
            "c": toolchain::compile_flags(Lang::C).collect::<Vec<_>>(),
            "cpp": toolchain::compile_flags(Lang::Cpp).collect::<Vec<_>>(),
            "link": toolchain::link_flags(),
        })),
        "loaded_modules": modules.split(':').filter(|module| !module.is_empty()).collect::<Vec<_>>(),
        "dependencies": dependencies.into_iter().map(|dep| dependency(dep, opts)).collect::<Vec<_>>(),
        "libraries": libraries,
        "programs": programs,
    });
    let path = opts.dir().join("build-report.json");
    let error = |error| format!("cannot write {}: {error}", path.display());
    let mut content = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?;
    content.push('\n');
    fs::create_dir_all(opts.dir()).map_err(error)?;
    generated::publish(&path, &content, true).map_err(error)?;
    ui::status("Wrote", &path.display().to_string());
    Ok(())
}

fn compiler(program: &Path) -> Value {
    let path = if program.components().count() > 1 {
        fs::canonicalize(program).ok()
    } else {
        program.to_str().and_then(process::find_in_path)
    };
    json!({
        "driver": program.to_string_lossy(),
        "path": path.as_ref().map(|path| path.to_string_lossy()),
        "version": output(Command::new(program).arg("--version")),
    })
}

fn dependency(dependency: &SysDep, opts: &Options) -> Value {
    let label = dependency.label();
    match dependency {
        SysDep::Pkg(name) if !kde::is_native(name) => {
            let (version, metadata) = system::package_metadata(name, opts.cross.as_ref());
            json!({
                "name": name,
                "label": label,
                "provider": if conan::provides(name) { "conan" } else { "pkg-config" },
                "version": version,
                "metadata": metadata,
            })
        }
        SysDep::Pkg(name) => {
            json!({"name": name, "label": label, "provider": "kde-cmake", "version": null})
        }
        SysDep::Lib { name, dir } => json!({
            "name": name, "label": label, "provider": "linker",
            "search_directory": dir.as_ref().map(|dir| dir.to_string_lossy()), "version": null,
        }),
        SysDep::OpenMp | SysDep::CudaRuntime => json!({
            "name": label, "label": label, "provider": "toolchain", "version": null,
        }),
    }
}

fn output(command: &mut Command) -> Option<String> {
    let output = command.output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    (output.status.success() && !text.trim().is_empty()).then(|| text.trim().to_owned())
}
