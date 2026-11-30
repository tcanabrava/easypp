//! Installs build artifacts and shared data into a local prefix.
use crate::{builder, project::Project, ui};
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, mkdirat, open, openat, renameat, statat, unlinkat,
};
use rustix::io::Errno;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

const LAUNCHER: &str = include_str!("launch.sh");
const DIRECTORY_FLAGS: OFlags = OFlags::PATH
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

#[derive(Clone, Copy)]
enum Payload<'a> {
    File(&'a Path),
    Launcher,
}

pub fn run(project: &Project, opts: &builder::Options) -> Result<(), String> {
    let programs: Vec<_> = project.bins.iter().collect();
    builder::build(project, opts, &programs)?;

    let mut files = BTreeMap::new();
    for program in programs {
        files.insert(
            Path::new("bin").join(&program.name),
            builder::exe_path(opts, program),
        );
    }
    for name in project.libs.keys() {
        let path = builder::library_path(opts, name);
        if path.is_file() {
            files.insert(Path::new("lib").join(path.file_name().unwrap()), path);
        }
    }
    let data = Path::new("data");
    if fs::symlink_metadata(data).is_ok_and(|metadata| !metadata.is_dir()) {
        return Err("data/ must be a directory".into());
    }
    walk(data, &mut |path| {
        let relative = path.strip_prefix("data").unwrap();
        let dest = data_destination(relative);
        if let Some(other) = files.insert(dest.clone(), path.to_path_buf()) {
            return Err(format!(
                "{} and {} would both install as {}",
                other.display(),
                path.display(),
                dest.display()
            ));
        }
        Ok(())
    })?;
    if files.is_empty() {
        return Err("there are no programs, libraries, or data files to install".into());
    }

    let system = Path::new("/usr/local");
    let payloads = || {
        files
            .iter()
            .map(|(dest, src)| (dest.as_path(), Payload::File(src)))
    };
    let prefix = match stage(system, payloads()) {
        Ok(staged) => {
            commit(staged)?;
            system.to_path_buf()
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
            ) =>
        {
            ui::warn(&format!("{e}; installing in ~/easypp"));
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .ok_or("set HOME to an absolute path to install in ~/easypp")?;
            let prefix = home.join("easypp");
            let staged = stage(
                &prefix,
                payloads().chain([(Path::new("launch.sh"), Payload::Launcher)]),
            )
            .map_err(|e| e.to_string())?;
            commit(staged)?;
            if !project.bins.is_empty() {
                ui::help(
                    "run ~/easypp/launch.sh (pass a program name if you have installed several)",
                );
            }
            prefix
        }
        Err(e) => return Err(e.to_string()),
    };
    ui::status(
        "Installed",
        &format!("{} file(s) to {}", files.len(), prefix.display()),
    );
    Ok(())
}

/// A data/ directory mirrors share/. Recognize conventional top-level desktop
/// metadata and KDE's size-apps-name image filenames as well.
fn data_destination(path: &Path) -> PathBuf {
    let share = Path::new("share");
    if path.components().count() == 1
        && let Some(name) = path.to_str()
    {
        if name.ends_with(".desktop") {
            return share.join("applications").join(path);
        }
        if name.ends_with(".metainfo.xml") || name.ends_with(".appdata.xml") {
            return share.join("metainfo").join(path);
        }
        if let Some((size, icon)) = name.split_once("-apps-")
            && size.parse::<u32>().is_ok_and(|n| n > 0)
            && icon.ends_with(".png")
        {
            return share
                .join("icons/hicolor")
                .join(format!("{size}x{size}/apps"))
                .join(icon);
        }
    }
    share.join(path)
}

fn walk(dir: &Path, visit: &mut impl FnMut(&Path) -> Result<(), String>) -> Result<(), String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound && dir == Path::new("data") => return Ok(()),
        Err(e) => return Err(format!("cannot read {}: {e}", dir.display())),
    };
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| format!("cannot inspect {}: {e}", path.display()))?;
        if kind.is_dir() {
            walk(&path, visit)?;
        } else if kind.is_file() {
            visit(&path)?;
        } else {
            return Err(format!(
                "cannot install {}: expected a regular file",
                path.display()
            ));
        }
    }
    Ok(())
}

struct StagedFile {
    directory: Rc<OwnedFd>,
    temporary: OsString,
    destination: PathBuf,
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = unlinkat(&*self.directory, &self.temporary, AtFlags::empty());
    }
}

/// Prepare every file before replacing any installed files. A failed permission
/// check leaves the existing installation intact.
fn stage<'a>(
    prefix: &Path,
    files: impl Iterator<Item = (&'a Path, Payload<'a>)>,
) -> io::Result<Vec<StagedFile>> {
    let prefix_error = |e: io::Error| {
        io::Error::new(
            e.kind(),
            format!("cannot open installation prefix {}: {e}", prefix.display()),
        )
    };
    fs::create_dir_all(prefix).map_err(&prefix_error)?;
    let root = open(prefix, DIRECTORY_FLAGS, Mode::empty()).map_err(|e| prefix_error(e.into()))?;
    let mut directories = BTreeMap::new();
    files
        .map(|(relative, payload)| {
            let destination = prefix.join(relative);
            let parent = relative
                .parent()
                .ok_or_else(|| io::Error::other("missing installation directory"))?;
            let directory = match directories.entry(parent.to_path_buf()) {
                std::collections::btree_map::Entry::Occupied(entry) => Rc::clone(entry.get()),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let dir = open_destination_dir(&root, parent)
                        .map_err(|e| install_error(&destination, e.into()))?;
                    Rc::clone(entry.insert(Rc::new(dir)))
                }
            };
            stage_file(directory, destination, relative.starts_with("bin"), payload)
        })
        .collect()
}

fn open_destination_dir(root: &OwnedFd, relative: &Path) -> rustix::io::Result<OwnedFd> {
    let mut fd = openat(root, ".", DIRECTORY_FLAGS, Mode::empty())?;
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(Errno::INVAL);
        };
        fd = match openat(&fd, name, DIRECTORY_FLAGS, Mode::empty()) {
            Err(Errno::NOENT) => {
                match mkdirat(&fd, name, Mode::from_raw_mode(0o777)) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(e) => return Err(e),
                }
                openat(&fd, name, DIRECTORY_FLAGS, Mode::empty())?
            }
            dir => dir?,
        };
    }
    Ok(fd)
}

fn install_error(destination: &Path, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("cannot install {}: {error}", destination.display()),
    )
}

fn stage_file(
    directory: Rc<OwnedFd>,
    destination: PathBuf,
    executable: bool,
    payload: Payload<'_>,
) -> io::Result<StagedFile> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = destination
        .file_name()
        .ok_or_else(|| io::Error::other("missing installation filename"))?;
    let context = |e: io::Error| install_error(&destination, e);
    match statat(&*directory, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(meta) if FileType::from_raw_mode(meta.st_mode) == FileType::Directory => {
            return Err(io::Error::other(format!(
                "{} is a directory",
                destination.display()
            )));
        }
        Ok(_) => {}
        Err(Errno::NOENT) => {}
        Err(e) => return Err(context(e.into())),
    }

    let (temporary, mut file) = loop {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = OsString::from(format!(".easypp-install-{}-{serial}", std::process::id()));
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        match openat(&*directory, &name, flags, Mode::from_raw_mode(0o600)) {
            Ok(file) => break (name, File::from(file)),
            Err(Errno::EXIST) => continue,
            Err(e) => return Err(context(e.into())),
        }
    };
    let staged = StagedFile {
        directory,
        temporary,
        destination: destination.clone(),
    };
    match payload {
        Payload::File(src) => {
            let mut source = File::open(src)
                .map_err(|e| io::Error::other(format!("cannot read {}: {e}", src.display())))?;
            io::copy(&mut source, &mut file).map_err(&context)?;
        }
        Payload::Launcher => file.write_all(LAUNCHER.as_bytes()).map_err(&context)?,
    }
    let mode = if executable || matches!(payload, Payload::Launcher) {
        0o755
    } else {
        0o644
    };
    file.set_permissions(fs::Permissions::from_mode(mode))
        .map_err(&context)?;
    Ok(staged)
}

fn commit(mut staged: Vec<StagedFile>) -> Result<(), String> {
    // Publish launchers and binaries after the libraries and data they use.
    staged.sort_by_key(|file| {
        if file.destination.ends_with("launch.sh") {
            2
        } else {
            usize::from(
                file.destination
                    .parent()
                    .is_some_and(|p| p.ends_with("bin")),
            )
        }
    });
    for file in staged {
        renameat(
            &*file.directory,
            &file.temporary,
            &*file.directory,
            file.destination.file_name().unwrap(),
        )
        .map_err(|e| format!("cannot replace {}: {e}", file.destination.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn installs_launchable_files_and_xdg_data() {
        let dir = std::env::temp_dir().join(format!("easypp-install-test-{}", std::process::id()));
        let prefix = dir.join("home with spaces/easypp");
        fs::create_dir_all(&dir).unwrap();
        let program = dir.join("program");
        fs::write(
            &program,
            "#!/bin/sh\nprintf '%s\\n' \"$1\"\nIFS=: read -r share rest <<EOF\n$XDG_DATA_DIRS\nEOF\ncat \"$share/demo/asset\"\n",
        ).unwrap();
        let asset = dir.join("asset");
        fs::write(&asset, "installed data\n").unwrap();
        let files = [
            (Path::new("bin/demo"), Payload::File(&program)),
            (Path::new("share/demo/asset"), Payload::File(&asset)),
            (Path::new("launch.sh"), Payload::Launcher),
        ];
        commit(stage(&prefix, files.into_iter()).unwrap()).unwrap();
        let output = Command::new(prefix.join("launch.sh"))
            .args(["demo", "argument with spaces"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        assert_eq!(output.stdout, b"argument with spaces\ninstalled data\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn installation_does_not_follow_directory_symlinks() {
        use std::os::unix::fs::symlink;

        let dir = std::env::temp_dir().join(format!("easypp-install-links-{}", std::process::id()));
        let prefix = dir.join("install");
        let outside = dir.join("outside");
        fs::create_dir_all(prefix.join("bin")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(prefix.join("bin/demo"), "original command").unwrap();
        fs::write(outside.join("notes"), "keep these notes").unwrap();
        symlink(&outside, prefix.join("share")).unwrap();
        let source = dir.join("new");
        fs::write(&source, "new contents").unwrap();
        let files = [
            (Path::new("bin/demo"), Payload::File(&source)),
            (Path::new("share/notes"), Payload::File(&source)),
        ];
        assert!(stage(&prefix, files.into_iter()).is_err());
        assert_eq!(
            fs::read_to_string(outside.join("notes")).unwrap(),
            "keep these notes"
        );
        assert_eq!(
            fs::read_to_string(prefix.join("bin/demo")).unwrap(),
            "original command"
        );
        assert_eq!(fs::read_dir(prefix.join("bin")).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn maps_desktop_assets_into_xdg_directories() {
        for (input, output) in [
            ("demo.desktop", "share/applications/demo.desktop"),
            ("demo.appdata.xml", "share/metainfo/demo.appdata.xml"),
            (
                "32-apps-demo.png",
                "share/icons/hicolor/32x32/apps/demo.png",
            ),
            (
                "demo/themes/classic.desktop",
                "share/demo/themes/classic.desktop",
            ),
        ] {
            assert_eq!(data_destination(Path::new(input)), Path::new(output));
        }
    }
}
