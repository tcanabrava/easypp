//! EasyBuild and Spack recipes that build the project from a source archive.
//!
//! The archive contains the CMake export, so a site needs neither easypp nor
//! its configuration. Dependencies are identified by where they are installed:
//! EasyBuild keeps the easyconfig and Spack a spec.json in every prefix.

use crate::{export, package};
use easypp_build::project::Project;
use easypp_core::{
    generated,
    layout::{self, is_hidden},
    process, project_config, ui,
};
use easypp_deps::system::{self, SysDep};
use flate2::{Compression, GzBuilder};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Recipe {
    EasyBuild,
    Spack,
}

/// Write the source archive and a recipe for each requested package manager.
pub fn write(
    project: &Project,
    recipes: &[Recipe],
    output_dir: &Path,
    shared: bool,
) -> Result<(), String> {
    let name = package::project_name(project);
    let version = project.version.as_deref().unwrap_or("0");
    let base = format!("{name}-{version}");
    let files = export::files(project, shared)?;
    let archive = source_archive(project, &files, output_dir, &base)?;
    let requirements = requirements(project);
    for recipe in recipes.iter().collect::<BTreeSet<_>>() {
        match recipe {
            Recipe::EasyBuild => {
                let dir = output_dir.join("easybuild");
                let recipe = easyconfig(project, &name, version, &requirements, &archive)?;
                let archive_name = format!("{base}{}.tar.gz", project.variant.suffix());
                put(&dir.join(archive_name), &archive.bytes)?;
                put(&dir.join(recipe.file), recipe.text.as_bytes())?;
                recipe.missing.report("EasyBuild");
            }
            Recipe::Spack => {
                let module = spack_module(&name);
                let namespace = format!("easypp_{}", module.trim_start_matches('_'));
                let repo = output_dir.join("spack/spack_repo").join(&namespace);
                let recipe = spack_package(project, &name, version, &requirements, &archive);
                put(
                    &repo.join("repo.yaml"),
                    format!("repo:\n  namespace: {namespace}\n  api: v2.0\n").as_bytes(),
                )?;
                let dir = repo.join("packages").join(module);
                put(&dir.join(format!("{base}.tar.gz")), &archive.bytes)?;
                put(&dir.join(recipe.file), recipe.text.as_bytes())?;
                recipe.missing.report("Spack");
            }
        }
    }
    Ok(())
}

fn put(path: &Path, contents: &[u8]) -> Result<(), String> {
    fs::create_dir_all(path.parent().unwrap())
        .and_then(|()| fs::write(path, contents))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    ui::status("Wrote", &path.display().to_string());
    Ok(())
}

struct Archive {
    bytes: Vec<u8>,
    sha256: String,
}

/// The archive depends only on file names, contents and the executable bit,
/// so an unchanged project keeps its checksum.
fn source_archive(
    project: &Project,
    export: &[(PathBuf, String)],
    output_dir: &Path,
    base: &str,
) -> Result<Archive, String> {
    let root = &project.root;
    let mut entries: BTreeMap<PathBuf, Option<&str>> = source_files(project, output_dir)?
        .into_iter()
        .map(|path| (path, None))
        .collect();
    for (path, contents) in export {
        entries.insert(path.clone(), Some(contents));
    }
    let bytes = (|| {
        let gzip = GzBuilder::new().write(Vec::new(), Compression::best());
        let mut tar = tar::Builder::new(gzip);
        for (path, contents) in &entries {
            let mut header = tar::Header::new_gnu();
            // Tar programs warn about files from 1970.
            header.set_mtime(315_532_800);
            let name = Path::new(base).join(path);
            let source = root.join(path);
            if let Some(contents) = contents {
                header.set_mode(0o644);
                header.set_size(contents.len() as u64);
                tar.append_data(&mut header, name, contents.as_bytes())?;
                continue;
            }
            let meta = source.symlink_metadata()?;
            if meta.is_symlink() {
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_mode(0o777);
                header.set_size(0);
                tar.append_link(&mut header, name, fs::read_link(&source)?)?;
            } else {
                use std::os::unix::fs::PermissionsExt;
                let executable = meta.permissions().mode() & 0o100 != 0;
                header.set_mode(if executable { 0o755 } else { 0o644 });
                header.set_size(meta.len());
                tar.append_data(&mut header, name, File::open(&source)?)?;
            }
        }
        tar.into_inner()?.finish()
    })()
    .map_err(|e: io::Error| format!("cannot write the source archive: {e}"))?;
    let sha256 = generated::digest_file(bytes.as_slice())
        .map_err(|e| format!("cannot hash the source archive: {e}"))?;
    Ok(Archive { bytes, sha256 })
}

/// Project files relative to the root. Hidden files such as .env can hold
/// secrets, and Git knows which files the project ignores.
fn source_files(project: &Project, output_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let root = &project.root;
    let output_dir = root.join(output_dir);
    let build = root.join("build");
    let managed = root.join(project_config::MANAGED_SOURCES);
    // CMake plans the generator again and compares the result, so it needs the
    // inputs of every job, also in a library that this build leaves out.
    let inputs: Vec<_> = (project.generator_export().into_iter())
        .flat_map(|export| &export.plan.jobs)
        .flat_map(|job| &job.inputs)
        .map(|input| root.join(input))
        .collect();
    let include = |path: &Path| {
        path != build
            && path != output_dir
            && !path.file_name().is_some_and(is_hidden)
            && (!project.excluded(path) || inputs.iter().any(|input| input.starts_with(path)))
    };
    let mut files = Vec::new();
    let mut visit = |path: PathBuf, kind: fs::FileType| {
        if kind.is_symlink() {
            check_link(root, &path)?;
        }
        if kind.is_file() || kind.is_symlink() {
            files.push(path.strip_prefix(root).unwrap().to_path_buf());
        }
        Ok(())
    };
    if let Some(tracked) = git_files(root) {
        for relative in tracked {
            let path = root.join(&relative);
            let wanted = relative
                .ancestors()
                .filter(|part| !part.as_os_str().is_empty())
                .all(|part| include(&root.join(part)));
            // A deleted file stays in the index until it is staged.
            if wanted && let Ok(meta) = path.symlink_metadata() {
                if meta.is_dir() {
                    // Git lists a submodule as a single entry.
                    package::walk(&path, &include, &mut visit)?;
                } else {
                    visit(path, meta.file_type())?;
                }
            }
        }
    } else {
        package::walk(root, &include, &mut visit)?;
    }
    if generated::directory_exists(&managed).unwrap_or(false) {
        let visible = |path: &Path| !path.file_name().is_some_and(is_hidden);
        package::walk(&managed, &visible, &mut visit)?;
    }
    Ok(files)
}

fn check_link(root: &Path, link: &Path) -> Result<(), String> {
    let target = fs::read_link(link).map_err(|e| format!("cannot read {}: {e}", link.display()))?;
    let mut depth = link.strip_prefix(root).unwrap().components().count() - 1;
    let inside = target.components().all(|part| match part {
        Component::Normal(_) => {
            depth += 1;
            true
        }
        Component::ParentDir if depth > 0 => {
            depth -= 1;
            true
        }
        Component::CurDir => true,
        _ => false,
    });
    if inside {
        Ok(())
    } else {
        Err(format!(
            "{} links outside the project, so the source archive would be incomplete. Replace the link with the files.",
            link.display()
        ))
    }
}

fn git_files(root: &Path) -> Option<Vec<PathBuf>> {
    use std::os::unix::ffi::OsStringExt;
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "--cached", "--others"])
        .arg("--exclude-standard")
        .output()
        .ok()?;
    let files: Vec<_> = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| PathBuf::from(std::ffi::OsString::from_vec(name.to_vec())))
        .collect();
    // A project below an ignored folder of another repository has no files.
    (output.status.success() && !files.is_empty()).then_some(files)
}

/// Something the project uses, with a file or folder of its installation.
struct Requirement {
    label: String,
    path: Option<PathBuf>,
    build_only: bool,
}

fn requirements(project: &Project) -> Vec<Requirement> {
    let mut found = BTreeMap::new();
    for dep in project.system_dependencies() {
        let path = match dep {
            SysDep::Pkg(name) => {
                let name = name.replace("::", "");
                system::package_metadata(&name, None).1.map(PathBuf::from)
            }
            // The C library.
            SysDep::Lib {
                name,
                dir: None,
                include_dir: None,
            } if matches!(name.as_str(), "m" | "dl" | "pthread" | "rt") => continue,
            SysDep::Lib {
                name,
                dir,
                include_dir,
            } => include_dir
                .clone()
                .or_else(|| dir.clone())
                .or_else(|| library_in_path(name)),
            SysDep::Component { include_dir, .. } => Some(include_dir.clone()),
            SysDep::CMake { package, .. } => cmake_package(package),
            SysDep::HipRuntime => process::find_in_path("hipcc"),
            SysDep::CudaRuntime => process::find_in_path("nvcc"),
            // The compiler supplies its OpenMP runtime.
            SysDep::OpenMp => continue,
        };
        found.insert(dep.label(), (path, false));
    }
    for (tool, path) in project.tools.iter() {
        found
            .entry(tool.name().to_owned())
            .or_insert_with(|| (Some(path.to_owned()), true));
    }
    let generators = project.codegen_inputs().flat_map(|inputs| &inputs.scripted);
    for input in generators {
        if let Some(name) = input.program() {
            found
                .entry(name.to_owned())
                .or_insert_with(|| (Some(name.into()), true));
        }
        let Some(name) = input.package() else {
            continue;
        };
        found.entry(name.to_owned()).or_insert_with(|| {
            let metadata = system::package_metadata(name, None).1;
            (metadata.map(PathBuf::from), true)
        });
    }
    if project.generator_export().is_some() {
        found.insert("python3".into(), (process::find_in_path("python3"), true));
    }
    found
        .into_iter()
        .map(|(label, (path, build_only))| Requirement {
            label,
            path,
            build_only,
        })
        .collect()
}

fn uses_pkg_config(project: &Project) -> bool {
    project
        .system_dependencies()
        .any(|dep| matches!(dep, SysDep::Pkg(_)))
}

fn path_entries(variable: &str) -> Vec<PathBuf> {
    std::env::var_os(variable)
        .map(|value| std::env::split_paths(&value).collect())
        .unwrap_or_default()
}

/// Modules put their libraries on LIBRARY_PATH, which the linker searches
/// by default.
fn library_in_path(name: &str) -> Option<PathBuf> {
    path_entries("LIBRARY_PATH")
        .into_iter()
        .flat_map(|dir| ["so", "a"].map(|ext| dir.join(format!("lib{name}.{ext}"))))
        .find(|path| path.is_file())
}

fn cmake_package(package: &str) -> Option<PathBuf> {
    path_entries("CMAKE_PREFIX_PATH")
        .into_iter()
        .chain(easybuild_roots().into_values())
        .flat_map(|prefix| {
            ["lib", "lib64", "share"].map(|dir| prefix.join(dir).join("cmake").join(package))
        })
        .find(|path| path.is_dir())
}

/// Requirements without a recipe, for the person who completes the file.
#[derive(Default)]
struct Missing(Vec<String>);

impl Missing {
    fn add(&mut self, requirement: &Requirement) {
        let kind = if requirement.build_only {
            " (build tool)"
        } else {
            ""
        };
        self.0.push(match &requirement.path {
            Some(path) => format!("{}{kind}, found in {}", requirement.label, path.display()),
            None => format!("{}{kind}", requirement.label),
        });
    }

    fn comments(&self, indent: &str) -> String {
        if self.0.is_empty() {
            return String::new();
        }
        let mut text = format!("{indent}# Add the packages that provide:\n");
        for label in &self.0 {
            let label = label.replace(char::is_control, "?");
            let _ = writeln!(text, "{indent}#   {label}");
        }
        text
    }

    fn report(&self, manager: &str) {
        if !self.0.is_empty() {
            ui::warn(&format!(
                "{manager} did not install these requirements, so add their packages to the recipe:\n  {}",
                self.0.join("\n  ")
            ));
        }
    }
}

struct Written {
    file: String,
    text: String,
    missing: Missing,
}

/// JSON strings are also Python string literals.
fn python(value: &str) -> String {
    serde_json::to_string(value).unwrap()
}

/// An installed EasyBuild package, read from its easyconfig.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Easyconfig {
    name: String,
    version: String,
    suffix: String,
    /// Name and version, or None for the SYSTEM toolchain.
    toolchain: Option<(String, String)>,
    class: String,
}

impl Easyconfig {
    fn parse(file_stem: &str, text: &str) -> Option<Self> {
        let value = |key: &str| {
            text.lines().find_map(|line| {
                let (name, value) = line.split_once('=')?;
                (name.trim_end() == key).then(|| value.trim())
            })
        };
        let name = quoted(value("name")?)?;
        let version = quoted(value("version")?)?;
        let toolchain = value("toolchain")?;
        let toolchain = if toolchain.starts_with('{') {
            let field = |key: &str| {
                let rest = ['\'', '"']
                    .iter()
                    .find_map(|q| toolchain.split_once(&format!("{q}{key}{q}")))?
                    .1;
                quoted(rest.trim_start().strip_prefix(':')?.trim_start())
            };
            let name = field("name")?;
            (!name.eq_ignore_ascii_case("system")).then_some((name, field("version")?))
        } else {
            None
        };
        // The suffix can contain templates. The file name has their values.
        let prefix = match &toolchain {
            Some((tc, tc_version)) => format!("{name}-{version}-{tc}-{tc_version}"),
            None => format!("{name}-{version}"),
        };
        Some(Self {
            suffix: file_stem.strip_prefix(&prefix)?.to_owned(),
            class: value("moduleclass").and_then(quoted).unwrap_or_default(),
            name,
            version,
            toolchain,
        })
    }

    fn dependency(&self) -> String {
        let toolchain = match &self.toolchain {
            Some((name, version)) => format!("({}, {})", python(name), python(version)),
            None => "SYSTEM".into(),
        };
        format!(
            "({}, {}, {}, {toolchain})",
            python(&self.name),
            python(&self.version),
            python(&self.suffix)
        )
    }
}

fn quoted(value: &str) -> Option<String> {
    let quote = value.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    let (text, _) = value[1..].split_once(quote)?;
    (!text.is_empty()).then(|| text.to_owned())
}

/// The prefix of every loaded EasyBuild module.
fn easybuild_roots() -> BTreeMap<String, PathBuf> {
    std::env::vars_os()
        .filter_map(|(key, root)| {
            let name = key.to_str()?.strip_prefix("EBROOT")?.to_owned();
            let root = PathBuf::from(root);
            root.is_absolute().then_some((name, root))
        })
        .collect()
}

/// The easyconfig that installed `root`, and its text.
fn installed_easyconfig(root: &Path) -> Option<(Easyconfig, String)> {
    let mut files: Vec<_> = fs::read_dir(root.join("easybuild"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "eb"))
        .collect();
    files.sort();
    files.iter().find_map(|path| {
        let text = fs::read_to_string(path).ok()?;
        let recipe = Easyconfig::parse(path.file_stem()?.to_str()?, &text)?;
        Some((recipe, text))
    })
}

/// A build tool from the loaded modules, or one that EasyBuild installed
/// beside them with the same compiler.
fn build_tool(
    name: &str,
    roots: &[PathBuf],
    loaded: &[(Easyconfig, String)],
) -> Option<Easyconfig> {
    let named = |recipe: &Easyconfig| recipe.name == name;
    if let Some((recipe, _)) = loaded.iter().find(|(recipe, _)| named(recipe)) {
        return Some(recipe.clone());
    }
    // Packages are installed in software/NAME/VERSION.
    let software: BTreeSet<_> = roots
        .iter()
        .filter_map(|root| root.parent()?.parent())
        .collect();
    software
        .into_iter()
        .flat_map(|dir| layout::sorted_entries(&dir.join(name)))
        .filter_map(|root| Some(installed_easyconfig(&root)?.0))
        .filter(named)
        .find(|recipe| {
            recipe.toolchain.as_ref().is_some_and(|(name, version)| {
                loaded
                    .iter()
                    .any(|(other, _)| other.name == *name && other.version == *version)
            })
        })
}

fn mentions(text: &str, name: &str) -> bool {
    text.contains(&format!("'{name}'")) || text.contains(&format!("\"{name}\""))
}

/// The loaded toolchain, or the one the dependencies were built with.
/// The text of its recipe names the packages it already contains.
fn toolchain(
    loaded: &[(Easyconfig, String)],
    dependencies: &BTreeSet<Easyconfig>,
) -> Result<Option<(String, String)>, String> {
    // foss names gompi, and GCC names GCCcore. Keep the outermost.
    let outermost = |found: Vec<&(Easyconfig, String)>| -> Vec<(String, String)> {
        found
            .iter()
            .filter(|(recipe, _)| {
                !found
                    .iter()
                    .any(|(other, text)| other.name != recipe.name && mentions(text, &recipe.name))
            })
            .map(|(recipe, _)| (recipe.name.clone(), recipe.version.clone()))
            .collect()
    };
    let class = |class: &str| {
        loaded
            .iter()
            .filter(|(recipe, _)| recipe.class == class)
            .collect::<Vec<_>>()
    };
    let compilers = class("compiler");
    let mut found = outermost(class("toolchain"));
    if found.is_empty() {
        // An MPI library can be loaded without the toolchain that names it.
        let combined: BTreeSet<_> = dependencies
            .iter()
            .filter_map(|recipe| recipe.toolchain.clone())
            .filter(|(name, _)| !compilers.iter().any(|(compiler, _)| compiler.name == *name))
            .collect();
        found = combined.into_iter().collect();
    }
    if found.is_empty() {
        found = outermost(compilers);
    }
    match found.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one.clone())),
        several => Err(format!(
            "the loaded modules use several toolchains ({}). Load the toolchain module for this recipe and run the command again.",
            several
                .iter()
                .map(|(name, version)| format!("{name}/{version}"))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn easyconfig(
    project: &Project,
    name: &str,
    version: &str,
    requirements: &[Requirement],
    archive: &Archive,
) -> Result<Written, String> {
    let roots: Vec<_> = easybuild_roots()
        .into_values()
        .filter_map(|root| root.canonicalize().ok())
        .collect();
    let mut loaded: Vec<_> = roots
        .iter()
        .filter_map(|root| installed_easyconfig(root))
        .collect();
    loaded.sort();
    loaded.dedup();
    let mut missing = Missing::default();
    let mut dependencies = BTreeSet::new();
    let mut build = BTreeSet::new();
    for requirement in requirements {
        let recipe = requirement
            .path
            .as_ref()
            .and_then(|path| path.canonicalize().ok())
            .and_then(|path| {
                let root = roots
                    .iter()
                    .filter(|root| path.starts_with(root))
                    .max_by_key(|root| root.components().count())?;
                installed_easyconfig(root)
            });
        match recipe {
            Some((recipe, _)) if requirement.build_only => {
                build.insert(recipe);
            }
            Some((recipe, _)) => {
                dependencies.insert(recipe);
            }
            None => missing.add(requirement),
        }
    }
    let toolchain = toolchain(&loaded, &dependencies)?;
    let contents = toolchain.as_ref().and_then(|(name, version)| {
        loaded
            .iter()
            .find(|(recipe, _)| recipe.name == *name && recipe.version == *version)
            .map(|(_, text)| text.as_str())
    });
    dependencies.retain(|dep| !contents.is_some_and(|text| mentions(text, &dep.name)));
    build.retain(|dep| !dependencies.contains(dep));
    let cmake = build_tool("CMake", &roots, &loaded);
    if cmake.is_none() {
        missing.add(&Requirement {
            label: "cmake 3.25 or newer".into(),
            path: process::find_in_path("cmake"),
            build_only: true,
        });
    }
    build.extend(cmake);
    if uses_pkg_config(project) {
        build.extend(build_tool("pkgconf", &roots, &loaded));
    }

    // Sites can install several variants, so EasyBuild names them differently.
    let suffix = project.variant.suffix();
    let (variant, sources) = if suffix.is_empty() {
        (String::new(), "SOURCE_TAR_GZ".into())
    } else {
        (
            format!("versionsuffix = {}\n", python(&suffix)),
            python(&format!("{name}-{version}{suffix}.tar.gz")),
        )
    };
    let description = match project.variant.options().as_str() {
        "" => format!("{name} {version}"),
        options => format!("{name} {version} with the options {options}"),
    };
    let (file, toolchain_text) = match &toolchain {
        Some((tc, tc_version)) => (
            format!("{name}-{version}-{tc}-{tc_version}{suffix}.eb"),
            format!(
                "{{'name': {}, 'version': {}}}",
                python(tc),
                python(tc_version)
            ),
        ),
        None => (format!("{name}-{version}{suffix}.eb"), "SYSTEM".into()),
    };
    let mut text = format!(
        "# Written by `easypp package --format easybuild`.\n\
         easyblock = 'CMakeMake'\n\n\
         name = {}\nversion = {}\n{variant}\n\
         # Describe the project before you publish this recipe.\n\
         homepage = ''\ndescription = {}\n\n\
         toolchain = {toolchain_text}\n\n\
         sources = [{sources}]\nchecksums = [{}]\n\n",
        python(name),
        python(version),
        python(&description),
        python(&archive.sha256),
    );
    if !project.modules.is_empty() {
        text.push_str(
            "# C++ modules need Ninja and a recent CMake.\n\
             # Add their modules to builddependencies.\ngenerator = 'Ninja'\n",
        );
    }
    for (key, recipes) in [
        ("builddependencies", &build),
        ("dependencies", &dependencies),
    ] {
        if !recipes.is_empty() {
            let _ = writeln!(text, "{key} = [");
            for recipe in recipes {
                let _ = writeln!(text, "    {},", recipe.dependency());
            }
            text.push_str("]\n");
        }
    }
    text.push_str(&missing.comments(""));
    text.push_str("\nsanity_check_paths = {\n    'files': [");
    let programs: Vec<_> = project
        .bins
        .iter()
        .map(|bin| python(&format!("bin/{}", bin.name)))
        .collect();
    text.push_str(&programs.join(", "));
    text.push_str("],\n    'dirs': [");
    if !package::libraries(project).is_empty() {
        text.push_str("'include', 'lib'");
    }
    let _ = write!(
        text,
        "],\n}}\n\nmoduleclass = '{}'\n",
        if programs.is_empty() { "lib" } else { "tools" }
    );
    Ok(Written {
        file,
        text,
        missing,
    })
}

/// Spack names use lowercase letters, digits and dashes.
fn spack_name(name: &str) -> String {
    let name = name.to_ascii_lowercase().replace('_', "-");
    let parts: Vec<_> = name.split('-').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        "project".into()
    } else {
        parts.join("-")
    }
}

/// The package's folder is a Python module.
fn spack_module(name: &str) -> String {
    let module = spack_name(name).replace('-', "_");
    if module.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{module}")
    } else {
        module
    }
}

fn spack_class(name: &str) -> String {
    let class: String = spack_name(name)
        .split('-')
        .map(|part| part[..1].to_ascii_uppercase() + &part[1..])
        .collect();
    if class.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{class}")
    } else {
        class
    }
}

/// Name and version of the Spack package that installed `path`.
fn installed_spec(path: &Path) -> Option<(String, String)> {
    let path = path.canonicalize().ok()?;
    let record = path
        .ancestors()
        .map(|dir| dir.join(".spack/spec.json"))
        .find(|file| file.is_file())?;
    let record: serde_json::Value = serde_json::from_slice(&fs::read(record).ok()?).ok()?;
    // The first node is the installed package. Its dependencies follow.
    let node = record["spec"]["nodes"].get(0)?;
    Some((
        node["name"].as_str()?.to_owned(),
        node["version"].as_str()?.to_owned(),
    ))
}

/// The specs a user asked for, from the lockfile beside the environment's view.
fn requested_specs(path: &Path) -> Vec<String> {
    let Some(environment) = path
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == ".spack-env"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("SPACK_ENV").map(PathBuf::from))
    else {
        return Vec::new();
    };
    let lock = fs::read(environment.join("spack.lock"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    lock.iter()
        .flat_map(|lock| lock["roots"].as_array().into_iter().flatten())
        .filter_map(|root| root["spec"].as_str().map(str::to_owned))
        .collect()
}

fn spec_name(spec: &str) -> &str {
    let end = spec
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(spec.len());
    &spec[..end]
}

fn spack_package(
    project: &Project,
    name: &str,
    version: &str,
    requirements: &[Requirement],
    archive: &Archive,
) -> Written {
    let mut missing = Missing::default();
    // Spec to whether only the build needs it, and the version used here.
    let mut specs: BTreeMap<String, (bool, String)> = BTreeMap::new();
    for requirement in requirements {
        let Some(path) = &requirement.path else {
            missing.add(requirement);
            continue;
        };
        let Some((package, used)) = installed_spec(path) else {
            missing.add(requirement);
            continue;
        };
        // Keep the variants and versions that the project asked for.
        let spec = requested_specs(path)
            .into_iter()
            .find(|spec| spec_name(spec) == package)
            .unwrap_or(package);
        let entry = specs.entry(spec).or_insert((true, used));
        entry.0 &= requirement.build_only;
    }
    let mut text = format!(
        "# Written by `easypp package --format spack` for Spack 1.0 or newer.\n\
         from pathlib import Path\n\n\
         from spack_repo.builtin.build_systems.cmake import CMakePackage\n\n\
         from spack.package import *\n\n\n\
         class {}(CMakePackage):\n    \
         \"\"\"{name} {version}{}\"\"\"\n\n    \
         # Replace this with the address of a release before you publish the recipe.\n    \
         url = (Path(__file__).parent / {}).as_uri()\n\n    \
         version({}, sha256={})\n\n",
        spack_class(name),
        match project.variant.options().as_str() {
            "" => String::new(),
            options => format!(" with the options {options}"),
        },
        python(&format!("{name}-{version}.tar.gz")),
        python(version),
        python(&archive.sha256),
    );
    if !project.modules.is_empty() {
        text.push_str("    generator(\"ninja\")\n\n");
    }
    for language in ["c", "cxx"] {
        let _ = writeln!(text, "    depends_on(\"{language}\", type=\"build\")");
    }
    text.push_str("    depends_on(\"cmake@3.25:\", type=\"build\")\n");
    if uses_pkg_config(project) {
        text.push_str("    depends_on(\"pkgconfig\", type=\"build\")\n");
    }
    for (spec, (build_only, used)) in &specs {
        let kind = if *build_only { ", type=\"build\"" } else { "" };
        let used = used.replace(char::is_control, "?");
        let _ = writeln!(
            text,
            "    depends_on({}{kind})  # used here: {used}",
            python(spec)
        );
    }
    text.push_str(&missing.comments("    "));
    Written {
        file: "package.py".into(),
        text,
        missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(stem: &str, text: &str) -> (Easyconfig, String) {
        (Easyconfig::parse(stem, text).unwrap(), text.to_owned())
    }

    #[test]
    fn reads_installed_easyconfigs() {
        let (fftw, _) = recipe(
            "FFTW-3.3.10-GCC-13.2.0-CUDA-12.6.0",
            "name = 'FFTW'\nversion = '3.3.10'\nversionsuffix = '-CUDA-%(cudaver)s'\n\
             toolchain = {'name': 'GCC', 'version': '13.2.0'}\nmoduleclass = 'numlib'\n",
        );
        assert_eq!(
            fftw.dependency(),
            r#"("FFTW", "3.3.10", "-CUDA-12.6.0", ("GCC", "13.2.0"))"#
        );
        let (cuda, _) = recipe(
            "CUDA-12.6.0",
            "name = \"CUDA\"\nversion = \"12.6.0\"\ntoolchain = SYSTEM\n",
        );
        assert_eq!(cuda.dependency(), r#"("CUDA", "12.6.0", "", SYSTEM)"#);
        assert_eq!(Easyconfig::parse("x-1", "name = local_name\n"), None);
    }

    #[test]
    fn selects_the_outermost_toolchain() {
        let gcccore = recipe(
            "GCCcore-13.2.0",
            "name = 'GCCcore'\nversion = '13.2.0'\ntoolchain = SYSTEM\nmoduleclass = 'compiler'\n",
        );
        let gcc = recipe(
            "GCC-13.2.0",
            "name = 'GCC'\nversion = '13.2.0'\ntoolchain = SYSTEM\n\
             dependencies = [('GCCcore', version)]\nmoduleclass = 'compiler'\n",
        );
        let gompi = recipe(
            "gompi-2023b",
            "name = 'gompi'\nversion = '2023b'\ntoolchain = SYSTEM\n\
             dependencies = [('GCC', '13.2.0'), ('OpenMPI', '4.1.6')]\nmoduleclass = 'toolchain'\n",
        );
        let hdf5 = |toolchain: &str| {
            recipe(
                &format!("HDF5-1.14.3-{toolchain}-2023b"),
                &format!(
                    "name = 'HDF5'\nversion = '1.14.3'\n\
                     toolchain = {{'name': '{toolchain}', 'version': '2023b'}}\n"
                ),
            )
            .0
        };
        let name = |loaded: &[(Easyconfig, String)], deps: &[Easyconfig]| {
            toolchain(loaded, &deps.iter().cloned().collect())
                .map(|found| found.map(|(name, version)| format!("{name}/{version}")))
        };
        assert_eq!(name(&[], &[]), Ok(None));
        let compilers = [gcccore, gcc];
        assert_eq!(name(&compilers, &[]).unwrap().unwrap(), "GCC/13.2.0");
        let mut loaded = compilers.to_vec();
        loaded.push(gompi);
        assert_eq!(name(&loaded, &[]).unwrap().unwrap(), "gompi/2023b");
        assert_eq!(
            name(&compilers, &[hdf5("gompi")]).unwrap().unwrap(),
            "gompi/2023b"
        );
        let error = name(&compilers, &[hdf5("gompi"), hdf5("iimpi")]).unwrap_err();
        assert!(error.contains("gompi/2023b, iimpi/2023b"), "{error}");
    }

    #[test]
    fn follows_spack_naming_rules() {
        for (project, name, module, class) in [
            ("My_App", "my-app", "my_app", "MyApp"),
            ("3d__viewer", "3d-viewer", "_3d_viewer", "_3dViewer"),
            ("_", "project", "project", "Project"),
        ] {
            assert_eq!(spack_name(project), name);
            assert_eq!(spack_module(project), module);
            assert_eq!(spack_class(project), class);
        }
        assert_eq!(spec_name("hdf5@1.14+mpi %gcc"), "hdf5");
        assert_eq!(spec_name("zlib"), "zlib");
    }

    #[test]
    fn archive_links_stay_in_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src/bin")).unwrap();
        for (name, target, accepted) in [
            ("inside", "../../data/x", true),
            ("outside", "../../../x", false),
            ("absolute", "/etc/hosts", false),
        ] {
            let link = root.join("src/bin").join(name);
            std::os::unix::fs::symlink(target, &link).unwrap();
            assert_eq!(check_link(root, &link).is_ok(), accepted, "{name}");
        }
    }
}
