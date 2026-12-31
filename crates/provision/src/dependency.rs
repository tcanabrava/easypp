//! Project dependency managers and their pkg-config metadata overlays.

pub mod git_source;
mod manifests;
mod mxe;
mod packages;
mod plugins;
pub mod sources;
pub use manifests::vcpkg_program;

use crate::conan;
use easypp_core::project_config::{Configuration, Sources};
use easypp_core::{generated, options::Options, project_config, ui};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

pub use easypp_core::project_config::DependencyManagerKind as Kind;

const MANIFESTS: [(Kind, &str); 3] = [
    (Kind::Conan, conan::MANIFEST),
    (Kind::Vcpkg, manifests::VCPKG),
    (Kind::Spack, manifests::SPACK),
];

fn ready(root: &Path, opts: &Options) -> Result<bool, String> {
    let config = CONFIGURED.read().unwrap();
    if let Some((path, expected)) = &config.manifest
        && (!generated::directory_exists(&config.dirs.manifests).map_err(|e| e.to_string())?
            || config.kind != Kind::Spack
                && generated::open_regular(path)
                    .and_then(std::io::read_to_string)
                    .ok()
                    .as_ref()
                    != Some(expected))
    {
        return Ok(false);
    }
    match config.kind {
        Kind::Mxe => Ok(
            mxe::markers(opts.cross.as_ref().unwrap(), &config.mxe_packages)
                .iter()
                .all(|file| file.is_file()),
        ),
        Kind::None => Ok(true),
        Kind::Conan => Ok(!conan::needs_install(&config.dirs, root, opts)?),
        Kind::Vcpkg => manifests::vcpkg_current(&config.dirs),
        Kind::Spack => manifests::spack_current(
            &config.dirs,
            config.manifest.as_ref().map(|(_, text)| text.as_str()),
        ),
    }
}

pub fn name(kind: Kind) -> &'static str {
    match kind {
        Kind::None => "none",
        Kind::Conan => "Conan",
        Kind::Vcpkg => "vcpkg",
        Kind::Spack => "Spack",
        Kind::Mxe => "MXE",
    }
}

fn select(root: &Path, selected: Option<Kind>, default_to_conan: bool) -> Result<Kind, String> {
    if let Some(selected) = selected {
        return Ok(selected);
    }
    let manifests: Vec<_> = MANIFESTS
        .into_iter()
        .filter(|(_, path)| root.join(path).is_file())
        .collect();
    match manifests.as_slice() {
        [] if default_to_conan => Ok(Kind::Conan),
        [] => Ok(Kind::None),
        [(kind, _)] => Ok(*kind),
        _ => Err(format!(
            "Found multiple dependency manifests ({}). Set dependency_manager in easypp.conf.",
            manifests
                .iter()
                .map(|(_, path)| *path)
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

// Project manifests stay at the project root even when the active
// environment has its own installation directory.
#[derive(Clone)]
pub(crate) struct ProviderDirs {
    pub(crate) manifests: PathBuf,
    pub(crate) build: PathBuf,
}

struct Configured {
    dirs: ProviderDirs,
    manifest: Option<(PathBuf, String)>,
    mxe_packages: Vec<String>,
    kind: Kind,
    project_prefix: Option<PathBuf>,
    metadata_dirs: Vec<PathBuf>,
    plugins: Vec<plugins::Plugin>,
    plugin_dirs: Vec<PathBuf>,
    installations: BTreeMap<String, PluginInstallation>,
    static_plugins: bool,
}

// One project per process. Watch replaces this between discovery passes,
// while no workers are using the previous manager or its metadata.
static CONFIGURED: RwLock<Configured> = RwLock::new(Configured {
    kind: Kind::None,
    dirs: ProviderDirs {
        manifests: PathBuf::new(),
        build: PathBuf::new(),
    },
    manifest: None,
    mxe_packages: Vec::new(),
    project_prefix: None,
    metadata_dirs: Vec::new(),
    plugins: Vec::new(),
    plugin_dirs: Vec::new(),
    installations: BTreeMap::new(),
    static_plugins: false,
});

fn declared_sources<'a>(root: &'a Path, environment: Option<&str>) -> Result<Sources<'a>, String> {
    Sources::for_environment(root, project_config::read(root)?, environment)
}

/// Check the publication journal before reading managed library manifests.
/// Options and package selection must use the same resolved graph.
pub fn prepare(
    root: &Path,
    opts: &mut Options,
    mode: sources::Mode,
) -> Result<Configuration, String> {
    let sources = declared_sources(root, opts.named_environment())?;
    let config = sources::prepare(root, sources, mode)?;
    opts.select_dependencies(&config)?;
    Ok(config)
}

/// Select package metadata after module replay. Probes and commands without
/// source preparation can only inspect the copies already on disk.
pub fn configure(
    root: &Path,
    opts: &Options,
    prepared: Option<Configuration>,
) -> Result<Kind, String> {
    let config = match prepared {
        Some(config) => config,
        None => configuration(root, opts.named_environment())?,
    };
    configure_packages(root, opts, false, &config)
}

fn configuration(root: &Path, environment: Option<&str>) -> Result<Configuration, String> {
    declared_sources(root, environment)?.resolve(|_, _| Ok(None))
}

fn replaces_defaults(config: &Configuration, environment: Option<&str>) -> bool {
    environment
        .and_then(|name| config.environment.get(name))
        .is_some_and(|profile| profile.packages.is_some())
}

/// The native package declarations that can supply headers before module discovery.
/// Read the requested manifest even when the provider has not been installed yet.
pub fn native_manifest(
    root: &Path,
    environment: Option<&str>,
) -> Result<Option<(&'static str, String)>, String> {
    let config = configuration(root, environment)?;
    if let Some((kind, specs)) = packages::select(&config, None)? {
        return Ok(Some(packages::manifest(kind, &specs)));
    }
    if replaces_defaults(&config, environment) {
        return Ok(None);
    }
    let kind = select(root, config.dependency_manager, false)?;
    let Some((_, file)) = MANIFESTS.into_iter().find(|(k, _)| *k == kind) else {
        return Ok(None);
    };
    Ok(packages::contents(&root.join(file))?.map(|text| (file, text)))
}

fn configure_packages(
    root: &Path,
    opts: &Options,
    default_to_conan: bool,
    config: &Configuration,
) -> Result<Kind, String> {
    let mut dirs = ProviderDirs {
        manifests: root.to_owned(),
        build: root.join(opts.environment_dir()),
    };
    let mut manifest = None;
    let mut mxe_packages = Vec::new();
    let selected = packages::select(config, opts.cross.as_ref())?;
    let replaces_defaults = replaces_defaults(config, opts.named_environment());
    let kind = if opts
        .cross
        .as_ref()
        .is_some_and(|target| target.mxe.is_some())
    {
        if let Some((provider, specs)) = selected {
            if provider != Kind::Mxe {
                return Err("MXE targets require mxe packages".into());
            }
            mxe_packages = specs;
        }
        Kind::Mxe
    } else if let Some((kind, specs)) = selected {
        if opts.cross.is_some() {
            return Err(format!(
                "{} package lists require a native build",
                name(kind)
            ));
        }
        if !replaces_defaults {
            packages::check_manifest(root, config, kind)?;
        }
        dirs.manifests = dirs.build.join("deps");
        dirs.build = dirs.manifests.join(easypp_core::layout::BUILD_DIR);
        let (file, contents) = packages::manifest(kind, &specs);
        manifest = Some((dirs.manifests.join(file), contents));
        kind
    } else if replaces_defaults {
        Kind::None
    } else {
        if config.dependency_manager == Some(Kind::Mxe) {
            return Err("select MXE using --target x86_64-w64-mingw32.static".into());
        }
        select(
            root,
            config.dependency_manager,
            default_to_conan
                || opts.cross.is_none()
                    && pc_files(&conan::package_dir(&dirs, opts)).next().is_some(),
        )?
    };
    let metadata_dirs = match kind {
        _ if opts.cross.is_some() => Vec::new(),
        Kind::None | Kind::Mxe => Vec::new(),
        Kind::Conan => vec![conan::package_dir(&dirs, opts)],
        Kind::Vcpkg => manifests::vcpkg_dirs(&dirs, opts.release)?,
        Kind::Spack => manifests::spack_dirs(&dirs.manifests),
    };
    let project_prefix = match (&config.pkg_config_prefix, &opts.cross) {
        (Some(prefix), None) => Some(root.join(prefix)),
        _ => None,
    };
    *CONFIGURED.write().unwrap() = Configured {
        kind,
        dirs,
        manifest,
        mxe_packages,
        project_prefix,
        metadata_dirs,
        plugins: plugins::declarations(config),
        plugin_dirs: Vec::new(),
        installations: BTreeMap::new(),
        static_plugins: !opts.shared,
    };
    Ok(kind)
}

pub fn kind() -> Kind {
    CONFIGURED.read().unwrap().kind
}

pub fn prefix_dirs(prefix: &Path) -> Vec<PathBuf> {
    ["lib/pkgconfig", "lib64/pkgconfig", "share/pkgconfig"]
        .map(|suffix| prefix.join(suffix))
        .into()
}

pub fn has_project_prefix() -> bool {
    CONFIGURED.read().unwrap().project_prefix.is_some()
}

pub fn project_prefix() -> Option<PathBuf> {
    CONFIGURED.read().unwrap().project_prefix.clone()
}

/// Plugin and manager packages take priority over other providers sharing
/// an include directory. A project prefix only extends PKG_CONFIG_PATH.
pub fn pkg_config_dirs() -> impl Iterator<Item = PathBuf> {
    let config = CONFIGURED.read().unwrap();
    let mut dirs = config.plugin_dirs.clone();
    dirs.extend_from_slice(&config.metadata_dirs);
    if let Some(prefix) = &config.project_prefix {
        dirs.extend(prefix_dirs(prefix));
    }
    dirs.into_iter().filter(|dir| dir.is_dir())
}

pub fn metadata_files() -> Vec<PathBuf> {
    let config = CONFIGURED.read().unwrap();
    let mut files: Vec<_> = config
        .plugin_dirs
        .iter()
        .chain(&config.metadata_dirs)
        .flat_map(|dir| pc_files(dir))
        .collect();
    files.sort();
    files.dedup();
    files
}

/// Files that can change manager selection or installation readiness.
/// Keep watching manifests even when selection is ambiguous or incomplete.
pub fn watch_inputs(root: &Path, opts: &Options) -> Vec<PathBuf> {
    let mut files: Vec<_> = MANIFESTS
        .into_iter()
        .map(|(_, path)| root.join(path))
        .collect();
    let config = CONFIGURED.read().unwrap();
    if let Some((file, _)) = &config.manifest {
        files.push(file.clone());
    }
    files.extend(
        config
            .plugins
            .iter()
            .filter_map(|plugin| easypp_core::process::executable_in_path(&plugin.program)),
    );
    let conan_dir = conan::package_dir(&config.dirs, opts);
    // Installed Conan packages can select Conan without a project manifest.
    match config.kind {
        Kind::Conan => files.extend(conan::watch_inputs(root, &conan_dir)),
        Kind::Vcpkg => files.extend(manifests::watch_vcpkg(&config.dirs)),
        Kind::Spack => files.extend(manifests::watch_spack(&config.dirs)),
        Kind::Mxe => files.extend(mxe::markers(
            opts.cross.as_ref().unwrap(),
            &config.mxe_packages,
        )),
        Kind::None => {}
    }
    files.push(conan_dir);
    files
}

pub fn pc_paths(dir: impl AsRef<Path>) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|file| file.extension().is_some_and(|ext| ext == "pc"))
}

pub fn pc_files(dir: &Path) -> impl Iterator<Item = PathBuf> {
    pc_paths(dir).filter(|path| path.is_file())
}

pub use plugins::PluginInstallation;

/// Plugin identity and verified prefix as selected during preparation.
pub fn plugin_installations() -> BTreeMap<String, PluginInstallation> {
    CONFIGURED.read().unwrap().installations.clone()
}

pub fn is_plugin_path(path: &Path) -> bool {
    CONFIGURED
        .read()
        .unwrap()
        .installations
        .values()
        .any(|plugin| path.starts_with(&plugin.prefix))
}

pub fn static_plugin(package: &str) -> bool {
    let config = CONFIGURED.read().unwrap();
    config.static_plugins && plugin_package(&config, package)
}

fn plugin_package(config: &Configured, package: &str) -> bool {
    if config.plugin_dirs.is_empty() {
        return false;
    }
    let file = format!("{package}.pc");
    config
        .plugin_dirs
        .iter()
        .any(|dir| dir.join(&file).is_file())
}

pub fn provider(package: &str) -> Option<&'static str> {
    let config = CONFIGURED.read().unwrap();
    if plugin_package(&config, package) {
        return Some("build plugin");
    }
    let file = format!("{package}.pc");
    config
        .metadata_dirs
        .iter()
        .any(|dir| dir.join(&file).is_file())
        .then(|| name(config.kind))
}

pub fn require_installed(root: &Path, opts: &Options) -> Result<(), String> {
    if kind() != Kind::None {
        if opts.cross.is_some() && kind() != Kind::Mxe {
            return Err(format!(
                "This cross target does not use {} dependencies. Install the target packages in its sysroot.",
                name(kind())
            ));
        }
        if !ready(root, opts)? {
            let release = if opts.release { " --release" } else { "" };
            let environment = opts
                .environment
                .as_deref()
                .map(|name| format!(" --environment {name}"))
                .unwrap_or_default();
            let target = opts
                .cross
                .as_ref()
                .map(|t| format!(" --target {}", t.triple))
                .unwrap_or_default();
            let disabled = if opts.provision {
                ""
            } else {
                "Provisioning is disabled by --no-provision. "
            };
            return Err(format!(
                "{disabled}{} metadata is missing or out of date. Run `easypp deps install{target}{environment}{release}`.",
                name(kind())
            ));
        }
    }
    plugins::prepare(root, opts, false, None)
}

pub fn ensure_installed(root: &Path, opts: &Options) -> Result<(), String> {
    if !opts.provision {
        return require_installed(root, opts);
    }
    if !ready(root, opts)? {
        ui::status(
            "Installing",
            &format!("{} dependencies for {}", name(kind()), opts.profile()),
        );
        install_manager(root, opts, &[], kind() == Kind::Conan)?;
    }
    plugins::prepare(root, opts, true, None)
}

/// What `deps add` declares.
pub enum Addition {
    /// References for `conanfile.txt`.
    Manifest(Vec<String>),
    Packages(Kind, Vec<String>),
    Git(git_source::Request),
}

pub fn install(
    root: &Path,
    opts: &Options,
    addition: Option<Addition>,
    build_missing: bool,
) -> Result<(), String> {
    if !opts.provision {
        return Err(
            "The deps command installs packages and cannot be used with --no-provision.".into(),
        );
    }
    let mut config = project_config::read(root)?;
    let mut packages = Vec::new();
    let mut added = None;
    let edit = match addition {
        None => None,
        Some(Addition::Manifest(references)) => {
            if let Some(url) = references.iter().find(|r| r.contains("://")) {
                return Err(format!(
                    "{url} is not a Conan package. Add a Git repository with `easypp deps add --git {url}`"
                ));
            }
            packages = references;
            None
        }
        Some(Addition::Packages(kind, specs)) => Some(packages::Edit::prepare(
            root,
            opts,
            &mut config,
            kind,
            &specs,
        )?),
        Some(Addition::Git(request)) => {
            let (name, source) = request.resolve(root, &config)?;
            let edit = packages::Edit::source(root, &name, &source)?;
            let version = source.tag.as_ref().or(source.rev.as_ref()).unwrap();
            added = Some(format!("{name} {version}"));
            config.dependencies.sources.insert(name, source);
            Some(edit)
        }
    };
    let packages = &packages[..];
    let sources = Sources::for_environment(root, config, opts.named_environment())?;
    let has_sources = !sources.is_empty();
    let (config, staged) = sources::stage(root, sources, sources::Mode::Install)?;
    let manager = configure_packages(root, opts, !packages.is_empty(), &config)?;
    if build_missing && manager != Kind::Conan {
        return Err("--build-missing requires a Conan project".into());
    }
    if !packages.is_empty() && manager != Kind::Conan {
        return Err("`deps add` without a provider edits conanfile.txt. Edit your project's package list and run `easypp deps install`.".into());
    }
    // A module-only environment is prepared by the HPC layer before this call.
    let has_modules = opts
        .named_environment()
        .and_then(|name| config.environment.get(name))
        .is_some_and(|profile| profile.settings.contains_key("lmod"));
    if manager != Kind::None || !(has_sources || has_modules) || !packages.is_empty() {
        install_manager(root, opts, packages, build_missing)?;
    }
    plugins::prepare(root, opts, true, Some(&staged))?;
    let changed = staged.publish(edit)?;
    if let Some(added) = added {
        let (verb, place) = if changed {
            ("Added", "to")
        } else {
            ("Unchanged", "in")
        };
        ui::status(verb, &format!("{added} {place} {}", project_config::FILE));
    }
    Ok(())
}

fn install_manager(
    root: &Path,
    opts: &Options,
    packages: &[String],
    build_missing: bool,
) -> Result<(), String> {
    let (dirs, manifest) = {
        let config = CONFIGURED.read().unwrap();
        (config.dirs.clone(), config.manifest.clone())
    };
    if let Some((path, contents)) = &manifest {
        if !packages.is_empty() {
            return Err(
                "Edit the package list in [dependencies] of easypp.conf to add packages".into(),
            );
        }
        generated::write_if_changed(path, contents)
            .map_err(|e| format!("cannot prepare {}: {e}", path.display()))?;
    }
    match kind() {
        Kind::Mxe => {
            let specs = CONFIGURED.read().unwrap().mxe_packages.clone();
            mxe::install(opts, &specs)
        }
        Kind::None => Err("No dependency manager selected. Declare [dependencies] in easypp.conf or add a conanfile.txt, vcpkg.json, or spack.yaml manifest.".into()),
        Kind::Conan => conan::install(&dirs, root, packages, build_missing, opts),
        Kind::Vcpkg => manifests::install_vcpkg(&dirs, opts),
        Kind::Spack => manifests::install_spack(&dirs, opts, manifest.as_ref().map(|(_, text)| text.as_str())),
    }
}
