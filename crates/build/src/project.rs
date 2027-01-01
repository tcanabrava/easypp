//! Project discovery: finds libraries, executables and tests by looking at the
//! folder layout, and works out which internal and system libraries each one
//! needs by scanning `#include` directives.
//!
//! ```text
//! project_root/
//!     src/
//!         thirdparty/     header-only third-party code (added with -isystem)
//!         libs/<name>/    one static library per folder
//!         bin/            one executable per file (or per sub-folder)
//!         tests/          one test executable per file (or per sub-folder)
//! ```

mod abi;
pub use abi::recognized_abi_flags;
mod include_probe;
mod includes;

use crate::{
    builder::generator_hook,
    cache::{Cache, IncludeIndex},
};
use easypp_core::{
    cross,
    layout::{
        BIN_DIR, ExecutableSelection, FIRMWARE_DIR, KERNEL_DIR, LIBS_DIR, NameFilter, PROJECT_DIRS,
        TESTS_DIR, THIRDPARTY_DIR, sorted_entries,
    },
    options::Options,
    project_config,
    source::{Lang, entry_files, executable_entries, thirdparty_files, thirdparty_include_root},
    toolchain, ui,
};
use easypp_deps::{
    codegen, dependency, glib, gsettings, scripted,
    system::{Flags, SysDep, System},
};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

pub use crate::builder::generator_hook::{
    GENERATOR_RUNNER, Generated, Generation, GeneratorExport, SCRIPT as GENERATOR_SCRIPT,
    exists as has_generator,
};

/// All components participating in one invocation of the generator graph.
pub struct BuildSelection {
    pub userspace: Option<ExecutableSelection>,
    pub firmware: bool,
    pub kernel: bool,
}

impl BuildSelection {
    pub const USERSPACE: Self = Self {
        userspace: Some(ExecutableSelection::ALL),
        firmware: false,
        kernel: false,
    };

    pub(crate) fn includes(&self, root: &Path, opts: &Options, path: &Path) -> bool {
        if path.starts_with(FIRMWARE_DIR) {
            return self.firmware
                && opts
                    .board
                    .as_ref()
                    .is_none_or(|board| path.ends_with(board));
        }
        if path.starts_with(KERNEL_DIR) {
            return self.kernel;
        }
        (self.firmware && path.starts_with(LIBS_DIR))
            || self
                .userspace
                .as_ref()
                .is_some_and(|s| s.includes(root, path))
    }
}

/// Discovered inputs shared by libraries, programs and tests.
#[derive(Debug, Default)]
pub struct BuildInputs {
    pub sources: Vec<PathBuf>,
    /// Sources that contribute device code, including C++ selected by an option.
    pub cuda_sources: BTreeSet<PathBuf>,
    /// Transitive project libraries in static-link order (dependents first).
    pub libs: Vec<String>,
    /// Direct libraries and their public closure, in linker order.
    pub compile_libs: Vec<String>,
    /// Dependencies used to compile this component, excluding static link-only inputs.
    pub compile_system: Vec<SysDep>,
    /// Direct dependencies for libraries. Executables retain the full runtime
    /// closure in static link order, including private shared-library dependencies.
    pub system: Vec<SysDep>,
    pub(crate) header_libraries: BTreeMap<String, Option<SysDep>>,
    pub cflags: Vec<String>,
    pub link_flags: Vec<String>,
    pub codegen: codegen::Inputs,
    /// A Unity test without main() gets a generated runner.
    pub unity: Option<crate::unity::Runner>,
}

impl BuildInputs {
    fn from_files(files: &[PathBuf]) -> Self {
        Self {
            sources: files
                .iter()
                .filter(|file| Lang::of(file).is_some())
                .cloned()
                .collect(),
            ..Self::default()
        }
    }

    pub fn has_hip_sources(&self) -> bool {
        self.sources
            .iter()
            .any(|src| Lang::of(src) == Some(Lang::Hip))
    }

    /// Paths that select compile rules, paired with the language of their output.
    /// A source with an inline moc include already occurs in `sources`.
    pub fn compile_inputs(&self) -> impl Iterator<Item = (&Path, Lang)> {
        self.sources
            .iter()
            .map(|src| {
                let lang = if self.cuda_sources.contains(src) {
                    Lang::Cuda
                } else {
                    Lang::of(src).expect("translation unit")
                };
                (src.as_path(), lang)
            })
            .chain(self.codegen.moc_headers().map(|path| (path, Lang::Cpp)))
            .chain(
                self.codegen
                    .scripted
                    .iter()
                    .filter_map(|input| Some((input.path(), input.language()?))),
            )
    }

    pub fn linked_libs(&self, shared: bool) -> &[String] {
        if shared {
            &self.compile_libs
        } else {
            &self.libs
        }
    }

    /// Use the same dependencies to generate link flags and verify the linked SDKs.
    pub(crate) fn linked_system(&self, shared: bool) -> &[SysDep] {
        if shared {
            &self.compile_system
        } else {
            &self.system
        }
    }
}

/// One representative use per dependency. A public use wins over any
/// number of implementation uses, including other headers of the same package.
#[derive(Clone, Debug)]
pub struct Origin {
    pub file: PathBuf,
    pub public: bool,
}

#[derive(Default, Debug)]
pub struct Visibility {
    pub libraries: BTreeMap<String, Origin>,
    pub system: BTreeMap<SysDep, Origin>,
    pub conservative: bool,
}

impl Visibility {
    pub fn private_lib(&self, name: &str) -> bool {
        !self.conservative && self.libraries.get(name).is_some_and(|o| !o.public)
    }

    pub fn private_system(&self, dep: &SysDep) -> bool {
        !self.conservative && self.system.get(dep).is_some_and(|o| !o.public)
    }
}

pub fn private_header(relative: &Path) -> bool {
    relative.starts_with("private")
}

#[derive(Debug)]
pub struct Library {
    pub name: String,
    /// Relative to the project root, e.g. 'src/libs/greeting'.
    pub dir: PathBuf,
    /// Build-tree header search root, shared by native and exported targets.
    pub include_root: PathBuf,
    /// Direct project dependencies, also used to compute link order.
    pub deps: BTreeSet<String>,
    pub visibility: Visibility,
    pub abi_flags: Vec<String>,
    /// Link-only arguments for static consumers via pkg-config.
    pub private_link_flags: Vec<String>,
    /// Private providers whose search paths pkgconf can refresh at link time.
    pub private_link_packages: BTreeSet<String>,
    /// Flags for direct CMake-only dependencies that have no pkg-config entry.
    pub native_flags: Flags,
    pub build: BuildInputs,
    /// A folder in src/thirdparty with sources: compiled without -Werror.
    pub third_party: bool,
}

impl Library {
    fn new(name: String, dir: PathBuf, files: &[PathBuf], third_party: bool) -> Self {
        let include_root = if third_party {
            thirdparty_include_root(&dir)
        } else {
            LIBS_DIR.into()
        };
        Self {
            name,
            dir,
            include_root,
            build: BuildInputs::from_files(files),
            deps: BTreeSet::new(),
            visibility: Visibility::default(),
            abi_flags: Vec::new(),
            private_link_flags: Vec::new(),
            private_link_packages: BTreeSet::new(),
            native_flags: Flags::default(),
            third_party,
        }
    }

    pub fn public_libs(&self) -> impl Iterator<Item = &String> {
        self.deps
            .iter()
            .filter(|dep| !self.visibility.private_lib(dep))
    }

    pub fn private_libs(&self) -> impl Iterator<Item = &String> {
        self.deps
            .iter()
            .filter(|dep| self.visibility.private_lib(dep))
    }

    pub fn private_system(&self) -> impl Iterator<Item = &SysDep> + Clone {
        self.build
            .system
            .iter()
            .filter(|dep| self.visibility.private_system(dep))
    }

    pub fn public_system(&self) -> impl Iterator<Item = &SysDep> + Clone {
        self.build
            .system
            .iter()
            .filter(|dep| !self.visibility.private_system(dep))
    }

    /// Static builds link registration objects directly into the executable.
    pub fn has_objects(&self, shared: bool) -> bool {
        !self.build.sources.is_empty()
            || self.build.codegen.generates_sources()
            || (shared && self.build.codegen.has_resources())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Bin,
    Test,
}

#[derive(Debug)]
pub struct Target {
    pub name: String,
    pub kind: Kind,
    /// The component's source directory or single-file entry point.
    pub entry: PathBuf,
    /// Source directory relative to the project root.
    pub dir: PathBuf,
    pub build: BuildInputs,
}

#[derive(Debug, Default)]
pub struct Project {
    pub hip: Option<crate::hip::Toolkit>,
    pub cuda: Option<crate::cuda::Toolkit>,
    pub root: PathBuf,
    pub version: Option<String>,
    compile: Vec<project_config::CompileRule>,
    exclude: Vec<project_config::SourcePattern>,
    /// What the selected options leave out, for messages.
    pub skipped: Vec<String>,
    pub variant: project_config::Variant,
    pub libs: BTreeMap<String, Library>,
    /// Library names with dependencies before dependents (build order).
    pub lib_order: Vec<String>,
    pub bins: Vec<Target>,
    pub tests: Vec<Target>,
    /// Third-party include folders, passed with `-isystem`.
    pub system_includes: Vec<PathBuf>,
    /// The compiler's implicit header search paths, needed by standalone preprocessors.
    pub(crate) compiler_include_dirs: Vec<PathBuf>,
    pub(crate) compiler_lib_dirs: Vec<PathBuf>,
    /// Nested include directories and presence tests per input, with the local search mode.
    pub(crate) include_watch_paths: HashMap<PathBuf, Vec<(PathBuf, bool)>>,
    pub package_abi: BTreeMap<String, Vec<String>>,
    pub generated: Generated,
    /// The code generators some component or catalog needs.
    pub tools: codegen::Tools,
    /// gettext catalogs and GSettings schemas.
    pub data: Vec<scripted::Input>,
    pub modules: crate::modules::Modules,
    pub(crate) executables: ExecutableSelection,
}

impl Project {
    pub fn exclusions(&self) -> &[project_config::SourcePattern] {
        &self.exclude
    }

    pub fn excluded(&self, path: &Path) -> bool {
        project_config::excluded(&self.exclude, path.strip_prefix(&self.root).unwrap_or(path))
    }

    pub fn compile_options(&self, source: &Path) -> impl Iterator<Item = &String> + use<'_> {
        self.generated.compile_options(&self.compile, source)
    }

    /// Compiler and linker response files used by the selected targets and
    /// libraries. Keep missing paths so watch can notice their creation.
    pub fn response_files<'a>(
        &'a self,
        opts: &Options,
        targets: impl IntoIterator<Item = &'a Target>,
    ) -> BTreeMap<PathBuf, Option<String>> {
        let mut responses = if opts.cross.is_none() {
            toolchain::host_response_files()
        } else {
            toolchain::response_files(
                [Lang::C, Lang::Cpp]
                    .into_iter()
                    .flat_map(|lang| toolchain::driver(opts, lang).args()),
            )
        };
        responses.extend(toolchain::response_files(
            self.selected_inputs(targets).flat_map(|build| {
                build.cflags.iter().chain(&build.link_flags).chain(
                    build
                        .compile_inputs()
                        .flat_map(|(src, _)| self.compile_options(src)),
                )
            }),
        ));
        responses
    }

    /// Handwritten and generated inputs for a source component.
    pub fn component_files(&self, entry: &Path) -> Vec<PathBuf> {
        component_files(entry, &self.generated, &self.exclude, Path::new(""))
    }

    pub fn generator_export(&self) -> Option<&GeneratorExport> {
        self.generated.export.as_ref()
    }

    pub fn generated_files<'a>(
        &'a self,
        component: &Path,
    ) -> impl Iterator<Item = (&'a Path, &'a Path)> {
        let directory = self.generated.include_dir(component);
        self.generated
            .files(component)
            .iter()
            .filter_map(move |file| Some((file.strip_prefix(directory?).ok()?, file.as_path())))
    }

    pub fn targets(&self) -> impl Iterator<Item = &Target> {
        self.bins.iter().chain(&self.tests)
    }

    pub(crate) fn selected_inputs<'a>(
        &'a self,
        targets: impl IntoIterator<Item = &'a Target>,
    ) -> impl Iterator<Item = &'a BuildInputs> {
        self.libs
            .values()
            .map(|lib| &lib.build)
            .chain(targets.into_iter().map(|target| &target.build))
    }

    pub fn build_inputs(&self) -> impl Iterator<Item = &BuildInputs> {
        self.selected_inputs(self.targets())
    }

    /// Everything that a Lua script describes.
    pub fn scripted_inputs(&self) -> impl Iterator<Item = &scripted::Input> {
        self.codegen_inputs()
            .flat_map(|inputs| &inputs.scripted)
            .chain(&self.data)
    }

    pub fn schemas(&self) -> Option<&scripted::Input> {
        gsettings::find(&self.data)
    }

    pub fn catalogs(&self) -> impl Iterator<Item = &scripted::Input> {
        let schemas = self.schemas().map(scripted::Input::outputs);
        let data = self.data.iter();
        data.filter(move |input| Some(input.outputs()) != schemas)
    }

    pub fn codegen_inputs(&self) -> impl Iterator<Item = &codegen::Inputs> {
        self.build_inputs().map(|build| &build.codegen)
    }

    pub fn system_dependencies(&self) -> impl Iterator<Item = &SysDep> {
        self.build_inputs().flat_map(|build| &build.system)
    }

    /// Libraries whose metatypes must be available to a named QML module.
    pub fn qml_dependencies(&self) -> BTreeSet<&str> {
        self.build_inputs()
            .filter(|build| build.codegen.qml_module().is_some())
            .flat_map(|build| &build.libs)
            .map(String::as_str)
            .collect()
    }

    pub fn uses_gpu(&self) -> bool {
        self.cuda.is_some() || self.hip.is_some()
    }

    pub fn has_cuda_sources(&self) -> bool {
        self.build_inputs()
            .any(|build| !build.cuda_sources.is_empty())
    }

    /// The component itself followed by its libraries in link order.
    pub fn linked_inputs<'a>(
        &'a self,
        build: &'a BuildInputs,
    ) -> impl Iterator<Item = &'a BuildInputs> + Clone {
        std::iter::once(build).chain(build.libs.iter().map(|name| &self.libs[name].build))
    }

    pub fn target_has_cuda_sources(&self, target: &Target) -> bool {
        self.linked_inputs(&target.build)
            .any(|build| !build.cuda_sources.is_empty())
    }

    pub fn target_uses_mpi(&self, target: &Target) -> bool {
        target.build.system.iter().any(SysDep::is_mpi)
            || self
                .linked_inputs(&target.build)
                .any(|build| easypp_deps::system::links_mpi(&build.link_flags))
    }
}

/// Discovers the project at `root` (the current directory), using the cache
/// unless disabled. The cache is released before returning.
pub fn load(root: &Path, opts: &Options) -> Result<Project, String> {
    load_selected(root, opts, &BuildSelection::USERSPACE, Generation::Skip)
}

/// Run the selected generators once, before any backend discovers its sources.
pub fn load_selected(
    root: &Path,
    opts: &Options,
    selection: &BuildSelection,
    generation: Generation,
) -> Result<Project, String> {
    if selection.userspace.is_some() {
        dependency::require_installed(root, opts)?;
    }
    let exports = matches!(generation, Generation::Export);
    let generated = generator_hook::generate(root, opts, selection, generation)?;
    let mut cache = if opts.cache && selection.userspace.is_some() {
        match Cache::open(&opts.cache_dir()) {
            Ok(cache) => Some(cache),
            Err(e) => {
                ui::warn(&format!(
                    "build cache unavailable ({e}); continuing without it"
                ));
                None
            }
        }
    } else {
        None
    };
    let project = discover(
        root,
        opts,
        cache.as_mut(),
        None,
        selection,
        generated,
        exports,
    )?;
    if let Some(cuda) = &project.cuda {
        if let Some(cache) = &cache {
            cuda.restore(cache)?;
        } else if !opts.cache && opts.cache_dir().join("easypp.db").is_file() {
            let database = Cache::open(&opts.cache_dir())?;
            cuda.restore(&database)?;
        }
    }
    if opts.verbose && selection.userspace.is_some() {
        match &cache {
            Some(c) if c.redetected() => {
                eprintln!(
                    "cache: saved the system snapshot to {}",
                    opts.cache_dir().join("easypp.db").display()
                )
            }
            Some(_) => eprintln!(
                "cache: system and include lists from {}",
                opts.cache_dir().join("easypp.db").display()
            ),
            None => eprintln!("cache: not used"),
        }
    }
    Ok(project)
}

/// Discovers the project without using the cache and reports the system
/// headers it encounters to the caller.
pub fn inspect_headers(
    root: &Path,
    opts: &Options,
    check: impl Fn(&System, &str, &Path),
) -> Result<Project, String> {
    discover(
        root,
        opts,
        None,
        Some(&check),
        &BuildSelection::USERSPACE,
        Generated::default(),
        false,
    )
}

type HeaderCheck<'a> = &'a dyn Fn(&System, &str, &Path);

/// CMake's default preprocessor symbol for a shared library target.
pub fn shared_export_symbol(name: &str) -> String {
    let identifier = name.replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "_");
    let prefix = if name.starts_with(|c: char| c.is_ascii_digit()) {
        "_"
    } else {
        ""
    };
    format!("{prefix}{identifier}_EXPORTS")
}

/// Discovers the project from the current directory. With a cache,
/// unchanged files are not re-read and the system is not re-detected.
/// `exports` leaves out all packages that only switched-off code includes.
fn discover(
    root: &Path,
    opts: &Options,
    mut cache: Option<&mut Cache>,
    check_header: Option<HeaderCheck<'_>>,
    selection: &BuildSelection,
    generated: Generated,
    exports: bool,
) -> Result<Project, String> {
    // Libraries.
    let mut configuration =
        project_config::read_with_libraries(root, selection.userspace.is_some())?;
    let components = generated.components(root)?;
    if !exports {
        for path in project_config::unmatched_paths(&configuration.compile, root) {
            // Inspection skips the hook, and selective builds only have the
            // generated files of the components they discovered.
            let source = Path::new(path);
            if generated.matches_path(source)
                || ((components.is_none() || !selection.includes(root, opts, source))
                    && PROJECT_DIRS.iter().any(|dir| source.starts_with(dir))
                    && has_generator(root)?)
            {
                continue;
            }
            ui::warn(&format!(
                "easypp.conf: the [[compile]] flags for {path} apply to nothing, because it does not exist"
            ));
        }
        project_config::misnamed(root)
            .into_iter()
            .chain(project_config::joined_flags(&configuration.compile))
            .for_each(|advice| ui::warn(&advice));
    }
    let skipped =
        configuration.apply_options(root, opts, selection.userspace.as_ref(), components)?;
    if !exports {
        for off in opts.switched_off() {
            let path = off.pattern();
            if !path.contains(['*', '?', '[']) && !root.join(path).exists() {
                ui::warn(&format!(
                    "easypp.conf: {path} in the paths of an option does not exist"
                ));
            }
        }
    }
    let mut entries = Vec::new();
    if selection.userspace.is_some() || selection.firmware {
        entries = sorted_entries(Path::new(LIBS_DIR));
        entries.retain(|entry| {
            if project_config::excluded(&configuration.exclude, entry) {
                return false;
            }
            if entry.is_dir() {
                return true;
            }
            if Lang::of(entry).is_some() {
                ui::warn(&format!(
                    "ignoring {}: library code must live in a folder, e.g. src/libs/<name>/",
                    entry.display()
                ));
            }
            false
        });
    }

    let Some(executables) = selection.userspace.clone() else {
        // Platform-only builds use their own toolchains and skip host package probes.
        return Ok(Project {
            root: root.into(),
            generated,
            compile: configuration.compile,
            exclude: configuration.exclude,
            version: configuration.version,
            skipped,
            variant: opts.selected().variant(),
            ..Project::default()
        });
    };

    let mut libs = BTreeMap::<String, Library>::new();
    let mut inventory = HashMap::new();
    let mut system_includes = Vec::new();
    if Path::new(THIRDPARTY_DIR).is_dir() {
        system_includes.push(THIRDPARTY_DIR.into());
    }
    entries.extend(configuration.vendors(Path::new("")));
    for entry in entries {
        let third_party = entry.starts_with(THIRDPARTY_DIR);
        let name = file_name(&entry);
        if third_party && let Some(other) = libs.get(&name) {
            return Err(format!(
                "{} and {} have the same name; rename one",
                other.dir.display(),
                entry.display()
            ));
        }
        let files = component_files(&entry, &generated, &configuration.exclude, Path::new(""));
        let lib = Library::new(name, entry.clone(), &files, third_party);
        if third_party {
            system_includes.push(lib.include_root.clone());
        }
        inventory.insert(entry, files);
        libs.insert(lib.name.clone(), lib);
    }

    let system = match cache.as_mut() {
        Some(c) => c.system(opts.cross.as_ref()),
        None => System::detect(opts.cross.as_ref()),
    }
    .with_choices(opts);
    if opts.cross.is_some() && !configuration.generators.is_empty() {
        return Err(
            "The generators of installed libraries are not available for cross targets.".into(),
        );
    }
    let mut scripts = vec![scripted::Script::built_in()];
    for package in &configuration.generators {
        scripts.push(scripted::Script::load(package, &system)?);
    }
    let index = cache.as_mut().map(|c| c.take_index()).unwrap_or_default();

    let (mut bins, mut tests) = executable_inventory(
        &executables,
        &generated,
        &configuration.exclude,
        &scripts[..1],
        &mut inventory,
    )?;
    let generated_root = generated.library_root();
    let mut discovery = Discovery {
        canonical_root: includes::canonical(root),
        opts,
        system: &system,
        system_includes: &system_includes,
        generated: &generated,
        config: &configuration,
        scripts,
        generated_root,
        canonical_generated_root: generated_root.and_then(|path| path.canonicalize().ok()),
        library_dirs: libs
            .values()
            .map(|l| (l.name.clone(), (l.dir.clone(), includes::canonical(&l.dir))))
            .collect(),
        compiler_includes: toolchain::CompilerIncludes::new(opts),
        index: RefCell::new(index),
        check_header,
        inventory,
        vendor_roots: Inventory::new(),
        cache: cache.is_some().then(OnceCell::new),
        exports,
        inactive: OnceCell::new(),
    };
    for lib in libs.values_mut().filter(|lib| lib.third_party) {
        // Vendored example programs are not part of the library.
        lib.build.sources.retain(|s| !discovery.defines_main(s));
        discovery
            .vendor_roots
            .insert(lib.dir.clone(), lib.build.sources.clone());
    }
    let modules = discovery.modules(&libs, bins.iter().chain(&tests))?;
    let (lib_order, scans) = loop {
        let mut vendor_moc = BTreeSet::new();
        let mut scans: Vec<_> = libs
            .values_mut()
            .map(|lib| {
                let scan = discovery.scan(&lib.dir, &modules, Some(&lib.name), Some(&lib.build));
                (lib, scan)
            })
            .collect();
        discovery.expand_macros(scans.iter_mut().map(|(lib, scan)| {
            let flags = (!scan.macro_sources.is_empty())
                .then(|| discovery.codegen_include(&crate::builder::lib_key(&lib.name)))
                .into_iter()
                .collect();
            (lib.dir.as_path(), Some(lib.name.as_str()), scan, flags)
        }))?;
        for (lib, mut scan) in scans {
            vendor_moc.append(&mut scan.vendor_moc);
            lib.visibility = std::mem::take(&mut scan.visibility);
            let (deps, packages) = discovery.resolve(&lib.dir, &lib.name, &mut lib.build, scan)?;
            lib.deps = deps;
            lib.deps.extend(modules.libraries(
                &lib.build.sources,
                Some(&lib.name),
                |name, src| {
                    includes::record(
                        &mut lib.visibility.libraries,
                        name.to_owned(),
                        src,
                        modules.provides(src),
                    );
                },
            )?);
            // Generated interfaces and vendor layouts may have consumers the
            // textual scan cannot see. Header-only libraries have no private link.
            lib.visibility.conservative |= lib.third_party
                || lib.build.sources.is_empty()
                || !lib.build.codegen.is_empty()
                || generated
                    .files(&lib.dir)
                    .iter()
                    .any(|file| Lang::of(file).is_none() || modules.provides(file));
            let mut direct = BTreeSet::new();
            for (header, dep) in &lib.build.header_libraries {
                let Some(dep) = dep else { continue };
                for companion in system.with_companions(header, dep) {
                    if let Some(origin) = lib.visibility.system.get(dep).cloned() {
                        let known = lib.visibility.system.entry(companion.clone());
                        known.or_insert(origin);
                    }
                    direct.insert(companion);
                }
            }
            direct.extend(packages);
            lib.build.system = direct.into_iter().collect();
            lib.native_flags = system.native_flags(&lib.public_system().cloned().collect());
        }
        let lib_order = topo_order(&libs)?;

        // Program probes also need the compile flags and generated headers of their libraries.
        let mut scans: Vec<_> = bins
            .iter_mut()
            .chain(&mut tests)
            .map(|target| {
                let scan = discovery.scan(&target.entry, &modules, None, Some(&target.build));
                (target, scan)
            })
            .collect();
        discovery.expand_macros(scans.iter_mut().map(|(target, scan)| {
            let mut flags = Vec::new();
            if !scan.macro_sources.is_empty() {
                let libraries = link_order(&scan.libs, &libs, &lib_order, LinkMode::Probe).compile;
                let dependencies = libraries
                    .iter()
                    .flat_map(|name| libs[name].public_system().cloned())
                    .collect();
                flags = system.compile_flags(&dependencies);
                flags.push(discovery.codegen_include(&crate::builder::target_key(target)));
                for name in libraries {
                    flags.extend(discovery.library_includes(&libs[&name]));
                }
            }
            (target.entry.as_path(), None, scan, flags)
        }))?;
        for (_, scan) in &mut scans {
            vendor_moc.append(&mut scan.vendor_moc);
        }
        // A vendor header reached through another component (even by macro)
        // can produce an object. Resolve it with its owner's flags and dependencies.
        if !discovery.add_vendor_moc(vendor_moc) {
            break (lib_order, scans);
        }
    };
    for (target, scan) in scans {
        let build = &mut target.build;
        let defines_main = scan.defines_main;
        if !defines_main
            && target.kind == Kind::Test
            && let Some(include) = discovery.unity_include(&target.entry)
        {
            let runner = crate::unity::Runner::discover(&target.entry, include, &build.sources);
            let test = target.entry.display();
            for name in &runner.skipped {
                ui::warn(&format!(
                    "{test}: {name} is static, so the generated Unity runner cannot call it; \
                     remove `static` or define main()"
                ));
            }
            if runner.tests.is_empty() {
                ui::warn(&format!(
                    "{test} includes {} but defines no test functions such as `void test_name(void)`",
                    crate::unity::HEADER
                ));
            }
            build.unity = Some(runner);
        }
        let (mut deps, packages) = discovery.resolve(&target.entry, &target.name, build, scan)?;
        deps.extend(modules.libraries(&build.sources, None, |_, _| {})?);
        let links = link_order(&deps, &libs, &lib_order, LinkMode::Build);
        build.libs = links.all;
        build.compile_libs = links.compile;
        let own: Vec<_> = build
            .header_libraries
            .iter()
            .filter_map(|(header, dep)| Some((header, dep.as_ref()?)))
            .flat_map(|(header, dep)| system.with_companions(header, dep))
            .collect();
        let dependencies = |libraries: &[String], public_only: bool| {
            let inherited = libraries.iter().flat_map(|name| {
                let lib = &libs[name];
                lib.build
                    .system
                    .iter()
                    .filter(move |dep| !public_only || !lib.visibility.private_system(dep))
            });
            let deps = own.iter().chain(inherited);
            // Only dependencies from includes or libraries can supply a missing main().
            if defines_main {
                ordered_system(deps.chain(&packages))
            } else {
                let tests: Vec<_> = deps.flat_map(|dep| system.with_main(dep)).collect();
                ordered_system(tests.iter().chain(&packages))
            }
        };
        build.compile_system = dependencies(&build.compile_libs, true);
        // The launcher needs to know about MPI and Qt even when a shared
        // library is the only component that uses them.
        build.system = dependencies(&build.libs, false);
    }

    discovery.save();
    let include_watch_paths = discovery.index.borrow().include_watch_paths(root);
    if let Some(c) = cache
        && let Err(e) = c.save(&system, discovery.index.take())
    {
        ui::warn(&format!("could not update the build cache: {e}"));
    }

    let data = scripted::discover_data(&discovery.scripts[0])?;
    let components = libs
        .values()
        .map(|lib| (lib.name.as_str(), &lib.build))
        .chain(
            bins.iter()
                .chain(&tests)
                .map(|t| (t.name.as_str(), &t.build)),
        );
    let mut dependencies = components.clone().flat_map(|(_, build)| &build.system);
    let package_abi = abi::package_flags(&system, dependencies.clone());
    let uses_hip = dependencies.clone().any(|dep| *dep == SysDep::HipRuntime);
    let hip = uses_hip
        .then(|| crate::hip::Toolkit::discover(opts))
        .transpose()?;
    let uses_cuda = dependencies.clone().any(|dep| *dep == SysDep::CudaRuntime);
    let uses_qt = dependencies.any(SysDep::is_qt);
    let mut tools = codegen::Tools::resolve(
        components
            .clone()
            .flat_map(|(name, build)| build.codegen.needs().map(move |need| (name, need))),
        uses_qt,
        opts.cross.as_ref(),
    )?;
    let scripted = components.flat_map(|(_, build)| &build.codegen.scripted);
    tools.add_programs(scripted.chain(&data))?;
    let sdk_metatypes = tools
        .find(codegen::Tool::QmlTypeRegistrar)
        .and_then(sdk_metatypes_directory);
    let metatypes = sdk_metatypes.as_deref();
    for name in &lib_order {
        let lib = &libs[name];
        let mode = if !opts.shared && lib.private_libs().next().is_some() {
            LinkMode::StaticPackage(&lib.visibility)
        } else {
            LinkMode::Build
        };
        let LinkOrder {
            all,
            compile,
            hidden,
        } = link_order(&lib.deps, &libs, &lib_order, mode);
        let compile_system = ordered_system(
            lib.build
                .system
                .iter()
                .chain(compile.iter().flat_map(|name| libs[name].public_system())),
        );
        let (private_link_flags, private_link_packages) = if opts.shared {
            Default::default()
        } else {
            static_link_only(lib, hidden, &system, hip.as_ref())
        };
        let abi = discovery
            .abi_flags(&lib.build, &lib.build.system, &compile, &libs, &package_abi)
            .map_err(|e| format!("{name}: {e}"))?;
        let lib = libs.get_mut(name).unwrap();
        lib.abi_flags = abi;
        lib.private_link_flags = private_link_flags;
        lib.private_link_packages = private_link_packages;
        let build = &mut lib.build;
        build.libs = all;
        build.compile_libs = compile;
        build.compile_system = compile_system;
        discovery.prepare_flags(build, &lib.dir, Some(name), &lib.abi_flags, metatypes);
    }
    for target in bins.iter_mut().chain(&mut tests) {
        let build = &mut target.build;
        let abi = discovery
            .abi_flags(
                build,
                &build.compile_system,
                &build.compile_libs,
                &libs,
                &package_abi,
            )
            .map_err(|e| format!("{}: {e}", target.name))?;
        discovery.prepare_flags(build, &target.entry, None, &abi, metatypes);
    }

    for build in (libs.values().map(|lib| &lib.build))
        .chain(bins.iter().chain(&tests).map(|target| &target.build))
    {
        check_option_macros(opts, &system, build)?;
    }

    let cuda = uses_cuda
        .then(|| {
            if !cfg!(target_os = "linux") {
                return Err("CUDA builds currently require Linux.".into());
            }
            if opts.shared {
                return Err("CUDA projects currently require --linkage static.".into());
            }
            if opts.cross.is_some() {
                return Err("CUDA builds are not available for cross targets.".into());
            }
            crate::cuda::Toolkit::discover(opts)
        })
        .transpose()?;
    if let Some(cuda) = &cuda
        && !system_includes.contains(&cuda.include)
    {
        system_includes.push(cuda.include.clone());
    }
    if let Some(hip) = &hip
        && !system_includes.contains(&hip.include)
    {
        system_includes.push(hip.include.clone());
    }
    let snapshot = system.into_snapshot();
    Ok(Project {
        hip,
        cuda,
        root: root.to_path_buf(),
        version: configuration.version,
        skipped,
        variant: opts.selected().variant(),
        compile: configuration.compile,
        exclude: configuration.exclude,
        libs,
        lib_order,
        bins,
        tests,
        system_includes,
        compiler_include_dirs: snapshot.include_dirs,
        compiler_lib_dirs: snapshot.lib_dirs,
        include_watch_paths,
        package_abi,
        generated,
        tools,
        data,
        modules,
        executables,
    })
}

type Inventory = HashMap<PathBuf, Vec<PathBuf>>;

struct Discovery<'a> {
    canonical_root: PathBuf,
    opts: &'a Options,
    system: &'a System,
    system_includes: &'a [PathBuf],
    generated: &'a Generated,
    config: &'a project_config::Configuration,
    /// Flex and Bison, then the generators of installed libraries.
    scripts: Vec<scripted::Script>,
    generated_root: Option<&'a Path>,
    canonical_generated_root: Option<PathBuf>,
    /// Library name to its relative and canonical directories.
    library_dirs: BTreeMap<String, (PathBuf, PathBuf)>,
    compiler_includes: toolchain::CompilerIncludes,
    index: RefCell<IncludeIndex>,
    check_header: Option<HeaderCheck<'a>>,
    inventory: Inventory,
    /// Compiled vendor sources and reached headers that generate their own moc unit.
    vendor_roots: Inventory,
    cache: Option<OnceCell<RefCell<include_probe::ProbeCache>>>,
    exports: bool,
    /// External headers included only by switched-off code.
    inactive: OnceCell<BTreeSet<String>>,
}

impl Discovery<'_> {
    fn prepare_flags(
        &self,
        build: &mut BuildInputs,
        entry: &Path,
        library: Option<&str>,
        abi: &[String],
        sdk_metatypes: Option<&Path>,
    ) {
        // Sort compiler inputs, preserving first-use order for the linker.
        let visible = build.compile_system.iter().cloned().collect();
        build.cflags = self.compile_flags(entry, &visible, library);
        for flag in abi {
            if !build.cflags.contains(flag) {
                build.cflags.push(flag.clone());
            }
        }

        let link = library.is_none() || self.opts.shared;
        let qml = sdk_metatypes.filter(|_| build.codegen.qml_module().is_some());
        let deps = if link {
            build.linked_system(self.opts.shared)
        } else if qml.is_some() {
            // Static QML archives still need Qt module names for qmltyperegistrar.
            &build.compile_system
        } else {
            return;
        };
        let mut flags = self.system.link_flags(deps);
        if library.is_none() && cfg!(target_os = "linux") && glib::links_gtk(&flags) {
            let export = "-Wl,--export-dynamic";
            if !flags.iter().any(|flag| flag == export) {
                flags.push(export.into());
            }
        }
        if let Some(directory) = qml {
            build.codegen.sdk_metatypes = linked_metatypes(directory, &flags);
        }
        if link {
            build.link_flags = flags;
        }
    }

    fn modules<'a>(
        &self,
        libs: &'a BTreeMap<String, Library>,
        programs: impl Iterator<Item = &'a Target>,
    ) -> Result<crate::modules::Modules, String> {
        use crate::modules::{Modules, Source};
        let libraries = libs
            .values()
            .map(|l| (&l.dir, Some(l.name.as_str()), &l.build));
        let programs = programs.map(|t| (&t.entry, None, &t.build));
        let sources = libraries
            .chain(programs)
            .flat_map(|(component, library, build)| {
                build.sources.iter().map(move |path| Source {
                    path,
                    component,
                    library,
                })
            });
        // The module scanner needs the defines and include directories of reachable
        // packages. Scan each component only once, even for shared dependencies.
        let empty = Modules::default();
        let mut scans = HashMap::new();
        let mut flags = HashMap::new();
        Modules::discover(
            sources,
            self.opts,
            self.system.snapshot(),
            self.cache.is_some(),
            |src| {
                let flags = flags.entry(src.component).or_insert_with(|| {
                    let mut pending = vec![src.component];
                    let mut visited = HashSet::new();
                    let mut dependencies = BTreeSet::new();
                    while let Some(path) = pending.pop() {
                        if !visited.insert(path) {
                            continue;
                        }
                        let scan = scans
                            .entry(path)
                            .or_insert_with(|| self.scan(path, &empty, None, None));
                        dependencies.extend(
                            scan.external
                                .iter()
                                .filter_map(|header| self.system.resolve(header)),
                        );
                        pending.extend(scan.libs.iter().map(|name| libs[name].dir.as_path()));
                    }
                    self.compile_flags(src.component, &dependencies, src.library)
                });
                self.source_flags(src.path, flags)
            },
        )
    }

    fn resolve(
        &self,
        entry: &Path,
        name: &str,
        build: &mut BuildInputs,
        mut scan: includes::Scan,
    ) -> Result<(BTreeSet<String>, Vec<SysDep>), String> {
        let files = &self.inventory[entry];
        build.codegen.scripted = scripted::discover(
            &self.scripts,
            &scripted::Component {
                base: entry,
                files,
                installed: &|header| self.system.has_header(header),
                soap: &self.config.soap,
                meta_objects: &scan.moc,
                known: self.opts.known(),
            },
            &mut scan.external,
        )?;
        // Say this before asking for the packages of a Qt that cannot be there.
        if let Some(target) = &self.opts.cross {
            check_cross_generators(target, &build.codegen).map_err(|e| format!("{name}: {e}"))?;
        }
        build.codegen.quote_dirs = scan.quote_dirs;
        build.codegen.angle_dirs = scan.angle_dirs;
        build.header_libraries = self.header_libraries(scan.external, name)?;
        let mut packages = build.codegen.packages(self.system)?;
        build.cuda_sources = build
            .sources
            .iter()
            .filter(|src| self.opts.language(src) == Some(Lang::Cuda))
            .cloned()
            .collect();
        if build.has_hip_sources() {
            packages.push(SysDep::HipRuntime);
        }
        if !build.cuda_sources.is_empty() {
            packages.push(SysDep::CudaRuntime);
        }
        Ok((scan.libs, packages))
    }
}

/// Find the SDK's metatype directory relative to the Qt installation's registrar.
fn sdk_metatypes_directory(registrar: &Path) -> Option<PathBuf> {
    let tools = registrar.parent()?;
    let prefix = tools.parent()?;
    [
        tools.join("metatypes"),
        prefix.join("metatypes"),
        prefix.join("lib/metatypes"),
    ]
    .into_iter()
    .find(|dir| dir.is_dir())
}

/// The Qt modules' own metadata, for those that a QML module links.
fn linked_metatypes(directory: &Path, link_flags: &[String]) -> Vec<PathBuf> {
    link_flags
        .iter()
        .filter_map(|flag| flag.strip_prefix("-lQt6"))
        .map(|module| directory.join(format!("qt6{}_metatypes.json", module.to_lowercase())))
        .filter(|file| file.is_file())
        .collect()
}

/// Suggest a library prefix only for a visible, included project file.
pub(crate) fn library_with_file<'a>(
    include: &str,
    exclude: &[project_config::SourcePattern],
    mut libraries: impl Iterator<Item = (&'a String, &'a PathBuf)>,
) -> Option<&'a str> {
    let include = Path::new(include);
    if include.has_root() || include.iter().any(easypp_core::layout::is_hidden) {
        return None;
    }
    libraries.find_map(|(name, dir)| {
        let path = dir.join(include);
        (path.is_file() && !project_config::excluded(exclude, &path)).then_some(name.as_str())
    })
}

fn component_files(
    entry: &Path,
    generated: &Generated,
    exclude: &[project_config::SourcePattern],
    root: &Path,
) -> Vec<PathBuf> {
    let relative = entry.strip_prefix(root).unwrap_or(entry);
    let mut files = if relative.starts_with(THIRDPARTY_DIR) {
        thirdparty_files(entry)
    } else {
        entry_files(entry)
    };
    files
        .retain(|file| !project_config::excluded(exclude, file.strip_prefix(root).unwrap_or(file)));
    files.extend_from_slice(generated.files(relative));
    files
}

/// Select and validate entries once. Previews keep only names, while a
/// build retains each component's files for dependency discovery.
fn collect_targets<T>(
    kind: Kind,
    filter: &NameFilter,
    generated: &Generated,
    exclude: &[project_config::SourcePattern],
    root: &Path,
    scripts: &[scripted::Script],
    mut select: impl FnMut(String, PathBuf, Vec<PathBuf>) -> T,
) -> Result<Vec<T>, String> {
    let dir = root.join(match kind {
        Kind::Bin => BIN_DIR,
        Kind::Test => TESTS_DIR,
    });
    let mut targets = Vec::new();
    let mut seen: HashMap<String, PathBuf> = HashMap::new();

    for (entry, name) in executable_entries(&dir) {
        if !filter.matches(&name) {
            continue;
        }
        let relative = entry.strip_prefix(root).unwrap_or(&entry);
        if project_config::excluded(exclude, relative) {
            continue;
        }
        let files = component_files(&entry, generated, exclude, root);
        if !files
            .iter()
            .any(|path| Lang::of(path).is_some() || scripted::language(scripts, path).is_some())
        {
            ui::warn(&format!(
                "ignoring {}: it contains no C/C++ sources or Flex/Bison grammars",
                entry.display()
            ));
            continue;
        }
        if let Some(other) = seen.insert(name.clone(), entry.clone()) {
            return Err(format!(
                "{} and {} would both produce an executable named '{name}'",
                other.display(),
                entry.display()
            ));
        }
        targets.push(select(name, entry, files));
    }
    Ok(targets)
}

fn executable_inventory(
    executables: &ExecutableSelection,
    generated: &Generated,
    exclude: &[project_config::SourcePattern],
    scripts: &[scripted::Script],
    inventory: &mut Inventory,
) -> Result<(Vec<Target>, Vec<Target>), String> {
    let mut collect = |enabled: bool, kind| {
        if !enabled {
            return Ok(Vec::new());
        }
        collect_targets(
            kind,
            &executables.filter,
            generated,
            exclude,
            Path::new(""),
            scripts,
            |name, entry, files| {
                let build = BuildInputs::from_files(&files);
                inventory.insert(entry.clone(), files);
                let mut dir = entry.clone();
                if !dir.is_dir() {
                    dir.pop();
                }
                Target {
                    name,
                    kind,
                    entry,
                    dir,
                    build,
                }
            },
        )
    };
    Ok((
        collect(executables.binaries, Kind::Bin)?,
        collect(executables.tests, Kind::Test)?,
    ))
}

/// Inspect the declared targets without executing generator jobs.
fn preview_names(
    root: &Path,
    opts: &Options,
    kind: Kind,
    filter: &NameFilter,
) -> Result<(Vec<String>, Generation<'static>), String> {
    let mut exclude = project_config::read(root)?.exclude;
    exclude.extend(opts.switched_off().iter().map(|off| off.path.clone()));
    let (generated, generation) = generator_hook::declared_files(root, opts, kind == Kind::Bin)?;
    // A program of nothing but grammars counts. Others need a C or C++ source.
    let scripts = [scripted::Script::built_in()];
    let select = |name, _, _| name;
    let names = collect_targets(kind, filter, &generated, &exclude, root, &scripts, select)?;
    Ok((names, generation))
}

/// Prefer a named program over a test, including programs made entirely by a
/// generator. Reuse its plan so selection and execution see the same outputs.
pub fn debug_target(
    root: &Path,
    opts: &Options,
    selection: &mut ExecutableSelection,
) -> Result<Generation<'static>, String> {
    let (bins, generation) = preview_names(root, opts, Kind::Bin, &selection.filter)?;
    selection.binaries = !bins.is_empty();
    selection.tests = bins.is_empty();
    Ok(generation)
}

pub fn test_names(root: &Path, opts: &Options, filter: &NameFilter) -> Result<Vec<String>, String> {
    preview_names(root, opts, Kind::Test, filter).map(|(names, _)| names)
}

/// MXE's shared SDKs are the only cross targets with a Qt that easypp can
/// find, and with Qt tools of the same release.
fn check_cross_generators(target: &cross::Target, inputs: &codegen::Inputs) -> Result<(), String> {
    // These generators and their libraries come only from the build machine.
    if inputs.uses(codegen::Tool::KConfigCompiler) || inputs.uses(codegen::Tool::KdWsdl2Cpp) {
        return Err("KDE and KD SOAP code generation are not available for cross targets.".into());
    }
    if !inputs.uses_qt() {
        return Ok(());
    }
    if target.mxe.is_none() {
        return Err(format!(
            "Qt code generation is not available for {}. Among the cross targets, only MXE's shared ones support it, such as x86_64-w64-mingw32.shared.",
            target.triple
        ));
    }
    if !target.uses_mxe_dlls() {
        return Err(format!(
            "Qt 6 has no pkg-config files in {}. Use {}.shared.",
            target.triple,
            target.triple.trim_end_matches(".static")
        ));
    }
    if inputs.qml_module().is_some() {
        return Err("QML modules are not available for cross targets.".into());
    }
    Ok(())
}

/// A package can define the macro of an option, most likely because easypp
/// built it with an option of the same name. The code would then see another
/// value than the one that is selected.
fn check_option_macros(opts: &Options, system: &System, build: &BuildInputs) -> Result<(), String> {
    let options = &opts.known().options;
    if options.is_empty() {
        return Ok(());
    }
    for dep in &build.compile_system {
        let flags = system.compile_flags(&BTreeSet::from([dep.clone()]));
        let flags = toolchain::expanded_compile_flags(&flags);
        for (kind, definition) in toolchain::compile_args(&flags) {
            let (name, value) = definition.split_once('=').unwrap_or((definition, "1"));
            if kind == toolchain::Flag::Define
                && let Some(selected) = options.get(name)
                && selected.as_deref() != Some(value)
            {
                let state = match selected {
                    Some(value) => format!("defines it as {value}"),
                    None => "leaves it undefined".into(),
                };
                return Err(format!(
                    "{} defines {name}={value}, but an option in {} has the same macro and {state}. Give the option another macro with define, or select the value of the package",
                    dep.label(),
                    project_config::FILE
                ));
            }
        }
    }
    Ok(())
}

/// A static-only .pc must work with plain --libs. Requires.private would
/// still propagate compiler flags, so flatten just the hidden link edges.
fn static_link_only(
    lib: &Library,
    hidden: Vec<&Library>,
    system: &System,
    hip: Option<&crate::hip::Toolkit>,
) -> (Vec<String>, BTreeSet<String>) {
    let mut flags = Vec::new();
    let mut external: Vec<_> = lib.private_system().cloned().collect();
    for dep in hidden {
        if dep.has_objects(false) {
            flags.push(format!("-l{}", dep.name));
        }
        external.extend(dep.build.system.iter().cloned());
    }
    flags.extend(
        system
            .link_flags(&external)
            .into_iter()
            .filter(|flag| flag != "-Wl,--as-needed"),
    );
    if external.contains(&SysDep::HipRuntime) {
        flags.extend(hip.expect("discovered HIP toolkit").link_flags());
    }
    // Retain concrete flags for pkg-config implementations that ignore
    // Requires.internal. pkgconf can also find a subsequently moved SDK.
    let packages = external
        .iter()
        .filter_map(|dep| system.relocatable_link_package(dep))
        .map(str::to_owned)
        .collect();
    (flags, packages)
}

/// Preserve first use for the linker. Clone only dependencies that survive.
fn ordered_system<'a>(deps: impl Iterator<Item = &'a SysDep>) -> Vec<SysDep> {
    let mut seen = HashSet::new();
    deps.filter(|dep| seen.insert(*dep)).cloned().collect()
}

#[test]
fn system_dependencies_keep_first_use_across_distinct_providers() {
    let deps = ["z", "a", "z", "b", "a"].map(|name| SysDep::Pkg(name.into()));
    assert_eq!(
        ordered_system(deps.iter()),
        ["z", "a", "b"].map(|name| SysDep::Pkg(name.into()))
    );
}

enum LinkMode<'a> {
    Probe,
    Build,
    StaticPackage(&'a Visibility),
}

#[derive(Default)]
struct LinkOrder<'a> {
    all: Vec<String>,
    compile: Vec<String>,
    hidden: Vec<&'a Library>,
}

/// Direct dependencies always participate in compilation. Beyond the first
/// edge, crossing a private boundary only contributes to the final link.
fn link_order<'a>(
    direct: &BTreeSet<String>,
    libs: &'a BTreeMap<String, Library>,
    lib_order: &[String],
    mode: LinkMode<'_>,
) -> LinkOrder<'a> {
    // When multiple paths converge, the strongest use wins.
    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum Scope {
        LinkOnly,
        Compile,
        Public,
    }
    let mut needed = HashMap::with_capacity(direct.len());
    for name in direct {
        let scope = match mode {
            LinkMode::StaticPackage(v) if v.private_lib(name) => Scope::Compile,
            _ => Scope::Public,
        };
        needed.insert(name, scope);
    }
    let mut links = LinkOrder::default();
    // In reverse build order every incoming path is known before we emit a library.
    for name in lib_order.iter().rev() {
        if needed.is_empty() {
            break;
        }
        let Some(scope) = needed.remove(name) else {
            continue;
        };
        let lib = &libs[name];
        if scope != Scope::LinkOnly {
            links.compile.push(name.clone());
        }
        if !matches!(mode, LinkMode::Probe) {
            links.all.push(name.clone());
        }
        if matches!(mode, LinkMode::StaticPackage(_)) && scope != Scope::Public {
            links.hidden.push(lib);
        }
        for dep in &lib.deps {
            let next = if lib.visibility.private_lib(dep) {
                if matches!(mode, LinkMode::Probe) {
                    continue;
                }
                Scope::LinkOnly
            } else {
                scope
            };
            let current = needed.entry(dep).or_insert(next);
            *current = (*current).max(next);
        }
    }
    links
}

/// Orders libraries so that dependencies come first; fails on cycles.
fn topo_order(libs: &BTreeMap<String, Library>) -> Result<Vec<String>, String> {
    fn visit<'a>(
        name: &'a str,
        libs: &'a BTreeMap<String, Library>,
        state: &mut HashMap<&'a str, Option<usize>>,
        path: &mut Vec<&'a str>,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        // Active libraries record their position in the path. Completed ones have no position.
        if let Some(position) = state.get(name) {
            let Some(start) = *position else {
                return Ok(());
            };
            return Err(format!(
                "circular dependency between libraries: {} -> {name}\n       \
                 Move the shared code into its own library that both can use.",
                path[start..].join(" -> ")
            ));
        }
        state.insert(name, Some(path.len()));
        path.push(name);
        for dep in &libs[name].deps {
            visit(dep, libs, state, path, out)?;
        }
        path.pop();
        state.insert(name, None);
        out.push(name.to_owned());
        Ok(())
    }

    let mut state = HashMap::new();
    let mut path = Vec::new();
    let mut out = Vec::new();
    for name in libs.keys() {
        visit(name, libs, &mut state, &mut path, &mut out)?;
    }
    Ok(out)
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}
