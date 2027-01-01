//! Per-project cache in `build/easypp.db`, a Turso (SQLite-compatible) database.
//!
//! What is stored, and when it is thrown away:
//!
//! - the system snapshot (clang's search folders, the parsed pkg-config
//!   index): redone when its fingerprint changes, i.e. when clang, clang++
//!   or pkg-config is replaced, `PKG_CONFIG_PATH` changes, or any include,
//!   library or pkg-config folder or .pc file is modified;
//! - which system library each header maps to, and each package's flags:
//!   dropped together with the snapshot;
//! - the `#include` list of every project file: reused while the file's
//!   stamp and preprocessing conditions are unchanged.
//!
//! The first build of a project pays for detection and for writing the
//! database; later builds read it back in one pass. The cache is an
//! optimisation for discovery. The database also holds the CUDA architecture
//! chosen on the first build. `easypp clean` removes the database.

use easypp_core::{cond::Known, cross, generated, source::Lang, toolchain};
use easypp_deps::system::{Answers, Snapshot, System};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::future::Future;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use turso::{Connection, Database};

/// Both compiler probes inherit the environment and system header search paths.
pub(crate) fn hash_scan_context(snapshot: &Snapshot, key: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    snapshot.fingerprint().hash(key);
    let mut environment: Vec<_> = std::env::vars_os().collect();
    environment.sort_unstable();
    environment.hash(key);
}

/// Keep the three kinds of paths from one expansion of a compiler command.
#[derive(Default)]
pub(crate) struct CompilePaths {
    pub roots: Vec<PathBuf>,
    pub sysroots: Vec<PathBuf>,
    pub forced: Vec<PathBuf>,
}

impl CompilePaths {
    pub fn parse(args: &[String]) -> Self {
        let mut paths = Self::default();
        for (kind, path) in toolchain::compile_args(&toolchain::expanded_compile_flags(args)) {
            if kind.is_directory() {
                paths.roots.push(path.into());
            } else if kind == toolchain::Flag::Sysroot && !path.is_empty() {
                paths.sysroots.push(path.into());
            } else if kind.is_forced() {
                paths.forced.push(path.into());
            }
        }
        paths
    }

    /// Header probes without a known source language check both sets of paths.
    pub fn for_command(args: &[String], lang: Option<Lang>) -> Self {
        let mut paths = Self::parse(args);
        let variables: &[&str] = match lang {
            Some(Lang::C) => &["CPATH", "C_INCLUDE_PATH"],
            Some(Lang::Cpp) => &["CPATH", "CPLUS_INCLUDE_PATH"],
            _ => &["CPATH", "C_INCLUDE_PATH", "CPLUS_INCLUDE_PATH"],
        };
        for key in variables {
            if let Some(value) = std::env::var_os(key).filter(|paths| !paths.is_empty()) {
                paths
                    .roots
                    .extend(std::env::split_paths(&value).map(|path| {
                        if path.as_os_str().is_empty() {
                            PathBuf::from(".")
                        } else {
                            path
                        }
                    }));
            }
        }
        paths
    }

    /// A relative forced header is looked up in the working directory first.
    /// Track candidates below the search roots only when it is absent there.
    pub fn forced_paths(&self) -> impl Iterator<Item = PathBuf> {
        self.forced.iter().flat_map(|file| {
            let roots = if file.is_relative() && !file.is_file() {
                self.roots.as_slice()
            } else {
                &[]
            };
            std::iter::once(file.clone()).chain(roots.iter().map(move |root| root.join(file)))
        })
    }

    pub fn forced_stamp(&self) -> Option<u64> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        if self.forced.is_empty() {
            return None;
        }
        let mut hash = DefaultHasher::new();
        for path in self.forced_paths() {
            path.canonicalize().ok().hash(&mut hash);
        }
        Some(hash.finish())
    }
}

/// Search paths can be absent or dangling. Keep their observations separate
/// from mandatory depfile inputs, where either case requires a rebuild.
#[derive(Default)]
pub(crate) struct IncludeTimes(HashMap<PathBuf, HashMap<PathBuf, SearchTime>>);

#[derive(Clone, Copy)]
enum SearchTime {
    Known(SystemTime),
    Missing(SystemTime),
    Unknown,
}

impl SearchTime {
    fn extend(self, root: &Path, prefix: &Path) -> Self {
        fn observe(path: &Path) -> io::Result<SystemTime> {
            use easypp_core::process::{input_time, symlink_time};
            let entry = fs::symlink_metadata(path)?;
            if !entry.is_symlink() {
                return input_time(&entry);
            }
            let changed = symlink_time(path, &entry)?;
            match fs::metadata(path) {
                Ok(target) => Ok(changed.max(input_time(&target)?)),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(changed),
                Err(e) => Err(e),
            }
        }
        let Self::Known(previous) = self else {
            return self;
        };
        // Joining an empty prefix adds a slash, which follows a symlink root
        // before symlink_metadata can inspect the link itself.
        let candidate = if prefix.as_os_str().is_empty() {
            root.to_owned()
        } else {
            root.join(prefix)
        };
        match observe(&candidate) {
            Ok(time) => Self::Known(previous.max(time)),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                // Unix resolves each component before "..". Windows can
                // normalize it away. An empty root denotes the current directory.
                if cfg!(unix) && !candidate.as_os_str().is_empty() {
                    Self::Missing(previous)
                } else {
                    self
                }
            }
            Err(_) => Self::Unknown,
        }
    }
}

impl IncludeTimes {
    pub(crate) fn path_changed(&mut self, root: &Path, path: &Path, cutoff: SystemTime) -> bool {
        // Cache the newest timestamp from the search root through each prefix.
        // Translation units share these paths but have different build times.
        let paths = match self.0.get_mut(root) {
            Some(paths) => paths,
            None => self.0.entry(root.to_owned()).or_default(),
        };
        let mut missing = Vec::new();
        let mut newest = SearchTime::Known(UNIX_EPOCH);
        for prefix in path.ancestors() {
            if let Some(time) = paths.get(prefix) {
                newest = *time;
                break;
            }
            missing.push(prefix);
        }
        for prefix in missing.into_iter().rev() {
            newest = newest.extend(root, prefix);
            paths.insert(prefix.to_owned(), newest);
        }
        match newest {
            SearchTime::Known(t) | SearchTime::Missing(t) => t > cutoff,
            SearchTime::Unknown => true,
        }
    }
}

/// Whether two paths name the same directory entry. Generated moc files reach
/// their header through `../`, which works from every sibling folder. Two links
/// to one file stay different, because nested includes start at each link.
fn same_entry(left: &Path, right: &Path) -> bool {
    let folder = |path: &Path| path.parent()?.canonicalize().ok();
    left.file_name() == right.file_name()
        && folder(left).is_some_and(|left| folder(right) == Some(left))
}

/// A depfile records the selected file even when the include came from
/// a macro, a driver option or an SDK header. Check the same suffix in
/// other explicit search roots without walking their directory trees.
/// A quoted macro include can originate in any header in the depfile.
/// Check the candidate itself too: a dangling symlink becomes usable when
/// its target appears elsewhere, leaving every directory on the path unchanged.
pub(crate) fn shadowing_header<'a>(
    inputs: impl Iterator<Item = &'a Path> + Clone,
    roots: &'a [PathBuf],
    mut changed: impl FnMut(&Path, &Path) -> bool,
) -> Option<PathBuf> {
    if roots.is_empty() {
        return None;
    }
    // Compilers can drop a leading "./" in depfiles. Keep ".." intact
    // because it can traverse a symlink.
    fn without_dot(path: &Path) -> &Path {
        path.strip_prefix(".").unwrap_or(path)
    }
    let inputs = inputs.map(without_dot);
    // Repeated -I flags and quoted search directories can name the same root.
    let mut seen = HashSet::new();
    let mut search: Vec<_> = roots
        .iter()
        .map(PathBuf::as_path)
        .filter(|dir| seen.insert(*dir))
        .collect();
    let origins = search.len();
    search.extend(
        inputs
            .clone()
            .filter_map(Path::parent)
            .filter(|dir| seen.insert(*dir)),
    );
    for input in inputs.clone() {
        for &origin in &search[..origins] {
            let Ok(relative) = input.strip_prefix(without_dot(origin)) else {
                continue;
            };
            if !relative.is_relative() || relative.as_os_str().is_empty() {
                continue;
            }
            for &root in &search {
                if root == origin || !changed(root, relative) {
                    continue;
                }
                let candidate = root.join(relative);
                if candidate.is_file()
                    && !inputs.clone().any(|path| path == without_dot(&candidate))
                    && !same_entry(input, &candidate)
                {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

const SAVE_META: &str = "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)";

struct WakeCacheThread(thread::Thread);

impl Wake for WakeCacheThread {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// Turso can return Pending after advancing local I/O without issuing a wake.
/// Repoll after a short wait in that case, or immediately if the I/O wakes us.
fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let waker = Waker::from(Arc::new(WakeCacheThread(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(value) => return value,
            Poll::Pending => thread::park_timeout(Duration::from_millis(1)),
        }
    }
}

fn db_err(e: turso::Error) -> String {
    e.to_string()
}

// Read-only snapshot files can share a timestamp and size. Include the
// selected file identity in lexical, macro and module scans alike.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Stamp {
    pub(crate) modified: SystemTime,
    size: u64,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl Stamp {
    // Module scans also track the parent directories of reported headers.
    pub(crate) fn read(path: &Path) -> Option<Self> {
        Self::from_metadata(path, &path.metadata().ok()?)
    }

    pub(crate) fn from_metadata(path: &Path, metadata: &fs::Metadata) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(not(unix))]
        let _ = path;
        Some(Self {
            modified: easypp_core::process::input_time(metadata).ok()?,
            size: metadata.len(),
            #[cfg(unix)]
            identity: (
                generated::cache_device(path, metadata.dev()),
                metadata.ino(),
            ),
        })
    }
}

#[derive(Deserialize, Serialize)]
struct SourceScan {
    stamp: Stamp,
    known: Known,
    includes: Vec<String>,
    // A presence test affects freshness but does not introduce a dependency
    // for linking or package discovery.
    presence: Vec<String>,
}

/// `#include` lists of project files, keyed by canonical path.
#[derive(Default)]
pub struct IncludeIndex {
    entries: HashMap<PathBuf, SourceScan>,
    changed: HashSet<PathBuf>,
    seen: HashSet<PathBuf>,
}

// The sources table stores native paths in a TEXT column. Keep UTF-8 paths
// readable and hex-encode the others, including any that start with the marker.
const HEX_PATH: &str = "hex:";

fn encode_path(path: &Path) -> String {
    match path.to_str() {
        Some(text) if !text.starts_with(HEX_PATH) => text.to_owned(),
        _ => {
            let bytes = path.as_os_str().as_encoded_bytes();
            let mut text = String::with_capacity(HEX_PATH.len() + 2 * bytes.len());
            text.push_str(HEX_PATH);
            for byte in bytes {
                text.push_str(&format!("{byte:02x}"));
            }
            text
        }
    }
}

#[cfg(unix)]
fn decode_path(text: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let Some(hex) = text.strip_prefix(HEX_PATH) else {
        return Some(PathBuf::from(text));
    };
    if hex.len() % 2 != 0 {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| {
            hex.get(i..i + 2)
                .and_then(|byte| u8::from_str_radix(byte, 16).ok())
        })
        .collect::<Option<Vec<_>>>()?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&bytes)))
}

/// The index has the includes of the header that uic generates for a form.
fn is_form(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "ui")
}

impl IncludeIndex {
    pub(crate) fn presence_tests(&self, path: &Path) -> &[String] {
        self.entries.get(path).map_or(&[], |scan| &scan.presence)
    }

    /// Depfiles already track included files, so watch their nested directories
    /// for shadowing. For __has_include the file itself may be absent from
    /// the depfile even when it exists.
    pub(crate) fn include_watch_paths(
        &self,
        root: &Path,
    ) -> HashMap<PathBuf, Vec<(PathBuf, bool)>> {
        let mut paths = HashMap::new();
        for key in &self.seen {
            let Some(scan) = self.entries.get(key) else {
                continue;
            };
            let mut watched = Vec::new();
            for token in &scan.includes {
                let (name, quoted) = easypp_core::source::include_target(token);
                if let Some(parent) = Path::new(name).parent()
                    && !parent.as_os_str().is_empty()
                    && parent.is_relative()
                {
                    watched.push((parent.to_owned(), quoted));
                }
            }
            for token in &scan.presence {
                let (name, quoted) = easypp_core::source::include_target(token);
                if Path::new(name).is_relative() {
                    watched.push((PathBuf::from(name), quoted));
                }
            }
            if !watched.is_empty() {
                watched.sort_unstable();
                watched.dedup();
                paths.insert(key.strip_prefix(root).unwrap_or(key).to_owned(), watched);
            }
        }
        paths
    }

    /// The includes of `path`, from the index if the file is unchanged.
    pub fn includes(
        &mut self,
        path: &Path,
        known: &Known,
        cross: Option<&cross::Target>,
    ) -> Vec<String> {
        let key = path.to_path_buf();
        let Some(stamp) = Stamp::read(path) else {
            return Vec::new();
        };
        self.seen.insert(key.clone());

        if let Some(scan) = self.entries.get(&key)
            && scan.stamp == stamp
            && scan.known == *known
        {
            return scan.includes.clone();
        }
        let text = if is_form(path) {
            easypp_deps::codegen::form_header(path, cross)
        } else {
            fs::read(path)
                .ok()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        };
        let Some(text) = text else {
            return Vec::new();
        };
        let includes = easypp_core::source::include_tokens(&text, known);
        let scan = SourceScan {
            stamp,
            known: known.clone(),
            includes: includes.clone(),
            presence: easypp_core::source::include_presence_tests(&text),
        };
        self.entries.insert(key.clone(), scan);
        self.changed.insert(key);
        includes
    }
}

// A child spawned by another thread can hold a copy of the descriptor
// until exec. Release the lock when the database closes even in that window.
struct CacheLock(File);

impl Drop for CacheLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub struct Cache {
    conn: Connection,
    _db: Database,
    // Drop after both the connection and the database.
    _lock: CacheLock,
    /// The stored snapshot and its fingerprint, as loaded.
    stored: Option<(u64, Snapshot)>,
    answers: Answers,
    index: IncludeIndex,
    /// Set when this project needs a fresh system snapshot.
    redetected: bool,
}

impl Cache {
    /// Opens (or creates) `build_dir/easypp.db`.
    #[cfg(windows)]
    pub fn open(_: &Path) -> Result<Cache, String> {
        Err("the persistent discovery cache is unavailable on Windows".into())
    }

    #[cfg(unix)]
    pub fn open(build_dir: &Path) -> Result<Cache, String> {
        use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};
        use rustix::io::Errno;

        let directory = easypp_core::generated::open_directory(build_dir, true)
            .map_err(|e| format!("cannot open cache directory {}: {e}", build_dir.display()))?;
        // One easypp at a time per project; a second one just runs uncached.
        let lock_path = build_dir.join("easypp.lock");
        let lock = openat(
            &directory,
            "easypp.lock",
            OFlags::CREATE | OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::from_raw_mode(0o600),
        )
        .map(File::from)
        .map_err(|e| format!("cannot open cache lock {}: {e}", lock_path.display()))?;
        if !lock.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err(format!(
                "cache lock {} must be a regular file",
                lock_path.display()
            ));
        }
        lock.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => "another easypp is using this project's cache".into(),
            fs::TryLockError::Error(e) => format!("cannot lock {}: {e}", lock_path.display()),
        })?;
        let lock = CacheLock(lock);

        for name in ["easypp.db", "easypp.db-wal", "easypp.db-shm"] {
            match statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat)
                    if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
                        && stat.st_nlink == 1 => {}
                Err(Errno::NOENT) => {}
                Ok(_) => {
                    return Err(format!(
                        "{} must be a regular, unlinked cache file",
                        build_dir.join(name).display()
                    ));
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        let path = build_dir.join("easypp.db");
        match Cache::open_db(&path, lock) {
            Ok(cache) => Ok(cache),
            Err((e, lock)) => {
                // Unreadable or from an incompatible version: start over once.
                remove_db_files(&path);
                Cache::open_db(&path, lock).map_err(|(again, _)| format!("{e}; then: {again}"))
            }
        }
    }

    #[cfg(unix)]
    fn open_db(path: &Path, lock: CacheLock) -> Result<Cache, (String, CacheLock)> {
        let db = match block_on(turso::Builder::new_local(&path.to_string_lossy()).build()) {
            Ok(db) => db,
            Err(e) => return Err((db_err(e), lock)),
        };
        let conn = match db.connect() {
            Ok(c) => c,
            Err(e) => return Err((db_err(e), lock)),
        };
        let mut cache = Cache {
            conn,
            _db: db,
            _lock: lock,
            stored: None,
            answers: Answers::default(),
            index: IncludeIndex::default(),
            redetected: false,
        };
        match cache.load() {
            Ok(()) => Ok(cache),
            Err(e) => Err((e, cache._lock)),
        }
    }

    #[cfg(any(unix, test))]
    fn exec(&self, sql: &str) -> Result<(), String> {
        block_on(self.conn.execute_batch(sql)).map_err(db_err)
    }

    fn meta(&self, key: &str) -> Result<Option<String>, String> {
        block_on(async {
            let mut rows = self
                .conn
                .query("SELECT value FROM meta WHERE key = ?1", [key])
                .await?;
            rows.next().await?.map(|row| row.get(0)).transpose()
        })
        .map_err(db_err)
    }

    #[cfg(unix)]
    fn load(&mut self) -> Result<(), String> {
        // Bump when the tables or the saved source-scan results change.
        const SCHEMA_VERSION: &str = "28"; // Refresh cached system header providers.

        self.exec("CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")?;
        if self.meta("schema")?.as_deref() != Some(SCHEMA_VERSION) {
            // Keep CUDA configuration across upgrades. The other tables from
            // schema 10 are superseded by the snapshot and answers records.
            self.exec(&format!(
                "BEGIN;
                 DROP TABLE IF EXISTS toolchain;
                 DROP TABLE IF EXISTS packages;
                 DROP TABLE IF EXISTS headers;
                 DROP TABLE IF EXISTS pkg_flags;
                 DROP TABLE IF EXISTS sources;
                 CREATE TABLE sources (path TEXT PRIMARY KEY, includes TEXT NOT NULL);
                 DELETE FROM meta WHERE key IN ('snapshot', 'answers');
                 INSERT OR REPLACE INTO meta VALUES ('schema', '{SCHEMA_VERSION}');
                 COMMIT;"
            ))?;
            return Ok(());
        }

        // Snapshot and answers each change as a unit. Source scans are
        // independent, so keep one row per file for incremental updates.
        self.stored = self
            .meta("snapshot")?
            .and_then(|json| generated::decode_cache("snapshot", &json));
        // Header answers refer to packages in this particular toolchain.
        if let Some((fingerprint, _)) = &self.stored {
            self.answers = self
                .meta("answers")?
                .and_then(|json| generated::decode_cache(("answers", fingerprint), &json))
                .unwrap_or_default();
        }
        block_on(async {
            let mut rows = self
                .conn
                .query("SELECT path, includes FROM sources", ())
                .await?;
            while let Some(row) = rows.next().await? {
                let key: String = row.get(0)?;
                if let Some(path) = decode_path(&key)
                    && let Some(scan) = generated::decode_cache(&key, &row.get::<String>(1)?)
                {
                    self.index.entries.insert(path, scan);
                }
            }
            Ok(())
        })
        .map_err(db_err)
    }

    /// Something else that is worth keeping, checked by the caller.
    pub(crate) fn record<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        generated::decode_cache(key, &self.meta(key).ok()??)
    }

    pub(crate) fn save_record(&self, key: &str, value: &impl Serialize) -> Result<(), String> {
        let json = generated::encode_cache(key, value).map_err(|e| e.to_string())?;
        block_on(self.conn.execute(SAVE_META, [key, &json])).map_err(db_err)?;
        Ok(())
    }

    pub fn cuda_architecture(&self) -> Result<Option<String>, String> {
        self.meta("cuda_architecture")
    }

    pub fn save_cuda_architecture(&self, architecture: &str) -> Result<(), String> {
        block_on(
            self.conn
                .execute(SAVE_META, ["cuda_architecture", architecture]),
        )
        .map_err(db_err)?;
        Ok(())
    }

    /// True if this run had to ask the compiler and pkg-config again.
    pub fn redetected(&self) -> bool {
        self.redetected
    }

    /// The system description: from the cache when its fingerprint still
    /// matches, otherwise detected again.
    pub fn system(&mut self, cross: Option<&cross::Target>) -> System {
        if let Some((fingerprint, snapshot)) = &self.stored
            && snapshot.fingerprint() == *fingerprint
        {
            let (headers, flags) = self.answers.clone();
            return System::new(snapshot.clone(), headers, flags);
        }
        self.redetected = true;
        self.stored = None;
        self.answers = Answers::default();
        cross.map_or_else(System::detect_cached_host, |target| {
            System::detect(Some(target))
        })
    }

    /// Call this after [`Self::system`]: an update of Qt can change what uic writes.
    pub fn take_index(&mut self) -> IncludeIndex {
        let mut index = std::mem::take(&mut self.index);
        if self.redetected {
            index.entries.retain(|path, _| !is_form(path));
        }
        index
    }

    /// Writes back what this run learned, in one transaction. Does nothing
    /// (and touches no file) when nothing changed.
    pub fn save(&mut self, system: &System, index: IncludeIndex) -> Result<(), String> {
        let answers = system.answers();
        let mut removed = index
            .entries
            .keys()
            .filter(|p| !index.seen.contains(*p))
            .peekable();
        if !self.redetected
            && answers == self.answers
            && index.changed.is_empty()
            && removed.peek().is_none()
        {
            return Ok(());
        }
        block_on(async {
            let tx = self.conn.transaction().await?;
            if self.redetected || answers != self.answers {
                let fingerprint = if let Some((fingerprint, _)) = &self.stored {
                    *fingerprint
                } else {
                    let snapshot = system.snapshot();
                    let fingerprint = snapshot.fingerprint();
                    let json = generated::encode_cache("snapshot", &(fingerprint, snapshot))?;
                    tx.execute(SAVE_META, ["snapshot", &json]).await?;
                    fingerprint
                };
                let json = generated::encode_cache(("answers", fingerprint), &answers)?;
                tx.execute(SAVE_META, ["answers", &json]).await?;
            }
            let mut upsert = tx
                .prepare("INSERT OR REPLACE INTO sources VALUES (?1, ?2)")
                .await?;
            for path in &index.changed {
                let key = encode_path(path);
                let record = generated::encode_cache(&key, &index.entries[path])?;
                upsert.execute((key, record)).await?;
            }
            let mut delete = tx.prepare("DELETE FROM sources WHERE path = ?1").await?;
            for path in removed {
                delete.execute([encode_path(path)]).await?;
            }
            tx.commit().await?;
            Ok::<_, Box<dyn std::error::Error>>(())
        })
        .map_err(|e| e.to_string())?;
        self.answers = answers;
        Ok(())
    }
}

#[cfg(unix)]
fn remove_db_files(path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        let _ = fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cache_wait_repolls_local_io_that_does_not_wake() {
        let mut polls = 0;
        let result = block_on(std::future::poll_fn(|_| {
            polls += 1;
            if polls == 3 {
                Poll::Ready("done")
            } else {
                Poll::Pending
            }
        }));
        assert_eq!(result, "done");
        assert_eq!(polls, 3);
    }

    #[test]
    fn shadow_checks_visit_each_search_directory_once_per_suffix() {
        let inputs = [Path::new("sdk/value.h"), Path::new("local/main.c")];
        let roots = ["sdk", "local", "sdk", "local"].map(PathBuf::from);
        let mut probes = Vec::new();
        let shadow = shadowing_header(inputs.into_iter(), &roots, |root, path| {
            probes.push(root.join(path));
            false
        });
        assert_eq!(shadow, None);
        assert_eq!(
            probes,
            [Path::new("local/value.h"), Path::new("sdk/main.c")]
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn cached_header_search_times_respect_each_compile_start() {
        let dir = tempfile::tempdir().unwrap();
        let mut times = IncludeTimes::default();
        let root = dir.path();
        let path = Path::new("missing/pkg/header.h");
        let after = SystemTime::now() + Duration::from_secs(2);
        assert!(!times.path_changed(root, path, after));
        assert!(times.path_changed(root, path, UNIX_EPOCH));
        assert!(!times.path_changed(root, path, after));
    }

    #[test]
    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn a_dangling_search_root_retains_its_own_timestamp() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("link");
        std::os::unix::fs::symlink("missing", &root).unwrap();
        let mut times = IncludeTimes::default();
        assert!(times.path_changed(&root, Path::new("pkg/header.h"), UNIX_EPOCH));
    }

    #[test]
    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn another_spelling_of_the_selected_header_does_not_shadow_it() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for folder in ["gen/one", "gen/two", "src", "other/inner", "other/src"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        fs::write(root.join("src/a.h"), "").unwrap();
        let input = root.join("gen/one/../../src/a.h");
        let roots = [root.join("gen/one"), root.join("gen/two")];
        let shadow = || shadowing_header(std::iter::once(input.as_path()), &roots, |_, _| true);
        assert_eq!(shadow(), None);
        // The same path through a link leads to another folder.
        fs::remove_dir(&roots[1]).unwrap();
        symlink(root.join("other/inner"), &roots[1]).unwrap();
        assert_eq!(shadow(), None);
        fs::create_dir_all(root.join("other/inner/deep")).unwrap();
        fs::remove_file(&roots[1]).unwrap();
        symlink(root.join("other/inner/deep"), &roots[1]).unwrap();
        fs::write(root.join("other/src/a.h"), "").unwrap();
        assert_eq!(shadow(), Some(roots[1].join("../../src/a.h")));
        // A link to the header can change what its own includes find.
        fs::remove_file(root.join("other/src/a.h")).unwrap();
        symlink(root.join("src/a.h"), root.join("other/src/a.h")).unwrap();
        assert!(shadow().is_some());
    }

    #[test]
    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn refuses_linked_cache_paths_without_changing_their_targets() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let build = dir.path().join("build");
        fs::create_dir(&build).unwrap();
        let sentinel = dir.path().join("notes");
        fs::write(&sentinel, "keep").unwrap();
        for name in ["easypp.lock", "easypp.db"] {
            let link = build.join(name);
            symlink(&sentinel, &link).unwrap();
            assert!(Cache::open(&build).is_err());
            assert_eq!(fs::read_to_string(&sentinel).unwrap(), "keep");
            fs::remove_file(link).unwrap();
        }
        let alias = dir.path().join("alias");
        symlink(&build, &alias).unwrap();
        assert!(Cache::open(&alias).is_err());
    }

    use super::*;
    use easypp_deps::system::{Package, SysDep};

    #[test]
    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "opens a Turso database on the host filesystem")]
    fn a_duplicate_descriptor_does_not_keep_a_closed_cache_busy() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        // Model another thread spawning a child between fork and exec.
        let inherited = cache._lock.0.try_clone().unwrap();
        assert!(Cache::open(dir.path()).is_err());
        drop(cache);
        let reopened = Cache::open(dir.path()).unwrap();
        drop(inherited);
        assert!(Cache::open(dir.path()).is_err());
        drop(reopened);
    }

    #[test]
    #[cfg_attr(miri, ignore = "opens a Turso database on the host filesystem")]
    fn damaged_records_are_misses_even_if_the_json_still_parses() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("main.c");
        fs::write(&source, "#include <demo.h>").unwrap();
        let mut index = IncludeIndex::default();
        index.includes(&source, &easypp_core::cond::Platform::Linux.into(), None);
        let snapshot = Snapshot {
            packages: vec![Package {
                name: "demo".into(),
                include_dirs: vec![],
                cflags: vec![],
                libs: vec![],
                declared_libraries: vec![],
                ..Package::default()
            }],
            ..Default::default()
        };
        let headers = HashMap::from([("demo.h".into(), Some(SysDep::Pkg("demo".into())))]);
        let system = System::new(snapshot, headers, HashMap::new());
        {
            let mut cache = Cache::open(dir.path()).unwrap();
            cache.redetected = true;
            cache.save(&system, index).unwrap();
            cache.save_cuda_architecture("sm_70").unwrap();
            cache
                .exec(
                    "UPDATE sources SET includes = replace(includes, 'demo.h', 'gone.h');
                 UPDATE meta SET value = replace(value, 'demo\"', 'gone\"') WHERE key = 'answers';",
                )
                .unwrap();
        }
        let mut cache = Cache::open(dir.path()).unwrap();
        assert!(cache.stored.is_some());
        assert!(cache.answers.0.is_empty());
        assert!(cache.take_index().entries.is_empty());
        assert_eq!(cache.cuda_architecture().unwrap().as_deref(), Some("sm_70"));
    }

    #[test]
    #[cfg_attr(miri, ignore = "opens a Turso database on the host filesystem")]
    fn answers_from_an_older_snapshot_are_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let old = Snapshot {
            include_dirs: vec![dir.path().join("old-sdk")],
            ..Default::default()
        };
        let headers = HashMap::from([("stdio.h".into(), None)]);
        let system = System::new(old, headers, HashMap::new());
        {
            let mut cache = Cache::open(dir.path()).unwrap();
            cache.redetected = true;
            cache.save(&system, IncludeIndex::default()).unwrap();
            let answers = cache.meta("answers").unwrap().unwrap();
            let current = System::new(Snapshot::default(), HashMap::new(), HashMap::new());
            cache.save(&current, IncludeIndex::default()).unwrap();
            block_on(cache.conn.execute(SAVE_META, ["answers", &answers])).unwrap();
        }
        let cache = Cache::open(dir.path()).unwrap();
        assert!(cache.stored.is_some());
        assert!(cache.answers.0.is_empty());
    }

    #[test]
    #[cfg_attr(miri, ignore = "opens a Turso database on the host filesystem")]
    fn round_trips_a_snapshot_and_answers() {
        let dir = tempfile::tempdir().unwrap();

        let snapshot = Snapshot {
            include_dirs: vec!["/nonexistent/include".into()],
            builtin_dirs: vec![],
            lib_dirs: vec!["/nonexistent/lib".into()],
            default_lib_dirs: vec!["/nonexistent/lib".into()],
            default_libraries: Vec::new(),
            pc_dirs: vec!["/nonexistent/pc".into()],
            target_tools: vec!["/nonexistent/cross-pkg-config".into()],
            packages: vec![Package {
                name: "it's".into(),
                include_dirs: vec!["/x/y".into()],
                cflags: vec!["-I/x/y".into(), "-DA=1".into()],
                libs: vec!["-lfoo".into()],
                declared_libraries: vec!["foo".into()],
                ..Package::default()
            }],
            cmake_targets: [("KF6::ConfigGui".into(), Default::default())].into(),
            cmake_paths: vec!["/nonexistent/cmake".into()],
            pkg_config: true,
        };
        let mut headers = HashMap::new();
        headers.insert(
            "foo.h".to_string(),
            Some(SysDep::Lib {
                name: "foo".into(),
                include_dir: None,
                dir: Some("/opt/lib".into()),
            }),
        );
        headers.insert("stdio.h".to_string(), None);
        let flags = HashMap::from([(
            "it's".into(),
            (
                vec!["-DLINE=a\nb".into(), String::new()],
                vec!["-lfoo".into()],
            ),
        )]);
        let system = System::new(snapshot.clone(), headers.clone(), flags.clone());

        {
            let mut cache = Cache::open(dir.path()).unwrap();
            cache.redetected = true;
            cache.save(&system, IncludeIndex::default()).unwrap();
        }
        let mut cache = Cache::open(dir.path()).unwrap();
        let (fingerprint, stored) = cache.stored.clone().unwrap();
        assert_eq!(stored, snapshot);
        assert_eq!(fingerprint, snapshot.fingerprint());
        let loaded = cache.system(None);
        assert!(!cache.redetected());
        assert_eq!(loaded.answers(), (headers, flags));
    }

    #[test]
    #[cfg_attr(miri, ignore = "opens a Turso database on the host filesystem")]
    fn clears_obsolete_scan_results_without_losing_cuda_configuration() {
        let dir = tempfile::tempdir().unwrap();
        {
            let cache = Cache::open(dir.path()).unwrap();
            cache
                .exec(
                    "UPDATE meta SET value = '26' WHERE key = 'schema';
                     DROP TABLE sources;
                     CREATE TABLE sources (path TEXT PRIMARY KEY, mtime INTEGER NOT NULL,
                         size INTEGER NOT NULL, includes TEXT NOT NULL);
                     INSERT INTO sources VALUES ('src/probe.cpp', 1, 1, 'mpi.h');",
                )
                .unwrap();
            cache.save_cuda_architecture("sm_70").unwrap();
        }
        let mut cache = Cache::open(dir.path()).unwrap();
        assert!(cache.take_index().entries.is_empty());
        assert_eq!(cache.cuda_architecture().unwrap().as_deref(), Some("sm_70"));
    }
}
