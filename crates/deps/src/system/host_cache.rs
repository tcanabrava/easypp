//! Limits and reports the discovery records that native projects share.
//!
//! These records live outside every checkout, so `easypp clean` never sees them.
//! Each combination of compilers and search paths has its own record.

use easypp_core::generated;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use std::{env, fs, io};

/// Records kept after adding one. The least recently used are removed first.
pub const LIMIT: usize = 64;

pub struct Usage {
    pub records: usize,
    pub bytes: u64,
}

struct Record {
    path: PathBuf,
    used: SystemTime,
    bytes: u64,
}

/// `EASYPP_CACHE_DIR/toolchains`, or `easypp/toolchains` in the user cache directory.
pub fn directory() -> Option<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let cache = absolute("EASYPP_CACHE_DIR").or_else(|| {
        let user = absolute("XDG_CACHE_HOME").or_else(|| {
            let folder = if cfg!(target_os = "macos") {
                "Library/Caches"
            } else {
                ".cache"
            };
            absolute("HOME").map(|home| home.join(folder))
        })?;
        Some(user.join("easypp"))
    })?;
    Some(cache.join("toolchains"))
}

/// Keep a record that is still useful when others are removed.
pub(super) fn mark_used(path: &Path) {
    #[cfg(target_os = "linux")]
    let file = generated::open_generated(path);
    #[cfg(not(target_os = "linux"))]
    let file = fs::File::options().append(true).open(path);
    let _ = file.and_then(|file| file.set_modified(SystemTime::now()));
}

/// The cache is optional. A build continues when it cannot be written.
pub(super) fn write(path: &Path, content: &str) {
    if generated::write_if_changed(path, content).is_ok()
        && let Some(directory) = path.parent()
    {
        let _ = trim(directory, LIMIT);
    }
}

pub fn usage(directory: &Path) -> io::Result<Usage> {
    Ok(total(&records(directory)?))
}

/// Remove every record. Projects detect their toolchain again when they need it.
pub fn clear(directory: &Path) -> io::Result<Usage> {
    trim(directory, 0)
}

fn trim(directory: &Path, keep: usize) -> io::Result<Usage> {
    let mut records = records(directory)?;
    records.sort_by_key(|record| std::cmp::Reverse(record.used));
    let old = records.split_off(keep.min(records.len()));
    for record in &old {
        match generated::remove_file(&record.path) {
            // Another easypp process can remove the same record.
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(total(&old))
}

fn total(records: &[Record]) -> Usage {
    Usage {
        records: records.len(),
        bytes: records.iter().map(|record| record.bytes).sum(),
    }
}

fn host_record(name: &str) -> bool {
    name.strip_prefix("host-v1-")
        .and_then(|s| s.strip_suffix(".json"))
        .is_some_and(|key| {
            key.len() == 16
                && key
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
}

// Unix publication uses .easypp-<pid>-<sequence>.tmp. Give other
// processes a day to finish writing, as for abandoned runtime stages.
fn temporary(name: &str) -> bool {
    cfg!(unix)
        && name
            .strip_prefix(".easypp-")
            .and_then(|s| s.strip_suffix(".tmp"))
            .and_then(|s| s.split_once('-'))
            .is_some_and(|(pid, seq)| {
                [pid, seq]
                    .iter()
                    .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            })
}

fn records(directory: &Path) -> io::Result<Vec<Record>> {
    if !generated::directory_exists(directory)? {
        return Ok(Vec::new());
    }
    let entries = match fs::read_dir(directory) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        other => other?,
    };
    let mut records = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let temp = temporary(name);
        if !host_record(name) && !temp {
            continue;
        }
        let meta = match entry.metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            other => other?,
        };
        if meta.is_file() {
            let used = meta.modified()?;
            if temp
                && !used
                    .elapsed()
                    .is_ok_and(|age| age >= Duration::from_secs(86400))
            {
                continue;
            }
            records.push(Record {
                path: entry.path(),
                used,
                bytes: meta.len(),
            });
        }
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(directory: &Path, name: &str, age: u64) -> PathBuf {
        let path = directory.join(name);
        fs::write(&path, "data").unwrap();
        let file = fs::File::options().append(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
        path
    }

    #[test]
    fn writing_a_record_removes_the_least_recently_used() {
        let dir = tempfile::tempdir().unwrap();
        let old: Vec<_> = (0..LIMIT as u64 + 5)
            .map(|i| record(dir.path(), &format!("host-v1-{i:016x}.json"), 1000 + i))
            .collect();
        let oldest = old.last().unwrap();
        mark_used(oldest);

        let unrelated = record(dir.path(), "host-vendor.json", 5000);
        let new = dir.path().join("host-v1-9999999999999999.json");
        write(&new, "new");

        assert_eq!(usage(dir.path()).unwrap().records, LIMIT);
        assert!(new.exists() && oldest.exists());
        assert!(unrelated.exists());
        assert!(old[LIMIT - 3].exists() && !old[LIMIT - 2].exists());
    }

    #[test]
    fn clearing_keeps_files_that_easypp_did_not_write() {
        let dir = tempfile::tempdir().unwrap();
        record(dir.path(), "host-v1-0123456789abcdef.json", 0);
        #[cfg(unix)]
        record(dir.path(), ".easypp-12-0.tmp", 90000);
        let preserve = [
            "host-vendor.json",
            "host-v1-bad.json",
            ".easypp-backup.tmp",
            ".easypp-12-1.tmp",
        ]
        .map(|name| {
            record(
                dir.path(),
                name,
                if name == ".easypp-12-1.tmp" { 0 } else { 90000 },
            )
        });
        let notes = record(dir.path(), "notes.json", 0);
        let folder = dir.path().join("host-v1-folder.json");
        fs::create_dir(&folder).unwrap();

        let removed = clear(dir.path()).unwrap();
        let count = if cfg!(unix) { 2 } else { 1 };
        assert_eq!((removed.records, removed.bytes), (count, count as u64 * 4));
        assert!(preserve.iter().all(|file| file.exists()));
        assert!(notes.exists() && folder.exists());
        assert_eq!(usage(dir.path()).unwrap().records, 0);
        assert_eq!(clear(&dir.path().join("missing")).unwrap().records, 0);
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_rejects_directory_links() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("toolchains");
        fs::create_dir(&cache).unwrap();
        let keep = record(&cache, "host-v1-0123456789abcdef.json", 0);
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
        assert!(clear(&alias.join("toolchains")).is_err());
        assert!(keep.exists());
    }
}
