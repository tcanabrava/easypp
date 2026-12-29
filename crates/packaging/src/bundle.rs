//! Builds .tar.zst, .zip and .deb packages from a staged installation.

use crate::install::{self, Destination};
use crate::package;
use easypp_build::builder::BuildResult;
use easypp_core::{cross::Target, generated, ui};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    TarZst,
    Zip,
    Deb,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::TarZst => "tar.zst",
            Self::Zip => "zip",
            Self::Deb => "deb",
        }
    }
}

type Entry = (PathBuf, PathBuf);

/// Stage the installation under `prefix`, then write each format and its .sha256 file.
pub fn run(
    built: &BuildResult<'_>,
    formats: &[Format],
    output_dir: &Path,
    prefix: &Path,
    target: Option<&Target>,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    let project = built.plan.project();
    let stage = tempfile::Builder::new()
        .prefix("easypp-package-")
        .tempdir()
        .map_err(|e| format!("cannot create staging directory: {e}"))?;
    let destination = Destination::staged(stage.path(), prefix)?;
    install::run(built, &destination, true, &cancelled)?;

    let name = package::project_name(project);
    let version = project.version.as_deref().unwrap_or("0");
    let mut entries = Vec::new();
    collect(stage.path(), stage.path(), &mut entries)?;
    entries.sort();
    fs::create_dir_all(output_dir)
        .map_err(|e| format!("cannot create {}: {e}", output_dir.display()))?;

    let formats = if formats.is_empty() {
        &[Format::TarZst][..]
    } else {
        formats
    };
    let arch = target.map_or(std::env::consts::ARCH, Target::arch);
    // Packages for several targets can share a directory.
    let suffix = target.map_or(String::new(), |target| format!("-{}", target.triple));
    // So can packages with different options.
    let variant = project.variant.suffix();
    let mut done = Vec::new();
    for &format in formats {
        if done.contains(&format) {
            continue;
        }
        done.push(format);
        let file = match format {
            Format::Deb => format!(
                "{}_{version}_{}{variant}.deb",
                debian_name(&name),
                debian_arch(arch)
            ),
            _ => format!("{name}-{version}{variant}{suffix}.{}", format.extension()),
        };
        let output = output_dir.join(file);
        let error = |e: io::Error| format!("cannot write {}: {e}", output.display());
        let mut out = File::create(&output).map_err(error)?;
        match format {
            Format::TarZst => tar_zst(&mut out, &entries).map_err(error)?,
            Format::Zip => zip(&mut out, &entries).map_err(error)?,
            Format::Deb => {
                let options = project.variant.options();
                deb(&mut out, &entries, &name, version, arch, &options).map_err(error)?
            }
        }
        drop(out);
        let checksum = File::open(&output)
            .and_then(generated::digest_file)
            .map_err(error)?;
        let sidecar = output.with_added_extension("sha256");
        let file = output.file_name().unwrap().to_string_lossy();
        fs::write(&sidecar, format!("{checksum}  {file}\n"))
            .map_err(|e| format!("cannot write {}: {e}", sidecar.display()))?;
        ui::status("Packaged", &output.display().to_string());
    }
    Ok(())
}

/// Paths relative to the staging root, with directories before their contents.
fn collect(root: &Path, dir: &Path, entries: &mut Vec<Entry>) -> Result<(), String> {
    let error = |e| format!("cannot read {}: {e}", dir.display());
    for item in fs::read_dir(dir).map_err(error)? {
        let item = item.map_err(error)?;
        let path = item.path();
        let relative = path.strip_prefix(root).unwrap().to_path_buf();
        entries.push((relative, path.clone()));
        if item.file_type().map_err(error)?.is_dir() {
            collect(root, &path, entries)?;
        }
    }
    Ok(())
}

fn archive_name(relative: &Path) -> String {
    format!("./{}", relative.display())
}

/// Staged directories follow the builder's umask. Unpacking must not restrict
/// shared directories such as /usr.
fn mode(meta: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    if meta.is_dir() {
        0o755
    } else {
        meta.permissions().mode() & 0o7777
    }
}

fn tar_zst(out: &mut impl Write, entries: &[Entry]) -> io::Result<()> {
    let mut encoder = zstd::Encoder::new(out, 3)?;
    encoder.include_checksum(true)?;
    let mut tar = tar::Builder::new(encoder);
    tar.follow_symlinks(false);
    for (relative, path) in entries {
        let meta = path.symlink_metadata()?;
        let mut header = tar::Header::new_gnu();
        header.set_metadata(&meta);
        // Extracting as root applies the recorded owner, even to /usr.
        header.set_uid(0);
        header.set_gid(0);
        header.set_mode(mode(&meta));
        let name = archive_name(relative);
        if meta.is_dir() {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header.set_cksum();
            tar.append_data(&mut header, format!("{name}/"), io::empty())?;
        } else if meta.is_symlink() {
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            tar.append_link(&mut header, &name, fs::read_link(path)?)?;
        } else {
            tar.append_data(&mut header, &name, File::open(path)?)?;
        }
    }
    tar.into_inner()?.finish()?;
    Ok(())
}

fn zip(out: &mut (impl Write + io::Seek), entries: &[Entry]) -> io::Result<()> {
    let mut zip = zip::ZipWriter::new(out);
    for (relative, path) in entries {
        let meta = path.symlink_metadata()?;
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(mode(&meta));
        let name = relative.to_string_lossy();
        if meta.is_dir() {
            zip.add_directory(name, options)?;
        } else {
            zip.start_file(name, options)?;
            if meta.is_symlink() {
                zip.write_all(fs::read_link(path)?.as_os_str().as_encoded_bytes())?;
            } else {
                io::copy(&mut File::open(path)?, &mut zip)?;
            }
        }
    }
    zip.finish()?;
    Ok(())
}

/// Debian names are lowercase and use '-' where the project name has '_'.
fn debian_name(name: &str) -> String {
    name.to_ascii_lowercase().replace('_', "-")
}

fn debian_arch(arch: &str) -> &str {
    match arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "i386",
        "arm" => "armhf",
        "powerpc64" => "ppc64",
        other => other,
    }
}

fn deb(
    out: &mut impl Write,
    entries: &[Entry],
    name: &str,
    version: &str,
    arch: &str,
    options: &str,
) -> io::Result<()> {
    let size: u64 = entries
        .iter()
        .filter_map(|(_, path)| path.symlink_metadata().ok())
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
        .sum();
    // More lines of a description start with a space.
    let options = match options {
        "" => String::new(),
        options => format!(" Built with the options {options}.\n"),
    };
    let control = format!(
        "Package: {}\nVersion: {version}\nArchitecture: {}\nMaintainer: {name} <{}@localhost>\nInstalled-Size: {}\nDescription: {name} packaged by easypp\n{options}",
        debian_name(name),
        debian_arch(arch),
        debian_name(name),
        size.div_ceil(1024)
    );
    let mut control_tar = Vec::new();
    let mut builder = tar::Builder::new(&mut control_tar);
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o644);
    header.set_size(control.len() as u64);
    header.set_cksum();
    builder.append_data(&mut header, "./control", control.as_bytes())?;
    builder.finish()?;
    drop(builder);
    let control_tar = zstd::encode_all(control_tar.as_slice(), 3)?;

    let mut data_tar = Vec::new();
    tar_zst(&mut data_tar, entries)?;

    out.write_all(b"!<arch>\n")?;
    for (member, contents) in [
        ("debian-binary", b"2.0\n".as_slice()),
        ("control.tar.zst", control_tar.as_slice()),
        ("data.tar.zst", data_tar.as_slice()),
    ] {
        let header = format!(
            "{member:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            0,
            0,
            0,
            100644,
            contents.len()
        );
        out.write_all(header.as_bytes())?;
        out.write_all(contents)?;
        if contents.len() % 2 == 1 {
            out.write_all(b"\n")?;
        }
    }
    Ok(())
}
