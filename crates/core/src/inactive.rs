//! Finds headers that the current configuration never includes.
//!
//! The textual scan keeps an `#include` whose `#if` depends on a macro it does
//! not know, such as `HAVE_CUDA`. Where an unused package would become a
//! requirement, the compiler can tell which of these blocks are really on.

use crate::cond::Platform;
use crate::options::Options;
use crate::source::{
    Lang, OPENMP_PRAGMA, conditional_includes, include_target, include_tokens, is_header,
};
use crate::{depfile, parallel};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A file of the project, compiled by itself unless it is a header.
pub struct Unit {
    pub path: PathBuf,
    /// The library or program folder (or single file) that it belongs to.
    pub component: PathBuf,
    /// Project folders searched for its includes, in order.
    pub include_dirs: Vec<PathBuf>,
}

/// What one file includes, and whether an undecided `#if` surrounds it.
#[derive(Default)]
struct File {
    project: Vec<(PathBuf, bool)>,
    external: BTreeMap<String, bool>,
}

fn read(path: &Path, dirs: &[PathBuf], platform: Platform) -> File {
    let mut file = File::default();
    let Ok(bytes) = fs::read(path) else {
        return file;
    };
    let text = String::from_utf8_lossy(&bytes);
    let conditional = conditional_includes(&text, platform);
    for token in include_tokens(&text, platform) {
        if token == OPENMP_PRAGMA {
            file.external.insert(token, false);
            continue;
        }
        if token.starts_with('#') {
            continue;
        }
        let conditional = conditional.contains(&token);
        let (name, quoted) = include_target(&token);
        let header = path
            .parent()
            .filter(|_| quoted)
            .into_iter()
            .chain(dirs.iter().map(PathBuf::as_path))
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
            .and_then(|header| header.canonicalize().ok());
        match header {
            Some(header) => file.project.push((header, conditional)),
            None => *file.external.entry(name.to_owned()).or_insert(true) &= conditional,
        }
    }
    file
}

/// The headers from outside the project that no unit includes, although the
/// text of the project has them. `candidate` selects the headers that matter,
/// and `command` gives the compiler and flags for a unit whose text has the
/// given external headers.
pub fn headers(
    units: &[Unit],
    opts: &Options,
    candidate: impl Fn(&str) -> bool,
    command: impl Fn(&Unit, &BTreeSet<&str>) -> Vec<String>,
) -> BTreeSet<String> {
    let platform = opts.platform();
    let mut files: HashMap<(&[PathBuf], PathBuf), File> = HashMap::new();
    let mut reached = HashSet::new();
    let mut certain = BTreeSet::new();
    let mut undecided = BTreeSet::new();
    let mut probes = Vec::new();
    // A header that no source includes can still be part of a library's
    // interface. Nothing compiles it here, so its text decides.
    let (interfaces, sources): (Vec<_>, Vec<_>) =
        units.iter().partition(|unit| is_header(&unit.path));
    for unit in sources.into_iter().chain(interfaces) {
        let Ok(path) = unit.path.canonicalize() else {
            continue;
        };
        let interface = is_header(&unit.path);
        if interface && reached.contains(&path) {
            continue;
        }
        // Follow the includes that are surely active first, so that every
        // file is visited in the strongest way that reaches it.
        let mut visited = HashSet::from([path.clone()]);
        let mut pending = vec![path];
        let mut later = Vec::new();
        let mut external = BTreeMap::new();
        let mut conditional = false;
        loop {
            let Some(path) = pending.pop() else {
                conditional = true;
                pending.extend(
                    std::mem::take(&mut later)
                        .into_iter()
                        .filter(|path: &PathBuf| visited.insert(path.clone())),
                );
                if pending.is_empty() {
                    break;
                }
                continue;
            };
            let file = files
                .entry((&unit.include_dirs, path.clone()))
                .or_insert_with(|| read(&path, &unit.include_dirs, platform));
            for (name, maybe) in &file.external {
                *external.entry(name.clone()).or_insert(true) &= conditional || *maybe;
            }
            for (next, maybe) in &file.project {
                if *maybe && !conditional {
                    later.push(next.clone());
                } else if visited.insert(next.clone()) {
                    pending.push(next.clone());
                }
            }
        }
        reached.extend(visited);
        // nvcc has preprocessor passes of its own, so trust the text there.
        let trusted = interface || Lang::of(&unit.path) == Some(Lang::Cuda);
        let mut questions = BTreeSet::new();
        for (name, conditional) in &external {
            if trusted || !conditional || name == "omp.h" {
                certain.insert(name.clone());
            } else if candidate(name) {
                questions.insert(name.clone());
            }
        }
        if !questions.is_empty() {
            let names = external.keys().map(String::as_str).collect();
            probes.push((unit, command(unit, &names), questions.clone()));
            undecided.extend(questions);
        }
    }
    undecided.retain(|name| !certain.contains(name));
    probes.retain(|(_, _, questions)| !questions.is_disjoint(&undecided));
    let active = Mutex::new(BTreeSet::new());
    parallel::for_each(probes.into_iter(), opts.jobs, |(unit, args, questions)| {
        // One unit that includes a header is enough.
        if questions.is_subset(&active.lock().unwrap()) {
            return;
        }
        let output = opts
            .build_command(&args[0])
            .args(&args[1..])
            .args(["-M", "-MG", "-MT", "easypp", "-MF", "-"])
            .arg(&unit.path)
            .output();
        let paths = match output {
            Ok(output) if output.status.success() => {
                depfile::paths(&String::from_utf8_lossy(&output.stdout))
            }
            // Without an answer, keep what the text says.
            _ => questions.iter().map(PathBuf::from).collect(),
        };
        active.lock().unwrap().extend(
            questions
                .into_iter()
                .filter(|name| paths.iter().any(|path| path.ends_with(name))),
        );
    });
    let active = active.into_inner().unwrap();
    undecided.retain(|name| !active.contains(name));
    undecided
}
