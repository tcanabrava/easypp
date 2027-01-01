//! Optional project metadata. The source layout still defines all targets.

use crate::{generated, layout};
use glob::{MatchOptions, Pattern};
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, Error as _},
};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};

mod dependencies;
mod options;
mod sources;
mod unused;
mod usage;
use dependencies::packages_only;
pub use dependencies::{Dependencies, Packages, SourceDependencies};
pub(crate) use options::select_dependencies;
pub use options::{
    DependencyOptions, Description, HeaderPin, Origin, SAVED_FILE, Selected, Setting, Variant,
    describe, save, select_for, unknown_option, validate_header_pin,
};
pub use sources::{Sources, read_with_libraries};
pub use unused::{GeneratedFiles, KeptByTests, SwitchedOff};
pub use usage::{Usage, usage};

pub const FILE: &str = "easypp.conf";

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    pub version: Option<String>,
    pub dependency_manager: Option<DependencyManagerKind>,
    pub pkg_config_prefix: Option<PathBuf>,
    #[serde(default)]
    pub environment: BTreeMap<String, Environment>,
    #[serde(default)]
    pub target: BTreeMap<String, TargetPackages>,
    #[serde(default)]
    pub dependencies: Dependencies,
    /// Explicit build plugins in dependency-first order.
    #[serde(skip)]
    pub plugin_order: Vec<String>,
    /// pkg-config packages whose code generators the project uses.
    #[serde(default)]
    pub generators: BTreeSet<String>,
    #[serde(default)]
    pub soap: Vec<SoapBinding>,
    #[serde(default)]
    pub exclude: Vec<SourcePattern>,
    #[serde(default)]
    pub compile: Vec<CompileRule>,
    #[serde(default)]
    options: toml::Table,
    /// The options that each source dependency declares, by its folder.
    #[serde(skip)]
    library_options: BTreeMap<PathBuf, toml::Table>,
    /// What everyone asks of the options of each source dependency.
    #[serde(skip)]
    requests: BTreeMap<String, Vec<OptionRequest>>,
}

/// One entry of `with` in `[dependencies]`.
struct OptionRequest {
    /// The project or the library that declares the dependency.
    from: String,
    option: String,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SourceDependency {
    pub git: Option<String>,
    pub tag: Option<String>,
    #[serde(default, deserialize_with = "commit_pin")]
    pub rev: Option<String>,
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub files: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub build_options: BTreeMap<String, serde_json::Value>,
    /// Options of the dependency. They do not identify its source, so
    /// [`Sources::resolve`] moves them to the configuration.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<String>,
}

// Use the same identity for declarations, cached records and transitive pins.
fn commit_pin<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    let mut pin = Option::<String>::deserialize(input)?;
    if let Some(id) = &mut pin {
        id.make_ascii_lowercase();
    }
    Ok(pin)
}

pub const MANAGED_SOURCES: &str = "src/thirdparty/.easypp";

impl Configuration {
    /// Only declared packages participate, even if an old checkout is cached.
    pub fn vendors(&self, root: &Path) -> Vec<PathBuf> {
        let mut dirs = layout::sorted_entries(&root.join(layout::THIRDPARTY_DIR));
        dirs.extend(
            self.dependencies
                .sources
                .iter()
                .filter(|(_, source)| source.build.is_none())
                .map(|(name, _)| root.join(MANAGED_SOURCES).join(name)),
        );
        dirs.retain(|dir| {
            dir.is_dir() && !excluded(&self.exclude, dir.strip_prefix(root).unwrap())
        });
        dirs
    }
}

pub fn is_commit_id(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_source_name(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && !name.ends_with('.')
}

pub fn validate_git_url(url: &str) -> Result<(), &'static str> {
    let local = url.starts_with("file://")
        || Path::new(url).is_absolute()
        || url.starts_with("./")
        || url.starts_with("../");
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next());
    if url.contains(['\n', '\r', '\0'])
        || !local && host.is_none_or(|host| host.is_empty() || host.contains('@'))
    {
        return Err("use a credential-free HTTPS Git URL or a local Git repository path");
    }
    Ok(())
}

pub fn validate_source(name: &str, source: &SourceDependency) -> Result<(), &'static str> {
    if !is_source_name(name) {
        return Err("expected a single library name");
    }
    if let Some(plugin) = &source.build {
        if !is_source_name(plugin) {
            return Err("build must name a plugin, without a path");
        }
        if !source.with.is_empty() {
            return Err("use build_options instead of with for a build plugin");
        }
    } else if !source.build_options.is_empty() {
        return Err("build_options requires a build plugin");
    }
    if source
        .files
        .iter()
        .any(|file| file.is_empty() || file.starts_with('.') || file.contains(['/', '\\', ':']))
    {
        return Err("files must name visible top-level files or directories");
    }
    if source
        .path
        .as_ref()
        .is_some_and(|p| p.as_os_str().is_empty())
    {
        return Err("path cannot be empty");
    }
    if let Some(url) = &source.git {
        validate_git_url(url)?;
        if source.tag.is_none() && source.rev.is_none() {
            return Err("git requires a tag or a full commit ID in rev");
        }
        if let Some(tag) = &source.tag
            && (tag.is_empty()
                || tag.starts_with('-')
                || tag.contains("..")
                || !tag
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"./_+-".contains(&b)))
        {
            return Err("invalid Git tag");
        }
        if let Some(rev) = &source.rev
            && !is_commit_id(rev)
        {
            return Err("rev must be a full Git commit ID");
        }
    } else if source.path.is_none() || source.rev.is_some() || source.tag.is_some() {
        return Err("use path for a local dependency or git with tag or rev");
    }
    Ok(())
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum TestRunner {
    Native,
    Reframe,
}

/// Without `dependencies`, an environment inherits the native package lists.
/// An explicit table replaces them and keeps the source libraries.
#[derive(Default, Deserialize)]
pub struct Environment {
    #[serde(default, rename = "dependencies", deserialize_with = "packages_only")]
    pub packages: Option<Packages>,
    // The flattened settings below would accept the old name.
    #[serde(default, rename = "packages", deserialize_with = "dependencies::moved")]
    _packages: Option<Packages>,
    pub test_runner: Option<TestRunner>,
    // The Linux HPC crate owns the detailed schemas and validation of these tables.
    #[serde(flatten)]
    pub settings: toml::Table,
}

pub const ENVIRONMENT: &str = "EASYPP_ENVIRONMENT";

/// None preserves automatic discovery in projects without profiles.
/// "local" explicitly selects project defaults without cluster discovery.
pub fn select_environment(
    root: &Path,
    requested: Option<&str>,
    slurm: bool,
) -> Result<Option<String>, String> {
    let profiles = read(root)?.environment;
    let variable = std::env::var(ENVIRONMENT).ok();
    let requested = requested.or(variable.as_deref());
    let cluster = slurm
        || cfg!(target_os = "linux")
            && (std::env::var_os("SLURM_JOB_ID").is_some_and(|s| !s.is_empty())
                || std::env::var_os("LMOD_CMD").is_some_and(|s| Path::new(&s).is_absolute()));
    let name = match requested {
        Some(name) => name,
        None if profiles.is_empty() => return Ok(None),
        None if cluster && profiles.contains_key("hpc") => "hpc",
        None => "local",
    };
    if name != "local" && !profiles.contains_key(name) {
        return Err(format!("unknown environment {name:?} in easypp.conf"));
    }
    Ok(Some(name.to_owned()))
}

impl Configuration {
    fn apply_environment(&mut self, name: Option<&str>) -> Result<(), String> {
        if let Some(name) = name {
            let profile = self
                .environment
                .get_mut(name)
                .ok_or_else(|| format!("unknown environment {name:?} in easypp.conf"))?;
            if let Some(packages) = &mut profile.packages {
                self.dependencies.packages = std::mem::take(packages);
                self.dependency_manager = None;
            }
        }
        Ok(())
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetPackages {
    #[serde(rename = "dependencies", deserialize_with = "packages_only")]
    pub packages: Packages,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "lowercase")]
pub enum DependencyManagerKind {
    #[default]
    None,
    Conan,
    Vcpkg,
    Spack,
    Mxe,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourcePattern(Pattern);

impl<'de> Deserialize<'de> for SourcePattern {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value.is_empty()
            || !Path::new(&value)
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(D::Error::custom(
                "expected a project-relative source pattern",
            ));
        }
        Pattern::new(&value).map(Self).map_err(D::Error::custom)
    }
}

impl SourcePattern {
    fn literal(path: &Path) -> Self {
        let text = Pattern::escape(&path.to_string_lossy());
        Self(Pattern::new(&text).expect("an escaped pattern is valid"))
    }

    /// The same pattern for the files of a library in `directory`.
    fn inside(&self, directory: &Path) -> Self {
        let directory = Self::literal(directory);
        let text = format!("{}/{}", directory.0.as_str(), self.0.as_str());
        Self(Pattern::new(&text).expect("two valid patterns"))
    }

    pub(crate) fn matches(&self, source: &Path) -> bool {
        source.ancestors().any(|path| {
            self.0.matches_path_with(
                path,
                MatchOptions {
                    require_literal_separator: true,
                    ..MatchOptions::new()
                },
            )
        })
    }
}

pub fn excluded(rules: &[SourcePattern], source: &Path) -> bool {
    rules.iter().any(|rule| rule.matches(source))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompileRule {
    pub path: SourcePattern,
    pub flags: Vec<String>,
    #[serde(skip)]
    scope: PathBuf,
}

/// The project's own rules whose path has no wildcard and does not exist.
/// Generated files and downloaded sources can appear later.
pub fn unmatched_paths<'a>(rules: &'a [CompileRule], root: &Path) -> Vec<&'a str> {
    rules
        .iter()
        .filter(|rule| rule.scope.as_os_str().is_empty())
        .map(|rule| rule.path.0.as_str())
        .filter(|path| !path.contains(['*', '?', '[']))
        .filter(|path| {
            ![crate::layout::BUILD_DIR, MANAGED_SOURCES]
                .iter()
                .any(|dir| Path::new(path).starts_with(dir))
        })
        .filter(|path| !root.join(path).exists())
        .collect()
}

/// Advice for flags that look like several in one string: the compiler gets
/// `"-DA -DB"` or `"-I include"` as one argument. Spaces in a value are fine.
pub fn joined_flags(rules: &[CompileRule]) -> Vec<String> {
    let flags = rules
        .iter()
        .filter(|rule| !rule.scope.starts_with(layout::THIRDPARTY_DIR))
        .flat_map(|rule| rule.flags.iter().map(move |flag| (rule, flag)));
    flags
        .filter(|(_, flag)| flag.starts_with('-') && !flag.contains(['"', '\'']))
        .filter_map(|(rule, flag)| {
            let parts: Vec<_> = flag.split_whitespace().collect();
            let several = parts.iter().skip(1).any(|part| {
                let name = part.trim_start_matches('-');
                name != *part && name.starts_with(|c: char| c.is_ascii_alphabetic())
            });
            // -I include, -D NAME
            let apart = parts.len() > 1 && parts[0].len() == 2;
            (several || apart).then(|| {
                format!(
                    "{}: {flag:?} is a single compiler argument. Write each part in its own quotes: flags = {parts:?}",
                    rule.scope.join(FILE).display()
                )
            })
        })
        .collect()
}

/// A settings file with a name that easypp does not read: easypp.toml,
/// Easypp.conf, or the easypp.conf.txt that Notepad saves.
pub fn misnamed(root: &Path) -> Option<String> {
    if root.join(FILE).exists() {
        return None;
    }
    let found = layout::sorted_entries(root).into_iter().find(|path| {
        path.is_file()
            && path.file_name().is_some_and(|name| {
                ["easypp.toml", FILE, "easypp.conf.txt"]
                    .iter()
                    .any(|wrong| name.eq_ignore_ascii_case(wrong))
            })
    })?;
    Some(format!(
        "{} is not used. Rename it to {FILE}",
        Path::new(found.file_name()?).display()
    ))
}

pub fn compile_options<'a>(
    rules: &'a [CompileRule],
    source: &Path,
) -> impl Iterator<Item = &'a String> + use<'a> {
    let matching: Vec<_> = rules
        .iter()
        .filter(|rule| {
            source
                .strip_prefix(&rule.scope)
                .is_ok_and(|relative| rule.path.matches(relative))
        })
        .collect();
    matching.into_iter().flat_map(|rule| &rule.flags)
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum SoapBackend {
    Kdsoap,
    Gsoap,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoapBinding {
    pub component: Option<PathBuf>,
    pub wsdl: PathBuf,
    pub backend: SoapBackend,
    pub header: Option<String>,
}

fn read_file<T: Default + DeserializeOwned>(path: &Path) -> Result<T, String> {
    let mut file = match generated::open_regular(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(T::default()),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let mut text = String::new();
    file.read_to_string(&mut text)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    toml::from_str(&text).map_err(|error| {
        let message = error.to_string();
        let help = if message.contains("invalid type: map, expected a sequence") {
            "\nWrite the name in double brackets, such as [[compile]]. Repeat it for each entry."
        } else if message.contains("expected a sequence") {
            "\nWrite a list in square brackets, such as [\"first\", \"second\"]."
        } else if message.contains("unknown field `packages`") {
            dependencies::MOVED
        } else {
            ""
        };
        format!("invalid {}: {}{help}", path.display(), message.trim_end())
    })
}

fn validate_sources(path: &Path, dependencies: &SourceDependencies) -> Result<(), String> {
    for (name, source) in dependencies {
        validate_source(name, source)
            .map_err(|e| format!("{}: dependencies.{name}: {e}", path.display()))?;
    }
    Ok(())
}

/// Formatting needs valid selection rules even when build inputs such as
/// SOAP definitions are not available in the checkout.
pub fn read_exclusions(root: &Path) -> Result<Vec<SourcePattern>, String> {
    Ok(read_file::<Configuration>(&root.join(FILE))?.exclude)
}

pub fn read(root: &Path) -> Result<Configuration, String> {
    let path = root.join(FILE);
    let configuration: Configuration = read_file(&path)?;
    if let Some(prefix) = &configuration.pkg_config_prefix {
        if prefix.as_os_str().is_empty() {
            return Err(format!(
                "{}: pkg_config_prefix cannot be empty",
                path.display()
            ));
        }
        std::env::join_paths([root.join(prefix)])
            .map_err(|e| format!("{}: invalid pkg_config_prefix: {e}", path.display()))?;
    }
    validate_sources(&path, &configuration.dependencies.sources)?;
    options::validate(&configuration.options).map_err(|e| format!("{}: {e}", path.display()))?;
    for (name, profile) in &configuration.environment {
        if !is_source_name(name) || name == "local" {
            return Err(format!(
                "{}: invalid or reserved environment name {name:?}",
                path.display()
            ));
        }
        for (key, value) in &profile.settings {
            if !matches!(key.as_str(), "lmod" | "easybuild" | "slurm") || !value.is_table() {
                return Err(format!(
                    "{}: invalid environment.{name}.{key} section",
                    path.display()
                ));
            }
        }
    }
    if let Some(version) = &configuration.version
        && (version.split('.').count() > 4
            || !version.split('.').all(|part| {
                !part.is_empty()
                    && part.bytes().all(|c| c.is_ascii_digit())
                    && part.parse::<u32>().is_ok()
            }))
    {
        return Err(format!(
            "{}: version must contain one to four numeric components, for example \"1.2.3\"",
            path.display()
        ));
    }
    for binding in &configuration.soap {
        let relative = |p: &Path| {
            !p.as_os_str().is_empty()
                && p.components()
                    .all(|part| matches!(part, Component::Normal(_)))
        };
        if !relative(&binding.wsdl) || binding.wsdl.extension().is_none_or(|ext| ext != "wsdl") {
            return Err(format!(
                "{}: SOAP wsdl must be a project-relative .wsdl path: {}",
                path.display(),
                binding.wsdl.display()
            ));
        }
        if !root.join(&binding.wsdl).is_file() {
            return Err(format!(
                "{}: SOAP WSDL does not exist: {}",
                path.display(),
                binding.wsdl.display()
            ));
        }
        let is_entry = |entry: &Path| {
            entry.parent().is_some_and(|parent| {
                [
                    layout::LIBS_DIR,
                    layout::THIRDPARTY_DIR,
                    layout::BIN_DIR,
                    layout::TESTS_DIR,
                ]
                .iter()
                .any(|dir| parent == Path::new(dir))
            })
        };
        if binding.component.is_none() && !binding.wsdl.ancestors().skip(1).any(is_entry) {
            return Err(format!(
                "{}: set component for the SOAP WSDL at {}",
                path.display(),
                binding.wsdl.display()
            ));
        }
        if binding.component.as_deref().is_some_and(|p| !relative(p)) {
            return Err(format!(
                "{}: SOAP component must be a project-relative path",
                path.display()
            ));
        }
        if let Some(component) = &binding.component
            && (!is_entry(component) || !root.join(component).exists())
        {
            return Err(format!(
                "{}: SOAP component must name a project target: {}",
                path.display(),
                component.display()
            ));
        }
        if binding.header.as_deref().is_some_and(|h| !header_name(h)) {
            return Err(format!(
                "{}: SOAP header must be a .h filename using letters, digits, dots, underscores or hyphens",
                path.display()
            ));
        }
    }
    Ok(configuration)
}

pub fn header_name(header: &str) -> bool {
    header.strip_suffix(".h").is_some_and(|stem| {
        !stem.is_empty()
            && stem
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    })
}
