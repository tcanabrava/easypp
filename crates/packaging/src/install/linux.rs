//! Relocate plugin-built shared libraries before the installation transaction.
//! Never edit the linked outputs or the verified plugin installation in place.

use easypp_build::builder::BuildPlan;
use easypp_deps::{dependency, system};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

// Expand loader tokens relative to the importing image before flattening
// the plugin installation into lib/. Leave project and external paths alone.
fn plugin_directory(image: &Path, entry: &Path) -> Result<Option<PathBuf>, String> {
    if dependency::is_plugin_path(entry) {
        return Ok(Some(entry.to_owned()));
    }
    let Ok(tail) = entry
        .strip_prefix("$ORIGIN")
        .or_else(|_| entry.strip_prefix("${ORIGIN}"))
    else {
        return Ok(None);
    };
    if !dependency::is_plugin_path(image) {
        return Ok(None);
    }
    let path = image.parent().unwrap().join(tail);
    match path.canonicalize() {
        Ok(dir) => Ok(dependency::is_plugin_path(&dir).then_some(dir)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot resolve {}: {e}", path.display())),
    }
}

fn patchelf(path: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("patchelf")
        .args(args)
        .arg(path)
        .output()
        .map_err(|e| {
            format!(
                "install patchelf to relocate plugin libraries for {}: {e}",
                path.display()
            )
        })?;
    if !output.status.success() {
        return Err(format!(
            "patchelf failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    String::from_utf8(output.stdout)
        .map_err(|_| format!("non-UTF-8 dynamic library path in {}", path.display()))
}

pub(super) fn prepare(
    plan: &BuildPlan<'_>,
    files: &mut BTreeMap<PathBuf, PathBuf>,
) -> Result<Option<tempfile::TempDir>, String> {
    if dependency::plugin_installations().is_empty() {
        return Ok(None);
    }
    let managed = dependency::is_plugin_path;
    let mut pending = Vec::new();
    super::for_each_binary(plan, |source, flags| {
        if system::links_plugin_runtime(flags) {
            let dest = source
                .strip_prefix(plan.options().dir())
                .expect("build output");
            pending.push((dest.to_owned(), Vec::new()));
        }
    });
    if pending.is_empty() {
        return Ok(None);
    }
    let stage = tempfile::tempdir().map_err(|e| format!("cannot stage plugin libraries: {e}"))?;
    let mut edits = Vec::new();
    while let Some((dest, inherited)) = pending.pop() {
        let source = files[&dest].clone();
        let original = patchelf(&source, &["--print-rpath"])?;
        let mut paths = Vec::new();
        let mut search = Vec::new();
        for path in original
            .trim_end_matches('\n')
            .split(':')
            .filter(|s| !s.is_empty())
        {
            if let Some(dir) = plugin_directory(&source, Path::new(path))? {
                search.push(dir);
            } else {
                paths.push(path);
            }
        }
        if managed(&source) {
            search.push(source.parent().unwrap().to_owned());
        }
        search.extend(inherited);
        let mut bundled = false;
        for name in patchelf(&source, &["--print-needed"])?.lines() {
            if Path::new(name).file_name() != Some(std::ffi::OsStr::new(name)) {
                if managed(Path::new(name)) {
                    return Err(format!(
                        "{} imports {name} by absolute path. Give the plugin library a SONAME",
                        source.display()
                    ));
                }
                continue;
            }
            let Some(found) = search
                .iter()
                .map(|dir| dir.join(name))
                .find(|file| file.is_file())
            else {
                continue;
            };
            let found = found
                .canonicalize()
                .map_err(|e| format!("cannot resolve {}: {e}", found.display()))?;
            if !managed(&found) {
                continue;
            }
            bundled = true;
            let target = Path::new("lib").join(name);
            if let Some(previous) = files.get(&target) {
                if previous != &found {
                    return Err(format!(
                        "{} and {} would both install as {}",
                        previous.display(),
                        found.display(),
                        target.display()
                    ));
                }
            } else {
                files.insert(target.clone(), found);
                pending.push((target, search.clone()));
            }
        }
        if bundled {
            let relative = if dest.starts_with("bin") {
                "$ORIGIN/../lib"
            } else {
                "$ORIGIN"
            };
            if !paths.contains(&relative) {
                paths.insert(0, relative);
            }
        }
        let new = paths.join(":");
        if new != original.trim_end_matches('\n') {
            edits.push((dest, new));
        }
    }
    for (dest, paths) in edits {
        let source = files.get_mut(&dest).unwrap();
        let copy = stage.path().join(&dest);
        fs::create_dir_all(copy.parent().unwrap())
            .and_then(|()| fs::copy(&*source, &copy))
            .map_err(|e| format!("cannot stage {}: {e}", source.display()))?;
        if paths.is_empty() {
            patchelf(&copy, &["--remove-rpath"])?;
        } else {
            patchelf(&copy, &["--force-rpath", "--set-rpath", &paths])?;
        }
        *source = copy;
    }
    Ok(Some(stage))
}
