//! System libraries.
//!
//! An `#include` that is not part of the project is looked up in the
//! compiler's own search folders (`/usr/local/include`, `/usr/include`, ...),
//! and mapped to a library:
//!
//! 1. a pkg-config package whose name matches the header (`<SDL2/SDL.h>` ->
//!    `sdl2`, `<curl/curl.h>` -> `libcurl`), or whose private include folder
//!    contains it (`<SDL.h>` lives in `/usr/include/SDL2`, owned by `sdl2`);
//! 2. otherwise a library in the linker's search path, such as `libfoo.so`,
//!    `libfoo.dylib`, `libfoo.dll.a`, `foo.lib` or `libfoo.a` for `<foo.h>`.
//!
//! Flags for packages come from `pkg-config` (which follows `Requires:`), or
//! from the `.pc` file itself when `pkg-config` is not installed. On Linux
//! the linker drops unnecessary shared libraries with `--as-needed`.

mod discovery;
mod exports;
mod header_names;
pub mod host_cache;
mod scripts;

use self::discovery::query_pkg_flags;
pub use self::discovery::{
    Package, Snapshot, package_metadata, pkg_config_paths, watched_packages,
};
pub(crate) use self::discovery::{pkg_config_command, pkg_variable};
use self::header_names::{
    module_library, module_parts, names, ugly_companions, ugly_known_providers, without_api_digits,
};

use easypp_core::{
    cross,
    options::Options,
    project_config::{HeaderPin, validate_header_pin},
    source::{CUDA_RUNTIME_HEADERS, HIP_RUNTIME_HEADERS, Lang, NCCL_HEADER, OPENMP_PRAGMA},
    toolchain, ui,
};
use std::cell::{OnceCell, RefCell};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;

static HEADER_PROVIDERS: LazyLock<Result<BTreeMap<String, String>, String>> = LazyLock::new(|| {
    let variable = toolchain::HEADER_PROVIDERS;
    let Some(value) = std::env::var_os(variable).filter(|value| !value.is_empty()) else {
        return Ok(BTreeMap::new());
    };
    let value = value
        .to_str()
        .ok_or_else(|| format!("{variable} must be UTF-8"))?;
    let pins: BTreeMap<String, String> = serde_json::from_str(value).map_err(|error| {
        format!("{variable} must be a JSON object mapping headers to package names: {error}")
    })?;
    for (header, package) in &pins {
        validate_header_pin(header, package)
            .map_err(|error| format!("{variable} has an {error}"))?;
    }
    Ok(pins)
});

pub fn validate_header_providers() -> Result<(), String> {
    HEADER_PROVIDERS.as_ref().map(|_| ()).map_err(Clone::clone)
}

/// The runtime library of generated C code for SOAP.
pub const GSOAP_C: &str = "gsoap";
/// Its header needs `locale_t`, and generated C headers contain empty structs.
pub const GSOAP_C_FLAGS: [&str; 2] = ["-D_GNU_SOURCE", "-Wno-pedantic"];
/// How CMake finds the package with the targets of KD SOAP.
pub const KDSOAP_CMAKE_PACKAGE: &str = "KDSoap CONFIG NAMES KDSoap-qt6 KDSoap-Qt6 KDSoap";

/// The pins of the user, which win over the choices of a project.
fn environment_pins() -> Option<&'static BTreeMap<String, String>> {
    HEADER_PROVIDERS.as_ref().ok()
}

/// All pins of a build, as a value for `EASYPP_HEADER_PROVIDERS`.
pub fn header_providers(opts: &Options) -> Option<String> {
    let pins = (opts.header_pins().iter()).map(|(header, pin)| (header, &pin.package));
    let pins: BTreeMap<_, _> = pins
        .chain(environment_pins().into_iter().flatten())
        .collect();
    (!pins.is_empty()).then(|| serde_json::json!(pins).to_string())
}

/// Qt tests run without a display and report Qt's own warnings. Without a
/// platform, Qt aborts before the first test function; without stderr
/// logging, it sends the reason to the system journal. Variables the user
/// set win, so `QT_QPA_PLATFORM=xcb easypp test` shows the windows.
pub const QT_TEST_ENVIRONMENT: [(&str, &str); 2] = [
    ("QT_QPA_PLATFORM", "offscreen"),
    ("QT_FORCE_STDERR_LOGGING", "1"),
];

fn private_module(name: &str) -> Option<&str> {
    name.strip_prefix("Qt6::")?.strip_suffix("Private")
}

#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum SysDep {
    /// A pkg-config package, by `.pc` file name.
    Pkg(String),
    /// A plain `-l<name>`. `dir` is set when the linker does not search it by default.
    Lib {
        name: String,
        dir: Option<PathBuf>,
        include_dir: Option<PathBuf>,
    },
    /// OpenMP: `-fopenmp` when compiling and linking. Found from `<omp.h>` or
    /// from any `#pragma omp` line, since pragmas need no header.
    OpenMp,
    CudaRuntime,
    HipRuntime,
    /// An imported target of an installed CMake package without a `.pc` file.
    CMake {
        target: String,
        /// The name for `find_package`.
        package: String,
        /// Whether it uses Qt 6.
        qt: bool,
    },
    /// An installed CMake package matching a namespaced include.
    Component {
        package: String,
        component: String,
        include_dir: PathBuf,
        library: Option<String>,
    },
}

pub struct HeaderResolution {
    pub provider: Option<SysDep>,
    pub rule: &'static str,
    pub provider_header: Option<PathBuf>,
    pub other_packages: Vec<HeaderCandidate>,
    pub compiler_header: Option<PathBuf>,
}

pub struct HeaderCandidate {
    pub name: String,
    pub header: PathBuf,
    pub unsupported: bool,
}

impl SysDep {
    /// Whether this dependency supplies an MPI implementation.
    pub fn is_mpi(&self) -> bool {
        match self {
            Self::Pkg(name) => easypp_core::source::MPI_PACKAGES.contains(&name.as_str()),
            Self::Lib { name, .. } => mpi_library(name),
            _ => false,
        }
    }

    /// Whether it belongs to Qt 6. Qt 5 is not supported.
    pub fn is_qt(&self) -> bool {
        match self {
            Self::Pkg(name) => name.starts_with("Qt6"),
            Self::CMake { qt, .. } => *qt,
            _ => false,
        }
    }

    pub fn label(&self) -> String {
        match self {
            SysDep::Pkg(name) if let Some(manager) = crate::dependency::provider(name) => {
                format!("{name} ({manager})")
            }
            SysDep::Pkg(name) | SysDep::CMake { target: name, .. } => name.clone(),
            SysDep::OpenMp => "openmp".into(),
            SysDep::HipRuntime => "HIP runtime".into(),
            SysDep::CudaRuntime => "CUDA runtime".into(),
            SysDep::Component {
                package,
                component,
                library,
                ..
            } => library.as_ref().map_or_else(
                || format!("{package}::{component} (headers)"),
                |name| format!("-l{name}"),
            ),
            SysDep::Lib {
                name, dir: None, ..
            } => format!("-l{name}"),
            SysDep::Lib {
                name,
                dir: Some(dir),
                ..
            } => format!("-l{name} ({})", dir.display()),
        }
    }
}

/// Headers that live in libc but whose code is in a separate library.
fn libc_extra(include: &str) -> Option<&'static str> {
    match include {
        "math.h" | "complex.h" | "tgmath.h" | "fenv.h" => Some("m"),
        _ => None,
    }
}

/// Headers whose code glibc kept in separate libraries before version 2.34.
fn split_libc(include: &str) -> Option<&'static str> {
    match include {
        "dlfcn.h" => Some("dl"),
        "pthread.h" | "semaphore.h" | "thread" | "mutex" | "shared_mutex"
        | "condition_variable" | "future" => Some("pthread"),
        "aio.h" | "mqueue.h" | "sys/mman.h" => Some("rt"),
        _ => None,
    }
}

/// Compile flags and link flags.
pub type Flags = (Vec<String>, Vec<String>);

pub type Answers = (HashMap<String, Option<SysDep>>, HashMap<String, Flags>);

pub struct System {
    snapshot: Snapshot,
    /// Targets with include folders of their own, tried after all packages.
    cmake: Vec<Package>,
    by_name: HashMap<String, usize>,
    by_exact_name: HashMap<String, usize>,
    versioned_packages: HashMap<String, (Vec<u32>, usize)>,
    managed_packages: Vec<usize>,
    resolved: RefCell<HashMap<String, Option<SysDep>>>,
    pkg_flags: RefCell<HashMap<String, Flags>>,
    component_flags: RefCell<HashMap<String, Vec<String>>>,
    component_packages: RefCell<HashMap<(PathBuf, String), Option<String>>>,
    exports: RefCell<HashMap<PathBuf, exports::Names>>,
    import_libraries: OnceCell<Vec<exports::ImportLibrary>>,
    /// Where the selected options take headers from.
    choices: BTreeMap<String, HeaderPin>,
}

/// Conventional library directories next to an SDK's include directory,
/// including multiarch subdirectories on the compiler's library search path.
pub fn sdk_library_dirs<'a>(
    prefix: &Path,
    search: &'a [PathBuf],
) -> impl Iterator<Item = PathBuf> + 'a {
    let lib = prefix.join("lib");
    [lib.clone(), prefix.join("lib64")].into_iter().chain(
        search
            .iter()
            .filter(move |dir| dir.parent() == Some(&lib))
            .cloned(),
    )
}

// Keep the runtime path when a plugin builds shared libraries even though
// the request was static, or when we cannot inspect the directory.
fn archive_only(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return false;
        };
        if name.ends_with(".so") || name.contains(".so.") {
            return false;
        }
    }
    true
}

fn has_library(dir: &Path, name: &str) -> bool {
    library_file(dir, name).is_some()
}

fn library_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let suffixes: &[&str] = if cfg!(target_os = "macos") {
        &["dylib", "a"]
    } else if cfg!(windows) {
        &["dll.a", "a", "lib", "dll"]
    } else {
        &["so", "a"]
    };
    let prefixes: &[&str] = if cfg!(windows) {
        &["lib", ""]
    } else {
        &["lib"]
    };
    suffixes
        .iter()
        .flat_map(|ext| prefixes.iter().map(move |lib| (lib, ext)))
        .map(|(lib, ext)| dir.join(format!("{lib}{name}.{ext}")))
        .find(|path| path.is_file())
}

/// The null-terminated names in the symbol index of a static archive.
fn archive_symbols(path: &Path) -> Option<Vec<u8>> {
    let mut file = fs::File::open(path).ok()?;
    let mut header = [0; 68];
    file.read_exact(&mut header).ok()?;
    // Offsets come first, 32 or 64 bits wide.
    let width = match header[8..24].trim_ascii() {
        b"/" => 4,
        b"/SYM64/" => 8,
        _ => return None,
    };
    let size = std::str::from_utf8(header[56..66].trim_ascii()).ok()?;
    let mut index = Vec::new();
    file.take(size.parse().ok()?).read_to_end(&mut index).ok()?;
    let count = index.get(..width)?;
    let count = count.iter().fold(0, |n, &byte| n << 8 | usize::from(byte));
    let names = count.checked_add(1)?.checked_mul(width)?;
    index.get(names..).map(<[u8]>::to_vec)
}

fn package_include_dirs(flags: &[String]) -> impl Iterator<Item = &Path> {
    use toolchain::Flag;
    toolchain::compile_args(flags)
        .filter(|(kind, dir)| matches!(kind, Flag::Include | Flag::System) && !dir.is_empty())
        .map(|(_, dir)| Path::new(dir))
}

fn header_in_flags(flags: &[String], include: &str) -> Option<PathBuf> {
    package_include_dirs(flags)
        .map(|dir| dir.join(include))
        .find(|path| path.is_file())
}

impl Package {
    /// Headers never resolve to Qt 5.
    fn supported(&self) -> bool {
        !self.name.starts_with("Qt5")
    }

    fn has_header(&self, include: &str) -> bool {
        self.include_dirs
            .iter()
            .any(|dir| dir.join(include).is_file())
    }
}

impl Snapshot {
    fn into_system(self) -> System {
        System::new(self, HashMap::new(), HashMap::new())
    }
}

impl System {
    /// Asks the compiler and pkg-config from scratch.
    pub fn detect(cross: Option<&cross::Target>) -> System {
        cross
            .map_or_else(Snapshot::detect, Snapshot::detect_cross)
            .into_system()
    }

    pub fn detect_cached_host() -> System {
        Snapshot::detect_with_host_cache().into_system()
    }

    /// Builds the lookup state from a snapshot and previously resolved answers.
    pub fn new(
        snapshot: Snapshot,
        resolved: HashMap<String, Option<SysDep>>,
        pkg_flags: HashMap<String, Flags>,
    ) -> System {
        let mut by_name = HashMap::new();
        let mut by_exact_name = HashMap::new();
        let mut versioned_packages = HashMap::new();
        for (i, package) in snapshot.packages.iter().enumerate() {
            if package.supported() {
                by_name.entry(normalize(&package.name)).or_insert(i);
                by_exact_name.entry(package.name.clone()).or_insert(i);
                if let Some((base, version)) = package_api_version(&package.name) {
                    let entry = versioned_packages
                        .entry(base.to_ascii_lowercase())
                        .or_insert_with(|| (version.clone(), i));
                    if version > entry.0 {
                        *entry = (version, i);
                    }
                }
            }
        }
        let managed_packages = crate::dependency::metadata_files()
            .iter()
            .filter_map(|path| path.file_stem()?.to_str())
            .filter_map(|name| by_exact_name.get(name).copied())
            .collect();
        let cmake = crate::cmake::header_index(&snapshot.cmake_targets, &snapshot.include_dirs);
        System {
            cmake,
            snapshot,
            by_name,
            by_exact_name,
            versioned_packages,
            managed_packages,
            resolved: RefCell::new(resolved),
            pkg_flags: RefCell::new(pkg_flags),
            component_flags: RefCell::new(HashMap::new()),
            exports: RefCell::default(),
            import_libraries: OnceCell::new(),
            component_packages: RefCell::default(),
            choices: BTreeMap::new(),
        }
    }

    /// Takes headers from the packages that the selected options name.
    pub fn with_choices(mut self, opts: &Options) -> Self {
        self.choices = opts.header_pins().clone();
        if let Some(pins) = environment_pins() {
            self.choices.retain(|header, _| !pins.contains_key(header));
        }
        // Stored answers do not depend on the options.
        let resolved = self.resolved.get_mut();
        resolved.retain(|header, _| !self.choices.contains_key(header));
        self
    }

    fn pinned_provider(&self, header: &str) -> Option<&str> {
        let environment = environment_pins().and_then(|pins| pins.get(header));
        environment
            .or_else(|| Some(&self.choices.get(header)?.package))
            .map(String::as_str)
    }

    fn pinned_package(&self, name: &str) -> bool {
        environment_pins().is_some_and(|pins| pins.values().any(|pin| pin == name))
            || self.choices.values().any(|pin| pin.package == name)
    }

    /// Packages that are pinned, and then all others.
    fn pinned_first<'a>(
        &self,
        deps: impl Iterator<Item = &'a SysDep> + Clone,
    ) -> impl Iterator<Item = &'a SysDep> {
        let pinned = |dep: &&SysDep| matches!(dep, SysDep::Pkg(name) | SysDep::CMake { target: name, .. } if self.pinned_package(name));
        let (first, rest): (Vec<_>, Vec<_>) = deps.partition(pinned);
        first.into_iter().chain(rest)
    }

    pub fn into_snapshot(self) -> Snapshot {
        self.snapshot
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// CMake configs can appear or disappear inside an existing SDK directory.
    /// Keep these lookups local to this run instead of persisting stale answers.
    pub fn answers(&self) -> Answers {
        let mut headers = self.resolved.borrow().clone();
        headers.retain(|include, _| !self.choices.contains_key(include));
        let packages = self.component_packages.borrow();
        let namespaces: BTreeSet<_> = packages.keys().map(|(_, name)| name.as_str()).collect();
        if !namespaces.is_empty() {
            headers.retain(|include, _| {
                !include
                    .split_once('/')
                    .is_some_and(|(name, _)| namespaces.contains(name))
            });
        }
        (headers, self.pkg_flags.borrow().clone())
    }

    pub fn package(&self, name: &str) -> Option<SysDep> {
        self.by_exact_name
            .get(name)
            .or_else(|| self.by_name.get(&normalize(name)))
            .map(|&i| SysDep::Pkg(self.snapshot.packages[i].name.clone()))
    }

    /// A pkg-config package, or a CMake target when no package has that name.
    pub(crate) fn named_provider(&self, name: &str) -> Option<SysDep> {
        self.exact_package(name)
            .or_else(|| self.cmake_dep(name).ok())
    }

    pub(crate) fn exact_package(&self, name: &str) -> Option<SysDep> {
        self.by_exact_name
            .get(name)
            .map(|&i| SysDep::Pkg(self.snapshot.packages[i].name.clone()))
    }

    /// The system library behind an `#include`, if any.
    pub fn resolve(&self, include: &str) -> Option<SysDep> {
        if let Some(hit) = self.resolved.borrow().get(include) {
            return hit.clone();
        }
        self.lookup(include, None).0
    }

    /// Direct linker names for an inferred header provider. Explicit pins and
    /// compiler runtime libraries do not imply a copy of a project library.
    pub fn inferred_library_names<'a>(&'a self, include: &str, dep: &'a SysDep) -> &'a [String] {
        if self.pinned_provider(include).is_some() {
            return &[];
        }
        match dep {
            SysDep::Pkg(name) => self.by_exact_name.get(name).map_or(&[], |&index| {
                &self.snapshot.packages[index].declared_libraries
            }),
            SysDep::CMake { target, .. } => self
                .cmake
                .iter()
                .find(|package| package.name == *target)
                .map_or(&[], |package| &package.declared_libraries),
            SysDep::Lib { name, .. } if self.libc_library(include).is_none() => {
                std::slice::from_ref(name)
            }
            SysDep::Component {
                library: Some(name),
                ..
            } => std::slice::from_ref(name),
            _ => &[],
        }
    }

    /// The library with the code of a C library header. Newer glibc versions
    /// have only an empty static library in place of the ones they merged.
    fn libc_library(&self, include: &str) -> Option<&'static str> {
        libc_extra(include).or_else(|| {
            split_libc(include).filter(|name| {
                self.snapshot
                    .default_lib_dirs
                    .iter()
                    .any(|dir| dir.join(format!("lib{name}.so")).is_file())
            })
        })
    }

    fn compiler_header_dir(&self, include: &str) -> Option<&PathBuf> {
        self.snapshot
            .include_dirs
            .iter()
            .find(|dir| dir.join(include).is_file())
    }

    /// Headers found by the compiler outside its built-in and standard library paths.
    pub fn is_system_header(&self, include: &str) -> bool {
        self.compiler_header_dir(include)
            .is_some_and(|dir| !self.snapshot.builtin_dirs.contains(dir))
    }

    /// Whether the compiler finds the header without any flags.
    pub fn has_compiler_header(&self, include: &str) -> bool {
        self.compiler_header_dir(include).is_some()
    }

    /// Whether the header at this path belongs to the provider of `include`,
    /// and not only shares its name with a header of an installed package.
    pub fn supplies(&self, include: &str, header: &Path) -> bool {
        match self.resolve(include) {
            Some(SysDep::Pkg(name)) if self.pinned_provider(include).is_none() => {
                let package = &self.snapshot.packages[self.by_exact_name[&name]];
                !package.has_header(include)
                    || package.include_dirs.iter().any(|dir| {
                        dir.join(include)
                            .canonicalize()
                            .is_ok_and(|path| path == header)
                    })
            }
            dep => dep.is_some(),
        }
    }

    /// Check whether the current compiler and dependency resolver can use a header.
    pub fn has_header(&self, include: &str) -> bool {
        if self.pinned_provider(include).is_some() {
            return self.check_header_provider(include).is_ok();
        }
        let compiler_header = self.compiler_header_dir(include).is_some();
        match self.resolve(include) {
            Some(SysDep::Pkg(name)) => {
                let package = &self.snapshot.packages[self.by_exact_name[&name]];
                (compiler_header || package.has_header(include))
                    && self.try_flags_for(&name).is_ok()
            }
            // Only targets with this header and usable flags are selected.
            Some(SysDep::CMake { .. }) => true,
            // A standalone mpi.h does not identify a usable MPI installation.
            _ => compiler_header && (include != "mpi.h" || self.mpi_beside_header().is_some()),
        }
    }

    /// Validate an Lmod candidate using the same dependency flags as a build.
    pub fn links_header(
        &self,
        include: &str,
        scratch: &Path,
        diagnose: bool,
    ) -> Result<(), Vec<String>> {
        self.check_header_provider(include)
            .map_err(|error| vec![error])?;
        if include.contains(['\n', '\r', '>', '\0']) {
            return Err(vec!["invalid header name".into()]);
        }
        let deps: Vec<_> = self.resolve(include).into_iter().collect();
        let compile = self.compile_flags(&deps.iter().cloned().collect());
        let link = self.link_flags(&deps);
        let output = scratch.join("probe");
        let mut errors = Vec::new();
        let stderr = scratch.join("probe.stderr");
        for (lang, filename, standard) in [
            (Lang::Cpp, "probe.cpp", toolchain::CPP_STD),
            (Lang::C, "probe.c", "-std=c2x"),
        ] {
            let input = scratch.join(filename);
            if let Err(error) = fs::write(
                &input,
                format!("#include <{include}>\nint main(void) {{ return 0; }}\n"),
            ) {
                return Err(vec![format!("cannot write probe source: {error}")]);
            }
            let capture = diagnose
                .then(|| fs::File::create(&stderr))
                .and_then(Result::ok);
            let captured = capture.is_some();
            let compiler = toolchain::host(lang);
            let status = compiler
                .command()
                .arg(standard)
                .args(toolchain::compile_flags(lang))
                .args(&compile)
                .arg(input)
                .args(toolchain::link_flags())
                .args(&link)
                .arg("-o")
                .arg(&output)
                .stdout(Stdio::null())
                .stderr(capture.map_or_else(Stdio::null, Stdio::from))
                .status();
            if status.as_ref().is_ok_and(|status| status.success()) {
                return Ok(());
            }
            if diagnose {
                let mut bytes = Vec::new();
                if captured && let Ok(file) = fs::File::open(&stderr) {
                    let _ = file.take(4096).read_to_end(&mut bytes);
                }
                let detail = String::from_utf8_lossy(&bytes);
                if detail.trim().is_empty() {
                    let status =
                        status.map_or_else(|error| error.to_string(), |status| status.to_string());
                    errors.push(format!("{compiler}: {status}"));
                } else {
                    errors.push(format!("{compiler}: {}", detail.trim_end()));
                }
            }
        }
        Err(errors)
    }

    /// Describe the same resolution rule used by a build.
    pub fn explain_header(&self, include: &str) -> HeaderResolution {
        let mut matches = Vec::new();
        let (provider, rule) = self.lookup(include, Some(&mut matches));
        let selected = match &provider {
            Some(SysDep::Pkg(name) | SysDep::CMake { target: name, .. }) => Some(name.as_str()),
            _ => None,
        };
        matches.sort_by(|a, b| compare_header_matches(include, a, b));
        let provider_header = provider
            .as_ref()
            .filter(|_| self.pinned_provider(include).is_some())
            .and_then(|dep| self.provider_flags(dep).ok())
            .and_then(|(flags, _)| header_in_flags(&flags, include))
            .or_else(|| {
                matches
                    .iter()
                    .find(|(package, _)| Some(package.name.as_str()) == selected)
                    .map(|(_, directory)| directory.join(include))
            });
        let mut seen = BTreeSet::new();
        let other_packages = matches
            .into_iter()
            .filter(|(package, _)| Some(package.name.as_str()) != selected)
            .filter(|(package, _)| seen.insert(package.name.as_str()))
            .map(|(package, directory)| HeaderCandidate {
                name: package.name.clone(),
                header: directory.join(include),
                unsupported: !package.supported(),
            })
            .collect();
        let compiler_header = self
            .compiler_header_dir(include)
            .map(|dir| dir.join(include));
        HeaderResolution {
            provider,
            rule,
            provider_header,
            other_packages,
            compiler_header,
        }
    }

    /// Stream matches for builds and HPC probes. Only explanations need
    /// the alternatives, including packages excluded from selection.
    fn lookup<'a>(
        &'a self,
        include: &'a str,
        alternatives: Option<&mut Vec<HeaderMatch<'a>>>,
    ) -> (Option<SysDep>, &'static str) {
        let packages = header_matches(&self.snapshot.packages, include);
        let targets = header_matches(&self.cmake, include);
        let mut found = if let Some(matches) = alternatives {
            matches.extend(packages);
            let count = matches.len();
            if !matches.iter().any(|(package, _)| package.supported()) {
                matches.extend(targets);
            }
            let (packages, targets) = matches.split_at(count);
            self.find_provider(include, packages.iter().copied(), targets.iter().copied())
        } else {
            self.find_provider(include, packages, targets)
        };
        if let Some(SysDep::Pkg(name)) = &found.0
            && self.pinned_provider(include).is_none()
            && self.has_compiler_header(include)
            && self.links_startup_code(name)
        {
            found = (
                None,
                "header is in compiler search paths; its package links only standalone tools",
            );
        }
        self.resolved
            .borrow_mut()
            .insert(include.to_owned(), found.0.clone());
        found
    }

    /// Whether a package links an archive that defines `_start`. The C library
    /// already gives programs one, so such archives are for standalone tools:
    /// valgrind.pc is for writing Valgrind tools, not for <valgrind/memcheck.h>.
    fn links_startup_code(&self, name: &str) -> bool {
        let flags = &self.snapshot.packages[self.by_exact_name[name]].libs;
        let archive = |library: &str| {
            let dir = library_search_dirs(flags).find(|dir| has_library(dir, library))?;
            let shared = dir.join(format!("lib{library}.so")).exists();
            (!shared).then(|| dir.join(format!("lib{library}.a")))
        };
        cfg!(target_os = "linux")
            && flags
                .iter()
                .filter_map(|flag| archive(flag.strip_prefix("-l")?))
                .filter_map(|path| archive_symbols(&path))
                .any(|names| names.split(|&byte| byte == 0).any(|name| name == b"_start"))
    }

    /// The MPI installation whose mpi.h the compiler finds first, for example
    /// through CPATH. Another one can also be loaded, and mixing the header of
    /// one with the library of the other crashes. Intel's module sets no
    /// pkg-config path.
    fn mpi_beside_header(&self) -> Option<SysDep> {
        let include_dir = self.compiler_header_dir("mpi.h")?;
        let prefix = include_dir.parent()?;
        if [Path::new("/usr"), Path::new("/usr/local")].contains(&prefix) {
            return None;
        }
        let package = easypp_core::source::MPI_PACKAGES
            .iter()
            .filter(|name| self.by_exact_name.contains_key(**name))
            .find(|name| {
                let file = format!("{name}.pc");
                let mut dirs = self.snapshot.pc_dirs.iter();
                dirs.find(|dir| dir.join(&file).is_file())
                    .and_then(|dir| dir.canonicalize().ok())
                    .is_some_and(|dir| dir.starts_with(prefix))
            });
        if let Some(name) = package {
            return Some(SysDep::Pkg((*name).into()));
        }
        ["mpi", "mpich"].into_iter().find_map(|name| {
            let mut dirs = self.snapshot.lib_dirs.iter();
            let dir = dirs.find(|dir| dir.starts_with(prefix) && has_library(dir, name))?;
            Some(self.library(name, dir, include_dir))
        })
    }

    fn find_provider<'a>(
        &self,
        include: &str,
        packages: impl Iterator<Item = HeaderMatch<'a>>,
        targets: impl Iterator<Item = HeaderMatch<'a>>,
    ) -> (Option<SysDep>, &'static str) {
        if let Some(name) = self.pinned_provider(include) {
            return (
                self.named_provider(name),
                if self.choices.contains_key(include) {
                    "provider selected by an option in easypp.conf"
                } else {
                    "provider pinned by EASYPP_HEADER_PROVIDERS"
                },
            );
        }
        if include == "mpi.h"
            && let Some(dep) = self.mpi_beside_header()
        {
            return (
                Some(dep),
                "MPI installation of the header the compiler finds",
            );
        }
        if include == "mpi.h"
            && let Some(dep) = easypp_core::source::MPI_PACKAGES
                .iter()
                .find_map(|name| self.package(name))
        {
            return (Some(dep), "MPI package precedence");
        }
        if HIP_RUNTIME_HEADERS.contains(&include) {
            return (Some(SysDep::HipRuntime), "HIP runtime header");
        }
        if CUDA_RUNTIME_HEADERS.contains(&include) {
            return (Some(SysDep::CudaRuntime), "CUDA runtime header");
        }
        // <omp.h> ships with the compiler, so it would otherwise count as a built-in.
        if include == "omp.h" || include == OPENMP_PRAGMA {
            return (Some(SysDep::OpenMp), "OpenMP header or pragma");
        }
        if let Some((module, _)) = include.split_once("/private/")
            && let Some(module) = module.strip_prefix("Qt")
        {
            let name = format!("Qt6::{module}Private");
            if self
                .by_exact_name
                .get(&name)
                .is_some_and(|&index| self.snapshot.packages[index].has_header(include))
            {
                return (Some(SysDep::Pkg(name)), "version-matched Qt private header");
            }
        }
        if let Some(dep) = self.unqualified_qt_private(include) {
            return (Some(dep), "version-matched Qt private header");
        }
        if let Some(dep) = self.qt_module(include) {
            return (Some(dep), "Qt module name");
        }
        let runtime = |name: &str| SysDep::Lib {
            name: name.into(),
            dir: None,
            include_dir: None,
        };
        if let Some(name) = self.libc_library(include) {
            return (
                Some(runtime(name)),
                "C library header with a separate linker library",
            );
        }

        // GCC keeps the implementation in a separate library. LLVM has none.
        if include == "stacktrace"
            && let Some(dir) = self.compiler_header_dir(include)
            && let Some(name) = ["stdc++exp", "stdc++_libbacktrace"]
                .into_iter()
                .find(|name| self.snapshot.lib_dirs.iter().any(|d| has_library(d, name)))
            && !dir.ends_with("v1")
        {
            return (
                Some(runtime(name)),
                "C++ library header with a separate linker library",
            );
        }

        // Prefer a selected managed package that actually ships this header.
        // This also covers headers that have a system copy under /usr/include.
        let mut managed_matches = self
            .managed_packages
            .iter()
            .map(|&i| &self.snapshot.packages[i])
            .filter(|p| p.has_header(include));
        if let Some(first) = managed_matches.next() {
            // Components such as gtest and gmock can share an include directory.
            let names: Vec<_> = names(include).iter().map(|name| normalize(name)).collect();
            let rank = |p: &Package| {
                let key = normalize(&p.name);
                names.iter().position(|name| *name == key)
            };
            let package = std::iter::once(first)
                .chain(managed_matches)
                .min_by_key(|p| rank(p).unwrap_or(usize::MAX))
                .unwrap();
            return (
                Some(SysDep::Pkg(package.name.clone())),
                "selected managed package supplies the header",
            );
        }

        let compiler_dir = self.compiler_header_dir(include);
        if let Some(provider) = self.ugly_known_provider(include, compiler_dir) {
            return (Some(provider), "library known to provide this header");
        }

        let cmake_provider = |header: &str, matches, rule| match self.select_target(header, matches)
        {
            Ok(dep) => (Some(dep), rule),
            Err(_) => (
                None,
                "no usable CMake target could be selected for this header",
            ),
        };
        // In the compiler's default folders: guess the library from the header's name.
        if let Some(dir) = compiler_dir {
            // libassert provides <libassert/assert.hpp>, not the C assertion macro.
            if include == "assert.h" {
                return (None, "standard C assertion header");
            }
            if self.snapshot.builtin_dirs.contains(dir) {
                return (None, "compiler builtin header");
            }
            let names = self.names_from_path(include, dir);
            let named = self.package_named_like(include, &names);
            let named_rule = "header is in compiler search paths; provider matches its name";
            if named.as_ref().is_some_and(|dep| self.links_libraries(dep)) {
                return (named, named_rule);
            }
            let owner = self.package_with_folder(include, dir);
            let owner_rule = "header is in the include folder of this package";
            if let Some(SysDep::Pkg(name)) = &named {
                // python-3.14 links nothing, but python-3.14-embed does. An
                // unrelated owner may only use a header-only library's folder.
                let related = owner.filter(|owner| {
                    matches!(owner, SysDep::Pkg(owner)
                        if normalize(owner).starts_with(&normalize(name)))
                });
                return if related.is_some() {
                    (related, owner_rule)
                } else {
                    (named, named_rule)
                };
            }
            let provider = self.infer_library(include, dir, &names);
            let linked_component = matches!(
                provider,
                Some(SysDep::Component {
                    library: Some(_),
                    ..
                })
            );
            if !linked_component && owner.is_some() {
                return (owner, owner_rule);
            }
            if !matches!(provider, Some(SysDep::Lib { .. }))
                && let Some(package) = self.package_like_folder(include, dir)
            {
                return (
                    Some(package),
                    "header is in compiler search paths; provider matches its folder",
                );
            }
            if matches!(provider, Some(SysDep::Component { .. })) {
                return (
                    provider,
                    "installed CMake package matches the include namespace",
                );
            }
            if provider.is_some() {
                return (provider, named_rule);
            }
            if let Some((rest, matches)) = nested_headers(folders(&self.cmake), include, dir) {
                return cmake_provider(
                    &rest,
                    matches,
                    "header is in the include folder of this CMake target",
                );
            }
            if let Some(library) = self.windows_library(include, dir) {
                return (
                    Some(library),
                    "library of the Windows compiler exports the functions of this header",
                );
            }
            return (
                None,
                "header is in compiler search paths; no separate library was inferred",
            );
        }

        // Elsewhere: the package whose own include folder holds it. When several
        // do (gtk+-2.0, gtk+-3.0 and gtk4 all have <gtk/gtk.h>), always take the
        // latest version: prefer the most specific (deepest) folder, then the
        // highest version in the folder's name (gtk-4.0 over gtk-3.0, SDL2 over
        // SDL), then a package named for the include prefix when SDKs
        // share a directory, then the fewest folders, then the shortest
        // name (gtk4 over gtk4-x11, which share gtk-4.0).
        let provider = packages
            .filter(|(package, _)| package.supported())
            .min_by(|a, b| compare_header_matches(include, a, b));
        if let Some((package, dir)) = provider {
            if let Some(owner) = self.package_with_functions(include, package, dir) {
                return (
                    Some(owner),
                    "library of a package sharing this include folder has its functions",
                );
            }
            return (
                Some(SysDep::Pkg(package.name.clone())),
                "package header match ranked by include path specificity and version",
            );
        }
        // Then the libraries that only describe themselves to CMake.
        let targets: Vec<_> = targets.collect();
        if targets.is_empty() {
            return (
                None,
                "no compiler header or eligible package supplied this include",
            );
        }
        cmake_provider(
            include,
            targets,
            "CMake target match ranked by include path",
        )
    }

    /// Choose the target for a header, or explain why none can be chosen.
    /// Linking the wrong one would fail later with a less useful message.
    fn select_target(
        &self,
        include: &str,
        mut matches: Vec<HeaderMatch<'_>>,
    ) -> Result<SysDep, String> {
        let unusable = |name: &str, reason: &str| {
            format!(
                "belongs to the CMake target {name}, but {reason}. Pass its flags with \
                 CPPFLAGS and LDFLAGS"
            )
        };
        matches.sort_by(|a, b| compare_header_matches(include, a, b));
        let usable = matches
            .iter()
            .position(|(package, _)| self.cmake_flags(&package.name).is_ok());
        let Some(index) = usable else {
            let name = &matches[0].0.name;
            let reason = self.cmake_flags(name).err().unwrap_or_default();
            return Err(unusable(name, &reason));
        };
        let best = matches[index];
        let targets = &self.snapshot.cmake_targets;
        let package = |name: &str| targets[name].package.as_str();
        let links = |from: &str, to: &str| crate::cmake::closure(targets, from).contains(to);
        let rank = name_rank(include, best.0, best.1);
        let mut alike = vec![best.0];
        let mut other = false;
        for &(rival, dir) in &matches[index + 1..] {
            if name_rank(include, rival, dir) != rank || alike.iter().any(|p| p.name == rival.name)
            {
                continue;
            }
            if dir == best.1 {
                if rival.include_dirs == best.0.include_dirs {
                    alike.push(rival);
                }
            } else if package(&rival.name) != package(&best.0.name)
                && !links(&rival.name, &best.0.name)
                && !links(&best.0.name, &rival.name)
            {
                // Unrelated libraries with a header of the same name.
                alike.push(rival);
                other = true;
            }
        }
        let component = |name: &str| normalize(name.rsplit("::").next().unwrap_or(name));
        let stem = Path::new(include)
            .file_stem()
            .and_then(|name| name.to_str());
        let covers = |name: &str| alike.iter().all(|other| links(name, &other.name));
        let is_main = |name: &str| {
            let package = package(name);
            [package, without_api_digits(package)]
                .iter()
                .any(|package| [normalize(name), component(name)].contains(&normalize(package)))
        };
        let only = |test: &dyn Fn(&str) -> bool| {
            let mut found = alike.iter().filter(|package| test(&package.name));
            found.next().filter(|_| found.next().is_none())
        };
        let choice = if alike.len() == 1 {
            Some(&alike[0])
        } else if other {
            None
        } else {
            only(&|name| stem.is_some_and(|stem| component(name) == normalize(stem)))
                .or_else(|| only(&covers))
                .or_else(|| only(&is_main))
        };
        match choice {
            Some(package) => self
                .cmake_dep(&package.name)
                .map_err(|reason| unusable(&package.name, &reason)),
            None => {
                // A target that links all of these fits, but was not usable.
                let main = matches
                    .iter()
                    .find(|(package, dir)| !other && *dir == best.1 && covers(&package.name));
                if let Some((package, _)) = main
                    && let Err(reason) = self.cmake_flags(&package.name)
                {
                    return Err(unusable(&package.name, &reason));
                }
                let mut names: Vec<_> = alike.iter().map(|p| p.name.as_str()).collect();
                names.sort_unstable();
                Err(format!(
                    "is in the include folders of several CMake targets: {}. Choose one with \
                     {}='{{\"{include}\":\"{}\"}}'",
                    names.join(", "),
                    toolchain::HEADER_PROVIDERS,
                    names[0]
                ))
            }
        }
    }

    /// Why a header of an installed CMake package has no provider.
    pub fn cmake_help(&self, include: &str) -> Option<String> {
        if self.resolve(include).is_some() {
            return None;
        }
        let matches: Vec<_> = header_matches(&self.cmake, include).collect();
        if matches.is_empty() {
            return None;
        }
        self.select_target(include, matches).err()
    }

    fn cmake_dep(&self, name: &str) -> Result<SysDep, String> {
        // A link item can supply flags without being an installed target.
        let targets = &self.snapshot.cmake_targets;
        let target = targets
            .get(name)
            .ok_or_else(|| format!("no installed CMake target named {name}"))?;
        self.cmake_flags(name)?;
        Ok(SysDep::CMake {
            target: name.to_owned(),
            package: target.package.clone(),
            qt: crate::cmake::closure(targets, name)
                .iter()
                .any(|link| link.starts_with("Qt6::")),
        })
    }

    fn cmake_flags(&self, name: &str) -> Result<Flags, String> {
        // CMake targets and pkg-config packages can have the same name.
        let key = format!("cmake:{name}");
        if let Some(flags) = self.pkg_flags.borrow().get(&key) {
            return Ok(flags.clone());
        }
        let mut flags = Flags::default();
        self.collect_cmake_flags(name, &mut BTreeSet::new(), &mut flags)?;
        self.pkg_flags.borrow_mut().insert(key, flags.clone());
        Ok(flags)
    }

    fn collect_cmake_flags(
        &self,
        name: &str,
        seen: &mut BTreeSet<String>,
        flags: &mut Flags,
    ) -> Result<(), String> {
        if !seen.insert(name.to_owned()) {
            return Ok(());
        }
        let (compile, link) = &mut *flags;
        if let Some(target) = self.snapshot.cmake_targets.get(name) {
            if let Some(expression) = target.expression() {
                return Err(format!(
                    "easypp cannot evaluate {expression} in the settings of {name}"
                ));
            }
            compile.extend(
                target
                    .includes
                    .iter()
                    .filter(|dir| {
                        !self
                            .snapshot
                            .include_dirs
                            .iter()
                            .any(|d| d == Path::new(dir))
                    })
                    .map(|dir| format!("-I{dir}")),
            );
            compile.extend(target.definitions.iter().map(|name| format!("-D{name}")));
            compile.extend(target.options.iter().cloned());
            if let Some(location) = &target.location {
                if !Path::new(location).is_file() {
                    return Err(format!("{location} is missing"));
                }
                link.push(location.clone());
                if let Some(dir) = Path::new(location).parent() {
                    link.push(format!("-Wl,-rpath,{}", dir.display()));
                }
            }
            return target
                .links
                .iter()
                .try_for_each(|name| self.collect_cmake_flags(name, seen, flags));
        }
        // pkg-config describes Qt and most other dependencies.
        let joined = name.replace("::", "");
        let repeated = name
            .split_once("::")
            .filter(|(space, component)| space.eq_ignore_ascii_case(component))
            .map(|(_, component)| component);
        let package = self.snapshot.packages.iter().find(|package| {
            package.name.eq_ignore_ascii_case(&joined)
                || repeated.is_some_and(|name| package.name.eq_ignore_ascii_case(name))
        });
        if let Some(package) = package {
            let (cflags, libs) = self.flags_for(&package.name);
            compile.extend(cflags);
            link.extend(libs);
        } else if name.starts_with('-') || Path::new(name).is_absolute() {
            link.push(name.into());
        } else if name == "Threads::Threads" {
            compile.push("-pthread".into());
            link.push("-pthread".into());
        } else if ["OpenMP::OpenMP_CXX", "OpenMP::OpenMP_C"].contains(&name) {
            compile.push("-fopenmp".into());
            link.push("-fopenmp".into());
        } else if ["CUDA::cudart", "CUDA::cudart_static"].contains(&name) {
            // CUDA code needs nvcc, and its programs always link the runtime.
        } else if name == "CUDA::cuda_driver" {
            link.push("-lcuda".into());
        } else if !name.contains("::")
            && self
                .snapshot
                .lib_dirs
                .iter()
                .any(|dir| has_library(dir, name))
        {
            link.push(format!("-l{name}"));
        } else {
            return Err(format!("easypp found no package for its dependency {name}"));
        }
        Ok(())
    }

    /// Flags of a dependency that is described by installed metadata.
    fn provider_flags(&self, dep: &SysDep) -> Result<Flags, String> {
        match dep {
            SysDep::Pkg(name) => self.try_flags_for(name),
            SysDep::CMake { target, .. } => self.cmake_flags(target),
            _ => Ok(Flags::default()),
        }
    }

    /// Flags for a build. Metadata can break after a header was resolved.
    fn flags_of(&self, dep: &SysDep) -> Flags {
        match dep {
            SysDep::Pkg(name) => self.flags_for(name),
            _ => self.provider_flags(dep).unwrap_or_else(|error| {
                ui::warn(&format!("cannot use {}: {error}", dep.label()));
                Flags::default()
            }),
        }
    }

    /// `dep`, after the other libraries that a program using `include` can need.
    pub fn with_companions(&self, include: &str, dep: &SysDep) -> Vec<SysDep> {
        let mut all = Vec::new();
        if include == NCCL_HEADER {
            all.extend(self.resolve(CUDA_RUNTIME_HEADERS[0]));
        }
        if let SysDep::Pkg(package) = dep
            && self.pinned_provider(include).is_none()
        {
            // <QtTestWidgets> makes QTEST_MAIN use QtWidgets.
            if package == "Qt6Test"
                && let Some(module) = include.rsplit('/').next().unwrap().strip_prefix("QtTest")
            {
                all.extend(self.exact_package(&format!("Qt6{module}")));
            }
            let flags = &self.snapshot.packages[self.by_exact_name[package]].libs;
            all.extend(ugly_companions(include, package).iter().filter_map(|name| {
                if self.by_exact_name.contains_key(*name) {
                    return Some(SysDep::Pkg((*name).to_owned()));
                }
                let dir = library_search_dirs(flags)
                    .chain(self.snapshot.lib_dirs.iter().map(PathBuf::as_path))
                    .find(|dir| has_library(dir, name))?;
                let default = self.snapshot.default_lib_dirs.iter().any(|d| d == dir);
                Some(SysDep::Lib {
                    name: (*name).to_owned(),
                    dir: (!default).then(|| dir.to_owned()),
                    include_dir: None,
                })
            }));
        }
        all.push(dep.clone());
        all
    }

    /// For a program without main(): a test framework's variant that provides
    /// one (gtest -> gtest_main, catch2 -> catch2-with-main); otherwise `dep`.
    pub fn with_main(&self, dep: &SysDep) -> Vec<SysDep> {
        let main_of = |name: &str| match name {
            "gtest" => Some("gtest_main"),
            "gmock" => Some("gmock_main"),
            "catch2" | "Catch2" => Some("catch2-with-main"),
            _ => None,
        };
        match dep {
            SysDep::Pkg(name) => match main_of(name).and_then(|name| self.package(name)) {
                Some(package) => vec![package],
                None => vec![dep.clone()],
            },
            // No pkg-config file: libgtest_main.so next to libgtest.so.
            SysDep::Lib {
                name,
                dir,
                include_dir,
            } if matches!(name.as_str(), "gtest" | "gmock") => vec![
                SysDep::Lib {
                    name: format!("{name}_main"),
                    include_dir: include_dir.clone(),
                    dir: dir.clone(),
                },
                dep.clone(),
            ],
            _ => vec![dep.clone()],
        }
    }

    /// `<private/qaction_p.h>` and `<qpa/qplatformwindow.h>` leave out the module,
    /// as KDE Frameworks do. Some extensions reuse a name from a base module,
    /// whose own name is shorter: Gui and 3DInput, Core and 3DAnimation.
    fn unqualified_qt_private(&self, include: &str) -> Option<SysDep> {
        let (folder, _) = include.split_once('/')?;
        if !matches!(folder, "private" | "qpa" | "rhi") {
            return None;
        }
        self.snapshot
            .packages
            .iter()
            .filter(|package| private_module(&package.name).is_some())
            .filter(|package| package.has_header(include))
            .map(|package| &package.name)
            .min_by_key(|name| (name.len(), *name))
            .map(|name| SysDep::Pkg(name.clone()))
    }

    /// `<QtWidgets/QPushButton>` or `<QtWidgets>` -> Qt6Widgets.
    /// Every Qt package lists the shared `include/qt6` folder, so the generic
    /// rules cannot tell the modules apart.
    fn qt_module(&self, include: &str) -> Option<SysDep> {
        let module = include.split('/').next()?;
        let rest = module.strip_prefix("Qt")?;
        if !rest.starts_with(|c: char| c.is_ascii_uppercase()) {
            return None;
        }
        self.package(&format!("Qt6{rest}"))
    }

    /// Follow links first, so that a header linked into /usr/include is known by
    /// the folder that holds it.
    fn names_from_path(&self, include: &str, dir: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let real = dir.canonicalize().and_then(|dir| {
            let file = dir.join(include).canonicalize()?;
            Ok((dir, file))
        });
        if let Ok((dir, file)) = real
            && let Some(path) = file.strip_prefix(dir).ok().and_then(Path::to_str)
        {
            found = names(path);
        }
        for name in names(include) {
            if !found.contains(&name) {
                found.push(name);
            }
        }
        found
    }

    fn package_named_like(&self, include: &str, names: &[String]) -> Option<SysDep> {
        // A module such as <xcb/sync.h> has its own package (xcb-sync).
        module_library(include)
            .and_then(|name| self.package_with_libraries(&name))
            .or_else(|| self.abbreviated_module(include))
            .or_else(|| {
                names.iter().find_map(|name| {
                    self.package_with_libraries(name).or_else(|| {
                        let name = name.to_ascii_lowercase();
                        let (_, index) = self
                            .versioned_packages
                            .get(&name)
                            .or_else(|| self.versioned_packages.get(&format!("lib{name}")))?;
                        Some(SysDep::Pkg(self.snapshot.packages[*index].name.clone()))
                    })
                })
            })
    }

    fn links_libraries(&self, dep: &SysDep) -> bool {
        matches!(dep, SysDep::Pkg(name)
            if !self.snapshot.packages[self.by_exact_name[name]].declared_libraries.is_empty())
    }

    /// `name` or `lib<name>`. When both exist, one can be only for tools, as
    /// systemd.pc is next to libsystemd.pc.
    fn package_with_libraries(&self, name: &str) -> Option<SysDep> {
        let plain = self.package(name);
        if plain.as_ref().is_some_and(|dep| self.links_libraries(dep)) {
            return plain;
        }
        let library = self.package(&format!("lib{name}"));
        match plain {
            Some(_) => library.filter(|dep| self.links_libraries(dep)).or(plain),
            None => library,
        }
    }

    /// <brotli/decode.h> belongs to libbrotlidec.
    fn abbreviated_module(&self, include: &str) -> Option<SysDep> {
        let (folder, module) = module_parts(include)?;
        let (folder, module) = (normalize(folder), normalize(module));
        let length = |name: &str| {
            let name = name.strip_prefix("lib").unwrap_or(name);
            let part = name.strip_prefix(folder.as_str())?;
            (part.len() > 2 && module.starts_with(part)).then_some(part.len())
        };
        self.by_name
            .iter()
            .filter_map(|(name, index)| Some((length(name)?, *index)))
            .max_by_key(|&(length, index)| (length, std::cmp::Reverse(index)))
            .map(|(_, index)| SysDep::Pkg(self.snapshot.packages[index].name.clone()))
    }

    /// The package whose own include folder holds the header, as mysqlclient's
    /// /usr/include/mysql does for <mysql/mysql.h>.
    fn package_with_folder(&self, include: &str, include_dir: &Path) -> Option<SysDep> {
        let eligible = folders(&self.snapshot.packages).filter(|(package, dir)| {
            *dir != include_dir && package.supported() && !package.declared_libraries.is_empty()
        });
        let (rest, matches) = nested_headers(eligible, include, include_dir)?;
        let shared = matches.len() > 1;
        let (package, dir) = matches
            .into_iter()
            .min_by(|a, b| compare_header_matches(&rest, a, b))?;
        // <suitesparse/ccolamd.h> and <ccolamd.h> share the same owner.
        if shared && let Some(owner) = self.package_with_functions(&rest, package, dir) {
            return Some(owner);
        }
        Some(SysDep::Pkg(package.name.clone()))
    }

    /// The package for a header's folder when the names differ by an API
    /// version, such as lzo2 for `lzo` and libevent for `event2`, or when the
    /// library has variants, such as hidapi-hidraw for `hidapi`.
    fn package_like_folder(&self, include: &str, include_dir: &Path) -> Option<SysDep> {
        let (folder, _) = include.split_once('/')?;
        let base = without_api_digits(folder);
        // nettle3 can hold another version of nettle. <event2/event.h> shows
        // that event2 holds the headers of a library called event.
        let holds_library = include_dir.join(folder).join(format!("{base}.h")).is_file();
        let (folder, base) = (folder.to_ascii_lowercase(), base.to_ascii_lowercase());
        let rank = |package: &Package| {
            let name = package.name.to_ascii_lowercase();
            let name = name.strip_prefix("lib").unwrap_or(&name);
            if without_api_digits(name) == folder || holds_library && name == base {
                return Some(0);
            }
            let variant = name.strip_prefix(folder.as_str())?.strip_prefix('-')?;
            (holds_library && variant.starts_with(|c: char| c.is_ascii_alphabetic())).then_some(1)
        };
        self.snapshot
            .packages
            .iter()
            .filter(|package| !package.declared_libraries.is_empty())
            .filter_map(|package| Some((rank(package)?, package.name.len(), &package.name)))
            .min()
            .map(|(_, _, name)| SysDep::Pkg(name.clone()))
    }

    /// The installed package or library behind a header with an unrelated name.
    fn ugly_known_provider(&self, include: &str, compiler_dir: Option<&PathBuf>) -> Option<SysDep> {
        let names = ugly_known_providers(include);
        let package = names.iter().find_map(|name| {
            let index = *self.by_exact_name.get(*name)?;
            let package = &self.snapshot.packages[index];
            (compiler_dir.is_some() || package.has_header(include))
                .then(|| SysDep::Pkg(package.name.clone()))
        });
        package.or_else(|| {
            let include_dir = compiler_dir?;
            let (name, dir) = names.iter().find_map(|name| {
                let dirs = &mut self.snapshot.lib_dirs.iter();
                Some((*name, dirs.find(|dir| has_library(dir, name))?))
            })?;
            Some(self.library(name, dir, include_dir))
        })
    }

    fn library(&self, name: &str, dir: &Path, include_dir: &Path) -> SysDep {
        let default = self.snapshot.default_lib_dirs.iter().any(|d| d == dir);
        SysDep::Lib {
            name: name.into(),
            include_dir: Some(include_dir.to_owned()),
            dir: (!default).then(|| dir.to_owned()),
        }
    }

    fn infer_library(&self, include: &str, include_dir: &Path, names: &[String]) -> Option<SysDep> {
        let module = module_library(include);
        let found = module
            .as_deref()
            .into_iter()
            .chain(names.iter().map(String::as_str))
            // <libaio.h> belongs to libaio.so.
            .flat_map(|name| [Some(name), name.strip_prefix("lib")])
            .flatten()
            .find_map(|name| {
                let dir = self
                    .snapshot
                    .lib_dirs
                    .iter()
                    .find(|dir| has_library(dir, name))?;
                Some((name, dir))
            });
        // Keep explicit linker directories and monolithic libraries intact.
        // A package can also export components that have no native library.
        if let Some((namespace, component)) = module_parts(include)
            && include_dir.ends_with("include")
            && found.is_none_or(|(name, dir)| {
                module.as_deref() == Some(name) && self.snapshot.default_lib_dirs.contains(dir)
            })
            && component
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
            && let Some(package) = self.component_package(include_dir.parent()?, namespace)
        {
            return Some(SysDep::Component {
                package,
                component: component.into(),
                include_dir: include_dir.to_owned(),
                library: found.map(|(name, _)| name.to_owned()),
            });
        }
        let (name, dir) = found?;
        Some(self.library(name, dir, include_dir))
    }

    fn component_package(&self, prefix: &Path, namespace: &str) -> Option<String> {
        // Several components (and many headers) can share one package.
        self.component_packages
            .borrow_mut()
            .entry((prefix.to_owned(), namespace.to_owned()))
            .or_insert_with(|| self.snapshot.component_package(prefix, namespace))
            .clone()
    }

    /// Compiler flags for packages. `-I` becomes `-isystem`, so warnings inside
    /// system headers do not trip `-Werror`.
    pub fn compile_flags(&self, deps: &BTreeSet<SysDep>) -> Vec<String> {
        let mut out = Vec::new();
        for dep in self.pinned_first(deps.iter()) {
            match dep {
                SysDep::Pkg(_) | SysDep::CMake { .. } => {
                    let mut flags = self.flags_of(dep).0.into_iter();
                    while let Some(flag) = flags.next() {
                        // Deduplicate split options with their values. An earlier
                        // -I may already have emitted -isystem for another path.
                        if let Some((_, None)) = toolchain::Flag::parse(&flag) {
                            let Some(value) = flags.next() else {
                                out.push(flag);
                                break;
                            };
                            let option = if flag == "-I" { "-isystem" } else { &flag };
                            push_pair(&mut out, option, &value);
                        } else if let Some(dir) = flag.strip_prefix("-I") {
                            push_pair(&mut out, "-isystem", dir);
                        } else {
                            push_unique(&mut out, flag);
                        }
                    }
                }
                SysDep::OpenMp => push_unique(&mut out, "-fopenmp".into()),
                SysDep::HipRuntime => push_unique(&mut out, "-D__HIP_PLATFORM_AMD__=1".into()),
                SysDep::Lib { .. } | SysDep::Component { .. } | SysDep::CudaRuntime => {}
            }
        }
        // Qt is built with QT_REDUCE_RELOCATIONS: code using it must be -fPIC.
        if deps.iter().any(SysDep::is_qt) {
            push_unique(&mut out, "-fPIC".into());
        }
        if deps
            .iter()
            .any(|dep| matches!(dep, SysDep::Pkg(name) if name == GSOAP_C))
        {
            for flag in GSOAP_C_FLAGS {
                push_unique(&mut out, flag.into());
            }
        }
        out
    }

    /// Reuse the discovered packages when writing metadata for CMake-only providers.
    pub fn native_flags(&self, deps: &BTreeSet<SysDep>) -> Flags {
        let native: BTreeSet<_> = deps
            .iter()
            .filter(|dep| matches!(dep, SysDep::CMake { .. }))
            .cloned()
            .collect();
        if native.is_empty() {
            return Flags::default();
        }
        let compile = self.compile_flags(&native);
        (
            compile,
            self.link_flags(&native.into_iter().collect::<Vec<_>>()),
        )
    }

    pub fn check_header_provider(&self, include: &str) -> Result<(), String> {
        let Some(name) = self.pinned_provider(include) else {
            return Ok(());
        };
        let kind = if self.snapshot.cmake_targets.contains_key(name) || name.contains("::") {
            "CMake target"
        } else {
            "pkg-config package"
        };
        let origin = match self.choices.get(include) {
            Some(pin) => format!("option {}", pin.option),
            None => toolchain::HEADER_PROVIDERS.into(),
        };
        let pin = format!("{kind} {name:?} pinned for <{include}> by {origin}");
        let dep = self
            .named_provider(name)
            .ok_or_else(|| format!("{pin} is unavailable"))?;
        // A raw .pc file can expose the header even when Requires is broken.
        let (flags, _) = self
            .provider_flags(&dep)
            .map_err(|error| format!("{pin} is unusable: {error}"))?;
        // pkg-config omits folders that the compiler already searches.
        if header_in_flags(&flags, include).is_none() && !self.is_system_header(include) {
            return Err(format!(
                "{pin} does not expose that header through its include flags"
            ));
        }
        Ok(())
    }

    /// Linker flags, in the order given (dependents before dependencies).
    pub fn link_flags(&self, deps: &[SysDep]) -> Vec<String> {
        if deps
            .iter()
            .all(|dep| matches!(dep, SysDep::Component { library: None, .. }))
        {
            return Vec::new();
        }
        let mut all = Vec::new();
        if cfg!(target_os = "linux") {
            all.push("-Wl,--as-needed".into());
        }
        // Search the pinned package's library paths first, including when a
        // different package exposes a library with the same basename.
        for dep in self.pinned_first(deps.iter()) {
            match dep {
                SysDep::Pkg(name) => {
                    let flags = self.flags_for(name).1;
                    if !cfg!(windows) && crate::dependency::provider(name).is_some() {
                        // RPATH also covers indirect shared libraries in manager prefixes.
                        let option = if cfg!(target_os = "linux") {
                            "-Wl,--disable-new-dtags,-rpath"
                        } else {
                            "-Wl,-rpath"
                        };
                        let expanded = toolchain::expanded_link_flags(&flags);
                        let direct = linker_arguments(&expanded).filter_map(plugin_shared_dir);
                        for dir in library_search_dirs(&flags)
                            .chain(direct)
                            .filter(|dir| dir.is_absolute())
                        {
                            // An archive-only plugin has no runtime directory. Avoid
                            // embedding the disposable build path in its consumers.
                            if cfg!(target_os = "linux")
                                && crate::dependency::static_plugin(name)
                                && crate::dependency::is_plugin_path(dir)
                                && archive_only(dir)
                            {
                                continue;
                            }
                            all.push(format!("{option},{}", dir.display()));
                        }
                    } else {
                        for dir in self.runtime_dirs(&flags) {
                            all.push(format!("-Wl,-rpath,{}", dir.display()));
                        }
                        all.extend(self.component_link_flags(name, &flags));
                    }
                    all.extend(flags);
                }
                SysDep::CMake { .. } => {
                    let flags = self.flags_of(dep).1;
                    for dir in self.runtime_dirs(&flags) {
                        all.push(format!("-Wl,-rpath,{}", dir.display()));
                    }
                    all.extend(flags);
                }
                SysDep::Lib { name, dir, .. } => {
                    if let Some(dir) = dir {
                        all.push(format!("-L{}", dir.display()));
                        if !cfg!(windows) {
                            all.push(format!("-Wl,-rpath,{}", dir.display()));
                        }
                    }
                    all.push(format!("-l{name}"));
                }
                SysDep::OpenMp => all.push("-fopenmp".into()),
                SysDep::Component { library, .. } => {
                    all.extend(library.iter().map(|name| format!("-l{name}")))
                }
                SysDep::CudaRuntime | SysDep::HipRuntime => {}
            }
        }
        dedup_link_flags(all)
    }

    /// Folders from a package's flags that hold its shared libraries, where
    /// the loader would not look without an rpath.
    fn runtime_dirs<'a>(&'a self, flags: &'a [String]) -> impl Iterator<Item = &'a Path> {
        let shared = |dir: &Path| {
            flags
                .iter()
                .filter_map(|flag| flag.strip_prefix("-l"))
                .any(|name| {
                    dir.join(format!("lib{name}{}", std::env::consts::DLL_SUFFIX))
                        .is_file()
                })
        };
        let default = |dir: &Path| {
            let same = |other: &PathBuf| match (dir.canonicalize(), other.canonicalize()) {
                (Ok(dir), Ok(other)) => dir == other,
                _ => dir == other,
            };
            self.snapshot.default_lib_dirs.iter().any(same)
        };
        library_search_dirs(flags).filter(move |dir| {
            !cfg!(windows)
                // Cross snapshots leave this false. Their folders are not on the target.
                && self.snapshot.pkg_config
                && dir.is_absolute()
                // CUDA's stub libraries only satisfy the linker.
                && !dir.ends_with("stubs")
                && shared(dir)
                && !default(dir)
        })
    }

    /// Some projects publish their headers under one include directory, but
    /// split their symbols across several pkg-config packages. Offer those
    /// libraries to the linker as candidates; --as-needed drops unused ones.
    fn component_link_flags(&self, name: &str, libs: &[String]) -> Vec<String> {
        if !cfg!(target_os = "linux") || !self.snapshot.pkg_config || self.pinned_package(name) {
            return Vec::new();
        }
        if let Some(flags) = self.component_flags.borrow().get(name) {
            return flags.clone();
        }
        let base = &self.snapshot.packages[self.by_exact_name[name]];
        let mut flags = Vec::new();
        if let [base_library] = base.declared_libraries.as_slice() {
            let base_flag = format!("-l{base_library}");
            let mut pkg_flags = self.pkg_flags.borrow_mut();
            for package in &self.snapshot.packages {
                if package.name.len() <= name.len()
                    || !package.name.starts_with(name)
                    || package.cflags != base.cflags
                    || crate::dependency::provider(&package.name).is_some()
                {
                    continue;
                }
                let [library] = package.declared_libraries.as_slice() else {
                    continue;
                };
                if library == base_library || !library.starts_with(base_library) {
                    continue;
                }
                let flag = format!("-l{library}");
                if !pkg_flags.contains_key(&package.name) {
                    let Ok(expanded) = query_pkg_flags(&package.name, pkg_config_command) else {
                        continue;
                    };
                    pkg_flags.insert(package.name.clone(), expanded);
                }
                let expanded = &pkg_flags[&package.name].1;
                // Require a link to the base package and reject components
                // with extra link flags or search paths of their own.
                if expanded.contains(&base_flag)
                    && expanded.contains(&flag)
                    && expanded
                        .iter()
                        .all(|arg| arg == &flag || libs.contains(arg))
                    && library_search_dirs(libs)
                        .chain(self.snapshot.lib_dirs.iter().map(PathBuf::as_path))
                        .any(|dir| has_library(dir, library))
                {
                    flags.push(flag);
                }
            }
        }
        self.component_flags
            .borrow_mut()
            .insert(name.to_string(), flags.clone());
        flags
    }

    /// Packages whose library search paths can be refreshed by pkgconf.
    /// Some versions also copy Cflags from Requires.internal with --static.
    /// Never opt in a package that supplies definitions or compiler options.
    pub fn relocatable_link_package<'a>(&self, dep: &'a SysDep) -> Option<&'a str> {
        let SysDep::Pkg(name) = dep else { return None };
        if !self.snapshot.pkg_config || self.pinned_package(name) {
            return None;
        }
        let (compile, link) = self.try_flags_for(name).ok()?;
        (compile.iter().all(|arg| arg.starts_with("-I"))
            && link.iter().any(|arg| arg.starts_with("-L")))
        .then_some(name)
    }

    fn flags_for(&self, name: &str) -> Flags {
        self.try_flags_for(name).unwrap_or_else(|e| {
            ui::warn(&format!(
                "pkg-config failed for '{name}', using its .pc file as is: {e}"
            ));
            let package = &self.snapshot.packages[self.by_exact_name[name]];
            (package.cflags.clone(), package.libs.clone())
        })
    }

    // Probes must not mistake fallback flags for a successful pkg-config query.
    fn try_flags_for(&self, name: &str) -> Result<Flags, String> {
        if let Some(flags) = self.pkg_flags.borrow().get(name) {
            return Ok(flags.clone());
        }
        let package = &self.snapshot.packages[self.by_exact_name[name]];
        let flags = if let Some(module) = private_module(name) {
            let (mut cflags, libs) = self.flags_for(&format!("Qt6{module}"));
            let version = package.include_dirs[0].file_name().unwrap();
            let private_includes: Vec<_> = package_include_dirs(&cflags)
                .filter_map(|dir| discovery::qt_private_dir(dir, version))
                .flat_map(|dir| {
                    let module = dir.parent().unwrap().file_name().unwrap();
                    let legacy = dir.join(module);
                    [dir, legacy]
                })
                .map(|dir| format!("-I{}", dir.display()))
                .collect();
            cflags.extend(private_includes);
            (cflags, libs)
        } else if self.snapshot.pkg_config {
            let private = crate::dependency::static_plugin(name);
            query_pkg_flags(name, || {
                let mut command = pkg_config_command();
                if private {
                    command.arg("--static");
                }
                command
            })?
        } else {
            (package.cflags.clone(), package.libs.clone())
        };
        self.pkg_flags
            .borrow_mut()
            .insert(name.to_string(), flags.clone());
        Ok(flags)
    }
}

type HeaderMatch<'a> = (&'a Package, &'a Path);

/// Keep the deepest matching SDK folder and rank providers relative to it.
/// The compiler already found the header, so there is no need to reopen it.
fn nested_headers<'a>(
    folders: impl Iterator<Item = HeaderMatch<'a>>,
    include: &str,
    include_dir: &Path,
) -> Option<(String, Vec<HeaderMatch<'a>>)> {
    let path = include_dir.join(include);
    let mut matches: Vec<_> = folders
        .filter(|(_, dir)| dir.starts_with(include_dir) && path.starts_with(dir))
        .collect();
    let deepest = matches
        .iter()
        .map(|(_, dir)| *dir)
        .max_by_key(|dir| dir.components().count())?;
    matches.retain(|(_, dir)| *dir == deepest);
    Some((path.strip_prefix(deepest).ok()?.to_str()?.into(), matches))
}

fn folders(packages: &[Package]) -> impl Iterator<Item = HeaderMatch<'_>> {
    packages.iter().flat_map(|package| {
        let dirs = package.include_dirs.iter();
        dirs.map(move |dir| (package, dir.as_path()))
    })
}

fn header_matches<'a>(
    packages: &'a [Package],
    include: &'a str,
) -> impl Iterator<Item = HeaderMatch<'a>> + 'a {
    folders(packages).filter(move |(_, dir)| dir.join(include).is_file())
}

/// How well a package's name matches a header in one of its folders.
/// <SDL_image.h> in the SDL2 folder belongs to SDL2_image. <Python.h> in
/// python3.14 belongs to python-3.14-embed, because python-3.14 is for
/// extension modules and links nothing.
fn name_rank(include: &str, package: &Package, dir: &Path) -> (usize, usize) {
    let folder = dir.file_name().and_then(|name| name.to_str());
    let mut names = names(&format!("{}/{include}", folder.unwrap_or_default()));
    // <libsmbclient.h> shares a folder with other Samba libraries.
    names.extend(header_names::names(include));
    // Only accept an exact match for a short stem such as xc in xc_funcs.h.
    let allow_prefix_before = names.len();
    if let Some((short, _)) = include.split_once(['_', '-'])
        && short.len() == 2
        && !include.contains('/')
    {
        names.push(short.to_owned());
    }
    let links = !package.declared_libraries.is_empty();
    let package = normalize(&package.name);
    let matches = names.iter().enumerate().filter_map(|(position, name)| {
        let name = normalize(name);
        // Either side may carry the prefix (libsmbclient.h or libxc.pc).
        let same = package == name
            || name.strip_prefix("lib") == Some(package.as_str())
            || package.strip_prefix("lib") == Some(name.as_str());
        let detail = match (same, links) {
            (true, true) => 0,
            (false, true) if position < allow_prefix_before && package.starts_with(&name) => 1,
            (true, false) => 2,
            _ => return None,
        };
        Some((position, detail))
    });
    matches.min().unwrap_or((names.len(), 0))
}

fn compare_header_matches(
    include: &str,
    (left, left_dir): &(&Package, &Path),
    (right, right_dir): &(&Package, &Path),
) -> Ordering {
    right_dir
        .components()
        .count()
        .cmp(&left_dir.components().count())
        .then_with(|| include_version(right, right_dir).cmp(&include_version(left, left_dir)))
        .then_with(|| gtk_variant(right_dir).cmp(&gtk_variant(left_dir)))
        .then_with(|| name_rank(include, left, left_dir).cmp(&name_rank(include, right, right_dir)))
        .then_with(|| {
            let Some((prefix, _)) = include.split_once('/') else {
                return Ordering::Equal;
            };
            // dbus-1 owns <dbus/dbus.h> even if dbus-glib-1 lists fewer folders.
            let rank = |p: &Package| {
                if p.name.eq_ignore_ascii_case(prefix) {
                    0
                } else if p.name.rsplit_once('-').is_some_and(|(base, version)| {
                    base.eq_ignore_ascii_case(prefix) && is_numeric_version(version)
                }) {
                    1
                } else {
                    2
                }
            };
            rank(left).cmp(&rank(right))
        })
        .then(left.include_dirs.len().cmp(&right.include_dirs.len()))
        .then(left.name.len().cmp(&right.name.len()))
        .then(left.name.cmp(&right.name))
}

fn include_version(package: &Package, dir: &Path) -> Vec<u32> {
    // Qt module names such as Qt3DCore contain digits unrelated to the
    // installed Qt version. The modules share the selected Qt installation.
    if package.name.starts_with("Qt6") {
        return Vec::new();
    }
    folder_version(dir)
}

fn gtk_variant(dir: &Path) -> u32 {
    dir.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.rsplit_once("-gtk"))
        .and_then(|(_, version)| version.parse().ok())
        .unwrap_or(0)
}

/// Read versions from include folders such as gtk-4.0, glibmm-2.68 and SDL2.
/// Package names can be misleading (gdk-x11-3.0 would give version 11).
fn folder_version(dir: &Path) -> Vec<u32> {
    dir.file_name()
        .map_or_else(Vec::new, |name| version(&name.to_string_lossy()))
}

/// The first number in a name, as a version: `gtk-3.0` -> [3, 0].
fn version(name: &str) -> Vec<u32> {
    name.trim_start_matches(|c: char| !c.is_ascii_digit())
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()
        .unwrap_or_default()
        .split('.')
        .filter_map(|part| part.parse().ok())
        .collect()
}

/// `gtk+-3.0` -> `gtk30`, `SDL2` -> `sdl2`.
fn normalize(name: &str) -> String {
    // <grpcpp/grpcpp.h> belongs to grpc++.
    name.replace("++", "pp")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// pkg-config packages can include an API version in their filename.
fn package_api_version(name: &str) -> Option<(&str, Vec<u32>)> {
    let (base, suffix) = name.rsplit_once('-')?;
    let version = suffix
        .split('.')
        .map(str::parse)
        .collect::<Result<Vec<u32>, _>>()
        .ok()?;
    Some((base, version))
}

fn is_numeric_version(version: &str) -> bool {
    version
        .split('.')
        .all(|part| !part.is_empty() && part.bytes().all(|ch| ch.is_ascii_digit()))
}

pub(crate) fn library_artifact_name(path: &str) -> Option<&str> {
    let file = Path::new(path).file_name()?.to_str()?;
    let stem = [".so", ".dll.a", ".a", ".dylib", ".lib", ".dll", ".tbd"]
        .into_iter()
        .find_map(|suffix| file.strip_suffix(suffix))
        .or_else(|| {
            let (stem, version) = file.rsplit_once(".so.")?;
            is_numeric_version(version).then_some(stem)
        })?;
    let name = stem.strip_prefix("lib").unwrap_or(stem);
    (!name.is_empty()).then_some(name)
}

enum LinkInput<'a> {
    Search(&'a Path),
    RunPath(&'a str),
    Library(&'a str),
    Script(&'a str),
    VersionScript(&'a str),
    File(&'a str),
}

fn linker_arguments(flags: &[String]) -> impl Iterator<Item = LinkInput<'_>> {
    let mut flags = flags.iter().map(String::as_str);
    std::iter::from_fn(move || {
        loop {
            let arg = flags.next()?;
            let (option, value) = arg
                .split_once('=')
                .map_or((arg, None), |(key, value)| (key, Some(value)));
            let item = match option {
                "--version-script" => LinkInput::VersionScript(value.or_else(|| flags.next())?),
                "--script" | "--default-script" => {
                    LinkInput::Script(value.or_else(|| flags.next())?)
                }
                "--library-path" => LinkInput::Search(Path::new(value.or_else(|| flags.next())?)),
                "--library" => LinkInput::Library(value.or_else(|| flags.next())?),
                // GNU ld treats -R DIR like -rpath DIR. Recording a
                // --just-symbols file as a run path only adds a report entry.
                "-rpath" | "--rpath" | "-rpath-link" | "--rpath-link" | "-R" => {
                    LinkInput::RunPath(value.or_else(|| flags.next())?)
                }
                // Section address options also start with -T.
                "-Ttext" | "-Tdata" | "-Tbss" | "-Ttext-segment" | "-Trodata-segment"
                | "-Tldata-segment" | "-F" | "-u" | "-framework" | "-Xlinker" | "-o"
                | "-soname" | "--soname" | "-install_name" | "--out-implib" | "-Map" => {
                    value.or_else(|| flags.next())?;
                    continue;
                }
                "-T" | "-dT" if value.is_none() => LinkInput::Script(flags.next()?),
                "-L" if value.is_none() => LinkInput::Search(Path::new(flags.next()?)),
                "-l" if value.is_none() => LinkInput::Library(flags.next()?),
                _ if arg.starts_with("-R") => LinkInput::RunPath(&arg[2..]),
                _ if arg.starts_with("-T") => LinkInput::Script(&arg[2..]),
                _ if arg.starts_with("-L") => LinkInput::Search(Path::new(&arg[2..])),
                _ if arg.starts_with("-l") => LinkInput::Library(&arg[2..]),
                _ if !arg.starts_with('-') => LinkInput::File(arg),
                _ => continue,
            };
            return Some(item);
        }
    })
}

/// Explicit library directories in the order seen by the linker.
pub fn library_search_dirs(flags: &[String]) -> impl Iterator<Item = &Path> {
    linker_arguments(flags).filter_map(|input| match input {
        LinkInput::Search(path) => Some(path),
        _ => None,
    })
}

// A .pc file can link a shared object by path without supplying -L.
// The ELF loader still looks up its SONAME in the runtime search path.
fn plugin_shared_dir(input: LinkInput<'_>) -> Option<&Path> {
    let LinkInput::File(file) = input else {
        return None;
    };
    let path = Path::new(file);
    let name = path.file_name()?.to_str()?;
    if cfg!(target_os = "linux")
        && (name.ends_with(".so") || name.contains(".so."))
        && crate::dependency::is_plugin_path(path)
    {
        path.parent()
    } else {
        None
    }
}

/// Plugin run paths and directly linked shared objects may need relocation.
#[cfg(target_os = "linux")]
pub fn links_plugin_runtime(flags: &[String]) -> bool {
    let flags = toolchain::expanded_link_flags(flags);
    linker_arguments(&flags).any(|input| match input {
        LinkInput::RunPath(paths) => {
            std::env::split_paths(paths).any(|path| crate::dependency::is_plugin_path(&path))
        }
        other => plugin_shared_dir(other).is_some(),
    })
}

/// NVCC needs the static archives selected by the host link, in link order.
/// A shared library in an earlier search directory shadows a later archive.
pub fn link_archives(flags: &[String], compiler_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let flags = toolchain::expanded_link_flags(flags);
    let dirs: Vec<_> = library_search_dirs(&flags)
        .chain(compiler_dirs.iter().map(PathBuf::as_path))
        .collect();
    linker_arguments(&flags)
        .filter_map(|input| match input {
            LinkInput::File(file) => Some(PathBuf::from(file)),
            LinkInput::Library(name) => dirs.iter().find_map(|dir| {
                if let Some(file) = name.strip_prefix(':') {
                    let path = dir.join(file);
                    path.is_file().then_some(path)
                } else {
                    library_file(dir, name)
                }
            }),
            _ => None,
        })
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext == "a" || ext == "lib")
        })
        .collect()
}

/// Directories named by linker flags for build reports. Runtime paths must
/// not participate in the linker's search for a direct -l dependency.
/// A relative run path names a directory below the working directory.
/// Loader tokens such as $ORIGIN and @loader_path are not directories.
pub fn reported_link_dirs(flags: &[String]) -> Vec<PathBuf> {
    let flags = toolchain::expanded_link_flags(flags);
    let mut dirs = Vec::new();
    for input in linker_arguments(&flags) {
        match input {
            LinkInput::Search(dir) => dirs.push(dir.to_owned()),
            LinkInput::RunPath(paths) => dirs.extend(std::env::split_paths(paths).filter(|path| {
                !path.as_os_str().is_empty()
                    && !path
                        .to_str()
                        .is_some_and(|path| path.starts_with(['$', '@']))
            })),
            _ => {}
        }
    }
    dirs
}

/// Windows SDKs can be linked by a direct import archive or DLL path,
/// without adding its directory to the linker's search path.
pub fn dll_search_dirs(flags: &[String]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for input in linker_arguments(flags) {
        let dir = match input {
            LinkInput::Search(dir) => dir,
            LinkInput::File(file) => {
                let path = Path::new(file);
                if !path.extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("lib")
                        || ext.eq_ignore_ascii_case("a")
                        || ext.eq_ignore_ascii_case("dll")
                }) {
                    continue;
                }
                let Some(parent) = path.parent() else {
                    continue;
                };
                parent
            }
            LinkInput::RunPath(_)
            | LinkInput::Library(_)
            | LinkInput::Script(_)
            | LinkInput::VersionScript(_) => continue,
        };
        if let Some(prefix) = dir.parent()
            && dir.file_name().is_some_and(|name| {
                name.eq_ignore_ascii_case("lib") || name.eq_ignore_ascii_case("lib64")
            })
        {
            dirs.push(prefix.join("bin"));
        }
        dirs.push(dir.to_owned());
    }
    dirs
}

/// Watch explicit search directories too: removing a candidate can
/// change the selected library even when all remaining files are old.
/// Return the script that prevents reliable dependency tracking on failure.
pub fn link_inputs(flags: &[String], native: bool) -> Result<Vec<PathBuf>, PathBuf> {
    let flags = toolchain::expanded_link_flags(flags);
    let mut inputs = Vec::new();
    let mut dirs = Vec::new();
    let mut names = Vec::new();
    let mut scripts = Vec::new();
    let mut version_scripts = Vec::new();
    for arg in linker_arguments(&flags) {
        match arg {
            LinkInput::File(file)
                if library_artifact_name(file).is_some()
                    || file.ends_with(".o")
                    || file.ends_with(".obj") =>
            {
                inputs.push(PathBuf::from(file))
            }
            LinkInput::File(path) if path.ends_with(".ld") || path.ends_with(".lds") => {
                scripts.push(PathBuf::from(path));
            }
            LinkInput::Script(path) => scripts.push(PathBuf::from(path)),
            LinkInput::VersionScript(path) => version_scripts.push(PathBuf::from(path)),
            LinkInput::File(_) | LinkInput::RunPath(_) => (),
            LinkInput::Search(dir) => dirs.push(dir.to_owned()),
            LinkInput::Library(name) => {
                if let Some(exact) = name.strip_prefix(':') {
                    names.push(exact.to_owned());
                } else {
                    names.extend(
                        ["so", "a", "dylib", "dll.a"].map(|ext| format!("lib{name}.{ext}")),
                    );
                    if cfg!(windows) {
                        names.extend(
                            ["a", "dll.a", "lib", "dll"].map(|ext| format!("{name}.{ext}")),
                        );
                        names.extend(["lib", "dll"].map(|ext| format!("lib{name}.{ext}")));
                    }
                }
            }
        }
    }
    if native
        && (!names.is_empty() || !scripts.is_empty() || !version_scripts.is_empty())
        && let Some(paths) = std::env::var_os("LIBRARY_PATH")
    {
        dirs.extend(std::env::split_paths(&paths));
    }
    scripts::add_inputs(scripts, &dirs, &mut inputs)?;
    for map in version_scripts {
        let path = scripts::resolve(map, &dirs, &mut inputs);
        inputs.push(path);
    }
    if !names.is_empty() {
        for dir in dirs {
            let parent = dir
                .ancestors()
                .find(|p| p.is_dir())
                .unwrap_or(Path::new("."));
            inputs.push(parent.to_owned());
            inputs.extend(
                names
                    .iter()
                    .map(|name| dir.join(name))
                    .filter(|path| path.is_file()),
            );
        }
    }
    Ok(inputs)
}

fn mpi_library(name: &str) -> bool {
    matches!(name, "mpi" | "mpich")
}

/// An SDK can link MPI through pkg-config Requires or a CMake dependency
/// without exposing mpi.h to the application.
pub fn links_mpi(flags: &[String]) -> bool {
    declared_library_names(&toolchain::expanded_link_flags(flags))
        .iter()
        .any(|name| mpi_library(name))
}

fn declared_library_names(flags: &[String]) -> Vec<String> {
    let mut names = Vec::new();
    for arg in linker_arguments(flags) {
        let name = match arg {
            LinkInput::Library(name) => match name.strip_prefix(':') {
                Some(file) => library_artifact_name(file),
                None => (!name.is_empty()).then_some(name),
            },
            LinkInput::File(path) => library_artifact_name(path),
            LinkInput::Search(_)
            | LinkInput::RunPath(_)
            | LinkInput::Script(_)
            | LinkInput::VersionScript(_) => None,
        };
        if let Some(name) = name {
            push_unique(&mut names, name.to_owned());
        }
    }
    names
}

/// Removes repeated link flags without breaking static linking: a library
/// (`-lfoo`, `libfoo.a`, `libfoo.so`) keeps its *last* occurrence, so it
/// still comes after every library that needs it. Keep opaque linker options
/// in order, as successive `-Wl` or `-Xlinker` arguments can form a pair.
fn dedup_link_flags(flags: Vec<String>) -> Vec<String> {
    let takes_operand = |flag: &str| matches!(flag, "-Xlinker" | "-L" | "-l" | "-T" | "-u" | "-R");
    let mut keep = vec![true; flags.len()];
    let mut last = HashMap::new();
    for (i, flag) in flags.iter().enumerate() {
        let operand = i > 0 && takes_operand(&flags[i - 1]);
        if flag.starts_with("-L") && flag.len() > 2 || flag == "-fopenmp" {
            keep[i] = last.insert(flag, i).is_none() || operand;
        } else if !operand
            && (flag.starts_with("-l") && flag.len() > 2
                || !flag.starts_with('-')
                    && (flag.ends_with(".a") || flag.ends_with(".so") || flag.contains(".so.")))
            && let Some(previous) = last.insert(flag, i)
        {
            keep[previous] = false;
        }
    }
    flags
        .into_iter()
        .zip(keep)
        .filter_map(|(flag, keep)| keep.then_some(flag))
        .collect()
}

fn push_unique(out: &mut Vec<String>, flag: String) {
    if !out.contains(&flag) {
        out.push(flag);
    }
}

fn push_pair(out: &mut Vec<String>, flag: &str, value: &str) {
    let exists = out.windows(2).any(|w| w[0] == flag && w[1] == value);
    if !exists {
        out.extend([flag.to_string(), value.to_string()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packages<'a>(dir: &Path, names: impl IntoIterator<Item = &'a str>) -> Snapshot {
        Snapshot {
            include_dirs: vec![dir.to_owned()],
            packages: names
                .into_iter()
                .map(|name| Package {
                    name: name.into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn standard_assert_header_does_not_link_libassert() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("assert.h"), "").unwrap();
        fs::write(root.join("libassert.a"), "").unwrap();
        let system = Snapshot {
            include_dirs: vec![root.to_owned()],
            lib_dirs: vec![root.to_owned()],
            ..Default::default()
        }
        .into_system();
        assert_eq!(system.resolve("assert.h"), None);
    }

    #[test]
    fn link_items_are_not_installed_cmake_targets() {
        let system = Snapshot::default().into_system();
        assert_eq!(system.named_provider("Threads::Threads"), None);
    }

    fn scripted(files: &[&str], includes: &mut BTreeSet<String>) -> Vec<crate::scripted::Input> {
        let files: Vec<_> = files.iter().map(PathBuf::from).collect();
        let scripts = [crate::scripted::Script::built_in()];
        let component = crate::scripted::Component {
            base: Path::new("app"),
            files: &files,
            installed: &|_| false,
            soap: &[],
            meta_objects: &[],
            known: &Default::default(),
        };
        crate::scripted::discover(&scripts, &component, includes).unwrap()
    }

    #[test]
    fn generator_packages_keep_normalized_desktop_names() {
        let snapshot = packages(Path::new("include"), ["gio2.0"]);
        let inputs = crate::codegen::Inputs {
            scripted: scripted(&["app.gresource.xml"], &mut BTreeSet::new()),
            ..Default::default()
        };
        assert_eq!(
            inputs.packages(&snapshot.into_system()).unwrap(),
            [SysDep::Pkg("gio2.0".into())]
        );
    }

    #[test]
    fn generator_packages_keep_first_use_order_across_inputs() {
        let system =
            packages(Path::new("include"), ["protobuf", "grpc++", "gio-2.0"]).into_system();
        let files = [
            "app/app.gresource.xml",
            "app/message.proto",
            "app/a.proto",
            "app/b.proto",
            "app/service.gdbus.xml",
        ];
        let mut includes = BTreeSet::from(["a.grpc.pb.h".into(), "b.grpc.pb.h".into()]);
        let inputs = crate::codegen::Inputs {
            scripted: scripted(&files, &mut includes),
            ..Default::default()
        };
        assert_eq!(
            inputs.packages(&system).unwrap(),
            ["gio-2.0", "grpc++", "protobuf"].map(|name| SysDep::Pkg(name.into()))
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn qt_resource_alias_does_not_satisfy_kdsoap_package_lookup() {
        let snapshot = Snapshot {
            packages: ["qt6-core", "KDSoap::kdsoap"]
                .map(|name| Package {
                    name: name.into(),
                    ..Default::default()
                })
                .into(),
            ..Default::default()
        };
        let system = System::new(snapshot, Default::default(), Default::default());
        let mut inputs = crate::codegen::Inputs {
            scripted: scripted(&["app.qrc"], &mut BTreeSet::new()),
            ..Default::default()
        };
        assert_eq!(
            inputs.packages(&system).unwrap(),
            [SysDep::Pkg("qt6-core".into())]
        );
        // Schemas must be inside the project, which is the current directory.
        let project = tempfile::tempdir_in(".").unwrap();
        let wsdl = project.path().join("service.wsdl");
        fs::write(&wsdl, "<definitions/>").unwrap();
        let mut includes = BTreeSet::from(["wsdl_service.h".into()]);
        let bindings = scripted(&[wsdl.to_str().unwrap()], &mut includes);
        inputs.scripted.extend(bindings);
        assert!(includes.is_empty());
        assert_eq!(
            inputs.packages(&system).unwrap_err(),
            format!("{} needs the Qt6Core development package", wsdl.display())
        );
    }

    #[test]
    fn missing_grpc_package_names_the_service_schema() {
        let system = packages(Path::new("include"), ["protobuf", "grpcpp"]).into_system();
        let inputs = crate::codegen::Inputs {
            scripted: scripted(
                &["app/message.proto", "app/service.proto"],
                &mut BTreeSet::from(["service.grpc.pb.h".into()]),
            ),
            ..Default::default()
        };
        assert_eq!(
            inputs.packages(&system).unwrap_err(),
            "app/service.proto needs the grpc++ development package"
        );
    }

    #[test]
    fn dll_paths_include_direct_link_inputs_in_order() {
        let flags = [
            "-Lfirst/lib",
            "-lcodec",
            "SDK path/lib64/libcodec.dll.a",
            "-L",
            "other",
            "third/LIB/codec.LIB",
            "last/codec.dll",
            "-Xlinker",
            "ignored/option.lib",
            "objects/app.obj",
        ];
        assert_eq!(
            dll_search_dirs(&flags.map(str::to_owned)),
            [
                "first/bin",
                "first/lib",
                "SDK path/bin",
                "SDK path/lib64",
                "other",
                "third/bin",
                "third/LIB",
                "last"
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn identifies_declared_linker_inputs_by_library_name() {
        let flags = [
            "-L",
            "/opt/lib/libdirectory.so",
            "-lcodec",
            "-l",
            "decoder",
            "-l:libcodec.so.3",
            "/opt/lib/libvendor.so.2.1",
            "/opt/lib/libplug.dll.a",
            "-Wl,-rpath,/opt/lib",
        ];
        assert_eq!(
            declared_library_names(&flags.map(str::to_owned)),
            ["codec", "decoder", "vendor", "plug"]
        );
    }

    #[test]
    fn device_link_uses_the_first_library_match_and_preserves_order() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let fallback = dir.join("other");
        fs::create_dir(&fallback).unwrap();
        fs::write(dir.join("libshared.so"), "").unwrap();
        fs::write(dir.join("libshared.dylib"), "").unwrap();
        fs::write(dir.join("libshared.dll"), "").unwrap();
        fs::write(fallback.join("libshared.a"), "").unwrap();
        fs::write(dir.join("exact.a"), "").unwrap();
        fs::write(fallback.join("libsolver.a"), "").unwrap();
        let flags = [
            "-lshared".into(),
            "-lsolver".into(),
            "direct.a".into(),
            "-Wl,-l:exact.a".into(),
            format!("-L{}", dir.display()),
        ];
        assert_eq!(
            link_archives(&flags, std::slice::from_ref(&fallback)),
            [
                fallback.join("libsolver.a"),
                "direct.a".into(),
                dir.join("exact.a")
            ]
        );
    }

    #[test]
    fn mpi_detection_uses_linked_libraries_only() {
        for flag in [
            "-lmpi",
            "-Wl,-lmpich",
            "-l:libmpi.a",
            "/sdk/lib/libmpi.so.40",
        ] {
            assert!(links_mpi(&[flag.into()]), "{flag}");
        }
        let flags = ["-L/sdk/mpi", "-lmpi_tools", "-Wl,-rpath,/sdk/libmpi.so"];
        assert!(!links_mpi(&flags.map(str::to_owned)));
    }

    #[test]
    fn distinguishes_linker_scripts_from_addresses_and_output_files() {
        let flags = [
            "-Wl,-Ttext=0x10000,-Tdata,0x20000,-Tbss=0x30000",
            "-Wl,-Ttext-segment=0x40000,-Map,output.ld",
            "-Wl,--default-script=default",
            "-Ttextual",
            "values.ld",
            "memory.lds",
            "--version-script",
            "symbols.lib",
        ]
        .map(str::to_owned);
        assert_eq!(
            link_inputs(&flags, false).unwrap(),
            [
                "default",
                "textual",
                "values.ld",
                "memory.lds",
                "symbols.lib"
            ]
            .map(PathBuf::from)
        );
        assert!(dll_search_dirs(&flags).is_empty());
        assert!(declared_library_names(&flags).is_empty());
    }

    #[test]
    fn reports_run_path_aliases_and_relative_run_paths() {
        let flags = [
            "-Wl,-R,/opt/sdk/current",
            "-Wl,-R/opt/sdk/joined",
            "-Wl,-rpath,current",
            "-Wl,-rpath,$ORIGIN/../lib:/opt/runtime",
            "-Wl,-rpath,@loader_path/../lib",
            "-L/opt/sdk/lib",
        ];
        assert_eq!(
            reported_link_dirs(&flags.map(str::to_owned)),
            [
                PathBuf::from("/opt/sdk/current"),
                PathBuf::from("/opt/sdk/joined"),
                PathBuf::from("current"),
                PathBuf::from("/opt/runtime"),
                PathBuf::from("/opt/sdk/lib"),
            ]
        );
        // A loader token after -rpath is a value, not a response file.
        let flags = ["-Wl,-rpath,@loader_path/../lib", "-L/opt/sdk/lib"].map(str::to_owned);
        let expanded = toolchain::expanded_link_flags(&flags);
        assert_eq!(
            library_search_dirs(&expanded).collect::<Vec<_>>(),
            [Path::new("/opt/sdk/lib")]
        );
    }

    #[test]
    fn distinguishes_forwarded_inputs_from_linker_option_values() {
        let flags = [
            "-Wl,-soname,libapi.so",
            "-Wl,-rpath,libdir.so",
            "-Xlinker",
            "--out-implib",
            "-Xlinker",
            "libapi.dll.a",
            "-Wl,libvendor.a",
            "file,with,commas.o",
        ];
        assert_eq!(
            link_inputs(&flags.map(str::to_owned), false).unwrap(),
            [
                PathBuf::from("libvendor.a"),
                PathBuf::from("file,with,commas.o")
            ]
        );
    }

    #[test]
    fn normalizes_package_names() {
        assert_eq!(normalize("gtk+-3.0"), "gtk30");
        assert_eq!(normalize("grpc++"), "grpcpp");
    }

    #[test]
    fn reads_versions_from_folder_names() {
        assert_eq!(
            folder_version(Path::new("/usr/include/gtk-3.0")),
            vec![3, 0]
        );
        assert_eq!(folder_version(Path::new("/usr/include/SDL2")), vec![2]);
        assert_eq!(
            folder_version(Path::new("/usr/include/SDL")),
            Vec::<u32>::new()
        );
        assert!(folder_version(Path::new("glibmm-2.68")) > folder_version(Path::new("glibmm-2.4")));
    }

    #[test]
    fn qt_module_numbers_do_not_rank_as_versions() {
        let package = |name: &str, dir: &str| Package {
            name: name.into(),
            include_dirs: vec![PathBuf::from(dir)],
            ..Default::default()
        };
        for (base, extension) in [("Core", "3DCore"), ("Gui", "3DInput")] {
            let base = package(&format!("Qt6{base}"), &format!("/usr/include/qt6/Qt{base}"));
            let extension = package(
                &format!("Qt6{extension}"),
                &format!("/usr/include/qt6/Qt{extension}"),
            );
            assert_eq!(
                compare_header_matches(
                    "QtGlobal",
                    &(&base, &base.include_dirs[0]),
                    &(&extension, &extension.include_dirs[0]),
                ),
                Ordering::Less
            );
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn picks_the_latest_version_of_a_header() {
        // foo-4.0 has more include folders, which used to make foo-3.0 win.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for v in ["foo-3.0", "foo-4.0", "extra"] {
            fs::create_dir_all(root.join(v).join("foo")).unwrap();
            fs::write(root.join(v).join("foo/foo.h"), "").unwrap();
        }
        let package = |name: &str, dirs: &[&str]| Package {
            name: name.into(),
            include_dirs: dirs.iter().map(|d| root.join(d)).collect(),
            ..Default::default()
        };
        let system = Snapshot {
            packages: vec![
                package("foo-3.0", &["foo-3.0"]),
                package("foo-4.0", &["foo-4.0", "extra"]),
            ],
            ..Default::default()
        }
        .into_system();
        let fresh = system.snapshot().clone().into_system();
        let explanation = fresh.explain_header("foo/foo.h");
        assert_eq!(
            explanation.provider_header,
            Some(root.join("foo-4.0/foo/foo.h"))
        );
        assert_eq!(explanation.other_packages.len(), 1);
        assert_eq!(explanation.other_packages[0].name, "foo-3.0");
        assert_eq!(fresh.answers().0["foo/foo.h"], explanation.provider);
        assert_eq!(explanation.provider, system.resolve("foo/foo.h"));
        assert_eq!(
            system.resolve("foo/foo.h"),
            Some(SysDep::Pkg("foo-4.0".into()))
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn nested_sdk_headers_prefer_the_deepest_eligible_folder() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let header = "sdk/detail/feature.h";
        fs::create_dir_all(root.join("sdk/detail")).unwrap();
        fs::write(root.join(header), "").unwrap();
        let mut snapshot = packages(root, ["outer", "inner"]);
        for (package, folder) in snapshot.packages.iter_mut().zip(["sdk", "sdk/detail"]) {
            let dir = root.join(folder);
            package.include_dirs = vec![dir.clone()];
            package.declared_libraries.push(package.name.clone());
            snapshot.cmake_targets.insert(
                package.name.clone(),
                crate::cmake::Target {
                    package: package.name.clone(),
                    includes: vec![dir.to_str().unwrap().into()],
                    ..Default::default()
                },
            );
        }
        let resolve = |snapshot: &Snapshot| snapshot.clone().into_system().resolve(header);
        assert_eq!(resolve(&snapshot), Some(SysDep::Pkg("inner".into())));
        snapshot.packages[1].declared_libraries.clear();
        assert_eq!(resolve(&snapshot), Some(SysDep::Pkg("outer".into())));
        snapshot.packages.clear();
        assert!(
            matches!(resolve(&snapshot), Some(SysDep::CMake { target, .. }) if target == "inner")
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn exact_package_names_win_over_normalized_aliases() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("foo-bar.h"), "").unwrap();
        let system = packages(root, ["foobar", "foo-bar"]).into_system();
        assert_eq!(
            system.resolve("foo-bar.h"),
            Some(SysDep::Pkg("foo-bar".into()))
        );
        assert_eq!(system.package("foobar"), Some(SysDep::Pkg("foobar".into())));
        assert_eq!(system.package("FooBar"), Some(SysDep::Pkg("foobar".into())));
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn shared_x11_include_tree_selects_the_extension_package() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cases = [
            ("X11/Xlib-xcb.h", "x11-xcb"),
            ("X11/extensions/sync.h", "xext"),
            ("X11/extensions/scrnsaver.h", "xscrnsaver"),
            ("X11/extensions/Xfixes.h", "xfixes"),
            ("xcb/sync.h", "xcb-sync"),
        ];
        for (header, _) in cases {
            let header = root.join(header);
            fs::create_dir_all(header.parent().unwrap()).unwrap();
            fs::write(header, "").unwrap();
        }
        let names = ["x11", "xcb"]
            .into_iter()
            .chain(cases.iter().map(|(_, package)| *package));
        let system = packages(root, names).into_system();
        for (header, package) in cases {
            assert_eq!(system.resolve(header), Some(SysDep::Pkg(package.into())));
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn resolves_packages_with_versioned_pkg_config_filenames() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let header = "plist/plist.h";
        fs::create_dir_all(root.join("plist")).unwrap();
        fs::write(root.join(header), "").unwrap();
        let system =
            packages(root, ["libplist++-2.0", "libplist-1.10", "libplist-2.0"]).into_system();
        assert_eq!(
            system.resolve(header),
            Some(SysDep::Pkg("libplist-2.0".into()))
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn component_metadata_follows_multiarch_search_paths_and_config_changes() {
        let sdk = tempfile::tempdir().unwrap();
        let include = sdk.path().join("include");
        let lib = sdk.path().join("lib/test-triplet");
        let config = lib.join("cmake/Quartz-2.0/QuartzConfig.cmake");
        let header = "quartz/view/detail.hpp";
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::create_dir_all(include.join("quartz/view")).unwrap();
        fs::write(include.join(header), "").unwrap();
        let mut snapshot = packages(&include, ["view", "detail"]);
        snapshot.lib_dirs.push(lib);
        let mut answers = Answers::default();
        for installed in [false, true, false] {
            if installed {
                fs::write(&config, "").unwrap();
            } else if config.exists() {
                fs::remove_file(&config).unwrap();
            }
            let system = System::new(snapshot.clone(), answers.0, answers.1);
            assert_eq!(
                system.resolve(header),
                installed.then(|| SysDep::Component {
                    package: "Quartz".into(),
                    component: "view".into(),
                    include_dir: include.clone(),
                    library: None,
                })
            );
            answers = system.answers();
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn boost_components_ignore_unrelated_packages_and_libraries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let include = root.join("include");
        fs::create_dir_all(include.join("boost/system")).unwrap();
        fs::create_dir_all(root.join("lib/cmake/Boost-1.92.0")).unwrap();
        fs::write(root.join("lib/cmake/Boost-1.92.0/BoostConfig.cmake"), "").unwrap();
        let mut snapshot = packages(
            &include,
            ["asio", "json", "program_options", "system_error"],
        );
        snapshot.lib_dirs.push(root.to_owned());
        snapshot.default_lib_dirs.push(root.to_owned());
        for header in [
            "asio.hpp",
            "json.hpp",
            "program_options.hpp",
            "system/system_error.hpp",
        ] {
            fs::write(include.join("boost").join(header), "").unwrap();
        }
        for lib in [
            "boost_json",
            "boost_program_options",
            "asio",
            "system_error",
        ] {
            fs::write(root.join(format!("lib{lib}.a")), "").unwrap();
        }
        let system = snapshot.clone().into_system();
        for (header, component, compiled) in [
            ("asio.hpp", "asio", false),
            ("system/system_error.hpp", "system", false),
            ("json.hpp", "json", true),
            ("program_options.hpp", "program_options", true),
        ] {
            let header = format!("boost/{header}");
            let dep = system.resolve(&header).unwrap();
            let names = compiled.then(|| format!("boost_{component}"));
            let flags = system.link_flags(std::slice::from_ref(&dep));
            if compiled {
                assert!(flags.contains(&format!("-lboost_{component}")));
            } else {
                assert!(flags.is_empty());
            }
            assert_eq!(
                system.inferred_library_names(&header, &dep),
                names.as_slice()
            );
            assert_eq!(
                dep,
                SysDep::Component {
                    package: "Boost".into(),
                    component: component.into(),
                    include_dir: include.clone(),
                    library: names,
                }
            );
        }
        snapshot.default_lib_dirs.clear();
        assert_eq!(
            snapshot.clone().into_system().resolve("boost/json.hpp"),
            Some(SysDep::Lib {
                name: "boost_json".into(),
                include_dir: Some(include.clone()),
                dir: Some(root.to_owned()),
            })
        );
        snapshot.packages.push(Package {
            name: "boost_json".into(),
            ..Default::default()
        });
        assert_eq!(
            snapshot.into_system().resolve("boost/json.hpp"),
            Some(SysDep::Pkg("boost_json".into()))
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn older_glibc_needs_its_separate_libraries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut snapshot = Snapshot::default();
        snapshot.default_lib_dirs.push(root.to_owned());
        // Current versions keep only empty archives for old build scripts.
        fs::write(root.join("libdl.a"), "").unwrap();
        let system = snapshot.clone().into_system();
        assert_eq!(system.resolve("dlfcn.h"), None);

        fs::write(root.join("libdl.so"), "").unwrap();
        let system = snapshot.into_system();
        let expected = SysDep::Lib {
            name: "dl".into(),
            dir: None,
            include_dir: None,
        };
        assert_eq!(system.resolve("dlfcn.h"), Some(expected));
        assert_eq!(system.resolve("pthread.h"), None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn resolves_bzip2_with_or_without_pkg_config_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("bzlib.h"), "").unwrap();
        fs::write(root.join("libbz2.a"), "").unwrap();
        let mut snapshot = packages(root, ["bzip2"]);
        snapshot.lib_dirs.push(root.to_owned());
        snapshot.default_lib_dirs.push(root.to_owned());
        snapshot.packages[0].libs.push("-lbz2".into());
        snapshot.packages[0].declared_libraries.push("bz2".into());
        let system = snapshot.clone().into_system();
        assert_eq!(system.resolve("bzlib.h"), Some(SysDep::Pkg("bzip2".into())));

        snapshot.packages.clear();
        let system = snapshot.into_system();
        assert_eq!(
            system.resolve("bzlib.h"),
            Some(SysDep::Lib {
                name: "bz2".into(),
                include_dir: Some(root.to_owned()),
                dir: None,
            })
        );
    }

    #[test]
    fn link_flags_are_deduplicated() {
        for paired in [
            ["-Wl,-rpath", "-Wl,/a", "-Wl,-rpath", "-Wl,/b"],
            ["-L/a", "-Xlinker", "-L/a", "-lm"],
            ["-Xlinker", "-lm", "-la", "-lm"],
        ] {
            assert_eq!(dedup_link_flags(paired.map(String::from).into()), paired);
        }
        let system = Snapshot::default().into_system();
        let local = SysDep::Lib {
            name: "foo".into(),
            include_dir: None,
            dir: Some("/usr/local/lib".into()),
        };
        // Static order: a, z, b, z must become a, b, z (z after both users).
        let lib = |n: &str| SysDep::Lib {
            name: n.into(),
            include_dir: None,
            dir: None,
        };
        assert_eq!(
            system.link_flags(&[lib("a"), lib("z"), lib("b"), lib("z")]),
            vec!["-Wl,--as-needed", "-la", "-lb", "-lz"]
        );
        assert_eq!(
            dedup_link_flags(
                [
                    "-L/x",
                    "-lfoo",
                    "/p/libbar.a",
                    "-L/x",
                    "-lbaz",
                    "/p/libbar.a"
                ]
                .map(String::from)
                .into()
            ),
            vec!["-L/x", "-lfoo", "-lbaz", "/p/libbar.a"]
        );
        assert_eq!(
            system.link_flags(&[local, lib("m"), lib("m")]),
            vec![
                "-Wl,--as-needed",
                "-L/usr/local/lib",
                "-Wl,-rpath,/usr/local/lib",
                "-lfoo",
                "-lm"
            ]
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn packages_with_startup_code_do_not_link_into_programs() {
        let root = std::env::temp_dir().join(format!("easypp-startup-{}", std::process::id()));
        fs::create_dir_all(root.join("include/tracer")).unwrap();
        fs::write(root.join("include/tracer/client.h"), "").unwrap();
        let archive = |names: &str| {
            let index = [&[0, 0, 0, 2, 0, 0, 0, 8, 0, 0, 0, 8], names.as_bytes()].concat();
            let mut bytes = b"!<arch>\n".to_vec();
            bytes.extend(format!("{:<48}{:<10}`\n", "/", index.len()).bytes());
            bytes.extend(index);
            fs::write(root.join("libtracer.a"), bytes).unwrap();
        };
        let resolve = |include: &str| {
            let snapshot = Snapshot {
                include_dirs: vec![root.join("include")],
                packages: vec![Package {
                    name: "tracer".into(),
                    include_dirs: vec![root.join("include/tracer")],
                    cflags: Vec::new(),
                    libs: vec![format!("-L{}", root.display()), "-ltracer".into()],
                    declared_libraries: vec!["tracer".into()],
                    ..Package::default()
                }],
                ..Snapshot::default()
            };
            snapshot.into_system().resolve(include)
        };
        let package = Some(SysDep::Pkg("tracer".into()));
        archive("memcpy\0restart_start\0");
        assert_eq!(resolve("tracer/client.h"), package);
        archive("memcpy\0_start\0");
        assert_eq!(resolve("tracer/client.h"), None);
        // This spelling needs the folder in the package's flags.
        assert_eq!(resolve("client.h"), package);
        fs::write(root.join("libtracer.so"), "").unwrap();
        assert_eq!(resolve("tracer/client.h"), package);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn cmake_targets_provide_only_headers_without_a_package() {
        use crate::cmake::Target;
        let dir = tempfile::tempdir().unwrap();
        let folder = |name: &str, headers: &[&str]| {
            let path = dir.path().join(name);
            fs::create_dir_all(&path).unwrap();
            for header in headers {
                fs::write(path.join(header), "").unwrap();
            }
            path.to_str().unwrap().to_owned()
        };
        let packaged = folder("packaged", &["both.h"]);
        let one = folder("one", &["both.h", "one.h", "job.h"]);
        let parts = folder("parts", &["core.h", "shared.h", "job.h"]);
        let variants = folder("variants", &["variant.h"]);
        let layers = folder("layers", &["layer.h"]);
        let target = |package: &str, include: &str, links: &[&str]| Target {
            package: package.into(),
            includes: vec![include.into()],
            links: links.iter().map(|link| (*link).into()).collect(),
            ..Target::default()
        };
        let mut snapshot = Snapshot {
            packages: vec![Package {
                name: "packaged".into(),
                include_dirs: vec![packaged.into()],
                ..Package::default()
            }],
            ..Snapshot::default()
        };
        for (name, value) in [
            ("One::One", target("One", &one, &["Threads::Threads"])),
            ("Parts::Core", target("Parts", &parts, &[])),
            ("Parts::Gui", target("Parts", &parts, &[])),
            ("v_shared", target("v", &variants, &[])),
            ("v_static", target("v", &variants, &[])),
            ("Layers::Low", target("Layered", &layers, &[])),
            ("Layers::High", target("Layered", &layers, &["Layers::Low"])),
        ] {
            snapshot.cmake_targets.insert(name.into(), value);
        }
        let system = snapshot.clone().into_system();
        let label = |header: &str| system.resolve(header).map(|dep| dep.label());
        assert_eq!(label("both.h").as_deref(), Some("packaged"));
        assert_eq!(label("one.h").as_deref(), Some("One::One"));
        assert_eq!(label("core.h").as_deref(), Some("Parts::Core"));
        assert_eq!(label("layer.h").as_deref(), Some("Layers::High"));
        assert!(system.has_header("one.h"));
        assert_eq!(system.cmake_help("one.h"), None);
        assert_eq!(system.cmake_help("absent.h"), None);
        // An unsupported pkg-config match must not hide the selected CMake header.
        let mut legacy = snapshot.clone();
        legacy.packages[0].name = "Qt5Legacy".into();
        let legacy = legacy.into_system();
        let explanation = legacy.explain_header("both.h");
        assert_eq!(
            explanation.provider,
            legacy.snapshot().clone().into_system().resolve("both.h")
        );
        assert_eq!(explanation.provider.unwrap().label(), "One::One");
        assert_eq!(
            explanation.provider_header,
            Some(Path::new(&one).join("both.h"))
        );
        assert_eq!(explanation.other_packages.len(), 1);
        assert!(explanation.other_packages[0].unsupported);

        // A wrong guess would only fail when linking.
        for (header, first) in [
            ("shared.h", "Parts::Core, Parts::Gui"),
            ("variant.h", "v_shared, v_static"),
            ("job.h", "One::One, Parts::Core, Parts::Gui"),
        ] {
            assert_eq!(label(header), None, "{header}");
            let help = system.cmake_help(header).unwrap();
            assert!(help.contains(first), "{help}");
            assert!(help.contains(toolchain::HEADER_PROVIDERS), "{help}");
        }

        // An unreadable target says what is missing instead of losing it.
        for (link, reason) in [
            ("Missing::Library", "dependency Missing::Library"),
            ("$<LINK_ONLY:other>", "cannot evaluate $<LINK_ONLY:other>"),
        ] {
            let mut snapshot = snapshot.clone();
            let one = snapshot.cmake_targets.get_mut("One::One").unwrap();
            one.links = vec![link.into()];
            let system = snapshot.into_system();
            assert_eq!(system.resolve("one.h"), None);
            let help = system.cmake_help("one.h").unwrap();
            assert!(help.contains(reason), "{help}");
        }

        // Kokkos: every target has the same folder, and one links them all.
        let one = snapshot.cmake_targets.get_mut("Parts::Core").unwrap();
        one.links = vec!["OpenMP::OpenMP_CXX".into()];
        let all = target("Parts", &parts, &["Parts::Core", "Parts::Gui"]);
        snapshot.cmake_targets.insert("Parts::Parts".into(), all);
        let system = snapshot.clone().into_system();
        let dep = system.resolve("shared.h").unwrap();
        assert_eq!(dep.label(), "Parts::Parts");
        assert!(system.link_flags(&[dep]).contains(&"-fopenmp".to_owned()));

        // nvcc links the CUDA runtime, but not the driver library.
        let core = snapshot.cmake_targets.get_mut("Parts::Core").unwrap();
        core.links = vec!["CUDA::cudart".into(), "CUDA::cuda_driver".into()];
        let system = snapshot.clone().into_system();
        let dep = system.resolve("shared.h").unwrap();
        assert_eq!(system.link_flags(&[dep]), ["-Wl,--as-needed", "-lcuda"]);

        // The help names the target that fits, not only the readable others.
        let core = snapshot.cmake_targets.get_mut("Parts::Core").unwrap();
        core.links = vec!["Missing::Library".into()];
        let help = |snapshot: Snapshot| snapshot.into_system().cmake_help("shared.h").unwrap();
        let text = help(snapshot.clone());
        assert!(text.contains("CMake target Parts::Parts"), "{text}");
        assert!(text.contains("dependency Missing::Library"), "{text}");
        // The same when it sorts before the readable ones, as in Kokkos.
        let all = snapshot.cmake_targets.remove("Parts::Parts").unwrap();
        snapshot.cmake_targets.insert("Parts::All".into(), all);
        let more = target("Parts", &parts, &[]);
        snapshot.cmake_targets.insert("Parts::More".into(), more);
        let all = snapshot.cmake_targets.get_mut("Parts::All").unwrap();
        all.links.push("Parts::More".into());
        let text = help(snapshot);
        assert!(text.contains("CMake target Parts::All"), "{text}");
    }
}
