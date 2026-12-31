//! Compiler dependency probes for macro-expanded includes and their cached results.

use super::{
    Discovery,
    includes::{Scan, record},
    shared_export_symbol,
};
use crate::{
    builder,
    cache::{CompilePaths, Stamp},
};
use easypp_core::layout::THIRDPARTY_DIR;
use easypp_core::source::{Lang, MOC_MARKER, NCCL_HEADER, has_header_extension, include_target};
use easypp_core::{depfile, generated, inactive, options::Options, parallel, process, ui};
use easypp_deps::system::{SysDep, System};
use serde::{Deserialize, Serialize};
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

struct Probe {
    component: usize,
    consumer: bool,
    source: PathBuf,
    args: Vec<String>,
}

impl Discovery<'_> {
    /// Keep discovery and compilation on the same include paths and shared-library defines.
    pub(super) fn compile_flags(
        &self,
        entry: &Path,
        deps: &BTreeSet<SysDep>,
        library: Option<&str>,
    ) -> Vec<String> {
        let mut flags: Vec<_> = self.generated.include_flags(entry).collect();
        flags.extend(self.system.compile_flags(deps));
        if self.opts.shared
            && let Some(name) = library
        {
            if !cfg!(windows) && !flags.iter().any(|flag| flag == "-fPIC") {
                flags.push("-fPIC".into());
            }
            flags.push(format!("-D{}", shared_export_symbol(name)));
        }
        flags
    }

    pub(super) fn source_flags(&self, src: &Path, flags: &[String]) -> Vec<String> {
        let class = builder::CompileClass::of(self.opts, src, &self.opts.dir().join("gen"));
        let mut args = builder::source_flags(self.opts, class, self.system_includes, flags);
        args.extend(
            self.generated
                .compile_options(&self.config.compile, src)
                .cloned(),
        );
        args
    }

    /// Exports need every active package. Native builds only need to
    /// avoid requiring a toolkit for switched-off GPU code.
    pub(super) fn inactive_header(&self, header: &str) -> bool {
        // Wait for the scan to reach a candidate. Headers found through -I
        // can introduce GPU dependencies without appearing in the component inventory.
        if self.inactive.get().is_none() && !self.needs_probe(header) {
            return false;
        }
        self.inactive
            .get_or_init(|| self.inactive_headers())
            .contains(header)
    }

    fn needs_probe(&self, header: &str) -> bool {
        let Some(dep) = self.system.resolve(header) else {
            return false;
        };
        if self.exports || matches!(dep, SysDep::CudaRuntime | SysDep::HipRuntime) {
            return true;
        }
        if header == NCCL_HEADER {
            return self
                .system
                .with_companions(header, &dep)
                .contains(&SysDep::CudaRuntime);
        }
        // Toolkit packages also supply headers like <mma.h> that don't
        // name CUDA. Use their direct link requirements and respect pins.
        matches!(dep, SysDep::Pkg(_))
            && self
                .system
                .inferred_library_names(header, &dep)
                .iter()
                .any(|lib| matches!(lib.as_str(), "cuda" | "cudart" | "cublas"))
    }

    fn inactive_headers(&self) -> BTreeSet<String> {
        let wanted = |header: &str| self.needs_probe(header);
        let mut units = Vec::new();
        for entry in self.inventory.keys() {
            let rules = self.source_includes(entry);
            let generated = self.generated.include_dir(entry);
            for path in self.scan_roots(entry) {
                let roots = self.include_roots(generated, rules.for_source(path));
                units.push(inactive::Unit {
                    path: path.clone(),
                    component: entry.clone(),
                    include_dirs: roots.map(|(dir, _)| dir.to_owned()).collect(),
                });
            }
        }
        inactive::headers(&units, self.opts, wanted, |unit, headers| {
            let packages = headers
                .iter()
                .filter_map(|header| self.system.resolve(header))
                // Defining __HIP_PLATFORM_AMD__ here would activate the very
                // include we are checking for in CPU-only vendor headers.
                .filter(|dep| *dep != SysDep::HipRuntime)
                .collect();
            let library = self
                .library_dirs
                .iter()
                .find(|(_, (dir, _))| *dir == unit.component)
                .map(|(name, _)| name.as_str());
            let flags = self.compile_flags(&unit.component, &packages, library);
            self.source_flags(&unit.path, &flags)
        })
    }

    /// One worker queue for all components that need compiler expansion.
    pub(super) fn expand_macros<'s>(
        &self,
        scans: impl Iterator<Item = (&'s Path, Option<&'s str>, &'s mut Scan, Vec<String>)>,
    ) -> Result<(), String> {
        let mut scans: Vec<_> = scans
            .filter(|(_, _, scan, _)| {
                !scan.macro_sources.is_empty()
                    || !scan.consumer_headers.is_empty()
                    || scan.local_include.is_some()
            })
            .collect();
        let mut requests = Vec::new();
        for (index, (entry, library, scan, extra_flags)) in scans.iter().enumerate() {
            let dependencies = scan
                .external
                .iter()
                .filter_map(|header| self.system.resolve(header))
                .collect();
            let mut flags = self.compile_flags(entry, &dependencies, *library);
            flags.extend_from_slice(extra_flags);
            flags.extend(scan.component_include_flags());
            for src in &scan.macro_sources {
                requests.push(Probe {
                    component: index,
                    consumer: false,
                    source: src.clone(),
                    args: self.source_flags(src, &flags),
                });
            }
            if scan.consumer_headers.is_empty() && scan.local_include.is_none() {
                continue;
            }
            // Preprocess as a client: no producer-only _EXPORTS symbol or
            // per-implementation flags. The header may be valid only in C.
            let public = scan
                .visibility
                .system
                .iter()
                .filter(|(_, origin)| origin.public)
                .map(|(dep, _)| dep.clone())
                .collect();
            let flags = self.compile_flags(entry, &public, None);
            let files = &self.inventory[*entry];
            let c_only = files.iter().any(|f| Lang::of(f) == Some(Lang::C))
                && !files.iter().any(|f| Lang::of(f) == Some(Lang::Cpp));
            let extra = scan
                .local_include
                .as_ref()
                .map(|(src, _, _)| src)
                .filter(|src| !scan.consumer_headers.contains_key(*src));
            for header in scan.consumer_headers.keys().chain(extra) {
                let (lang, language) = if c_only && header.extension().is_some_and(|ext| ext == "h")
                {
                    (Lang::C, "c-header")
                } else {
                    (Lang::Cpp, "c++-header")
                };
                let mut args = builder::source_flags(
                    self.opts,
                    builder::CompileClass::plain(lang),
                    self.system_includes,
                    &flags,
                );
                args.extend(["-x".into(), language.into()]);
                requests.push(Probe {
                    component: index,
                    consumer: true,
                    source: header.clone(),
                    args,
                });
            }
        }
        let mut results = self.probe_files(&requests);
        let mut retries = Vec::new();
        let mut retry_indices = Vec::new();
        for (index, (request, paths)) in requests.iter().zip(&results).enumerate() {
            let (_, own, scan, _) = &mut scans[request.component];
            if request.consumer
                && let Some((src, include, installed)) = &scan.local_include
                && request.source == *src
            {
                if paths.contains(include) {
                    ui::warn(&format!(
                        "{} finds {} through a local -I path. Use #include <{}> so the header works after installation.",
                        src.display(),
                        include.display(),
                        installed.display()
                    ));
                }
                // A diagnostic alone must not pull in a system package with the same header.
                if !scan.consumer_headers.contains_key(src) {
                    continue;
                }
            }
            // -MG reports the spelling of missing includes. A macro can be
            // the first reference to an SDK. Retry once with its flags so its
            // definitions can select additional headers.
            let mut providers = BTreeSet::new();
            for header in paths
                .iter()
                .filter(|p| p.is_relative())
                .filter_map(|p| p.to_str())
            {
                if let Some(dep) = self.system.resolve(header) {
                    scan.external.insert(header.to_owned());
                    providers.insert(dep.clone());
                    if own.is_some() {
                        record(
                            &mut scan.visibility.system,
                            dep,
                            &request.source,
                            request.consumer,
                        );
                    }
                }
            }
            if !providers.is_empty() {
                let mut args = request.args.clone();
                args.extend(self.system.compile_flags(&providers));
                retries.push(Probe {
                    args,
                    source: request.source.clone(),
                    component: request.component,
                    consumer: request.consumer,
                });
                retry_indices.push(index);
            }
        }
        for (index, paths) in retry_indices.into_iter().zip(self.probe_files(&retries)) {
            results[index] = paths;
        }
        for (request, paths) in requests.into_iter().zip(results) {
            let (_, own, scan, _) = &mut scans[request.component];
            if request.consumer && !scan.consumer_headers.contains_key(&request.source) {
                continue;
            }
            self.apply_probe(scan, *own, request, paths)?;
        }
        Ok(())
    }

    fn apply_probe(
        &self,
        scan: &mut Scan,
        own: Option<&str>,
        request: Probe,
        paths: HashSet<PathBuf>,
    ) -> Result<(), String> {
        let Probe {
            source: src,
            consumer,
            ..
        } = request;
        if consumer {
            let unavailable = if !paths.iter().any(|path| path.is_absolute()) {
                // A header requiring context from its includer may not
                // preprocess alone. Keep any literal diagnostic.
                scan.visibility.conservative = true;
                scan.consumer_headers[&src].as_ref()
            } else {
                paths
                    .iter()
                    .filter(|path| self.unavailable_header(path, self.owner(path)))
                    .min()
            };
            if let Some(header) = unavailable {
                if self.excluded_header(header) {
                    return Err(format!(
                        "{} includes excluded header {}. Adjust exclude in easypp.conf or include it only from the implementation.",
                        src.display(),
                        self.display(header)
                    ));
                }
                return Err(format!(
                    "{} includes private header {}. Move the header out of private/ or include it only from the implementation.",
                    src.display(),
                    self.display(header)
                ));
            }
            for header in &scan.external {
                if paths.iter().any(|path| path.ends_with(header))
                    && let Some(dep) = self.system.resolve(header)
                {
                    record(&mut scan.visibility.system, dep, &src, true);
                }
            }
        }
        for path in &paths {
            let Some(name) = self.owner(path) else {
                continue;
            };
            // A macro can be the only route to a vendor adapter. If the
            // compiler already found its SDK, -MG reports the full path
            // instead of the include spelling needed for package lookup.
            if self.library_dirs[name].0.starts_with(THIRDPARTY_DIR) {
                for token in self.file_includes(path) {
                    if token == MOC_MARKER && has_header_extension(path) {
                        scan.vendor_moc.insert(path.clone());
                    }
                    let (header, _) = include_target(&token);
                    if !token.starts_with('#')
                        && let Some(dep) = self.system.resolve(header)
                        && paths.iter().any(|file| {
                            file.ends_with(header)
                                && self.owner(file).is_none()
                                && self.system.supplies(header, file)
                        })
                    {
                        scan.external.insert(header.to_owned());
                        if own.is_some() {
                            record(&mut scan.visibility.system, dep, &src, consumer);
                        }
                    }
                }
            }
            if Some(name) == own {
                continue;
            }
            scan.libs.insert(name.to_owned());
            if own.is_some() {
                record(
                    &mut scan.visibility.libraries,
                    name.to_owned(),
                    &src,
                    consumer,
                );
            }
        }
        Ok(())
    }

    fn probe_files(&self, requests: &[Probe]) -> Vec<HashSet<PathBuf>> {
        if requests.is_empty() {
            return Vec::new();
        }
        let mut headers = vec![HashSet::new(); requests.len()];
        let mut cache = self.cache.as_ref().map(|cache| {
            cache
                .get_or_init(|| std::cell::RefCell::new(ProbeCache::load(self.opts, self.system)))
                .borrow_mut()
        });
        let mut inputs = HashMap::new();
        let mut directories = crate::cache::IncludeTimes::default();
        let mut jobs = Vec::new();
        for (index, request) in requests.iter().enumerate() {
            let src = request.source.as_path();
            let args = &request.args;
            let paths = CompilePaths::for_command(args, None);
            let key = cache.as_mut().map(|cache| cache.key(args, &paths));
            if let Some(entry) = cache.as_ref().and_then(|cache| cache.entries.get(src))
                && Some(entry.key) == key
                && entry.inputs.iter().all(|input| {
                    let actual = inputs
                        .entry(input.path.clone())
                        .or_insert_with(|| Input::read(&input.path));
                    actual.as_ref() == Some(input)
                })
                && !entry.search_changed(&paths.roots, &self.index.borrow(), &mut directories)
            {
                headers[index].extend(entry.inputs.iter().map(|input| input.resolved.clone()));
            } else {
                jobs.push((index, src, args, key));
            }
        }

        let opts = self.opts;
        let results = Mutex::new(Vec::new());
        parallel::for_each(jobs.into_iter(), opts.jobs, |(index, src, args, key)| {
            let start = SystemTime::now();
            let paths = dependencies_for_source(opts, src, args);
            results
                .lock()
                .unwrap()
                .push((index, src, key, start, paths));
        });

        inputs.clear();
        for (index, src, key, start, paths) in results.into_inner().unwrap() {
            let mut observed = Vec::with_capacity(paths.len());
            let mut complete = paths.iter().any(|path| path == src);
            for path in paths {
                // -MG reports the spelling of missing includes. These entries
                // can be used after generation, so don't cache this answer.
                let input = inputs
                    .entry(path.clone())
                    .or_insert_with_key(|path| Input::read(path));
                if let Some(input) = input {
                    headers[index].insert(input.resolved.clone());
                    complete &= input.stamp.modified <= start;
                    observed.push(input.clone());
                } else {
                    headers[index].insert(path);
                    complete = false;
                }
            }
            if let Some(cache) = cache.as_mut() {
                if complete && let Some(key) = key {
                    cache.entries.insert(
                        src.to_path_buf(),
                        Entry {
                            key,
                            started: start,
                            inputs: observed,
                        },
                    );
                    cache.dirty = true;
                } else if cache.entries.remove(src).is_some() {
                    cache.dirty = true;
                }
            }
        }
        headers
    }

    pub(super) fn codegen_include(&self, key: &str) -> String {
        format!("-I{}", builder::gen_dir(self.opts, key).display())
    }

    pub(super) fn library_includes(&self, library: &super::Library) -> Vec<String> {
        library
            .build
            .codegen
            .public_include_flags(&builder::gen_dir(
                self.opts,
                &builder::lib_key(&library.name),
            ))
    }

    pub(super) fn save(&self) {
        if let Some(cache) = self.cache.as_ref().and_then(OnceCell::get)
            && let Err(error) = cache.borrow_mut().save()
        {
            ui::warn(&format!("could not save macro include probes: {error}"));
        }
    }
}

fn dependencies_for_source(opts: &Options, src: &Path, args: &[String]) -> Vec<PathBuf> {
    let output = opts
        .build_command(&args[0])
        .args(&args[1..])
        .args(["-M", "-MG", "-MT", "easypp", "-MF", "-"])
        .arg(src)
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    let mut paths = depfile::paths(&String::from_utf8_lossy(&output.stdout));
    if !output.status.success() {
        // A missing SDK can also trigger a downstream #error. Keep only
        // unresolved spellings for discovery, never cache a partial result.
        paths.retain(|path| path.is_relative() && !path.exists());
    }
    paths
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
struct Input {
    path: PathBuf,
    resolved: PathBuf,
    stamp: Stamp,
}

impl Input {
    fn read(path: &Path) -> Option<Self> {
        let resolved = path.canonicalize().ok()?;
        let metadata = resolved.metadata().ok()?;
        if !metadata.is_file() {
            return None;
        }
        Some(Self {
            path: path.to_path_buf(),
            stamp: Stamp::from_metadata(&resolved, &metadata)?,
            resolved,
        })
    }
}

#[derive(Deserialize, Serialize)]
struct Entry {
    key: u64,
    started: SystemTime,
    inputs: Vec<Input>,
}

impl Entry {
    fn search_changed(
        &self,
        roots: &[PathBuf],
        index: &crate::cache::IncludeIndex,
        directories: &mut crate::cache::IncludeTimes,
    ) -> bool {
        // A presence test can change which macro expands to an include
        // without ever opening the tested file.
        for input in &self.inputs {
            for token in index.presence_tests(&input.resolved) {
                let (name, quoted) = easypp_core::source::include_target(token);
                if input
                    .path
                    .parent()
                    .filter(|_| quoted)
                    .into_iter()
                    .chain(roots.iter().map(PathBuf::as_path))
                    .any(|root| directories.path_changed(root, Path::new(name), self.started))
                {
                    return true;
                }
            }
        }
        crate::cache::shadowing_header(
            self.inputs.iter().map(|input| input.path.as_path()),
            roots,
            |root, path| directories.path_changed(root, path, self.started),
        )
        .is_some()
    }
}

pub(super) struct ProbeCache {
    file: PathBuf,
    context: u64,
    toolchains: HashMap<String, String>,
    directories: HashMap<PathBuf, String>,
    entries: HashMap<PathBuf, Entry>,
    dirty: bool,
}

impl ProbeCache {
    fn load(opts: &Options, system: &System) -> Self {
        let file = opts.dir().join("macro-includes.json");
        let entries = generated::read_cache(&file).unwrap_or_default();

        let mut context = DefaultHasher::new();
        // Changes to the search path or to its project directory entries can
        // change which file an include finds without modifying the old header.
        crate::cache::hash_scan_context(system.snapshot(), &mut context);
        easypp_core::layout::hash_directory_tree(Path::new("src"), &mut context);
        Self {
            file,
            context: context.finish(),
            toolchains: HashMap::new(),
            directories: HashMap::new(),
            entries,
            dirty: false,
        }
    }

    fn key(&mut self, args: &[String], paths: &CompilePaths) -> u64 {
        let mut key = DefaultHasher::new();
        self.context.hash(&mut key);
        args.hash(&mut key);
        easypp_core::toolchain::response_files(args).hash(&mut key);
        if let Some(stamp) = paths.forced_stamp() {
            stamp.hash(&mut key);
        }
        self.toolchains
            .entry(args[0].clone())
            .or_insert_with(|| process::program_identity(&args[0]))
            .hash(&mut key);
        for path in &paths.roots {
            self.directories
                .entry(path.clone())
                .or_insert_with_key(|path| process::file_stamp(Some(path)))
                .hash(&mut key);
        }
        key.finish()
    }

    fn save(&mut self) -> Result<(), String> {
        if self.dirty {
            self.entries.retain(|source, _| source.is_file());
            let content = generated::encode_cache(&self.file, &self.entries)
                .map_err(|error| error.to_string())?;
            generated::write_if_changed(&self.file, &content).map_err(|error| error.to_string())?;
            self.dirty = false;
        }
        Ok(())
    }
}
