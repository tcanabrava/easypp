//! Native source builds delegated to explicitly selected executables.
//! A plugin sees private inputs and installs a pkg-config prefix. Nothing in
//! discovery needs to know which build system produced that prefix.
use super::{CONFIGURED, pc_files, pkg_config_dirs, prefix_dirs, sources};
use easypp_core::{
    generated,
    options::Options,
    process,
    project_config::{Configuration, MANAGED_SOURCES},
    source::Lang,
    toolchain, ui,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Error, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

const PROTOCOL: u32 = 1;

#[derive(Clone, Serialize)]
pub(super) struct Plugin {
    name: String,
    pub(super) program: String,
    options: BTreeMap<String, serde_json::Value>,
}

pub(super) fn declarations(config: &Configuration) -> Vec<Plugin> {
    config
        .plugin_order
        .iter()
        .map(|name| {
            let source = &config.dependencies.sources[name];
            Plugin {
                name: name.clone(),
                program: format!("easypp-build-{}", source.build.as_ref().unwrap()),
                options: source.build_options.clone(),
            }
        })
        .collect()
}

#[derive(Clone, Serialize)]
pub struct PluginInstallation {
    pub prefix: PathBuf,
    program: PathBuf,
    sha256: String,
}

#[derive(Deserialize)]
struct Response {
    protocol: u32,
    pkg_config: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Installed {
    directory: String,
    digest: String,
}

pub(super) fn prepare(
    root: &Path,
    opts: &Options,
    install: bool,
    staged: Option<&sources::Staged<'_>>,
) -> Result<(), String> {
    let plugins = {
        let config = CONFIGURED.read().unwrap();
        if config.plugins.is_empty() || !config.plugin_dirs.is_empty() {
            return Ok(());
        }
        config.plugins.clone()
    };
    if opts.cross.is_some() {
        return Err("build plugins currently require a native build".into());
    }
    let mut prefixes = Vec::new();
    let mut installations = BTreeMap::new();
    let mut dirs = Vec::new();
    let mut packages: BTreeSet<_> = super::metadata_files()
        .into_iter()
        .filter_map(|path| path.file_name().map(ToOwned::to_owned))
        .collect();
    for plugin in plugins {
        let input = staged
            .and_then(|s| s.path(&plugin.name))
            .unwrap_or_else(|| root.join(MANAGED_SOURCES).join(&plugin.name));
        let cache = root.join(opts.dir()).join("deps").join(&plugin.name);
        let installation = plugin
            .prepare(opts, &input, &cache, &prefixes, install)
            .map_err(|e| format!("dependencies.{} ({}): {e}", plugin.name, plugin.program))?;
        for dir in prefix_dirs(&installation.prefix)
            .into_iter()
            .filter(|d| d.is_dir())
        {
            for file in pc_files(&dir) {
                if !packages.insert(file.file_name().unwrap().to_owned()) {
                    return Err(format!(
                        "conflicting managed pkg-config package {}",
                        file.display()
                    ));
                }
            }
            dirs.push(dir);
        }
        prefixes.push(installation.prefix.clone());
        installations.insert(plugin.name, installation);
    }
    let mut config = CONFIGURED.write().unwrap();
    config.plugin_dirs = dirs;
    config.installations = installations;
    Ok(())
}

impl Plugin {
    fn prepare(
        &self,
        opts: &Options,
        input: &Path,
        cache: &Path,
        prefixes: &[PathBuf],
        install: bool,
    ) -> io::Result<PluginInstallation> {
        let executable = process::executable_in_path(&self.program).ok_or_else(|| {
            Error::other(format!(
                "install {} on PATH to build this library",
                self.program
            ))
        })?;
        let source_hash = sources::plugin_source(input)?;
        let cc = toolchain::host(Lang::C);
        let cxx = toolchain::host(Lang::Cpp);
        let paths: Vec<_> = prefixes
            .iter()
            .flat_map(|p| prefix_dirs(p))
            .chain(pkg_config_dirs())
            .collect();
        let sha256 = generated::digest(&executable)?;
        let record = self.record(cache, &source_hash, &executable, &sha256, &paths)?;
        let installation = |prefix| PluginInstallation {
            prefix,
            program: executable.clone(),
            sha256,
        };
        if generated::directory_exists(cache)?
            && let Some(prefix) = cached(&record, cache)?
        {
            return Ok(installation(prefix));
        }
        if !install {
            let prepare = if opts.shared {
                "build --linkage shared"
            } else {
                "deps install"
            };
            let profile = if opts.release { " --release" } else { "" };
            return Err(Error::other(format!(
                "plugin installation missing or stale. Run `easypp {prepare}{profile}` in the same environment"
            )));
        }

        ui::status("Building", &format!("{} with {}", self.name, self.program));
        generated::ensure_directory(cache)?;
        let scratch = tempfile::tempdir_in(cache)?;
        let source = scratch.path().join("source");
        sources::copy_for_plugin(input, &source, &source_hash)?;
        let build = scratch.path().join("build");
        fs::create_dir(&build)?;
        // .pc files may contain absolute paths. Publish a pointer only after
        // validation, without relocating the prefix or overwriting a good one.
        let prefix = tempfile::Builder::new()
            .prefix("install-")
            .tempdir_in(cache)?;
        let mut request = tempfile::tempfile()?;
        // The record key already checked that the parent paths are UTF-8.
        let message = serde_json::json!({
            "protocol": PROTOCOL, "name": self.name, "options": self.options,
            "source": source, "build": build, "prefix": prefix.path(),
            "prefixes": prefixes, "profile": opts.profile(),
            "linkage": if opts.shared { "shared" } else { "static" },
            "cc": cc.program(), "cc_args": cc.args(), "cxx": cxx.program(), "cxx_args": cxx.args(),
            "jobs": opts.jobs,
        });
        writeln!(request, "{message}")?;
        request.rewind()?;
        let response = tempfile::tempfile()?;
        let mut command = opts.build_command(&executable);
        // DESTDIR stages the application install. An upstream installer must
        // write directly to our private prefix even during packaging.
        command.env_remove("DESTDIR");
        if !paths.is_empty() {
            let extra = std::env::var_os("PKG_CONFIG_PATH");
            let paths = paths
                .into_iter()
                .chain(extra.iter().flat_map(std::env::split_paths));
            command.env(
                "PKG_CONFIG_PATH",
                std::env::join_paths(paths).map_err(Error::other)?,
            );
        }
        let status = command
            .stdin(request)
            .stdout(response.try_clone()?)
            .stderr(Stdio::inherit())
            .status()?;
        if !status.success() {
            return Err(Error::other(format!("plugin failed ({status})")));
        }
        let installed = Installed {
            directory: prefix.path().file_name().unwrap().to_str().unwrap().into(),
            digest: digest(prefix.path())?,
        };
        validate(response, prefix.path())?;
        generated::publish_bytes(&record, &serde_json::to_vec(&installed)?, true)?;
        Ok(installation(prefix.keep()))
    }

    fn record(
        &self,
        cache: &Path,
        source: &str,
        executable: &Path,
        sha256: &str,
        paths: &[PathBuf],
    ) -> io::Result<PathBuf> {
        let mut hash = Sha256::new();
        hash.update(serde_json::to_vec(&(
            PROTOCOL,
            self,
            source,
            cache,
            executable,
            paths,
            toolchain::host(Lang::C).identity(),
            toolchain::host(Lang::Cpp).identity(),
            toolchain::environment_identity(),
            toolchain::host_response_files(),
            format!("{:?}", std::env::var_os("PATH")),
        ))?);
        hash.update(sha256);
        for file in paths
            .iter()
            .flat_map(|dir| pc_files(dir))
            .collect::<BTreeSet<_>>()
        {
            hash.update(serde_json::to_vec(&file)?);
            hash.update(generated::digest(&file)?);
        }
        Ok(cache.join(format!("{:x}.json", hash.finalize())))
    }
}

fn validate(mut response: fs::File, prefix: &Path) -> io::Result<()> {
    if response.metadata()?.len() > 1024 * 1024 {
        return Err(Error::other("plugin response exceeds 1 MiB"));
    }
    response.rewind()?;
    let result: Response = serde_json::from_reader(response)
        .map_err(|e| Error::other(format!("invalid plugin response: {e}")))?;
    if result.protocol != PROTOCOL {
        return Err(Error::other(format!(
            "expected plugin protocol {PROTOCOL}, got {}",
            result.protocol
        )));
    }
    let mut expected = BTreeSet::new();
    for name in result.pkg_config {
        if !super::packages::valid_package_name(&name) {
            return Err(Error::other(format!("invalid pkg-config name {name:?}")));
        }
        expected.insert(format!("{name}.pc").into());
    }
    let mut actual = BTreeSet::new();
    for file in prefix_dirs(prefix).iter().flat_map(|dir| pc_files(dir)) {
        // A malformed file can be silently skipped in favour of a system
        // package of the same name. Check the required fields before publication.
        let text = std::io::read_to_string(generated::open_regular(&file)?)?;
        for field in ["Name", "Description", "Version"] {
            if !text.lines().any(|line| {
                line.split_once(':')
                    .is_some_and(|(key, value)| key.trim() == field && !value.trim().is_empty())
            }) {
                return Err(Error::other(format!(
                    "invalid pkg-config file {}: missing {field}",
                    file.display()
                )));
            }
        }
        actual.insert(file.file_name().unwrap().to_owned());
    }
    if expected.is_empty() || actual != expected {
        return Err(Error::other(format!(
            "plugin must report installed pkg-config files, reported {expected:?}, found {actual:?}"
        )));
    }
    Ok(())
}

fn cached(record: &Path, cache: &Path) -> io::Result<Option<PathBuf>> {
    let data = match generated::read_text(record) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let saved: Installed = serde_json::from_str(&data)?;
    if !saved
        .directory
        .strip_prefix("install-")
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Err(Error::other("invalid plugin installation directory"));
    }
    let prefix = cache.join(saved.directory);
    // A missing library can leave a chain of dangling SONAME links. Treat
    // that as a cache miss, while still rejecting links outside the prefix.
    match digest(&prefix) {
        Ok(actual) => Ok((actual == saved.digest).then_some(prefix)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Include headers and binaries, not just package metadata. Allow versioned
/// library symlinks but never follow a directory link or leave the prefix.
fn digest(prefix: &Path) -> io::Result<String> {
    generated::check_directory(prefix, false)?;
    let mut pending = vec![prefix.to_owned()];
    let mut entries = BTreeMap::new();
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                entries.insert(path, sources::plugin_file_digest(&entry.path())?);
            } else if kind.is_symlink()
                && path.canonicalize()?.starts_with(prefix)
                && path.is_file()
            {
                let target = fs::read_link(&path)?;
                entries.insert(path, format!("link {target:?}"));
            } else {
                return Err(Error::other(format!(
                    "unsupported plugin output {}",
                    path.display()
                )));
            }
        }
    }
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&entries)?)
    ))
}
