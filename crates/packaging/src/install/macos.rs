//! Make private SDK dylibs relocatable before the folder installer records
//! digests. Only temporary copies are ever changed or signed.

use easypp_build::builder::MachOPaths;
use easypp_core::ui;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

// Keep the same order as builder::link for this output only.
pub(super) fn search_dirs(global: &[String], target: &[String]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for flags in [global, target] {
        let expanded = easypp_core::toolchain::expanded_link_flags(flags);
        dirs.extend(easypp_deps::system::library_search_dirs(&expanded).map(Path::to_owned));
    }
    dirs
}

fn system(path: &Path) -> bool {
    path.starts_with("/usr/lib")
        || path.starts_with("/System")
        || path.starts_with("/Library/Apple")
}

fn expand(path: &Path, loader: &Path, bin: &Path) -> PathBuf {
    if let Ok(tail) = path.strip_prefix("@loader_path") {
        loader.join(tail)
    } else if let Ok(tail) = path.strip_prefix("@executable_path") {
        bin.join(tail)
    } else {
        path.to_owned()
    }
}

fn resolve(
    import: &Path,
    loader: &Path,
    bin: &Path,
    rpaths: &[PathBuf],
    search: &[PathBuf],
) -> Result<Option<PathBuf>, String> {
    let Ok(tail) = import.strip_prefix("@rpath") else {
        let path = expand(import, loader, bin);
        return Ok(path.is_file().then_some(path));
    };
    let dirs = rpaths
        .iter()
        .chain(search)
        .map(PathBuf::as_path)
        .chain([loader]);
    for dir in dirs {
        let path = dir.join(tail);
        if path.is_file() {
            return Ok(Some(path));
        }
        // Some SDKs only ship the linker filename. Require its embedded
        // install name to match before using it as a versioned runtime file.
        let mut stem = path.with_extension("");
        while stem
            .extension()
            .is_some_and(|s| s.as_encoded_bytes().iter().all(u8::is_ascii_digit))
        {
            let candidate = stem.with_extension("dylib");
            if candidate.is_file()
                && MachOPaths::read(&candidate)?
                    .ids
                    .iter()
                    .any(|id| id == import)
            {
                return Ok(Some(candidate));
            }
            stem.set_extension("");
        }
    }
    Ok(None)
}

struct Image {
    paths: MachOPaths,
    // Original install name to the SDK directory that supplied it.
    copied: BTreeMap<PathBuf, PathBuf>,
    // Imports left unchanged because a caller found them in the system or
    // not at all. Rewriting one of them for another caller would change
    // what every caller of this shared image loads.
    external: BTreeSet<PathBuf>,
}

fn conflicting_resolution(image: &Path, import: &Path) -> String {
    format!(
        "{} resolves {} to a bundled copy for one caller and to a system or missing library for another",
        image.display(),
        import.display()
    )
}

/// Follow the load commands of programs and project dylibs, including the
/// dependencies of newly discovered SDK libraries. Keep the original paths
/// until resolution finishes, so cycles and conflicting basenames are visible.
pub(super) fn prepare(
    files: &mut BTreeMap<PathBuf, PathBuf>,
    search: &BTreeMap<PathBuf, Vec<PathBuf>>,
    bin: &Path,
) -> Result<Option<tempfile::TempDir>, String> {
    let project: BTreeMap<_, _> = files
        .iter()
        .filter(|(p, _)| p.starts_with("bin") || p.extension().is_some_and(|s| s == "dylib"))
        .map(|(dest, source)| {
            let dirs = search.get(source).map(Vec::as_slice).unwrap_or_default();
            (dest.clone(), dirs)
        })
        .collect();
    let mut pending: Vec<_> = project
        .iter()
        .map(|(path, &dirs)| (path.clone(), Vec::new(), dirs))
        .collect();
    let mut visited = BTreeSet::new();
    let mut images = BTreeMap::new();
    while let Some((dest, inherited, dirs)) = pending.pop() {
        let source = files[&dest].clone();
        let image = match images.entry(dest.clone()) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => entry.insert(Image {
                paths: MachOPaths::read(&source)?,
                copied: BTreeMap::new(),
                external: BTreeSet::new(),
            }),
        };
        let loader = source.parent().unwrap();
        // A child can use a run path declared by its caller. Expand each
        // @loader_path relative to the image that declared it.
        let mut unique = BTreeSet::new();
        let run_paths: Vec<_> = image
            .paths
            .rpaths
            .iter()
            .map(|path| expand(path, loader, bin))
            .chain(inherited)
            .filter(|path| unique.insert(path.clone()))
            .collect();
        // The same SDK dylib can resolve a child differently for each
        // caller. Revisit distinct search orders, but stop on cycles.
        if !visited.insert((dest.clone(), run_paths.clone(), dirs)) {
            continue;
        }
        for import in &image.paths.imports {
            if system(import) || import.extension().is_none_or(|s| s != "dylib") {
                continue;
            }
            let name = import.file_name().unwrap();
            let target = Path::new("lib").join(name);
            if let Some(&own_dirs) = project.get(&target)
                && import == &Path::new("@rpath").join(name)
            {
                pending.push((target, run_paths.clone(), own_dirs));
                continue;
            }
            let Some(found) = resolve(import, loader, bin, &run_paths, dirs)? else {
                if image.copied.contains_key(import) {
                    return Err(conflicting_resolution(&source, import));
                }
                image.external.insert(import.clone());
                ui::warn(&format!(
                    "{} needs {}, which could not be located for installation",
                    source.display(),
                    import.display()
                ));
                continue;
            };
            let original_dir = found.parent().unwrap().to_owned();
            let found = found
                .canonicalize()
                .map_err(|e| format!("cannot resolve {}: {e}", found.display()))?;
            if system(&found) {
                if image.copied.contains_key(import) {
                    return Err(conflicting_resolution(&source, import));
                }
                image.external.insert(import.clone());
                continue;
            }
            if image.external.contains(import) {
                return Err(conflicting_resolution(&source, import));
            }
            image.copied.insert(import.clone(), original_dir);
            if let Some(previous) = files.get(&target) {
                if previous
                    .canonicalize()
                    .map_err(|e| format!("cannot resolve {}: {e}", previous.display()))?
                    != found
                {
                    return Err(format!(
                        "{} and {} would both install as {}",
                        previous.display(),
                        found.display(),
                        target.display()
                    ));
                }
            } else {
                files.insert(target.clone(), found);
            }
            let child_dirs = project.get(&target).copied().unwrap_or(dirs);
            pending.push((target, run_paths.clone(), child_dirs));
        }
    }

    // Merge resolutions from all callers before rewriting each image once.
    let mut edits = Vec::new();
    for (dest, Image { paths, copied, .. }) in images {
        let program = dest.starts_with("bin");
        let mut tool = Command::new(if cfg!(target_os = "macos") {
            "/usr/bin/install_name_tool"
        } else {
            "llvm-install-name-tool"
        });
        if !project.contains_key(&dest) {
            if paths.ids.is_empty() {
                return Err(format!("{} is not a Mach-O dylib", files[&dest].display()));
            }
            let id = Path::new("@rpath").join(dest.file_name().unwrap());
            if paths.ids.iter().any(|old| *old != id) {
                tool.arg("-id").arg(id);
            }
        }
        let mut uses_rpath = false;
        let mut copied_from = BTreeSet::new();
        for import in &paths.imports {
            let Some(dir) = copied.get(import) else {
                uses_rpath |= import.starts_with("@rpath");
                continue;
            };
            copied_from.insert(dir);
            let name = import.file_name().unwrap();
            let base = if program {
                "@loader_path/../lib"
            } else {
                "@loader_path"
            };
            let relative = Path::new(base).join(name);
            if import != &relative {
                tool.arg("-change").arg(import).arg(relative);
            }
        }
        if !uses_rpath {
            for path in &paths.rpaths {
                if path.is_absolute() && copied_from.contains(path) {
                    tool.arg("-delete_rpath").arg(path);
                }
            }
        }
        if tool.get_args().len() > 0 {
            edits.push((dest, tool));
        }
    }

    if edits.is_empty() {
        return Ok(None);
    }
    let scratch = tempfile::tempdir().map_err(|e| e.to_string())?;
    for (dest, mut tool) in edits {
        let path = scratch.path().join(&dest);
        let source = &files[&dest];
        let mode = fs::metadata(source)
            .map_err(|e| format!("cannot inspect {}: {e}", source.display()))?
            .permissions()
            .mode()
            & 0o777;
        fs::create_dir_all(path.parent().unwrap())
            .and_then(|()| fs::copy(source, &path))
            .and_then(|_| fs::set_permissions(&path, fs::Permissions::from_mode(mode | 0o200)))
            .map_err(|e| format!("cannot stage {}: {e}", source.display()))?;
        run(&mut tool, &path)?;
        // Changing Mach-O load commands invalidates the existing signature.
        #[cfg(target_os = "macos")]
        run(
            Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]),
            &path,
        )?;
        fs::set_permissions(&path, fs::Permissions::from_mode(mode))
            .map_err(|e| format!("cannot restore permissions on {}: {e}", path.display()))?;
        files.insert(dest, path);
    }
    Ok(Some(scratch))
}

fn run(tool: &mut Command, path: &Path) -> Result<(), String> {
    let program = tool.get_program().to_owned();
    let output = tool
        .arg(path)
        .output()
        .map_err(|e| format!("cannot run {program:?}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "{program:?} failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
