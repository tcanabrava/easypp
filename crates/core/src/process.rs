//! Executable lookup and metadata used to invalidate cached build state.

use std::fs;
use std::path::{Path, PathBuf};

pub fn in_path(program: &str) -> bool {
    find_in_path(program).is_some()
}

pub fn find_in_path(program: &str) -> Option<PathBuf> {
    executable_in_path(program).map(|path| fs::canonicalize(&path).unwrap_or(path))
}

pub fn executable_in_path(program: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(program))
        .find(|path| {
            path.is_file() && rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
        })
        .and_then(|path| std::path::absolute(path).ok())
}

pub fn program_identity(program: &str) -> String {
    let path = if program.contains('/') {
        fs::canonicalize(program).ok()
    } else {
        find_in_path(program)
    };
    format!("{program} {path:?} {}", file_stamp(path.as_deref()))
}

/// "mtime size" of a file or folder, or "missing".
pub fn file_stamp(path: Option<&Path>) -> String {
    let Some(meta) = path.and_then(|p| fs::metadata(p).ok()) else {
        return "missing".into();
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    format!("{mtime} {}", meta.len())
}
