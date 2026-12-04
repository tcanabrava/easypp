//! Preflight and recoverable publication of one installation prefix.
use super::LAUNCHER;
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, RenameFlags, Stat, chownat, fchown, fstat, mkdirat, open,
    openat, readlinkat, renameat, renameat_with, statat, symlinkat, unlinkat,
};
use rustix::io::Errno;
use rustix::process::{Gid, Uid, geteuid};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, FileTimes};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path};

const JOURNAL: &str = ".easypp-install-transaction";
const DIR: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const READ_FILE: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);
const CREATE_FILE: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::CLOEXEC);

#[derive(Clone, Copy)]
pub(super) enum Payload<'a> {
    File(&'a Path),
    Launcher,
}

pub(super) fn recover_pending(prefix: &Path) -> io::Result<()> {
    match fs::symlink_metadata(prefix.join(JOURNAL)) {
        Ok(_) => recover(&lock_prefix(prefix)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound || permission_blocked(&e) => Ok(()),
        Err(e) => Err(e),
    }
}

fn lock_prefix(prefix: &Path) -> io::Result<File> {
    // Lock the prefix inode so another project cannot recover a live transaction.
    let root = File::from(open(prefix, DIR | OFlags::RDONLY, Mode::empty())?);
    root.lock()?;
    Ok(root)
}

pub(super) fn install_into<'a>(
    prefix: &Path,
    files: impl Iterator<Item = (&'a Path, Payload<'a>)>,
    owner: u32,
    overwrite: bool,
    cancelled: &impl Fn() -> bool,
) -> io::Result<()> {
    let context = |e: io::Error| {
        io::Error::new(
            e.kind(),
            format!("cannot install in {}: {e}", prefix.display()),
        )
    };
    fs::create_dir_all(prefix).map_err(&context)?;
    let root = lock_prefix(prefix).map_err(&context)?;
    recover(&root).map_err(|e| {
        io::Error::other(format!(
            "cannot recover installation in {}: {e}",
            prefix.display()
        ))
    })?;
    check_cancelled(cancelled)?;

    let mut planned = preflight(&root, files, owner, overwrite).map_err(&context)?;
    if planned.is_empty() {
        return Ok(());
    }
    // Data and libraries must be visible before the executables that use them.
    planned.sort_by_key(|(record, _)| match record.path.as_slice() {
        b"launch.sh" => 2,
        path => usize::from(path.starts_with(b"bin/")),
    });
    let records: Vec<_> = planned.iter().map(|(record, _)| record).collect();
    mkdirat(&root, JOURNAL, Mode::from_raw_mode(0o700))
        .map_err(io::Error::from)
        .map_err(&context)?;
    let result = (|| {
        let journal = open_journal(&root)?
            .ok_or_else(|| io::Error::other("installation journal disappeared"))?;
        let id = fstat(&journal)?.st_ino;
        check_staging_names(&root, id, &records)?;
        save(&journal, "plan", &records)?;
        install(&root, &journal, id, &planned, owner, cancelled)
    })();
    // The same recovery path handles errors, signals, and an interrupted prior run.
    if let Err(e) = recover(&root) {
        let cause = result.err().map_or_else(
            || "installation committed".to_owned(),
            |cause| cause.to_string(),
        );
        return Err(io::Error::other(format!(
            "{cause}; cannot finish transaction cleanup in {}: {e}",
            prefix.display()
        )));
    }
    result.map_err(context)
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Identity {
    device: u64,
    inode: u64,
}

impl From<Stat> for Identity {
    fn from(stat: Stat) -> Self {
        Self {
            device: stat.st_dev,
            inode: stat.st_ino,
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Record {
    path: Vec<u8>,
    original: Option<Identity>,
}

impl Record {
    fn path(&self) -> io::Result<&Path> {
        let path = Path::new(OsStr::from_bytes(&self.path));
        let mut components = path.components();
        let allowed = match components.next() {
            Some(Component::Normal(first))
                if matches!(first.as_bytes(), b"bin" | b"lib" | b"share") =>
            {
                components.next().is_some()
                    && path
                        .components()
                        .all(|component| matches!(component, Component::Normal(_)))
            }
            Some(Component::Normal(first)) => first == "launch.sh" && components.next().is_none(),
            _ => false,
        };
        if !allowed || self.path.contains(&0) {
            return Err(io::Error::other(
                "invalid installation destination in journal",
            ));
        }
        Ok(path)
    }
}

pub(super) fn permission_blocked(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
    )
}

fn preflight<'a>(
    root: &File,
    files: impl Iterator<Item = (&'a Path, Payload<'a>)>,
    owner: u32,
    overwrite: bool,
) -> io::Result<Vec<(Record, Payload<'a>)>> {
    let mut planned = Vec::new();
    let mut blocked = None;
    for (path, payload) in files {
        let mut record = Record {
            path: path.as_os_str().as_bytes().to_vec(),
            original: None,
        };
        match inspect_destination(root, &mut record, payload, owner, overwrite) {
            Ok(true) => planned.push((record, payload)),
            Ok(false) => {}
            // Look for protected collisions in the other directories before
            // deciding whether a permission error can trigger prefix fallback.
            Err(e) if permission_blocked(&e) => {
                blocked.get_or_insert(e);
            }
            Err(e) => return Err(e),
        }
    }
    blocked.map_or(Ok(planned), Err)
}

fn inspect_destination(
    root: &File,
    record: &mut Record,
    payload: Payload<'_>,
    owner: u32,
    overwrite: bool,
) -> io::Result<bool> {
    let path = record.path()?;
    let dir = match destination_dir(root, path, false) {
        Ok(dir) => dir,
        Err(Errno::NOENT) => return Ok(true),
        Err(e) => return Err(e.into()),
    };
    let name = path.file_name().unwrap();
    let Some(stat) = file_stat(&dir, name)? else {
        return Ok(true);
    };
    let kind = FileType::from_raw_mode(stat.st_mode);
    if kind == FileType::RegularFile
        && matches!(payload, Payload::Launcher)
        && launcher_matches(&dir, name, &stat)?
    {
        return Ok(false);
    }
    authorize_replacement(&dir, path, owner, overwrite)?;
    if !matches!(kind, FileType::RegularFile | FileType::Symlink) {
        return Err(conflict(
            path,
            "the existing entry is not a file or symbolic link",
        ));
    }
    record.original = Some(stat.into());
    Ok(true)
}

fn launcher_matches(dir: &OwnedFd, name: &OsStr, stat: &Stat) -> io::Result<bool> {
    if stat.st_size as usize != LAUNCHER.len() || stat.st_mode & 0o111 == 0 {
        return Ok(false);
    }
    let mut contents = Vec::new();
    File::from(openat(dir, name, READ_FILE, Mode::empty())?)
        .take(LAUNCHER.len() as u64 + 1)
        .read_to_end(&mut contents)?;
    Ok(contents == LAUNCHER.as_bytes())
}

fn authorize_replacement(
    dir: &OwnedFd,
    path: &Path,
    owner: u32,
    overwrite: bool,
) -> io::Result<()> {
    if fstat(dir)?.st_uid != owner {
        return Err(conflict(
            path,
            "the destination directory is not owned by the invoking user",
        ));
    }
    if !overwrite {
        return Err(conflict(path, "pass --override to replace it"));
    }
    Ok(())
}

fn conflict(path: &Path, reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("{} already exists; {reason}", path.display()),
    )
}

fn install(
    root: &File,
    journal: &OwnedFd,
    id: u64,
    planned: &[(Record, Payload<'_>)],
    owner: u32,
    cancelled: &impl Fn() -> bool,
) -> io::Result<()> {
    let mut staged = Vec::with_capacity(planned.len());
    for (index, (record, payload)) in planned.iter().enumerate() {
        check_cancelled(cancelled)?;
        let path = record.path()?;
        let dir = destination_dir(root, path, true)?;
        let name = path.file_name().unwrap();
        let (new, backup) = staging_names(id, index);
        verify_destination(&dir, record, owner)?;
        if let Some(original) = record.original {
            copy_backup(&dir, name, &backup, original, cancelled)?;
        }
        let mut file = create_file(&dir, &new)?;
        match payload {
            Payload::File(src) => {
                let mut input = File::from(open(*src, READ_FILE, Mode::empty()).map_err(|e| {
                    io::Error::other(format!("cannot read {}: {e}", src.display()))
                })?);
                if FileType::from_raw_mode(fstat(&input)?.st_mode) != FileType::RegularFile {
                    return Err(io::Error::other(format!(
                        "{} is not a regular file",
                        src.display()
                    )));
                }
                copy_file(&mut input, &mut file, cancelled)?;
            }
            Payload::Launcher => file.write_all(LAUNCHER.as_bytes())?,
        }
        let executable = path.starts_with("bin") || matches!(payload, Payload::Launcher);
        file.set_permissions(fs::Permissions::from_mode(if executable {
            0o755
        } else {
            0o644
        }))?;
        staged.push(Identity::from(fstat(&file)?));
    }
    save(journal, "ready", &staged)?;

    for (index, ((record, _), identity)) in planned.iter().zip(staged).enumerate() {
        check_cancelled(cancelled)?;
        let path = record.path()?;
        let dir = destination_dir(root, path, false)?;
        verify_destination(&dir, record, owner)?;
        let name = path.file_name().unwrap();
        let (new, _) = staging_names(id, index);
        if file_stat(&dir, &new)?.map(Identity::from) != Some(identity) {
            return Err(io::Error::other(format!(
                "staged copy of {} changed before publication",
                path.display()
            )));
        }
        if record.original.is_some() {
            renameat(&dir, &new, &dir, name)?;
        } else {
            renameat_with(&dir, &new, &dir, name, RenameFlags::NOREPLACE)?;
        }
    }
    check_cancelled(cancelled)?;
    // This rename is the commit point. Recovery only discards backups afterward.
    renameat(journal, "ready", journal, "committed")?;
    Ok(())
}

fn verify_destination(dir: &OwnedFd, record: &Record, owner: u32) -> io::Result<()> {
    let path = record.path()?;
    let current = file_stat(dir, path.file_name().unwrap())?.map(Identity::from);
    if current != record.original {
        return Err(io::Error::other(format!(
            "{} changed during installation",
            path.display()
        )));
    }
    if current.is_some() {
        authorize_replacement(dir, path, owner, true)?;
    }
    Ok(())
}

fn copy_backup(
    dir: &OwnedFd,
    name: &OsStr,
    backup: &OsStr,
    original: Identity,
    cancelled: &impl Fn() -> bool,
) -> io::Result<()> {
    let changed = || io::Error::other(format!("{name:?} changed before it could be backed up"));
    let previous = file_stat(dir, name)?.ok_or_else(changed)?;
    if Identity::from(previous) != original {
        return Err(changed());
    }
    if FileType::from_raw_mode(previous.st_mode) == FileType::Symlink {
        let link = readlinkat(dir, name, Vec::new())?;
        if file_stat(dir, name)?.map(Identity::from) != Some(original) {
            return Err(changed());
        }
        symlinkat(&link, dir, backup)?;
        let stored = file_stat(dir, backup)?.ok_or_else(changed)?;
        if stored.st_uid != previous.st_uid || stored.st_gid != previous.st_gid {
            chownat(
                dir,
                backup,
                Some(Uid::from_raw(previous.st_uid)),
                Some(Gid::from_raw(previous.st_gid)),
                AtFlags::SYMLINK_NOFOLLOW,
            )?;
        }
        return Ok(());
    }
    let mut source = File::from(openat(dir, name, READ_FILE, Mode::empty())?);
    let stat = fstat(&source)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || Identity::from(stat) != original
    {
        return Err(changed());
    }
    let metadata = source.metadata()?;
    let mut target = create_file(dir, backup)?;
    copy_file(&mut source, &mut target, cancelled)?;
    let stored = fstat(&target)?;
    if stored.st_uid != stat.st_uid || stored.st_gid != stat.st_gid {
        fchown(
            &target,
            Some(Uid::from_raw(stat.st_uid)),
            Some(Gid::from_raw(stat.st_gid)),
        )?;
    }
    target.set_permissions(metadata.permissions())?;
    target.set_times(
        FileTimes::new()
            .set_accessed(metadata.accessed()?)
            .set_modified(metadata.modified()?),
    )?;
    Ok(())
}

fn copy_file(
    source: &mut File,
    target: &mut File,
    cancelled: &impl Fn() -> bool,
) -> io::Result<()> {
    loop {
        check_cancelled(cancelled)?;
        if io::copy(&mut Read::by_ref(source).take(1024 * 1024), target)? == 0 {
            return Ok(());
        }
    }
}

fn recover(root: &File) -> io::Result<()> {
    let Some(journal) = open_journal(root)? else {
        return Ok(());
    };
    let id = fstat(&journal)?.st_ino;
    if let Some(records) = load::<Vec<Record>>(&journal, "plan")? {
        let ready = load::<Vec<Identity>>(&journal, "ready")?;
        if ready
            .as_ref()
            .is_some_and(|staged| staged.len() != records.len())
        {
            return Err(io::Error::other("invalid installation journal"));
        }
        for (index, record) in records.iter().enumerate().rev() {
            let path = record.path()?;
            let dir = match destination_dir(root, path, false) {
                Ok(dir) => dir,
                Err(Errno::NOENT) if ready.is_none() => continue,
                Err(e) => return Err(e.into()),
            };
            let (new, backup) = staging_names(id, index);
            if let Some(ready) = &ready {
                let name = path.file_name().unwrap();
                let current = file_stat(&dir, name)?.map(Identity::from);
                if current == Some(ready[index]) {
                    if record.original.is_some() {
                        renameat(&dir, &backup, &dir, name)?;
                    } else {
                        unlinkat(&dir, name, AtFlags::empty())?;
                    }
                } else if record.original.is_some()
                    && current != record.original
                    && file_stat(&dir, &backup)?.is_some()
                    && file_stat(&dir, &new)?.is_none()
                {
                    return Err(io::Error::other(format!(
                        "{} changed after publication; its backup remains at {}",
                        path.display(),
                        path.with_file_name(&backup).display()
                    )));
                }
            }
            remove_file(&dir, &new)?;
            remove_file(&dir, &backup)?;
        }
    }
    for filename in ["plan", "ready", "committed", "draft"] {
        remove_file(&journal, filename)?;
    }
    unlinkat(root, JOURNAL, AtFlags::REMOVEDIR)?;
    Ok(())
}

fn open_journal(root: &File) -> io::Result<Option<OwnedFd>> {
    match openat(root, JOURNAL, DIR | OFlags::PATH, Mode::empty()) {
        Ok(dir) => {
            let stat = fstat(&dir)?;
            if stat.st_uid != geteuid().as_raw() || stat.st_mode & 0o077 != 0 {
                return Err(io::Error::other(
                    "installation journal belongs to a different user or is not private",
                ));
            }
            Ok(Some(dir))
        }
        Err(Errno::NOENT) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn destination_dir(root: &File, path: &Path, create: bool) -> rustix::io::Result<OwnedFd> {
    let mut dir = openat(root, ".", DIR | OFlags::PATH, Mode::empty())?;
    for component in path.parent().unwrap().components() {
        let Component::Normal(name) = component else {
            return Err(Errno::INVAL);
        };
        dir = match openat(&dir, name, DIR | OFlags::PATH, Mode::empty()) {
            Err(Errno::NOENT) if create => {
                match mkdirat(&dir, name, Mode::from_raw_mode(0o777)) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(e) => return Err(e),
                }
                openat(&dir, name, DIR | OFlags::PATH, Mode::empty())?
            }
            found => found?,
        };
    }
    Ok(dir)
}

fn staging_names(id: u64, index: usize) -> (OsString, OsString) {
    let stem = format!(".easypp-install-{id}-{index}");
    (
        format!("{stem}.new").into(),
        format!("{stem}.backup").into(),
    )
}

fn check_staging_names(root: &File, id: u64, records: &[&Record]) -> io::Result<()> {
    for (index, record) in records.iter().enumerate() {
        let path = record.path()?;
        let dir = match destination_dir(root, path, false) {
            Ok(dir) => dir,
            Err(Errno::NOENT) => continue,
            Err(e) => return Err(e.into()),
        };
        let (new, backup) = staging_names(id, index);
        if file_stat(&dir, &new)?.is_some() || file_stat(&dir, &backup)?.is_some() {
            return Err(io::Error::other(format!(
                "temporary installation files already exist beside {}",
                path.display()
            )));
        }
    }
    Ok(())
}
fn file_stat(dir: &impl AsFd, name: &OsStr) -> rustix::io::Result<Option<Stat>> {
    match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some(stat)),
        Err(Errno::NOENT) => Ok(None),
        Err(e) => Err(e),
    }
}

fn create_file(dir: &impl AsFd, name: impl rustix::path::Arg) -> io::Result<File> {
    Ok(File::from(openat(
        dir,
        name,
        CREATE_FILE,
        Mode::from_raw_mode(0o600),
    )?))
}

fn remove_file(dir: &impl AsFd, name: impl rustix::path::Arg) -> io::Result<()> {
    match unlinkat(dir, name, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn save(dir: &OwnedFd, name: &str, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(create_file(dir, "draft")?, value)?;
    renameat(dir, "draft", dir, name)?;
    Ok(())
}

fn load<T: DeserializeOwned>(dir: &OwnedFd, name: &str) -> io::Result<Option<T>> {
    match openat(dir, name, READ_FILE, Mode::empty()) {
        Ok(fd) => {
            if FileType::from_raw_mode(fstat(&fd)?.st_mode) != FileType::RegularFile {
                return Err(io::Error::other(
                    "installation journal entry is not a regular file",
                ));
            }
            Ok(Some(serde_json::from_reader(File::from(fd))?))
        }
        Err(Errno::NOENT) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn check_cancelled(cancelled: &impl Fn() -> bool) -> io::Result<()> {
    if cancelled() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "installation interrupted",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::process::getuid;

    fn fixture() -> (tempfile::TempDir, u32) {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("bin")).unwrap();
        fs::create_dir(temp.path().join("lib")).unwrap();
        fs::write(temp.path().join("old"), "previous build").unwrap();
        fs::write(temp.path().join("new"), "updated build").unwrap();
        (temp, getuid().as_raw())
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn collisions_require_ownership_and_override_for_every_artifact() {
        let (temp, owner) = fixture();
        let prefix = temp.path();
        for installed in ["bin/app", "lib/libapp.so", "lib/libapp.a"] {
            let path = prefix.join(installed);
            fs::copy(prefix.join("old"), &path).unwrap();
            let source = prefix.join("new");
            let files = [
                (Path::new("bin/another"), Payload::File(&source)),
                (Path::new(installed), Payload::File(&source)),
            ];

            let protected =
                install_into(prefix, files.into_iter(), owner ^ 1, true, &|| false).unwrap_err();
            assert_eq!(protected.kind(), io::ErrorKind::AlreadyExists);
            assert!(
                protected
                    .to_string()
                    .contains("not owned by the invoking user")
            );
            assert!(!prefix.join("bin/another").exists());

            let existing =
                install_into(prefix, files.into_iter(), owner, false, &|| false).unwrap_err();
            assert_eq!(existing.kind(), io::ErrorKind::AlreadyExists);
            assert!(existing.to_string().contains("pass --override"));
            assert!(!prefix.join("bin/another").exists());
            assert_eq!(fs::read_to_string(&path).unwrap(), "previous build");

            install_into(prefix, files.into_iter(), owner, true, &|| false).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), "updated build");
            assert_eq!(
                fs::read_to_string(prefix.join("bin/another")).unwrap(),
                "updated build"
            );
            assert!(!prefix.join(JOURNAL).exists());
            assert_eq!(
                fs::read_dir(path.parent().unwrap()).unwrap().count(),
                if installed.starts_with("bin/") { 2 } else { 1 }
            );
            fs::remove_file(path).unwrap();
            fs::remove_file(prefix.join("bin/another")).unwrap();
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn interruption_removes_new_files_and_restores_replaced_files() {
        let (temp, owner) = fixture();
        let prefix = temp.path();
        let original = prefix.join("lib/libapp.so");
        fs::copy(prefix.join("old"), &original).unwrap();
        fs::set_permissions(&original, fs::Permissions::from_mode(0o640)).unwrap();
        let source = prefix.join("new");
        let files = [
            (Path::new("lib/libapp.so"), Payload::File(&source)),
            (Path::new("bin/added"), Payload::File(&source)),
        ];
        let interrupted = || prefix.join("bin/added").is_file();
        let error = install_into(prefix, files.into_iter(), owner, true, &interrupted).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read_to_string(&original).unwrap(), "previous build");
        assert_eq!(
            fs::metadata(&original).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert!(!prefix.join("bin/added").exists());
        assert!(!prefix.join(JOURNAL).exists());
        assert_eq!(fs::read_dir(prefix.join("lib")).unwrap().count(), 1);
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn next_install_recovers_a_partially_published_transaction() {
        let (temp, owner) = fixture();
        let prefix = temp.path();
        let original = prefix.join("lib/libapp.so");
        fs::copy(prefix.join("old"), &original).unwrap();
        let source = prefix.join("new");
        let files = [
            (Path::new("lib/libapp.so"), Payload::File(&source)),
            (Path::new("bin/added"), Payload::File(&source)),
        ];
        // Abruptly leave the operation without invoking its normal rollback.
        let result = std::panic::catch_unwind(|| {
            let interrupted = || {
                assert!(
                    !prefix.join("bin/added").is_file(),
                    "simulated process loss"
                );
                false
            };
            install_into(prefix, files.into_iter(), owner, true, &interrupted).unwrap();
        });
        assert!(result.is_err());
        assert!(prefix.join(JOURNAL).is_dir());
        assert_eq!(fs::read_to_string(&original).unwrap(), "updated build");
        assert!(prefix.join("bin/added").is_file());

        recover_pending(prefix).unwrap();
        assert_eq!(fs::read_to_string(&original).unwrap(), "previous build");
        assert!(!prefix.join("bin/added").exists());
        assert!(!prefix.join(JOURNAL).exists());
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn overriding_a_library_symlink_keeps_its_target_intact() {
        use std::os::unix::fs::symlink;

        let (temp, owner) = fixture();
        let prefix = temp.path();
        let path = Path::new("lib/libapp.so");
        symlink("../old", prefix.join(path)).unwrap();
        let source = prefix.join("new");
        let files = [(path, Payload::File(&source))];
        let interrupted = || fs::symlink_metadata(prefix.join(path)).unwrap().is_file();
        let error = install_into(prefix, files.into_iter(), owner, true, &interrupted).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(
            fs::read_link(prefix.join(path)).unwrap(),
            Path::new("../old")
        );

        install_into(prefix, files.into_iter(), owner, true, &|| false).unwrap();
        assert_eq!(
            fs::read_to_string(prefix.join(path)).unwrap(),
            "updated build"
        );
        assert_eq!(
            fs::read_to_string(prefix.join("old")).unwrap(),
            "previous build"
        );
        assert!(!prefix.join(JOURNAL).exists());
    }
}
