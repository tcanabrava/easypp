//! Project directories, root discovery, and the shared project lock.

use crate::ui;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};

pub const BUILD_DIR: &str = "build";
pub const LIBS_DIR: &str = "src/libs";
pub const BIN_DIR: &str = "src/bin";
pub const TESTS_DIR: &str = "src/tests";
pub const THIRDPARTY_DIR: &str = "src/thirdparty";

/// Keep generated state consistent across commands. The root directory lock
/// survives `easypp clean` and covers the compilation database shared by profiles.
pub fn lock(root: &Path) -> Result<File, String> {
    let error = |e| format!("cannot lock project {}: {e}", root.display());
    let file = File::open(root).map_err(error)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            ui::status("Waiting", "for another easypp operation in this project");
            file.lock().map_err(error)?;
        }
        Err(TryLockError::Error(e)) => return Err(error(e)),
    }
    Ok(file)
}

/// Walks up from `start` to the first folder that looks like a project.
pub fn find_root(start: &Path) -> Result<PathBuf, String> {
    for dir in start.ancestors() {
        let src = dir.join("src");
        if ["libs", "bin", "tests", "kernel-module", "firmware"]
            .iter()
            .any(|d| src.join(d).is_dir())
        {
            return Ok(dir.to_path_buf());
        }
    }
    Err("no project found here or in any parent folder (expected src/bin, src/libs, src/tests, src/kernel-module or src/firmware).\n       \
         Create one with `easypp new <name>`."
        .into())
}

/// Direct children of `dir`, sorted, skipping hidden entries. Empty if `dir` is missing.
pub fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<PathBuf> = read
        .filter_map(|e| e.ok())
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .collect();
    entries.sort();
    entries
}

/// All files under `dir`, recursively, sorted.
pub fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in sorted_entries(dir) {
        if entry.is_dir() {
            out.extend(walk(&entry));
        } else {
            out.push(entry);
        }
    }
    out
}
