//! Lightweight include discovery with compiler expansion for macro includes.

use super::{HeaderCheck, Library};
use crate::{builder, cache::IncludeIndex, modules::Modules};
use easypp_core::{
    depfile,
    layout::LIBS_DIR,
    options::Options,
    source::{DEFINES_MAIN, Lang, MACRO_INCLUDE, MOC_MARKER, include_target, include_tokens},
    ui,
};
use easypp_deps::system::System;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Maps `#include` directives to the internal library that provides the header.
pub(super) struct Resolver {
    libs_root: PathBuf,
    /// (name, relative dir, canonical dir)
    libs: Vec<(String, PathBuf, PathBuf)>,
    thirdparty: Vec<PathBuf>,
    index: RefCell<IncludeIndex>,
}

impl Resolver {
    pub(super) fn new(
        libs: &BTreeMap<String, Library>,
        thirdparty: &[PathBuf],
        index: IncludeIndex,
    ) -> Self {
        Resolver {
            libs_root: PathBuf::from(LIBS_DIR),
            libs: libs
                .values()
                .map(|l| {
                    let canonical = fs::canonicalize(&l.dir).unwrap_or_else(|_| l.dir.clone());
                    (l.name.clone(), l.dir.clone(), canonical)
                })
                .collect(),
            thirdparty: thirdparty.to_vec(),
            index: RefCell::new(index),
        }
    }

    /// Finds the header the same way the compiler will: next to the including
    /// file, then under src/libs (so `"mylib/header.hpp"`), then in
    /// src/thirdparty. Anything else is left to the system.
    fn resolve(&self, from: &Path, include: &str, search_here: bool) -> Option<PathBuf> {
        let here = search_here
            .then(|| from.parent())
            .flatten()
            .map(|p| p.join(include));
        let candidates = here
            .into_iter()
            .chain(std::iter::once(self.libs_root.join(include)))
            .chain(self.thirdparty.iter().map(|dir| dir.join(include)));
        for candidate in candidates {
            if candidate.is_file() {
                return fs::canonicalize(&candidate).ok();
            }
        }
        None
    }

    pub(super) fn into_index(self) -> IncludeIndex {
        self.index.into_inner()
    }

    /// Check reachable library headers for macro includes without expanding
    /// the conventional library edges that the regular scan collects.
    fn has_macro_include(&self, mut headers: Vec<PathBuf>, visited: &mut HashSet<PathBuf>) -> bool {
        while let Some(header) = headers.pop() {
            for token in self.file_includes(&header) {
                if token == MACRO_INCLUDE {
                    return true;
                }
                if token.starts_with('#') {
                    continue;
                }
                let (include, search_here) = include_target(&token);
                if let Some(next) = self.resolve(&header, include, search_here)
                    && visited.insert(next.clone())
                {
                    headers.push(next);
                }
            }
        }
        false
    }

    /// True if `file` defines `main()`.
    pub(super) fn defines_main(&self, file: &Path) -> bool {
        let canonical = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
        self.file_includes(&canonical)
            .iter()
            .any(|i| i == DEFINES_MAIN)
    }

    fn file_includes(&self, canonical: &Path) -> Vec<String> {
        self.index.borrow_mut().includes(canonical, include_tokens)
    }

    /// The library that has `include` as a file, when it was written without
    /// the library's folder.
    fn library_with_file(&self, include: &str) -> Option<&str> {
        self.libs
            .iter()
            .find(|(_, dir, _)| dir.join(include).is_file())
            .map(|(name, _, _)| name.as_str())
    }

    /// A path relative to the project root, for messages.
    fn display(&self, canonical: &Path) -> String {
        let root = std::env::current_dir().unwrap_or_default();
        canonical
            .strip_prefix(&root)
            .unwrap_or(canonical)
            .display()
            .to_string()
    }

    fn owner(&self, canonical: &Path) -> Option<&str> {
        self.libs
            .iter()
            .find(|(_, _, dir)| canonical.starts_with(dir))
            .map(|(name, _, _)| name.as_str())
    }

    /// Returns the internal libraries `files` include from, and the includes
    /// not found in the project (left for the system). Follows includes
    /// through non-library headers, e.g. one next to an executable, or a
    /// third-party header.
    pub(super) fn scan(
        &self,
        files: Vec<PathBuf>,
        own_lib: Option<&str>,
        modules: &Modules,
        check_header: Option<(&System, HeaderCheck<'_>)>,
        probe: Option<(&IncludeProbe<'_>, &[PathBuf])>,
    ) -> Scan {
        let mut found = BTreeSet::new();
        let mut external = BTreeSet::new();
        let mut visited: HashSet<PathBuf> = HashSet::new();
        let mut work: Vec<PathBuf> = files
            .iter()
            .map(|f| fs::canonicalize(f).unwrap_or_else(|_| f.clone()))
            .collect();
        visited.extend(work.iter().cloned());
        // The component's own files, to report which of them need moc.
        let own: HashMap<PathBuf, PathBuf> = work.iter().cloned().zip(files).collect();
        let mut moc = Vec::new();
        let mut defines_main = false;
        let mut macro_include = false;
        let mut library_headers = Vec::new();

        while let Some(file) = work.pop() {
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
                        moc.push(original.clone());
                    }
                    continue;
                }
                if include == DEFINES_MAIN {
                    defines_main = defines_main || own.contains_key(&file);
                    continue;
                }
                if include == MACRO_INCLUDE {
                    macro_include = true;
                    continue;
                }
                let Some(header) = self.resolve(&file, include, search_here) else {
                    if let Some(lib) = self.library_with_file(include) {
                        ui::warn(&format!(
                            "{} includes \"{include}\", which is in library '{lib}': \
                             write #include \"{lib}/{include}\"",
                            self.display(&file)
                        ));
                    }
                    if let Some((system, check)) = check_header {
                        check(system, include, own.get(&file).unwrap_or(&file));
                    }
                    external.insert(include.to_string());
                    continue;
                };
                match self.owner(&header) {
                    Some(lib) => {
                        if Some(lib) != own_lib {
                            found.insert(lib.to_string());
                        }
                        if probe.is_some() && visited.insert(header.clone()) {
                            library_headers.push(header);
                        }
                    }
                    None => {
                        if visited.insert(header.clone()) {
                            work.push(header);
                        }
                    }
                }
            }
        }
        if let Some((probe, sources)) = probe
            && (macro_include || self.has_macro_include(library_headers, &mut visited))
        {
            let sources = sources.iter().map(PathBuf::as_path).filter(|src| {
                let canonical = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
                self.has_macro_include(vec![canonical.clone()], &mut HashSet::from([canonical]))
            });
            for header in probe.headers(sources, &external) {
                if let Some(lib) = self.owner(&header)
                    && Some(lib) != own_lib
                {
                    found.insert(lib.to_string());
                }
            }
        }
        moc.sort();
        Scan {
            libs: found,
            external,
            moc,
            defines_main,
        }
    }
}

/// What scanning a component's files found.
pub(super) struct Scan {
    /// Internal libraries it includes from.
    pub(super) libs: BTreeSet<String>,
    /// Includes not found in the project, for the system to resolve.
    pub(super) external: BTreeSet<String>,
    /// Its own files that need moc.
    pub(super) moc: Vec<PathBuf>,
    /// One of its own files defines main().
    pub(super) defines_main: bool,
}

pub(super) struct IncludeProbe<'a> {
    opts: &'a Options,
    system: &'a System,
    system_includes: &'a [PathBuf],
}

impl<'a> IncludeProbe<'a> {
    pub(super) fn new(
        opts: &'a Options,
        system: &'a System,
        system_includes: &'a [PathBuf],
    ) -> Self {
        Self {
            opts,
            system,
            system_includes,
        }
    }

    fn headers<'s>(
        &self,
        sources: impl Iterator<Item = &'s Path>,
        includes: &BTreeSet<String>,
    ) -> HashSet<PathBuf> {
        let dependencies = includes
            .iter()
            .filter_map(|header| self.system.resolve(header))
            .collect();
        let flags = self.system.compile_flags(&dependencies);
        sources
            .filter(|src| matches!(Lang::of(src), Some(Lang::C | Lang::Cpp)))
            .flat_map(|src| self.dependencies(src, &flags))
            .collect()
    }

    fn dependencies(&self, src: &Path, flags: &[String]) -> Vec<PathBuf> {
        let args = builder::source_flags(self.opts, src, self.system_includes, flags);
        let mut command = self.opts.build_command(&args[0]);
        // Keep probing when an include is missing, for example before a UI
        // header has been generated. Missing paths cannot name a project owner.
        let output = command
            .args(&args[1..])
            .args(["-M", "-MG", "-MT", "easypp", "-MF", "-"])
            .arg(src)
            .output();
        let Ok(output) = output else {
            return Vec::new();
        };
        if !output.status.success() {
            return Vec::new();
        }
        depfile::paths(&String::from_utf8_lossy(&output.stdout))
            .into_iter()
            .filter_map(|path| fs::canonicalize(path).ok())
            .collect()
    }
}
