//! Lightweight include discovery with compiler expansion for macro includes.

use super::{BuildInputs, Discovery, Origin, Visibility, private_header};
use crate::modules::Modules;
use easypp_core::{
    layout::{LIBS_DIR, THIRDPARTY_DIR},
    project_config,
    source::{
        DEFINES_MAIN, Lang, MACRO_INCLUDE, MOC_MARKER, has_header_extension, include_target,
        is_markdown,
    },
    toolchain::{self, IncludeDirs},
    ui,
};
use easypp_deps::{scripted, system::SysDep};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub(super) fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

const PRIVATE_CONFIG: &str = "config.h";

pub(super) struct SourceIncludes<'a> {
    common: &'a IncludeDirs,
    sources: HashMap<&'a Path, Rc<IncludeDirs>>,
}

impl SourceIncludes<'_> {
    pub(super) fn for_source(&self, source: &Path) -> &IncludeDirs {
        self.sources.get(source).map_or(self.common, AsRef::as_ref)
    }
}

// The same header can resolve an include differently in two translation units.
type ScopedFile<'a> = (PathBuf, &'a IncludeDirs);

impl Discovery<'_> {
    /// Keep the literal scan and conditional probes in compiler search order.
    /// Only explicit -I options can point outside the project at an SDK.
    pub(super) fn include_roots<'a>(
        &'a self,
        generated: Option<&'a Path>,
        dirs: &'a IncludeDirs,
    ) -> impl Iterator<Item = (&'a Path, bool)> {
        let project = std::iter::once(Path::new(LIBS_DIR))
            .chain(generated)
            .chain(self.generated_root);
        let explicit = |dir: &'a PathBuf| (dir.as_path(), true);
        dirs.driver
            .iter()
            .map(explicit)
            .chain(project.map(|dir| (dir, false)))
            .chain(dirs.flags.iter().map(explicit))
            .chain(
                self.system_includes
                    .iter()
                    .map(|dir| (dir.as_path(), false)),
            )
    }

    /// Return the header and whether it was found via an explicit -I.
    fn resolve_include(
        &self,
        from: &Path,
        include: &str,
        search_here: bool,
        generated: Option<&Path>,
        dirs: &IncludeDirs,
    ) -> Option<(PathBuf, bool)> {
        let here = from
            .parent()
            .filter(|_| search_here)
            .map(|dir| (dir, false));
        for (dir, explicit) in here.into_iter().chain(self.include_roots(generated, dirs)) {
            let candidate = dir.join(include);
            if candidate.is_file() {
                let canonical = fs::canonicalize(&candidate).ok()?;
                if !explicit {
                    return Some((canonical, false));
                }
                // A folder beside src can hold an SDK with a library to link.
                let source = canonical
                    .strip_prefix(&self.canonical_root)
                    .is_ok_and(|path| {
                        path.starts_with("src")
                            || !path.starts_with("build")
                                && !self.system.supplies(include, &canonical)
                    });
                return (source || self.owner(&canonical).is_some()).then_some((canonical, true));
            }
        }
        None
    }

    // A vendor header inherits the dependencies and visibility of the
    // including component. Starting from all adapters would require every SDK.
    pub(super) fn scan_roots(&self, entry: &Path) -> &[PathBuf] {
        self.vendor_roots
            .get(entry)
            .unwrap_or(&self.inventory[entry])
    }

    pub(super) fn add_vendor_moc(&mut self, headers: BTreeSet<PathBuf>) -> bool {
        let mut changed = false;
        for header in headers {
            let Some(name) = self.owner(&header) else {
                continue;
            };
            let (entry, base) = &self.library_dirs[name];
            if let Some(roots) = self.vendor_roots.get_mut(entry)
                && let Ok(relative) = header.strip_prefix(base)
            {
                let path = entry.join(relative);
                if !roots.contains(&path) && self.inventory[entry].contains(&path) {
                    roots.push(path);
                    changed = true;
                }
            }
        }
        if changed {
            self.inactive.take();
        }
        changed
    }

    pub(super) fn source_includes(&self, entry: &Path) -> SourceIncludes<'_> {
        let mut dirs = SourceIncludes {
            common: &self.compiler_includes.common,
            sources: HashMap::new(),
        };
        if self.config.compile.is_empty() && self.compiler_includes.by_lang.is_empty() {
            return dirs;
        }
        let mut seen = HashMap::new();
        for source in self.scan_roots(entry) {
            // Discovery precedes the generator plan.
            let lang = self
                .opts
                .language(source)
                .or_else(|| scripted::language(&self.scripts, source))
                .or_else(|| {
                    (has_header_extension(source)
                        && self
                            .file_includes(&canonical(source))
                            .iter()
                            .any(|token| token == MOC_MARKER))
                    .then_some(Lang::Cpp)
                });
            let Some(lang) = lang else { continue };
            let base = self.compiler_includes.for_language(Some(lang));
            let options: Vec<_> = self
                .generated
                .compile_options(&self.config.compile, source)
                .collect();
            let roots = seen
                .entry((base, options))
                .or_insert_with_key(|(base, options)| {
                    let flags: Vec<_> = options.iter().copied().cloned().collect();
                    let mut roots = (*base).clone();
                    roots.flags.extend(toolchain::include_dirs(&flags));
                    Rc::new(roots)
                });
            if roots.as_ref() != dirs.common {
                dirs.sources.insert(source, roots.clone());
            }
        }
        dirs
    }

    /// Find a component header and its include directory. Only check for
    /// higher-priority system providers if a local candidate actually exists.
    fn component_header(
        &self,
        entry: &Path,
        file: &Path,
        source: &Path,
        include: &str,
        search_here: bool,
    ) -> Option<(PathBuf, PathBuf)> {
        let root = if entry.is_dir() {
            entry
        } else {
            entry.parent()?
        };
        let beside = source
            .strip_prefix(&self.canonical_root)
            .unwrap_or(source)
            .parent()?;
        let (dir, header) = [beside, root].into_iter().find_map(|dir| {
            let path = dir.join(include);
            let header = path.is_file().then(|| canonical(&path))?;
            (header != file).then_some((dir, header))
        })?;
        // A generated source can include its input. Autotools and Meson
        // projects have their own config.h even if a package installs one.
        let generated = search_here
            && self
                .generated
                .include_dir(entry)
                .is_some_and(|dir| source.starts_with(dir));
        if self.system.has_compiler_header(include)
            || (!generated && include != PRIVATE_CONFIG && self.system.resolve(include).is_some())
        {
            return None;
        }
        Some((dir.to_owned(), header))
    }

    /// Check reachable library headers for macro includes without expanding
    /// the conventional library edges that the regular scan collects.
    fn has_macro_include<'a>(
        &self,
        mut headers: Vec<ScopedFile<'a>>,
        visited: &mut HashSet<ScopedFile<'a>>,
    ) -> bool {
        while let Some((header, dirs)) = headers.pop() {
            if !visited.insert((header.clone(), dirs)) {
                continue;
            }
            for token in self.file_includes(&header) {
                if token == MACRO_INCLUDE {
                    return true;
                }
                if token.starts_with('#') {
                    continue;
                }
                let (include, search_here) = include_target(&token);
                if let Some((next, _)) =
                    self.resolve_include(&header, include, search_here, None, dirs)
                {
                    headers.push((next, dirs));
                }
            }
        }
        false
    }

    /// True if `file` defines `main()`.
    pub(super) fn defines_main(&self, file: &Path) -> bool {
        self.file_includes(&canonical(file))
            .iter()
            .any(|i| i == DEFINES_MAIN)
    }

    /// How the component's own files include Unity's header, if they do.
    pub(super) fn unity_include(&self, entry: &Path) -> Option<String> {
        self.inventory[entry].iter().find_map(|file| {
            self.file_includes(&canonical(file))
                .iter()
                .filter(|token| !token.starts_with('#'))
                .map(|token| include_target(token).0)
                .find(|include| {
                    Path::new(include)
                        .file_name()
                        .is_some_and(|name| name == crate::unity::HEADER)
                })
                .map(str::to_owned)
        })
    }

    pub(super) fn file_includes(&self, canonical: &Path) -> Vec<String> {
        let read = |path: &Path| {
            let scanned = self.scripts[0].scan(path, self.opts.cross.as_ref());
            scanned.unwrap_or_else(|| Some(String::from_utf8_lossy(&fs::read(path).ok()?).into()))
        };
        let mut index = self.index.borrow_mut();
        index.includes(canonical, self.opts.known(), read)
    }

    /// A path relative to the project root, for messages.
    pub(super) fn display(&self, canonical: &Path) -> String {
        canonical
            .strip_prefix(&self.canonical_root)
            .unwrap_or(canonical)
            .display()
            .to_string()
    }

    // An excluded library may have no entry in library_dirs. Check the
    // project-relative path even when no component owns this include.
    pub(super) fn excluded_header(&self, header: &Path) -> bool {
        !self.config.exclude.is_empty()
            && header.strip_prefix(&self.canonical_root).is_ok_and(|path| {
                (path.starts_with(LIBS_DIR) || path.starts_with(THIRDPARTY_DIR))
                    && project_config::excluded(&self.config.exclude, path)
            })
    }

    pub(super) fn unavailable_header(&self, header: &Path, owner: Option<&str>) -> bool {
        self.excluded_header(header)
            || owner.is_some_and(|name| {
                let (dir, root) = &self.library_dirs[name];
                dir.starts_with(LIBS_DIR) && header.strip_prefix(root).is_ok_and(private_header)
            })
    }

    pub(super) fn owner(&self, canonical: &Path) -> Option<&str> {
        let generated_library = self
            .canonical_generated_root
            .as_ref()
            .and_then(|root| canonical.strip_prefix(root).ok())
            .and_then(|path| path.iter().next());
        self.library_dirs
            .iter()
            .find(|(name, (_, dir))| {
                canonical.starts_with(dir)
                    || generated_library.is_some_and(|part| part == name.as_str())
            })
            .map(|(name, _)| name.as_str())
    }

    pub(super) fn header_libraries(
        &self,
        headers: BTreeSet<String>,
        component: &str,
    ) -> Result<BTreeMap<String, Option<SysDep>>, String> {
        let mut libraries = BTreeMap::new();
        for header in headers {
            self.system.check_header_provider(&header)?;
            let dependency = self.system.resolve(&header);
            if let Some(installed) = &dependency
                && let Some((name, (dir, _))) = self
                    .system
                    .inferred_library_names(&header, installed)
                    .iter()
                    .find_map(|name| self.library_dirs.get_key_value(name))
            {
                return Err(format!(
                    "{component} needs <{header}>, but provider {} links an installed library with the same name as '{name}'. Use a header from {} or generate it as part of this build.",
                    installed.label(),
                    dir.display()
                ));
            }
            if dependency.is_some() || self.system.is_system_header(&header) {
                libraries.insert(header, dependency);
            }
        }
        Ok(libraries)
    }

    /// Returns the internal libraries `files` include from, and the includes
    /// not found in the project (left for the system). Follows includes
    /// through non-library headers, e.g. one next to an executable, or a
    /// third-party header.
    pub(super) fn scan(
        &self,
        entry: &Path,
        modules: &Modules,
        own_lib: Option<&str>,
        build: Option<&BuildInputs>,
    ) -> Scan {
        let check_header = build.and(self.check_header);
        let generated = self.generated.include_dir(entry);
        let search = self.source_includes(entry);
        let mut scan = Scan::default();
        let mut visited = HashSet::new();
        let mut work = Vec::new();
        let mut standalone = BTreeMap::new();
        let mut own = HashMap::new();
        for source in self.scan_roots(entry) {
            let path = canonical(source);
            own.insert(path.clone(), source);
            let dirs = search.for_source(source);
            // Follow headers with their includer's flags first. Also scan
            // unreferenced headers, which may be part of a public interface.
            if !search.sources.is_empty()
                && !search.sources.contains_key(source.as_path())
                && has_header_extension(source)
            {
                standalone.insert(path, dirs);
            } else {
                work.push((path, dirs, None));
            }
        }
        let mut macro_include = false;
        let mut library_headers = Vec::new();

        while let Some((file, dirs, inherited)) = work
            .pop()
            .or_else(|| standalone.pop_last().map(|(path, dirs)| (path, dirs, None)))
        {
            if !visited.insert((file.clone(), dirs, inherited)) {
                continue;
            }
            standalone.remove(&file);
            let source = own.get(&file).map_or(file.as_path(), |p| p.as_path());
            if is_markdown(source) {
                continue;
            }
            // Excluded paths are not entry points for consumers.
            let public = inherited.unwrap_or_else(|| {
                modules.provides(source)
                    || (has_header_extension(source)
                        && !source.strip_prefix(entry).is_ok_and(private_header)
                        && (own.contains_key(&file) || !self.excluded_header(&file)))
            });
            let file_includes = self.file_includes(&file);
            let headers = own
                .get(&file)
                .into_iter()
                .flat_map(|source| modules.headers(source))
                .map(|header| (header.name.as_str(), header.quoted));
            for (include, search_here) in file_includes
                .iter()
                .map(|token| include_target(token))
                .chain(headers)
            {
                if include == MOC_MARKER {
                    if let Some(original) = own.get(&file) {
                        scan.moc.push((*original).clone());
                    } else if inherited.is_some() && has_header_extension(&file) {
                        scan.vendor_moc.insert(file.clone());
                    }
                    continue;
                }
                if include == DEFINES_MAIN {
                    scan.defines_main |= own.contains_key(&file);
                    continue;
                }
                if include == MACRO_INCLUDE {
                    macro_include = true;
                    if public && entry.starts_with(LIBS_DIR) && build.is_some() {
                        scan.consumer_headers.entry(source.into()).or_default();
                    }
                    continue;
                }
                let found = self
                    .resolve_include(&file, include, search_here, generated, dirs)
                    .or_else(|| {
                        let (dir, header) =
                            self.component_header(entry, &file, source, include, search_here)?;
                        let dirs = if search_here {
                            &mut scan.quote_dirs
                        } else {
                            &mut scan.angle_dirs
                        };
                        dirs.insert(dir);
                        Some((header, false))
                    });
                let Some((header, explicit)) = found else {
                    if self.inactive_header(include) {
                        continue;
                    }
                    // Qt sources can include their moc output without declaring
                    // a class that needs it. moc then writes an empty file.
                    if let Some(original) = own.get(&file)
                        && Path::new(include).file_name() == Some(OsStr::new(include))
                        && Path::new(include).extension() == Some(OsStr::new("moc"))
                        && Path::new(include).file_stem() == original.file_stem()
                    {
                        scan.moc.push((*original).clone());
                        continue;
                    }
                    let libraries = self.library_dirs.iter().map(|(name, (dir, _))| (name, dir));
                    if let Some(lib) =
                        super::library_with_file(include, &self.config.exclude, libraries)
                    {
                        let file = self.display(&file);
                        ui::warn(&if source.extension() == Some(OsStr::new("ui")) {
                            format!(
                                "{file} needs \"{include}\", which is in library '{lib}': \
                                 set the widget's header file to {lib}/{include}"
                            )
                        } else {
                            format!(
                                "{file} includes \"{include}\", which is in library '{lib}': \
                                 write #include \"{lib}/{include}\""
                            )
                        });
                        if search_here
                            && include == PRIVATE_CONFIG
                            && !self.system.has_compiler_header(include)
                        {
                            continue;
                        }
                    }
                    if let Some(check) = check_header {
                        let source = own.get(&file).copied().unwrap_or(&file);
                        check(self.system, include, source);
                    }
                    if own_lib.is_some()
                        && build.is_some()
                        && let Some(dep) = self.system.resolve(include)
                    {
                        record(&mut scan.visibility.system, dep, source, public);
                    }
                    scan.external.insert(include.to_string());
                    continue;
                };
                // The file generated from this one is in another folder.
                if search_here
                    && (self.scripts[0].scans(source)
                        || scripted::language(&self.scripts, source).is_some())
                    && let Some(dir) = source.parent()
                    && dir.join(include).is_file()
                {
                    scan.quote_dirs.insert(dir.to_owned());
                }
                let owner = self.owner(&header);
                if public && own_lib.is_some() && build.is_some() {
                    if self.unavailable_header(&header, owner) {
                        scan.consumer_headers
                            .insert(source.into(), Some(header.clone()));
                    } else if explicit
                        && scan.local_include.is_none()
                        && source.starts_with(LIBS_DIR)
                        && has_header_extension(source)
                        && has_header_extension(&header)
                        && owner.is_some()
                        && let Ok(installed) = header
                            .strip_prefix(&self.canonical_root)
                            .and_then(|path| path.strip_prefix(LIBS_DIR))
                        && installed != Path::new(include)
                    {
                        scan.local_include =
                            Some((source.into(), include.into(), installed.into()));
                    }
                }
                match owner {
                    Some(lib) => {
                        if Some(lib) != own_lib {
                            scan.libs.insert(lib.to_string());
                            if own_lib.is_some() && build.is_some() {
                                record(
                                    &mut scan.visibility.libraries,
                                    lib.to_owned(),
                                    source,
                                    public,
                                );
                            }
                        }
                        if public && own_lib.is_some() && build.is_some() {
                            // Including an implementation file makes its dependencies visible too.
                            if Lang::of(&header).is_some() {
                                scan.visibility.conservative = true;
                            }
                        }
                        if self.library_dirs[lib].0.starts_with(THIRDPARTY_DIR) {
                            // A vendor header reached from a private implementation
                            // must not expose its dependencies to consumers.
                            work.push((header, dirs, Some(public)));
                        } else if own.contains_key(&header) {
                            work.push((header, dirs, None));
                        } else if build.is_some() {
                            library_headers.push((header, dirs));
                        }
                    }
                    None => work.push((header, dirs, inherited)),
                }
            }
        }
        if let Some(build) = build
            && (macro_include || self.has_macro_include(library_headers, &mut HashSet::new()))
        {
            for src in &build.sources {
                if matches!(self.opts.language(src), Some(Lang::C | Lang::Cpp))
                    && self.has_macro_include(
                        vec![(canonical(src), search.for_source(src))],
                        &mut HashSet::new(),
                    )
                {
                    scan.macro_sources.push(src.clone());
                }
            }
        }
        scan.moc.sort();
        scan.moc.dedup();
        scan
    }
}

pub(super) fn record<K: Ord>(map: &mut BTreeMap<K, Origin>, key: K, source: &Path, public: bool) {
    let origin = map.entry(key).or_insert_with(|| Origin {
        file: source.into(),
        public,
    });
    if public && !origin.public {
        origin.public = true;
        origin.file = source.into();
    }
}

/// What scanning a component's files found.
#[derive(Default)]
pub(super) struct Scan {
    pub(super) visibility: Visibility,
    /// Public headers needing a consumer probe and any literal non-installed include.
    pub(super) consumer_headers: BTreeMap<PathBuf, Option<PathBuf>>,
    /// Check one example per library of an include relying on a local -I.
    pub(super) local_include: Option<(PathBuf, PathBuf, PathBuf)>,
    /// Internal libraries it includes from.
    pub(super) libs: BTreeSet<String>,
    /// Includes not found in the project, for the system to resolve.
    pub(super) external: BTreeSet<String>,
    /// Its own files that need moc.
    pub(super) moc: Vec<PathBuf>,
    /// Headers whose moc code belongs to a vendor library.
    pub(super) vendor_moc: BTreeSet<PathBuf>,
    /// One of its own files defines main().
    pub(super) defines_main: bool,
    pub(super) macro_sources: Vec<PathBuf>,
    /// Project folders with headers that generated files name without a folder.
    pub(super) quote_dirs: BTreeSet<PathBuf>,
    /// Folders of the component with headers included as <config.h>.
    pub(super) angle_dirs: BTreeSet<PathBuf>,
}

impl Scan {
    /// The flags with which the build finds headers of the component itself.
    pub(super) fn component_include_flags(&self) -> impl Iterator<Item = String> {
        let flag = |name: &'static str| move |dir: &PathBuf| format!("{name}{}", dir.display());
        let quoted = self.quote_dirs.iter().map(flag("-iquote"));
        quoted.chain(self.angle_dirs.iter().map(flag("-I")))
    }
}
