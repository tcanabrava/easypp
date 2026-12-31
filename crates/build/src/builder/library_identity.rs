//! Compare the library identities recorded by the native linker and the SDK.
//! Never execute the binaries or interpret their ABI names as package releases.

mod darwin;
pub use darwin::MachOPaths;
mod windows;

use super::shared::Format;
use easypp_core::generated;
use easypp_deps::system::{SysDep, sdk_library_dirs};
use object::{Endianness, FileKind, ReadCache, elf, read::elf::FileHeader};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
enum Names {
    Imports,
    Identity,
}

pub(super) fn check(output: &Path, deps: &[SysDep], search: &[PathBuf]) -> Result<(), String> {
    let mut libraries = deps
        .iter()
        .filter_map(|dep| {
            let (name, include) = match dep {
                SysDep::Lib {
                    name,
                    include_dir: Some(dir),
                    ..
                }
                | SysDep::Component {
                    library: Some(name),
                    include_dir: dir,
                    ..
                } => (name, dir),
                _ => return None,
            };
            if !include.ends_with("include") {
                return None;
            }
            Some((name, include.parent()?))
        })
        .peekable();
    if libraries.peek().is_none() {
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    let file = generated::open_generated(output);
    #[cfg(not(target_os = "linux"))]
    let file = generated::open_regular(output);
    let file = file.map_err(|error| format!("cannot inspect {}: {error}", output.display()))?;
    let Some((format, needed)) = inspect(file, Names::Imports)
        .map_err(|error| format!("cannot read dependencies of {}: {error}", output.display()))?
    else {
        return Ok(());
    };

    for (name, prefix) in libraries {
        let Some(selected) = unique(needed.iter().filter(|entry| format.matches(name, entry)))
        else {
            continue;
        };
        let dirs = sdk_library_dirs(prefix, search);
        let expected = match format {
            Format::Pe => windows::reference(prefix, dirs, name),
            Format::Elf | Format::MachO => {
                let suffix = if format == Format::Elf { "so" } else { "dylib" };
                let stem = format!("lib{name}.{suffix}");
                let paths = dirs.map(|dir| dir.join(&stem));
                unique_file(paths).and_then(|path| identity(&path, format))
            }
        };
        if let Some(expected) = expected
            && format.matches(name, &expected)
            && *selected != expected
        {
            return Err(format!(
                "Shared library mismatch in {}. The SDK at {} supplies {expected}, but the linker selected {selected}. Check the include and library search paths.",
                output.display(),
                prefix.display()
            ));
        }
    }
    Ok(())
}

impl Format {
    fn matches(self, name: &str, entry: &str) -> bool {
        match self {
            Self::Elf => entry.starts_with(&format!("lib{name}.so.")),
            Self::MachO => entry
                .strip_suffix(".dylib")
                .and_then(|stem| stem.strip_prefix(&format!("lib{name}")))
                .is_some_and(version_suffix),
            Self::Pe => windows::matches(name, entry),
        }
    }
}

fn version_suffix(suffix: &str) -> bool {
    suffix.strip_prefix(['.', '-']).is_some_and(|version| {
        version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
    })
}

// Universal binaries can repeat an identity. Multiple distinct answers are ambiguous.
fn unique<T: Eq>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.all(|value| value == first).then_some(first)
}

fn unique_file(paths: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    unique(paths.filter_map(|path| path.canonicalize().ok()))
}

fn identity(path: &Path, format: Format) -> Option<String> {
    let file = generated::open_regular(path).ok()?;
    let (actual, names) = inspect(file, Names::Identity).ok()??;
    if actual != format {
        return None;
    }
    unique(names.into_iter())
}

/// The DLLs that programs need beside them.
#[derive(Default)]
pub struct RuntimeDlls {
    pub files: Vec<PathBuf>,
    /// Imports that neither Windows nor the SDK provides.
    pub warnings: Vec<String>,
}

/// Follow PE imports using each binary's ordered SDK and compiler directories.
/// Project DLLs are already installed. Leave Windows system DLLs to the OS.
pub fn runtime_dlls(binaries: &[(PathBuf, Vec<PathBuf>)]) -> Result<Vec<PathBuf>, String> {
    let system = std::env::var_os("SystemRoot").map(|dir| PathBuf::from(dir).join("System32"));
    let dlls = follow_imports(binaries, |name| {
        system.as_ref().is_some_and(|dir| dir.join(name).is_file())
    })?;
    for warning in &dlls.warnings {
        easypp_core::ui::warn(warning);
    }
    Ok(dlls.files)
}

/// The same for programs built on another system. There is no Windows to ask
/// for its DLLs, but MinGW-w64 has an import library for each of them.
pub fn cross_runtime_dlls(
    binaries: &[(PathBuf, Vec<PathBuf>)],
    sdk_libs: &Path,
) -> Result<RuntimeDlls, String> {
    let mut known = HashMap::new();
    follow_imports(binaries, |name| {
        *known
            .entry(name.to_owned())
            .or_insert_with(|| windows::has_system_import_library(sdk_libs, name))
    })
}

/// The names of the DLLs that a PE file imports, in lower case.
pub fn dll_imports(path: &Path) -> Result<Vec<String>, String> {
    let image = windows::Image::read(path)
        .map_err(|e| format!("cannot inspect {}: {e}", path.display()))?;
    Ok(image.imports.into_iter().map(|dep| dep.name).collect())
}

/// Windows ignores the case of file names. SDKs on other systems keep names
/// such as Qt6Core.dll in folders that do not.
#[derive(Default)]
struct DllFolders(HashMap<PathBuf, HashMap<String, PathBuf>>);

impl DllFolders {
    fn find(&mut self, dir: &Path, name: &str) -> Option<PathBuf> {
        let exact = dir.join(name);
        if exact.is_file() {
            return Some(exact);
        }
        if cfg!(windows) {
            return None;
        }
        let files = self.0.entry(dir.to_owned()).or_insert_with(|| {
            let mut paths: Vec<_> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .collect();
            // Choose the same file every time if two names differ only in case.
            paths.sort_unstable_by(|a, b| b.cmp(a));
            paths
                .into_iter()
                .filter_map(|path| {
                    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
                    Some((name, path))
                })
                .collect()
        });
        files.get(name).filter(|path| path.is_file()).cloned()
    }
}

fn follow_imports(
    binaries: &[(PathBuf, Vec<PathBuf>)],
    mut is_system: impl FnMut(&str) -> bool,
) -> Result<RuntimeDlls, String> {
    let mut project = HashMap::new();
    let mut pending = Vec::new();
    for (path, search) in binaries {
        if let Some(name) = path.file_name() {
            project.insert(name.to_ascii_lowercase(), path.clone());
        }
        pending.push((path.clone(), search, false));
    }
    // Two programs can load the same DLL but resolve its imports through
    // different SDKs. Only the installed filenames are shared globally.
    let mut images = HashMap::new();
    let mut load = |path: &Path| {
        images
            .entry(path.to_owned())
            .or_insert_with(|| windows::Image::read(path).map(Rc::new))
            .clone()
    };
    let mut warned = HashSet::new();
    let mut visited = HashSet::new();
    let mut selected = HashMap::new();
    let mut folders = DllFolders::default();
    let mut result = RuntimeDlls::default();
    while let Some((path, search, external)) = pending.pop() {
        let importer =
            load(&path).map_err(|e| format!("cannot inspect {}: {e}", path.display()))?;
        for dep in &importer.imports {
            let name = dep.name.as_str();
            if !name.ends_with(".dll")
                || name.contains(['/', '\\', ':'])
                || name.starts_with("api-ms-")
                || name.starts_with("ext-ms-")
                || is_system(name)
            {
                continue;
            }
            // An SDK may ship private dependencies beside its DLL. Never
            // pick up stale files beside project outputs in the build tree.
            let key = OsStr::new(name);
            let local = project.get(key);
            let sibling = external
                .then(|| folders.find(path.parent()?, name))
                .flatten();
            let mut candidates = sibling.into_iter().chain(local.cloned()).chain(
                search
                    .iter()
                    .filter(|_| local.is_none())
                    .filter_map(|dir| folders.find(dir, name)),
            );
            let mut rejected = Vec::new();
            let dll = candidates.find(|candidate| {
                match load(candidate).and_then(|image| image.check(&importer, dep)) {
                    Ok(()) => true,
                    Err(reason) => {
                        rejected.push(format!("{} ({reason})", candidate.display()));
                        false
                    }
                }
            });
            let Some(dll) = dll else {
                if !rejected.is_empty() {
                    return Err(format!(
                        "{} imports {name}, but no compatible DLL was found: {}",
                        path.display(),
                        rejected.join(", ")
                    ));
                }
                if warned.insert((search, key.to_owned())) {
                    result.warnings.push(format!(
                        "{} imports {name}, which was not found in the SDK or compiler directories",
                        path.display()
                    ));
                }
                continue;
            };
            // Validate every importer, even when a previous importer used
            // this path. Only traversal of the candidate's own imports is shared.
            if local == Some(&dll) || !visited.insert((search, dll.clone())) {
                continue;
            }
            if let Some(previous) = local.or_else(|| selected.get(key)) {
                let digest = |p: &Path| {
                    generated::digest(p).map_err(|e| format!("cannot compare {}: {e}", p.display()))
                };
                if previous != &dll && digest(previous)? != digest(&dll)? {
                    return Err(format!(
                        "{} and {} have different contents and would both install as {}",
                        previous.display(),
                        dll.display(),
                        Path::new("bin").join(name).display()
                    ));
                }
            } else {
                selected.insert(key.to_owned(), dll.clone());
                result.files.push(dll.clone());
            }
            pending.push((dll, search, true));
        }
    }
    Ok(result)
}

fn inspect(file: File, names: Names) -> object::Result<Option<(Format, Vec<String>)>> {
    let data = ReadCache::new(file);
    let tag = if names == Names::Imports {
        elf::DT_NEEDED
    } else {
        elf::DT_SONAME
    };
    Ok(Some(match FileKind::parse(&data) {
        Ok(FileKind::Elf32) => (
            Format::Elf,
            entries::<elf::FileHeader32<Endianness>>(&data, tag)?,
        ),
        Ok(FileKind::Elf64) => (
            Format::Elf,
            entries::<elf::FileHeader64<Endianness>>(&data, tag)?,
        ),
        Ok(
            kind @ (FileKind::MachO32
            | FileKind::MachO64
            | FileKind::MachOFat32
            | FileKind::MachOFat64),
        ) => (Format::MachO, darwin::entries(&data, kind, names)?),
        Ok(FileKind::Pe32) => (
            Format::Pe,
            windows::entries::<object::pe::ImageNtHeaders32>(&data, names)?,
        ),
        Ok(FileKind::Pe64) => (
            Format::Pe,
            windows::entries::<object::pe::ImageNtHeaders64>(&data, names)?,
        ),
        _ => return Ok(None),
    }))
}

fn entries<Elf: FileHeader>(data: &ReadCache<File>, tag: i64) -> object::Result<Vec<String>> {
    let header = Elf::parse(data)?;
    let endian = header.endian()?;
    let sections = header.sections(endian, data)?;
    let dynamic = sections.dynamic_table(endian, data)?;
    let mut names = Vec::new();
    for entry in &dynamic {
        if entry.tag == tag
            && let Ok(name) = std::str::from_utf8(dynamic.string(entry)?)
        {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

#[cfg(all(test, target_os = "linux", not(miri)))]
mod tests;
