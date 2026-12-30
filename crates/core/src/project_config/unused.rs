//! Which parts of a project the selected options leave out.
//!
//! An option lists the programs, tests and plugins that belong to it in
//! `paths`. Libraries need no list: one is left out when everything that uses
//! it is switched off. A library that nothing uses is still built, because
//! only its author can tell whether it is meant for others.

use super::{Configuration, SourcePattern, excluded};
use crate::cond::Known;
use crate::include_macros::{self, Definitions, Operand};
use crate::layout::{
    BIN_DIR, ExecutableSelection, LIBS_DIR, TESTS_DIR, THIRDPARTY_DIR, sorted_entries, walk,
};
use crate::options::Options;
use crate::source::{
    Lang, MACRO_INCLUDE, OPENMP_PRAGMA, entry_files, executable_entries, has_header_extension,
    include_target, included_tokens, is_markdown, thirdparty_files, thirdparty_include_root,
};
use crate::toolchain::{self, CompilerIncludes, Flag};
use crate::{inactive, module_scan, parallel};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Files that belong to an option which is off in this build.
#[derive(Clone, Debug)]
pub struct SwitchedOff {
    pub path: SourcePattern,
    /// The option, as in `gui` or `ui=gtk`.
    pub option: String,
    /// How to turn it on, as in `--with gui`.
    pub select: String,
}

impl SwitchedOff {
    pub fn matches(&self, path: &Path) -> bool {
        self.path.matches(path)
    }

    pub fn pattern(&self) -> &str {
        self.path.0.as_str()
    }
}

/// What a project generator wrote for one component.
#[derive(Debug)]
pub struct GeneratedFiles {
    pub directory: PathBuf,
    pub files: Vec<PathBuf>,
}

/// A library that would be left out if tests did not use it.
#[derive(Debug, PartialEq)]
pub struct KeptByTests {
    pub library: String,
    pub tests: Vec<PathBuf>,
}

struct Component {
    /// Relative to the project root.
    entry: PathBuf,
    /// The generated folder, as in include paths.
    generated: Option<PathBuf>,
    files: Vec<PathBuf>,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Library,
    ThirdParty,
    /// Whether this command builds it.
    Program(bool),
}

/// A form names the headers of its custom widgets.
fn form_headers(text: &str) -> impl Iterator<Item = String> {
    text.split("<header").skip(1).filter_map(|rest| {
        let (_, rest) = rest.split_once('>')?;
        let (name, _) = rest.split_once("</header>")?;
        Some(format!("\"{}", name.trim()))
    })
}

/// The project code that one file asks for.
#[derive(Default)]
struct Names {
    /// Spelled like in `include_tokens()`.
    includes: Vec<String>,
    imports: BTreeSet<String>,
    provides: Option<String>,
}

impl Names {
    fn read(file: &Path, text: &str, known: &Known) -> Self {
        let mut includes = included_tokens(text, known);
        // Only C++ has modules. A header can be part of a C++ source.
        if Lang::of(file) == Some(Lang::C) {
            return Self {
                includes,
                ..Self::default()
            };
        }
        let unit = module_scan::parse(text, known);
        includes.extend(unit.headers.into_iter().map(|header| {
            let quote = if header.quoted { '"' } else { '<' };
            format!("{quote}{}", header.name)
        }));
        Self {
            includes,
            imports: unit.imports,
            provides: unit.provides,
        }
    }
}

struct Scan {
    file: PathBuf,
    /// With every option undecided.
    possible: Names,
    /// With the selected options, if that makes a difference.
    active: Option<Names>,
}

impl Scan {
    fn read(file: &Path, known: &Known, undecided: &Known) -> Option<Self> {
        let bytes = fs::read(file).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let mut scan = Self {
            file: file.to_owned(),
            possible: Names::default(),
            active: None,
        };
        if file.extension().is_some_and(|ext| ext == "ui") {
            scan.possible.includes = form_headers(&text).collect();
            return Some(scan);
        }
        scan.possible = Names::read(file, &text, undecided);
        if known.options.keys().any(|name| text.contains(name)) {
            scan.active = Some(Names::read(file, &text, known));
        }
        Some(scan)
    }

    fn names(&self, active: bool) -> &Names {
        self.active
            .as_ref()
            .filter(|_| active)
            .unwrap_or(&self.possible)
    }
}

/// A file that an include names.
#[derive(Clone)]
struct Found {
    canonical: PathBuf,
    /// The library that it belongs to.
    owner: Option<usize>,
}

/// Files that are searched for in the same folders.
struct Search {
    dirs: Vec<PathBuf>,
    visited: HashSet<PathBuf>,
    pending: Vec<PathBuf>,
}

/// Follows the includes and imports of one component until they reach others.
struct Walk {
    component: usize,
    searches: Vec<Search>,
    /// Each `#include MACRO`, with its file and search.
    macros: Vec<(usize, PathBuf, Operand)>,
    libraries: BTreeSet<usize>,
    /// Only the preprocessor can tell what some include names.
    pieces: bool,
    /// The first use of something that is switched off.
    problem: Option<String>,
}

struct Graph<'a> {
    root: &'a Path,
    opts: &'a Options,
    config: &'a Configuration,
    /// The platform without the options.
    undecided: Known,
    compiler: CompilerIncludes,
    vendors: Vec<PathBuf>,
    /// The folder that holds the generated files of all libraries.
    generated_libraries: Option<PathBuf>,
    components: Vec<Component>,
    /// Each generated folder and the component that it belongs to.
    generated: Vec<(PathBuf, PathBuf)>,
    /// The library that each folder belongs to, by canonical path.
    owners: HashMap<PathBuf, usize>,
    /// Libraries share most of their headers, so each path is examined once.
    scans: RefCell<HashMap<PathBuf, Option<Arc<Scan>>>>,
    found: RefCell<HashMap<PathBuf, Option<Found>>>,
}

impl Graph<'_> {
    fn known(&self, active: bool) -> &Known {
        if active {
            self.opts.known()
        } else {
            &self.undecided
        }
    }

    fn switched_off(&self, path: &Path) -> Option<&SwitchedOff> {
        self.opts
            .switched_off()
            .iter()
            .find(|off| off.matches(path))
    }

    /// The path in the project. A generated file counts as part of its component.
    fn relative(&self, path: &Path) -> PathBuf {
        self.generated
            .iter()
            .find_map(|(directory, entry)| Some(entry.join(path.strip_prefix(directory).ok()?)))
            .unwrap_or_else(|| path.strip_prefix(self.root).unwrap_or(path).to_owned())
    }

    fn compile_options(&self, source: &Path) -> Vec<String> {
        super::compile_options(&self.config.compile, &self.relative(source))
            .cloned()
            .collect()
    }

    fn include_dirs(&self, component: &Component, source: &Path) -> Vec<PathBuf> {
        let dirs = self.compiler.for_language(self.opts.language(source));
        dirs.driver
            .iter()
            .chain([&PathBuf::from(LIBS_DIR)])
            .chain(&component.generated)
            .chain(&self.generated_libraries)
            .chain(&dirs.flags)
            .chain(&toolchain::include_dirs(&self.compile_options(source)))
            .chain([&PathBuf::from(THIRDPARTY_DIR)])
            .map(|dir| self.root.join(dir))
            .chain(self.vendors.iter().map(|dir| thirdparty_include_root(dir)))
            .collect()
    }

    /// The file at a path, if there is one.
    fn find(&self, path: PathBuf) -> Option<Found> {
        if let Some(found) = self.found.borrow().get(&path) {
            return found.clone();
        }
        let found = path.is_file().then(|| {
            let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
            let owner = canonical
                .ancestors()
                .find_map(|dir| self.owners.get(dir).copied());
            Found { canonical, owner }
        });
        self.found.borrow_mut().insert(path, found.clone());
        found
    }

    fn scan(&self, file: &Path, canonical: &Path) -> Option<Arc<Scan>> {
        if let Some(scan) = self.scans.borrow().get(canonical) {
            return scan.clone();
        }
        let scan = Scan::read(file, self.known(true), self.known(false)).map(Arc::new);
        let canonical = canonical.to_owned();
        self.scans.borrow_mut().insert(canonical, scan.clone());
        scan
    }

    /// Reading is most of the work in a large project, so share it.
    fn scan_components(&self) {
        let files: Vec<_> = (self.components.iter())
            .flat_map(|component| &component.files)
            .filter(|file| !is_markdown(file))
            .filter_map(|file| Some((file, self.find(file.clone())?.canonical)))
            .collect();
        let (known, undecided) = (self.known(true), self.known(false));
        let scans = Mutex::new(HashMap::new());
        parallel::for_each(files.into_iter(), self.opts.jobs, |(file, canonical)| {
            let scan = Scan::read(file, known, undecided).map(Arc::new);
            scans.lock().unwrap().insert(canonical, scan);
        });
        self.scans.replace(scans.into_inner().unwrap());
    }

    fn unavailable(&self, file: &Path, verb: &str, name: &str, off: &SwitchedOff) -> String {
        let file = self.relative(file);
        let SwitchedOff { option, select, .. } = off;
        let pattern = off.pattern();
        let advice = if file.starts_with(TESTS_DIR) {
            "add the test to the paths of the option".to_owned()
        } else {
            format!("{verb} it only while the option is on")
        };
        format!(
            "{} {verb}s {name}, but {pattern} belongs to option {option:?}, which is off. \
             Turn it on with {select}, or {advice}",
            file.display()
        )
    }

    /// Whether a component must not use what is switched off.
    fn is_built(&self, component: usize) -> bool {
        self.components[component].kind != Kind::Program(false)
    }

    /// Resolves one include and continues in the header that it names.
    /// With `active`, a switched-off header is a problem.
    fn include(&self, walk: &mut Walk, search: usize, file: &Path, token: &str, active: bool) {
        let (name, quoted) = include_target(token);
        let search = &mut walk.searches[search];
        let here = file.parent().filter(|_| quoted);
        let Some((header, found)) = here
            .into_iter()
            .chain(search.dirs.iter().map(PathBuf::as_path))
            .map(|dir| dir.join(name))
            .find_map(|path| Some((path.clone(), self.find(path)?)))
        else {
            return;
        };
        if active
            && self.is_built(walk.component)
            && let Some(off) = self.switched_off(&self.relative(&header))
        {
            walk.problem
                .get_or_insert_with(|| self.unavailable(file, "include", name, off));
            return;
        }
        if let Some(owner) = found.owner {
            if owner != walk.component {
                walk.libraries.insert(owner);
            }
            // Project headers are scanned as part of their own component.
            // A vendor adapter is only active through the code using it.
            if self.components[owner].kind != Kind::ThirdParty {
                return;
            }
        }
        if !search.visited.contains(&found.canonical) {
            search.pending.push(header);
        }
    }

    /// Visits the pending files of a component.
    fn follow(&self, walk: &mut Walk, modules: &Modules, active: bool) {
        for index in 0..walk.searches.len() {
            while let Some(file) = walk.searches[index].pending.pop() {
                let Some(Found { canonical, .. }) = self.find(file.clone()) else {
                    continue;
                };
                if is_markdown(&file) || !walk.searches[index].visited.insert(canonical.clone()) {
                    continue;
                }
                let Some(scan) = self.scan(&file, &canonical) else {
                    continue;
                };
                let names = scan.names(active);
                for token in &names.includes {
                    if token == MACRO_INCLUDE {
                        let text = String::from_utf8_lossy(&fs::read(&file).unwrap_or_default())
                            .into_owned();
                        let macros = include_macros::read(&text, self.known(active));
                        let operands = macros.includes.into_iter();
                        walk.macros
                            .extend(operands.map(|operand| (index, file.clone(), operand)));
                    } else if !token.starts_with('#') {
                        self.include(walk, index, &file, token, active);
                    }
                }
                for name in &names.imports {
                    let Some(provider) = modules.get(name) else {
                        continue;
                    };
                    if let Some(off) = &provider.off
                        && provider.components.is_empty()
                        && self.is_built(walk.component)
                    {
                        walk.problem
                            .get_or_insert_with(|| self.unavailable(&file, "import", name, off));
                    }
                    let others = provider.components.iter().copied();
                    walk.libraries
                        .extend(others.filter(|other| *other != walk.component));
                }
            }
        }
    }

    /// The values of all macros that can matter to an `#include MACRO`.
    fn definitions(&self, active: bool) -> Definitions {
        let known = self.known(active);
        let mut scans: Vec<_> = self.scans.borrow().values().flatten().cloned().collect();
        scans.retain(|scan| !active || self.switched_off(&self.relative(&scan.file)).is_none());
        let definitions = Mutex::new(Definitions::new());
        let define = |name: String, value| {
            let mut definitions = definitions.lock().unwrap();
            let values = definitions.entry(name).or_default();
            if !values.contains(&value) {
                values.push(value);
            }
        };
        parallel::for_each(scans.iter(), self.opts.jobs, |scan| {
            let Ok(bytes) = fs::read(&scan.file) else {
                return;
            };
            let text = String::from_utf8_lossy(&bytes);
            if text.contains("define") {
                for (name, value) in include_macros::read(&text, known).defines {
                    define(name, value);
                }
            }
        });
        let mut flags: Vec<_> = (self.config.compile.iter())
            .flat_map(|rule| rule.flags.iter().cloned())
            .collect();
        for lang in [Lang::C, Lang::Cpp] {
            flags.extend_from_slice(toolchain::driver(self.opts, lang).args());
            if self.opts.cross.is_none() {
                flags.extend(toolchain::compile_flags(lang).cloned());
            }
        }
        for (kind, value) in toolchain::compile_args(&toolchain::expanded_compile_flags(&flags)) {
            if kind == Flag::Define
                && let Some((name, value)) = value.split_once('=')
                && let Some(value) = Operand::parse(value)
            {
                define(name.to_owned(), value);
            }
        }
        definitions.into_inner().unwrap()
    }

    fn modules(&self, active: bool) -> Modules {
        let mut modules = Modules::new();
        for (index, component) in self.components.iter().enumerate() {
            for file in &component.files {
                let scan =
                    (self.find(file.clone())).and_then(|found| self.scan(file, &found.canonical));
                let Some(name) = scan
                    .as_ref()
                    .and_then(|s| s.names(active).provides.as_ref())
                else {
                    continue;
                };
                let provider = modules.entry(name.clone()).or_default();
                match self.switched_off(&self.relative(file)) {
                    Some(off) if active => provider.off = Some(off.clone()),
                    _ => provider.components.push(index),
                }
            }
        }
        modules
    }

    /// The libraries that each component includes from or imports. With
    /// `active`, only for code that this build compiles.
    fn uses(&self, active: bool) -> References {
        let skip = |path: &Path| active && self.switched_off(&self.relative(path)).is_some();
        let modules = self.modules(active);
        let mut walks = Vec::new();
        for (index, component) in self.components.iter().enumerate() {
            if active && self.switched_off(&component.entry).is_some() {
                continue;
            }
            // Sources with the same folders find the same headers.
            let mut searches = BTreeMap::<Vec<PathBuf>, Vec<PathBuf>>::new();
            for source in component.files.iter().filter(|file| !skip(file)) {
                let dirs = self.include_dirs(component, source);
                searches.entry(dirs).or_default().push(source.clone());
            }
            walks.push(Walk {
                component: index,
                searches: searches
                    .into_iter()
                    .map(|(dirs, pending)| Search {
                        dirs,
                        visited: HashSet::new(),
                        pending,
                    })
                    .collect(),
                macros: Vec::new(),
                libraries: BTreeSet::new(),
                pieces: false,
                problem: None,
            });
        }
        loop {
            for walk in &mut walks {
                self.follow(walk, &modules, active);
            }
            if walks.iter().all(|walk| walk.macros.is_empty()) {
                break;
            }
            // A header that a macro names can define or include more of them.
            let definitions = self.definitions(active);
            for walk in &mut walks {
                walk.pieces = false;
                for (search, file, operand) in walk.macros.clone() {
                    let (headers, pieces) = include_macros::expand(&operand, &definitions);
                    walk.pieces |= pieces;
                    for header in headers {
                        self.include(walk, search, &file, &header, active);
                    }
                }
            }
            let mut searches = walks.iter().flat_map(|walk| &walk.searches);
            if searches.all(|search| search.pending.is_empty()) {
                break;
            }
        }
        let mut references = References::default();
        for walk in walks {
            if walk.pieces {
                references.pieces.push(walk.component);
            }
            if let Some(problem) = walk.problem {
                references.problems.insert(walk.component, problem);
            }
            references.uses.insert(walk.component, walk.libraries);
        }
        references
    }

    /// The libraries that some selection can put together from the value of an
    /// option, as in `#include HEADER(BACKEND)`.
    fn named_by_options(&self) -> impl Iterator<Item = usize> {
        let words = self.opts.option_words();
        (self.components.iter().enumerate())
            .filter(|(_, component)| component.kind == Kind::Library)
            .filter(|(_, component)| {
                let name = component.entry.file_name().unwrap_or_default();
                let name = name.to_string_lossy();
                words.iter().any(|word| {
                    !word.starts_with(|c: char| c.is_ascii_digit()) && name.contains(word.as_str())
                })
            })
            .map(|(index, _)| index)
    }

    /// Asks the compiler about the sources that can reach an include which is
    /// put together from pieces.
    fn preprocess(&self, references: &mut References) {
        let References {
            uses,
            pieces,
            problems,
        } = references;
        let mut sources = Vec::new();
        for index in uses.keys().copied() {
            let reached = reach(vec![index], uses);
            if !pieces.iter().any(|piece| reached.contains(piece)) {
                continue;
            }
            for file in &self.components[index].files {
                if let Some(lang) = self.opts.language(file)
                    && self.switched_off(&self.relative(file)).is_none()
                {
                    sources.push((index, file, lang));
                }
            }
        }
        let commands: Vec<_> = sources
            .iter()
            .map(|(index, file, lang)| {
                let component = &self.components[*index];
                let openmp = (self.find((*file).clone()))
                    .and_then(|found| self.scan(file, &found.canonical))
                    .is_some_and(|scan| scan.possible.includes.iter().any(|i| i == OPENMP_PRAGMA));
                inactive::command(
                    self.opts,
                    *lang,
                    component.kind == Kind::ThirdParty,
                    openmp,
                    &self.include_dirs(component, file),
                    self.compile_options(file),
                )
            })
            .collect();
        let answers = Mutex::new(BTreeMap::new());
        parallel::for_each(sources.iter().zip(&commands), self.opts.jobs, |job| {
            let ((index, file, _), command) = job;
            let paths = inactive::dependencies(self.opts, command, file);
            answers.lock().unwrap().insert((*index, *file), paths);
        });
        for ((index, file), paths) in answers.into_inner().unwrap() {
            let Some(paths) = paths else {
                // Without an answer, the component can use every library.
                let libraries = (0..self.components.len()).filter(|other| {
                    let component = &self.components[*other];
                    *other != index
                        && !matches!(component.kind, Kind::Program(_))
                        && self.switched_off(&component.entry).is_none()
                });
                uses.entry(index).or_default().extend(libraries);
                continue;
            };
            for path in paths {
                let Some(owner) = self.find(path.clone()).and_then(|found| found.owner) else {
                    continue;
                };
                if owner == index {
                    continue;
                }
                let relative = self.relative(&path);
                if let Some(off) = self.switched_off(&relative)
                    && self.is_built(index)
                {
                    let name = relative.display().to_string();
                    problems
                        .entry(index)
                        .or_insert_with(|| self.unavailable(file, "include", &name, off));
                    continue;
                }
                uses.entry(index).or_default().insert(owner);
            }
        }
    }

    /// The libraries that only switched-off code uses.
    fn unused(&self) -> Result<Vec<usize>, String> {
        let mut active = self.uses(true);
        let mut possible = self.uses(false);
        for component in possible.pieces {
            possible
                .uses
                .entry(component)
                .or_default()
                .extend(self.named_by_options().filter(|other| *other != component));
        }
        let unused = self.without_users(&active.uses, &possible.uses);
        // The compiler only has to answer if something could be left out.
        if active.pieces.is_empty() || unused.is_empty() && self.opts.switched_off().is_empty() {
            self.check(&active, &unused)?;
            return Ok(unused);
        }
        self.preprocess(&mut active);
        let unused = self.without_users(&active.uses, &possible.uses);
        self.check(&active, &unused)?;
        Ok(unused)
    }

    /// Fails if code that is not left out uses something that is switched off.
    fn check(&self, active: &References, unused: &[usize]) -> Result<(), String> {
        let mut problems = active.problems.iter();
        match problems.find(|(component, _)| !unused.contains(component)) {
            Some((_, problem)) => Err(problem.clone()),
            None => Ok(()),
        }
    }

    fn is_test(&self, component: usize) -> bool {
        self.components[component].entry.starts_with(TESTS_DIR)
    }

    /// Libraries of switched-off code that only tests keep in the build.
    fn kept_by_tests(&self) -> Result<Vec<KeptByTests>, String> {
        let active = self.uses(true);
        let possible = self.uses(false).uses;
        self.check(&active, &self.without_users(&active.uses, &possible))?;
        let active = active.uses;
        let programs = |uses: &Uses| -> Uses {
            (uses.iter())
                .filter(|(index, _)| !self.is_test(**index))
                .map(|(index, libraries)| (*index, libraries.clone()))
                .collect()
        };
        let unused = self.without_users(&active, &possible);
        let without_tests = self.without_users(&programs(&active), &programs(&possible));
        let kept = without_tests
            .into_iter()
            .filter(|library| !unused.contains(library));
        Ok(kept
            .map(|library| KeptByTests {
                library: self.components[library].entry.display().to_string(),
                tests: (active.keys())
                    .filter(|index| self.is_test(**index))
                    .filter(|index| reach(vec![**index], &active).contains(&library))
                    .map(|index| self.components[*index].entry.clone())
                    .collect(),
            })
            .collect())
    }

    /// The libraries that something could use, but nothing active does.
    fn without_users(&self, active: &Uses, possible: &Uses) -> Vec<usize> {
        let mut possible = possible.clone();
        for (index, libraries) in active {
            possible.entry(*index).or_default().extend(libraries);
        }
        let used: BTreeSet<_> = possible.values().flatten().collect();
        // Programs, and libraries that nothing in the project uses.
        let roots = |uses: &Uses| -> Vec<usize> {
            uses.keys()
                .copied()
                .filter(|index| {
                    matches!(self.components[*index].kind, Kind::Program(_))
                        || !used.contains(index)
                })
                .collect()
        };
        let needed = reach(roots(active), active);
        let all = reach(roots(&possible), &possible);
        all.into_iter()
            .filter(|index| !needed.contains(index) && active.contains_key(index))
            .collect()
    }
}

/// The libraries that each component uses directly.
type Uses = BTreeMap<usize, BTreeSet<usize>>;

/// What the includes and imports of the project lead to.
#[derive(Default)]
struct References {
    uses: Uses,
    /// Components with an include that only the preprocessor can put together.
    pieces: Vec<usize>,
    /// Components that use something which is switched off. This only matters
    /// if the build needs them.
    problems: BTreeMap<usize, String>,
}

/// Where the interface of each C++ module is.
type Modules = HashMap<String, Provider>;

#[derive(Default)]
struct Provider {
    components: Vec<usize>,
    /// Why another component does not provide it.
    off: Option<SwitchedOff>,
}

/// Everything that the starting components need, directly or not.
fn reach(start: Vec<usize>, uses: &Uses) -> BTreeSet<usize> {
    let mut reached = BTreeSet::new();
    let mut pending = start;
    while let Some(index) = pending.pop() {
        if reached.insert(index) {
            pending.extend(uses.get(&index).into_iter().flatten());
        }
    }
    reached
}

impl Configuration {
    /// Applies the selected options: defines their macros and excludes what is
    /// switched off. Returns what was left out, for messages. `generated` has
    /// the files of each component that has a generator, and is missing when
    /// the generator did not run.
    pub fn apply_options(
        &mut self,
        root: &Path,
        opts: &Options,
        executables: Option<&ExecutableSelection>,
        generated: Option<&BTreeMap<PathBuf, GeneratedFiles>>,
    ) -> Result<Vec<String>, String> {
        self.define_options(opts.known())?;
        if opts.known().options.is_empty() {
            return Ok(Vec::new());
        }
        let unused: Vec<_> = match generated {
            Some(generated) => {
                let graph = self.graph(root, opts, executables, generated);
                graph.scan_components();
                let unused = graph.unused()?;
                let entry = |index: usize| graph.components[index].entry.clone();
                unused.into_iter().map(entry).collect()
            }
            // Generated code can use any library.
            None => Vec::new(),
        };
        let off = opts.switched_off();
        let mut skipped: Vec<_> = off.iter().map(|off| off.pattern().to_owned()).collect();
        self.exclude.extend(off.iter().map(|off| off.path.clone()));
        for entry in unused {
            self.exclude.push(SourcePattern::literal(&entry));
            skipped.push(entry.display().to_string());
        }
        Ok(skipped)
    }

    /// Libraries of switched-off code that this build has only for its tests.
    pub fn kept_by_tests(&self, root: &Path, opts: &Options) -> Result<Vec<KeptByTests>, String> {
        let graph = self.graph(
            root,
            opts,
            Some(&ExecutableSelection::ALL),
            &BTreeMap::new(),
        );
        graph.scan_components();
        graph.kept_by_tests()
    }

    fn graph<'a>(
        &'a self,
        root: &'a Path,
        opts: &'a Options,
        executables: Option<&ExecutableSelection>,
        generated: &BTreeMap<PathBuf, GeneratedFiles>,
    ) -> Graph<'a> {
        let relative = |path: &Path| path.strip_prefix(root).unwrap_or(path).to_owned();
        let mut components = Vec::new();
        let mut add = |entry: &Path, files: Vec<PathBuf>, kind| {
            let name = relative(entry);
            let generated = generated.get(&name);
            let files = files
                .into_iter()
                .filter(|file| !excluded(&self.exclude, &relative(file)))
                .chain(
                    generated
                        .into_iter()
                        .flat_map(|made| made.files.iter().map(|file| root.join(file))),
                )
                .filter(|file| {
                    Lang::of(file).is_some()
                        || kind != Kind::ThirdParty && has_header_extension(file)
                        || file.extension().is_some_and(|ext| {
                            ["ui", "l", "ll", "y", "yy"].iter().any(|e| ext == *e)
                        })
                })
                .collect();
            let directory = generated.map(|made| root.join(&made.directory));
            components.push(Component {
                entry: name,
                generated: directory,
                files,
                kind,
            });
        };
        let kept = |entry: &Path| !excluded(&self.exclude, &relative(entry));
        for dir in sorted_entries(&root.join(LIBS_DIR)) {
            if dir.is_dir() && kept(&dir) {
                add(&dir, walk(&dir), Kind::Library);
            }
        }
        let vendors = self.vendors(root);
        for dir in &vendors {
            add(dir, thirdparty_files(dir), Kind::ThirdParty);
        }
        for (dir, selected) in [
            (BIN_DIR, executables.is_some_and(|all| all.binaries)),
            (TESTS_DIR, executables.is_some_and(|all| all.tests)),
        ] {
            for (entry, name) in executable_entries(&root.join(dir)).filter(|(e, _)| kept(e)) {
                let built = selected && executables.is_some_and(|all| all.filter.matches(&name));
                add(&entry, entry_files(&entry), Kind::Program(built));
            }
        }
        // Firmware and kernel modules can use the same libraries.
        for dir in [crate::layout::FIRMWARE_DIR, crate::layout::KERNEL_DIR] {
            for entry in sorted_entries(&root.join(dir)) {
                add(&entry, entry_files(&entry), Kind::Program(false));
            }
        }
        let generated_libraries = generated
            .iter()
            .find(|(component, _)| component.starts_with(LIBS_DIR))
            .and_then(|(_, made)| Some(root.join(made.directory.parent()?)));
        let mut owners = HashMap::new();
        for (index, component) in components.iter().enumerate() {
            if !matches!(component.kind, Kind::Program(_)) {
                let dirs = [
                    Some(root.join(&component.entry)),
                    component.generated.clone(),
                ];
                owners.extend(
                    (dirs.into_iter().flatten())
                        .map(|dir| (dir.canonicalize().unwrap_or(dir), index)),
                );
            }
        }
        Graph {
            root,
            opts,
            config: self,
            undecided: Known::from(opts.known().platform),
            compiler: CompilerIncludes::new(opts),
            vendors,
            generated_libraries,
            owners,
            generated: (components.iter())
                .filter_map(|part| Some((part.generated.clone()?, part.entry.clone())))
                .collect(),
            components,
            scans: RefCell::default(),
            found: RefCell::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_name_the_headers_of_custom_widgets() {
        let form = "<customwidget>\n<header location=\"global\">plot/plot.h</header>\n\
                    <header> dial.h </header></customwidget>";
        let headers: Vec<_> = form_headers(form).collect();
        assert_eq!(headers, ["\"plot/plot.h", "\"dial.h"]);
        assert_eq!(form_headers("<headerless/>").count(), 0);
    }
}
