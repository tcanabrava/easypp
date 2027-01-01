//! Materialize source dependencies before project and HPC discovery.
//! Only the project lock holder may publish a new copy.
use super::packages::Edit;
use crate::git;
use easypp_core::{
    generated,
    project_config::{self, MANAGED_SOURCES, SourceDependency, Sources},
    ui,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Error};
use std::path::{Path, PathBuf};

const RECORD: &str = ".easypp-source.json";
const JOURNAL: &str = ".pending.json";
const SCRATCH: &str = ".update-";

#[derive(Deserialize, Serialize, PartialEq)]
pub struct Record {
    source: SourceDependency,
    commit: Option<String>,
    sha256: String,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum Mode {
    Install,
    Check,
    // Inspection commands must leave interrupted updates for the next build.
    Inspect,
    // A worker must use the frozen copy even if the submitting checkout
    // has changed or isn't mounted on the compute node.
    Snapshot,
}

impl Mode {
    pub fn for_build(provision: bool) -> Self {
        if provision {
            Self::Install
        } else {
            Self::Check
        }
    }
}

const GIT_SETTINGS: [&str; 4] = [
    "protocol.allow=never",
    "protocol.https.allow=always",
    "protocol.file.allow=always",
    "gitoxide.credentials.terminalPrompt=false",
];

fn address(root: &Path, url: &str) -> io::Result<String> {
    if url.starts_with("https://") || url.starts_with("file://") {
        return Ok(url.to_owned());
    }
    root.join(url)
        .canonicalize()?
        .into_os_string()
        .into_string()
        .map_err(|_| Error::other("non-UTF-8 Git repository path"))
}

fn git_error(url: &str, error: &str) -> Error {
    // Hosts ask for a password instead of saying that a repository is missing.
    Error::other(if error.contains("obtain credentials") {
        format!(
            "git fetch failed: {url} asks for credentials that Git does not have. Check the URL: the repository may \
             not exist, or it is private"
        )
    } else {
        format!("git fetch failed: {error}")
    })
}

/// The tags of a repository, addressed as in `easypp.conf`.
pub(super) fn references(root: &Path, url: &str) -> io::Result<git::References> {
    let url = address(root, url)?;
    git::references(&url, &GIT_SETTINGS).map_err(|e| git_error(&url, &e))
}

fn checkout(root: &Path, dest: &Path, source: &SourceDependency) -> io::Result<String> {
    let url = address(root, source.git.as_deref().unwrap())?;
    let reference = match &source.tag {
        Some(tag) => format!("refs/tags/{tag}"),
        None => source.rev.clone().unwrap(),
    };
    git::checkout(&url, dest, &reference, &GIT_SETTINGS, |commit| {
        verify_commit(source, Some(commit)).map_err(|e| e.to_string())
    })
    .map_err(|e| git_error(&url, &e))
}

// The default mirrors easypp_core::source::thirdparty_files. A published
// copy is checked in full, including any unexpected files.
fn selected(source: Option<&SourceDependency>, name: &str, directory: bool) -> bool {
    match source {
        None => name != RECORD,
        Some(s) if s.files.is_empty() && s.build.is_some() => {
            !name.eq_ignore_ascii_case(".git") && name != RECORD
        }
        Some(s) if s.files.is_empty() => {
            !name.starts_with('.') && (!directory || matches!(name, "include" | "src" | "source"))
        }
        Some(s) => name == project_config::FILE || s.files.contains(name),
    }
}

fn unsupported(path: &Path) -> Error {
    Error::other(format!("unsupported dependency entry {}", path.display()))
}

type Tree = BTreeMap<PathBuf, Option<String>>;

// Resolve only names already recorded in the selected tree. Never open a
// path through an input link or create a symlink in the published copy.
fn link_target(link: &Path, target: &Path, files: &Tree) -> Option<PathBuf> {
    use std::path::Component;
    let mut path = link.parent()?.to_owned();
    for part in target.components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::CurDir => (),
            Component::ParentDir if files.get(&path) == Some(&None) => {
                path.pop();
            }
            _ => return None,
        }
    }
    Some(path)
}

fn expand_links(
    files: &mut Tree,
    mut links: BTreeMap<PathBuf, PathBuf>,
    copy: Option<&Path>,
) -> io::Result<()> {
    for (link, target) in &mut links {
        *target = link_target(link, target, files).ok_or_else(|| unsupported(link))?;
    }
    let mut directory_copies = BTreeSet::<PathBuf>::new();
    // Expand leaves first. Missing targets and cycles never become ready.
    while let Some((first, _)) = links.first_key_value() {
        let ready = links.iter().find(|(_, target)| {
            files.contains_key(*target) && !links.keys().any(|link| link.starts_with(target))
        });
        let Some((link, target)) = ready else {
            return Err(unsupported(first));
        };
        let link = link.clone();
        // Do not recursively multiply directory copies inside other copies.
        if files[target].is_none() {
            if directory_copies
                .iter()
                .any(|dir| dir != target && dir.starts_with(target))
            {
                return Err(unsupported(&link));
            }
            directory_copies.insert(link.clone());
        }
        let mut aliases = Tree::new();
        for (path, digest) in files
            .range(target.clone()..)
            .take_while(|(path, _)| path.starts_with(target))
        {
            let mut alias = link.clone();
            alias.extend(path.strip_prefix(target).unwrap());
            if let Some(dest) = copy {
                if digest.is_some() {
                    fs::copy(dest.join(path), dest.join(&alias))?;
                } else {
                    fs::create_dir(dest.join(&alias))?;
                }
            }
            aliases.insert(alias, digest.clone());
        }
        files.extend(aliases);
        links.remove(&link);
    }
    Ok(())
}

// Upstream builds can invoke scripts from the checkout or the installed
// prefix. Git distinguishes executable files even when their bytes match.
pub(super) fn plugin_file_digest(path: &Path) -> io::Result<String> {
    let digest = generated::digest(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(path)?.permissions().mode() & 0o111 != 0 {
            return Ok(format!("executable:{digest}"));
        }
    }
    Ok(digest)
}

enum Input<'a> {
    Checkout(&'a SourceDependency),
    Cached { plugin: bool },
}

fn tree(root: &Path, input: Input<'_>, copy: Option<&Path>) -> io::Result<String> {
    let (selection, plugin) = match input {
        Input::Checkout(source) => (Some(source), source.build.is_some()),
        Input::Cached { plugin } => (None, plugin),
    };
    let file_digest = if plugin {
        plugin_file_digest
    } else {
        generated::digest
    };
    let mut pending = vec![PathBuf::new()];
    let mut hashes = BTreeMap::new();
    let mut links = BTreeMap::new();
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(root.join(&dir))? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| Error::other("expected UTF-8 filenames"))?;
            let kind = entry.file_type()?;
            if dir.as_os_str().is_empty() && !selected(selection, &name, kind.is_dir()) {
                continue;
            }
            let path = dir.join(&name);
            // Resolve nested manifests ourselves. A library's own working cache
            // can contain stale or unrelated checkouts, even during an update.
            if selection.is_some() && path == Path::new(MANAGED_SOURCES) {
                continue;
            }
            if name.eq_ignore_ascii_case(".git") {
                return Err(unsupported(&path));
            }
            if kind.is_symlink() && selection.is_some() {
                links.insert(path, fs::read_link(entry.path())?);
                continue;
            }
            if !kind.is_dir() && !kind.is_file() {
                return Err(unsupported(&path));
            }
            if kind.is_dir() {
                if let Some(dest) = copy {
                    fs::create_dir(dest.join(&path))?;
                }
                hashes.insert(path.clone(), None);
                pending.push(path);
            } else {
                let input = entry.path();
                let digest = if let Some(dest) = copy {
                    let output = dest.join(&path);
                    fs::copy(input, &output)?;
                    file_digest(&output)?
                } else {
                    file_digest(&input)?
                };
                hashes.insert(path, Some(digest));
            }
        }
    }
    expand_links(&mut hashes, links, copy)?;
    if let Some(source) = selection {
        for file in &source.files {
            if !hashes.contains_key(Path::new(file)) {
                return Err(Error::other(format!("missing dependency input {file}")));
            }
        }
    }
    if !hashes.values().any(Option::is_some) {
        return Err(Error::other("no dependency files found"));
    }
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&hashes)?)
    ))
}

fn verify_commit(source: &SourceDependency, commit: Option<&str>) -> io::Result<()> {
    // A path override can retain a Git pin in the manifest, but it describes
    // a working tree and therefore has no resolved Git commit.
    match (source.path.as_ref(), commit) {
        (Some(_), None) => Ok(()),
        (None, Some(id)) if source.git.is_some() && project_config::is_commit_id(id) => {
            if let Some(rev) = &source.rev
                && !id.eq_ignore_ascii_case(rev)
            {
                return Err(Error::other(format!("expected commit {rev}, found {id}")));
            }
            Ok(())
        }
        _ => Err(Error::other("invalid commit for source dependency")),
    }
}

fn read_record(dest: &Path) -> io::Result<Record> {
    let record: Record = serde_json::from_str(&generated::read_text(&dest.join(RECORD))?)?;
    verify_commit(&record.source, record.commit.as_deref())?;
    Ok(record)
}

pub(super) fn plugin_source(dir: &Path) -> io::Result<String> {
    Ok(read_record(dir)?.sha256)
}

/// Build tools may write into their source tree. Never pass the verified
/// cache or a pending publication to a plugin.
pub(super) fn copy_for_plugin(dir: &Path, dest: &Path, expected: &str) -> io::Result<()> {
    fs::create_dir(dest)?;
    if tree(dir, Input::Cached { plugin: true }, Some(dest))? != expected {
        return Err(Error::other("dependency changed during plugin preparation"));
    }
    Ok(())
}

fn verified_copy(dest: &Path) -> io::Result<Record> {
    let saved = read_record(dest)
        .map_err(|e| Error::other(format!("cannot verify {}: {e}", dest.display())))?;
    let plugin = saved.source.build.is_some();
    if tree(dest, Input::Cached { plugin }, None)? != saved.sha256 {
        return Err(Error::other(format!(
            "modified dependency at {}. Move it aside and run easypp deps install",
            dest.display()
        )));
    }
    Ok(saved)
}

struct Update {
    scratch: tempfile::TempDir,
    name: String,
    pending: Pending,
}

fn prepare_one(
    root: &Path,
    name: &str,
    source: &SourceDependency,
    mode: Mode,
) -> io::Result<Option<Update>> {
    let cache = root.join(MANAGED_SOURCES);
    let dest = cache.join(name);
    let exists = generated::directory_exists(&dest)?;
    let local = source.path.as_ref().map(|p| root.join(p));
    if exists {
        let mut saved = verified_copy(&dest)?;
        // Changing plugin options never re-resolves a Git tag.
        saved.source.build_options.clone_from(&source.build_options);
        if &saved.source == source
            && (mode == Mode::Snapshot
                || match &local {
                    None => true,
                    Some(dir) => tree(dir, Input::Checkout(source), None)? == saved.sha256,
                })
        {
            return Ok(None);
        }
    }
    if mode != Mode::Install {
        return Err(Error::other(
            "source dependency missing or out of date. Run easypp deps install",
        ));
    }

    generated::ensure_ignored_directory(&cache)?;
    let scratch = tempfile::Builder::new()
        .prefix(SCRATCH)
        .tempdir_in(&cache)?;
    let stage = scratch.path().join("new");
    fs::create_dir(&stage)?;
    let mut commit = None;
    let repo;
    let input = if let Some(path) = local {
        ui::status("Copying", name);
        let path = path.canonicalize()?;
        if cache.starts_with(&path) || path.starts_with(&cache) {
            return Err(Error::other(
                "a dependency path cannot contain or be inside its cache",
            ));
        }
        path
    } else {
        ui::status("Fetching", name);
        repo = tempfile::tempdir_in(&cache)?;
        commit = Some(checkout(root, repo.path(), source)?);
        repo.path().to_owned()
    };
    let sha256 = tree(&input, Input::Checkout(source), Some(&stage))?;
    let record = Record {
        source: source.clone(),
        commit,
        sha256,
    };
    fs::write(stage.join(RECORD), serde_json::to_vec(&record)?)?;

    Ok(Some(Update {
        name: name.to_owned(),
        pending: Pending {
            scratch: scratch
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            record,
            existed: exists,
        },
        scratch,
    }))
}

#[derive(Deserialize, Serialize)]
struct Pending {
    scratch: String,
    record: Record,
    existed: bool,
}

// The optional key cannot be a library name. Old journals have only the
// flattened entries and always roll back.
#[derive(Deserialize, Serialize)]
struct Journal<T> {
    #[serde(rename = ".manifest", skip_serializing_if = "Option::is_none")]
    manifest: Option<String>,
    #[serde(flatten)]
    entries: BTreeMap<String, T>,
}

// The presence of new/ and old/ tells us which renames actually happened,
// even if an earlier rollback was itself interrupted. Validate the entire
// plan before moving anything. Never accept arbitrary paths from the journal.
fn recover(root: &Path, mode: Mode) -> io::Result<()> {
    let cache = root.join(MANAGED_SOURCES);
    let journal = cache.join(JOURNAL);
    let text = match generated::read_text(&journal) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if mode == Mode::Inspect {
        return Err(Error::other(
            "interrupted dependency update. Run easypp build to recover",
        ));
    }
    let pending: Journal<Pending> = serde_json::from_str(&text)?;
    // A kill after replacing easypp.conf but before unlinking the journal
    // must keep the graph matching the new pin.
    let mut committed = match pending.manifest {
        Some(expected) => super::packages::contents(&root.join(project_config::FILE))
            .map_err(Error::other)?
            .is_some_and(|text| format!("{:x}", Sha256::digest(text)) == expected),
        None => false,
    };
    let mut moves = Vec::new();
    let mut directories = BTreeSet::new();
    for (name, entry) in pending.entries {
        let scratch = cache.join(&entry.scratch);
        if !project_config::is_source_name(&name)
            || !entry
                .scratch
                .strip_prefix(SCRATCH)
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
            || !directories.insert(scratch.clone())
            || !generated::directory_exists(&scratch)?
        {
            return Err(Error::other("invalid dependency recovery path"));
        }
        let dest = cache.join(name);
        let new = scratch.join("new");
        let old = scratch.join("old");
        let installed = !generated::directory_exists(&new)?;
        committed &= installed;
        let current = if installed { &dest } else { &new };
        if !generated::directory_exists(current)? || verified_copy(current)? != entry.record {
            return Err(Error::other(format!(
                "unexpected dependency at {}",
                current.display()
            )));
        }
        let backup = generated::directory_exists(&old)?;
        if (installed || backup) && backup != entry.existed {
            return Err(Error::other(format!(
                "unexpected backup state for {}",
                dest.display()
            )));
        }
        if installed {
            moves.push((dest.clone(), new));
        }
        if backup {
            if !installed && generated::directory_exists(&dest)? {
                return Err(Error::other(format!(
                    "cannot restore over {}",
                    dest.display()
                )));
            }
            verified_copy(&old)?;
            moves.push((old, dest));
        }
    }
    if !committed {
        for (from, to) in moves {
            fs::rename(from, to)?;
        }
    }
    generated::remove_file(&journal)?;
    for scratch in directories {
        let _ = fs::remove_dir_all(scratch.join(if committed { "old" } else { "new" }));
        let _ = fs::remove_dir(scratch);
    }
    Ok(())
}

// A manifest replacement commits the new graph. Without an edit, removing
// the journal is the commit point.
fn publish(root: &Path, updates: Vec<Update>, edit: Option<Edit>) -> io::Result<bool> {
    let finish = |edit: Option<Edit>| edit.map_or(Ok(false), Edit::publish).map_err(Error::other);
    if updates.is_empty() {
        return finish(edit);
    }
    let cache = root.join(MANAGED_SOURCES);
    let journal = cache.join(JOURNAL);
    let pending = Journal {
        manifest: edit
            .as_ref()
            .and_then(Edit::replacement)
            .map(|text| format!("{:x}", Sha256::digest(text))),
        entries: updates
            .iter()
            .map(|u| (u.name.clone(), &u.pending))
            .collect(),
    };
    generated::publish_bytes(&journal, &serde_json::to_vec(&pending)?, false)?;
    let publish_all = || {
        for update in &updates {
            let scratch = update.scratch.path();
            let dest = cache.join(&update.name);
            if update.pending.existed {
                fs::rename(&dest, scratch.join("old"))?;
            }
            fs::rename(scratch.join("new"), dest)?;
        }
        // Keep the backups until the manifest has passed its concurrent-edit
        // check and been written successfully.
        let changed = finish(edit)?;
        generated::remove_file(&journal)?;
        Ok(changed)
    };
    publish_all().map_err(|error: Error| {
        for update in updates {
            let _ = update.scratch.keep();
        }
        if let Err(rollback) = recover(root, Mode::Install) {
            return Error::other(format!(
                "cannot publish dependencies: {error}. Cannot restore previous copies: {rollback}"
            ));
        }
        error
    })
}

pub(super) struct Staged<'a> {
    root: &'a Path,
    updates: Vec<Update>,
}

impl Staged<'_> {
    pub(super) fn path(&self, name: &str) -> Option<PathBuf> {
        self.updates
            .iter()
            .find(|update| update.name == name)
            .map(|update| update.scratch.path().join("new"))
    }

    pub(super) fn publish(self, edit: Option<Edit>) -> Result<bool, String> {
        publish(self.root, self.updates, edit).map_err(|e| e.to_string())
    }
}

pub fn prepare(
    root: &Path,
    sources: Sources<'_>,
    mode: Mode,
) -> Result<project_config::Configuration, String> {
    let (config, staged) = stage(root, sources, mode)?;
    staged.publish(None)?;
    Ok(config)
}

/// Resolve the new manifests without replacing working copies while a
/// package manager can still reject the proposed dependency graph.
pub(super) fn stage<'a>(
    root: &'a Path,
    sources: Sources<'_>,
    mode: Mode,
) -> Result<(project_config::Configuration, Staged<'a>), String> {
    let cache = root.join(MANAGED_SOURCES);
    if !sources.is_empty()
        && mode != Mode::Snapshot
        && generated::directory_exists(&cache).map_err(|e| e.to_string())?
    {
        recover(root, mode).map_err(|e| format!("cannot recover source dependencies: {e}"))?;
    }
    let mut pending = Vec::new();
    let config = sources.resolve(|name, source| {
        let update = prepare_one(root, name, source, mode).map_err(|e| {
            let location = source
                .path
                .as_ref()
                .map(|p| format!(" ({})", p.display()))
                .unwrap_or_default();
            format!("easypp.conf: dependencies.{name}{location}: {e}")
        })?;
        Ok(update.map(|update| {
            let stage = update.scratch.path().join("new");
            pending.push(update);
            stage
        }))
    })?;
    Ok((
        config,
        Staged {
            root,
            updates: pending,
        },
    ))
}

pub fn records(root: &Path) -> Result<BTreeMap<String, Record>, String> {
    project_config::read_with_libraries(root, true)?
        .dependencies
        .sources
        .into_iter()
        .map(|(name, source)| {
            let mut record = read_record(&root.join(MANAGED_SOURCES).join(&name))
                .map_err(|e| format!("cannot read source dependency {name}: {e}"))?;
            record.source.build_options = source.build_options;
            Ok((name, record))
        })
        .collect()
}

#[test]
fn failed_publish_restores_all_previous_copies() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("input");
    fs::create_dir(&input).unwrap();
    let source = SourceDependency {
        path: Some(input.clone()),
        git: None,
        tag: None,
        rev: None,
        files: BTreeSet::new(),
        build: None,
        build_options: Default::default(),
        with: Vec::new(),
    };
    let cache = root.path().join(MANAGED_SOURCES);
    let stage = |name| {
        prepare_one(root.path(), name, &source, Mode::Install)
            .unwrap()
            .unwrap()
    };
    fs::write(input.join("value"), "old").unwrap();
    publish(root.path(), vec![stage("existing")], None).unwrap();
    fs::write(input.join("value"), "new").unwrap();
    let mut broken = stage("broken");
    // Its previous directory is missing, so the final backup rename fails.
    broken.pending.existed = true;
    assert!(
        publish(
            root.path(),
            vec![stage("existing"), stage("fresh"), broken],
            None
        )
        .is_err()
    );
    assert!(!cache.join("fresh").exists());
    assert!(!cache.join(JOURNAL).exists());
    assert_eq!(
        fs::read_to_string(cache.join("existing/value")).unwrap(),
        "old"
    );
}

#[test]
fn recovery_after_manifest_replacement_keeps_the_committed_graph() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cache = root.join(MANAGED_SOURCES);
    let config = root.join(project_config::FILE);
    let input = root.join("input");
    fs::create_dir(&input).unwrap();
    fs::write(input.join("value"), "old").unwrap();
    fs::write(&config, "[dependencies]\nlib = {path='input'}\n").unwrap();
    prepare(root, Sources::new(root).unwrap(), Mode::Install).unwrap();

    fs::write(input.join("value"), "new").unwrap();
    let manifest = "[dependencies]\nlib = {path='input', files=['value']}\n";
    fs::write(&config, manifest).unwrap();
    let (_, mut staged) = stage(root, Sources::new(root).unwrap(), Mode::Install).unwrap();
    let update = staged.updates.pop().unwrap();
    let scratch = update.scratch.keep();
    let dest = cache.join("lib");
    let journal = Journal {
        manifest: Some(format!("{:x}", Sha256::digest(manifest))),
        entries: BTreeMap::from([(update.name, update.pending)]),
    };
    fs::write(cache.join(JOURNAL), serde_json::to_vec(&journal).unwrap()).unwrap();
    fs::rename(&dest, scratch.join("old")).unwrap();
    fs::rename(scratch.join("new"), &dest).unwrap();

    prepare(root, Sources::new(root).unwrap(), Mode::Check).unwrap();
    assert_eq!(fs::read_to_string(dest.join("value")).unwrap(), "new");
    assert!(!scratch.exists() && !cache.join(JOURNAL).exists());
}
