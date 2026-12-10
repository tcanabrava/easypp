//! Compiler commands and incremental compilation of sources, modules, and header units.

use super::{Job, SANITIZE, bmi_path, depfile_path, object_path, path_str, run_jobs, up_to_date};
use crate::project::Project;
use easypp_core::{
    depfile, generated, layout::LIBS_DIR, options::Options, process, source::Lang, toolchain,
};
use easypp_deps::grammar;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

pub const WARNINGS: [&str; 4] = ["-Wall", "-Wextra", "-pedantic", "-Werror"];

const C_STD: &str = "-std=c17";
pub const CPP_STD: &str = "-std=c++23";

pub(super) fn header_unit(
    project: &Project,
    opts: &Options,
    src: &Path,
    flags: &[String],
    header: &crate::modules::HeaderUnit,
) -> (PathBuf, Vec<String>) {
    let mut cmd = compile_flags(project, opts, src, flags);
    let mut search = cmd.clone();
    let language = if header.quoted {
        let parent = src.parent().unwrap();
        if parent.join(&header.name).is_file() {
            search.extend(["-iquote".into(), path_str(parent)]);
        }
        "c++-user-header"
    } else {
        "c++-system-header"
    };
    search.extend(["-x".into(), language.into()]);
    let input = if let Some(path) = project.modules.resolve_header(search.clone(), &header.name) {
        cmd.extend(["-x".into(), "c++-header".into(), "-fmodule-header".into()]);
        path_str(&path)
    } else {
        // Let the precompile command report the compiler's full diagnostic.
        cmd = search;
        header.name.clone()
    };
    cmd.push("--precompile".into());

    // Clang identifies header units by their underlying header. Importers
    // with the same compiler context must refer to the same PCM.
    let mut hash = DefaultHasher::new();
    (&cmd, &input).hash(&mut hash);
    let output = opts
        .dir()
        .join("obj/header-units")
        .join(format!("{:016x}.pcm", hash.finish()));
    let depfile = depfile_path(&output);
    cmd.extend([
        "-MD".into(),
        "-MF".into(),
        path_str(&depfile),
        "-MT".into(),
        path_str(&output),
        "-o".into(),
        path_str(&output),
        "--".into(),
        input,
    ]);
    (output, cmd)
}

/// A compiler replacement can invalidate every PCM, even when its source
/// files and flags did not change or the replacement's timestamp is older.
fn module_compiler_stamp(opts: &Options) -> Result<PathBuf, String> {
    let path = opts.dir().join("module-compiler");
    let identity = process::program_identity(toolchain::host(Lang::Cpp));
    generated::write_if_changed(&path, &identity)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

pub(super) fn compile_header_units<'a>(
    project: &Project,
    opts: &Options,
    units: impl Iterator<Item = (&'a Path, &'a [String])>,
) -> Result<(), String> {
    let mut seen = HashSet::new();
    let mut jobs = Vec::new();
    let mut compiler = None;
    for (src, flags) in units {
        for header in project.modules.headers(src) {
            if compiler.is_none() {
                compiler = Some(module_compiler_stamp(opts)?);
            }
            let (output, cmd) = header_unit(project, opts, src, flags, header);
            let depfile = depfile_path(&output);
            if seen.insert(output.clone())
                && !fs::read_to_string(&depfile).ok().is_some_and(|text| {
                    let mut inputs = depfile::paths(&text);
                    inputs.extend(compiler.iter().cloned());
                    up_to_date(&output, &cmd, &inputs)
                })
            {
                jobs.push(Job {
                    verb: "Precompiling",
                    label: format!("header unit {} for {}", header.name, src.display()),
                    output,
                    additional_outputs: vec![depfile],
                    cmd,
                    compiler: true,
                });
            }
        }
    }
    run_jobs(jobs, opts, project)
}

pub(super) fn compile_units<'a>(
    project: &Project,
    opts: &Options,
    units: impl Iterator<Item = (&'a Path, &'a [String])>,
) -> Result<(), String> {
    // A provider emits its object and BMI together. Each wave waits for the
    // previous one before checking timestamps, so rebuilt BMIs invalidate users.
    let mut waves = BTreeMap::<usize, Vec<(&Path, &[String])>>::new();
    for (src, cflags) in units {
        let depth = project.modules.plan(src).map_or(0, |plan| plan.depth);
        waves.entry(depth).or_default().push((src, cflags));
    }
    let compiler = (!project.modules.is_empty())
        .then(|| module_compiler_stamp(opts))
        .transpose()?;
    for units in waves.into_values() {
        compile_header_units(project, opts, units.iter().copied())?;
        let jobs =
            units
                .into_iter()
                .filter_map(|(src, cflags)| {
                    let obj = object_path(opts, src);
                    let cmd = compile_command(project, opts, src, &obj, cflags);
                    let depfile = depfile_path(&obj);
                    let bmi = project.modules.provides(src).then(|| bmi_path(opts, src));
                    let fresh =
                        bmi.as_ref().is_none_or(|path| path.is_file())
                            && depfile_inputs(&depfile, &project.root).is_some_and(|mut inputs| {
                                if let Some(plan) = project.modules.plan(src) {
                                    inputs.extend(compiler.iter().cloned());
                                    inputs.extend(plan.imports.iter().map(|name| {
                                        bmi_path(opts, project.modules.provider(name))
                                    }));
                                }
                                inputs.extend(project.modules.headers(src).map(|header| {
                                    header_unit(project, opts, src, cflags, header).0
                                }));
                                up_to_date(&obj, &cmd, &inputs)
                            });
                    (!fresh).then(|| Job {
                        verb: "Compiling",
                        label: src.display().to_string(),
                        output: obj,
                        additional_outputs: std::iter::once(depfile).chain(bmi).collect(),
                        cmd,
                        compiler: true,
                    })
                })
                .collect();
        run_jobs(jobs, opts, project)?;
    }

    Ok(())
}

/// The `-I` flag every compilation gets: only `src/libs`, so a library's
/// header is always included as `"mylib/header.hpp"`. (A library's own
/// headers can also be included as `"header.hpp"`: quoted includes are looked
/// up next to the including file first.)
pub(super) fn base_includes() -> Vec<String> {
    vec![format!("-I{}", LIBS_DIR)]
}

fn compile_flags(
    project: &Project,
    opts: &Options,
    src: &Path,
    system_cflags: &[String],
) -> Vec<String> {
    let mut flags = source_flags(opts, src, &project.system_includes, system_cflags);
    if Lang::of(src) == Some(Lang::Cuda) {
        let cuda = project.cuda.as_ref().expect("discovered CUDA toolkit");
        flags[0] = path_str(&cuda.nvcc);
        flags.extend(cuda.architecture_flag());
    }
    if project.modules.is_standard_source(src) {
        flags.push("-w".into());
    }
    if src.starts_with(opts.dir().join("gen")) && Lang::of(src) == Some(Lang::C) {
        flags.push("-Wno-overlength-strings".into());
    }
    flags
}

pub(crate) fn source_flags(
    opts: &Options,
    src: &Path,
    system_includes: &[PathBuf],
    system_cflags: &[String],
) -> Vec<String> {
    let lang = Lang::of(src).expect("only sources are compiled");
    // Third-party code is not the student's: the GNU dialect (it often relies on
    // extensions) and no warnings, so it can never break a -Werror build.
    let third_party = src.starts_with("src/thirdparty");
    let generated_grammar = src.starts_with(opts.dir().join("gen"))
        && src
            .parent()
            .is_some_and(|parent| parent.ends_with("grammar"));
    let std = match (lang, third_party) {
        (Lang::C, false) => C_STD,
        (Lang::Cpp, false) => CPP_STD,
        (Lang::C, true) => "-std=gnu17",
        (Lang::Cpp, true) => "-std=gnu++23",
        (Lang::Cuda, _) => "-std=c++20",
    };
    let mut cmd: Vec<String> = vec![toolchain::driver(opts, lang).into(), std.into()];
    if let Some(target) = &opts.cross {
        cmd.extend(target.flags());
    }
    if opts.shared {
        cmd.push("-fPIC".into());
    }
    if third_party {
        cmd.push("-w".into());
    } else if lang == Lang::Cuda {
        // nvcc's generated host source uses GNU line markers.
        cmd.push(crate::cuda::HOST_WARNINGS.into());
    } else {
        cmd.extend(WARNINGS.map(String::from));
    }
    if generated_grammar {
        cmd.extend(grammar::C_FLAGS.iter().map(|flag| (*flag).to_owned()));
    }
    if opts.release {
        cmd.extend(["-O2".into(), "-DNDEBUG".into()]);
    } else {
        cmd.extend(["-O0".into(), "-g".into()]);
    }
    if lang == Lang::Cuda {
        cmd.extend([
            "--forward-unknown-to-host-compiler".into(),
            "--relocatable-device-code=true".into(),
        ]);
    } else if opts.sanitizers() {
        cmd.extend(SANITIZE.map(String::from));
    }
    cmd.extend(base_includes());
    for dir in system_includes {
        cmd.extend(["-isystem".into(), path_str(dir)]);
    }
    cmd.extend(system_cflags.iter().cloned());
    if opts.cross.is_none() && lang != Lang::Cuda {
        cmd.extend(toolchain::compile_flags(lang).cloned());
    }
    cmd
}

pub(super) fn compile_command(
    project: &Project,
    opts: &Options,
    src: &Path,
    obj: &Path,
    cflags: &[String],
) -> Vec<String> {
    let mut cmd = compile_flags(project, opts, src, cflags);
    if project.modules.headers(src).next().is_some() {
        cmd.push("-Wno-experimental-header-units".into());
    }
    for header in project.modules.headers(src) {
        let (path, _) = header_unit(project, opts, src, cflags, header);
        cmd.push(format!("-fmodule-file={}", path.display()));
    }
    if project.modules.provides(src) {
        cmd.extend([
            "-x".into(),
            "c++-module".into(),
            format!("-fmodule-output={}", bmi_path(opts, src).display()),
        ]);
    }
    if let Some(plan) = project.modules.plan(src) {
        for name in &plan.imports {
            cmd.push(format!(
                "-fmodule-file={name}={}",
                bmi_path(opts, project.modules.provider(name)).display()
            ));
        }
    }
    cmd.extend([
        // -MD, not -MMD: -MMD leaves out headers found through -isystem, so
        // editing a src/thirdparty header would not rebuild its users.
        "-MD".into(),
        "-MP".into(),
        "-MF".into(),
        path_str(&depfile_path(obj)),
    ]);
    cmd.extend(["-c".into(), path_str(src), "-o".into(), path_str(obj)]);
    cmd
}

/// Parses a Makefile-style depfile written by `clang -MD -MP`.
fn depfile_inputs(path: &Path, root: &Path) -> Option<Vec<PathBuf>> {
    let text = fs::read_to_string(path).ok()?;
    let mut paths = depfile::paths(&text);
    // Skip the compiler's absolute system header paths on ordinary builds.
    paths.retain(|path| path.is_relative() || path.starts_with(root));
    Some(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn keeps_relative_and_absolute_project_headers() {
        let dir = tempfile::tempdir().unwrap();
        let dep = dir.path().join("a.d");
        let project_header = dir.path().join("src/settings.hpp");
        fs::write(
            &dep,
            format!(
                "obj/a.o: src/a.cpp {} /usr/include/cstdio\n",
                project_header.display()
            ),
        )
        .unwrap();
        let inputs = depfile_inputs(&dep, dir.path()).unwrap();
        assert_eq!(inputs, [PathBuf::from("src/a.cpp"), project_header]);
    }
}
