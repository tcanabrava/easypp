//! Publish generated project files in one rename so readers see a whole file.

use rustix::fs::{AtFlags, FileType, Mode, OFlags, mkdirat, open, openat, statat};
use rustix::io::Errno;
use std::fs::{File, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

pub fn open_directory(path: &Path, create: bool) -> io::Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = open(
        if path.is_absolute() { "/" } else { "." },
        flags,
        Mode::empty(),
    )?;
    for component in path.components() {
        let name = match component {
            Component::RootDir | Component::CurDir => continue,
            Component::Normal(name) => name,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected a path without '..'",
                ));
            }
        };
        directory = match openat(&directory, name, flags, Mode::empty()) {
            Err(Errno::NOENT) if create => {
                match mkdirat(&directory, name, Mode::from_raw_mode(0o777)) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(error) => return Err(error.into()),
                }
                openat(&directory, name, flags, Mode::empty())
            }
            result => result,
        }?;
    }
    Ok(directory)
}

pub fn publish(path: &Path, content: &str, replace: bool) -> io::Result<()> {
    let directory = open_directory(path.parent().unwrap_or(Path::new(".")), false)?;
    publish_at(&directory, path, content.as_bytes(), replace)
}

pub fn write_if_changed(path: &Path, content: &str) -> io::Result<()> {
    let directory = open_directory(path.parent().unwrap_or(Path::new(".")), true)?;
    let name = path.file_name().ok_or(Errno::INVAL)?;
    if let Ok(stat) = statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW)
        && FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
        && let Ok(fd) = openat(
            &directory,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
    {
        let mut previous = Vec::new();
        if File::from(fd)
            .take(content.len() as u64 + 1)
            .read_to_end(&mut previous)
            .is_ok()
            && previous == content.as_bytes()
        {
            return Ok(());
        }
    }
    publish_at(&directory, path, content.as_bytes(), true)
}

fn publish_at(directory: &OwnedFd, path: &Path, content: &[u8], replace: bool) -> io::Result<()> {
    let parent = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
    let destination = parent.join(path.file_name().ok_or(Errno::INVAL)?);
    let mut file = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o666))
        .tempfile_in(&parent)?;
    file.write_all(content)?;
    if replace {
        file.persist(destination)?;
    } else {
        file.persist_noclobber(destination)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    #[cfg_attr(miri, ignore = "uses /proc/self/fd")]
    fn writing_generated_content_replaces_only_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original");
        let output = dir.path().join("generated");
        fs::write(&original, "keep").unwrap();
        symlink(&original, &output).unwrap();
        write_if_changed(&output, "generated").unwrap();
        assert_eq!(fs::read_to_string(original).unwrap(), "keep");
        assert_eq!(fs::read_to_string(&output).unwrap(), "generated");
        assert!(fs::symlink_metadata(output).unwrap().is_file());
    }
}
