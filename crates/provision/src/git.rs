//! Fetch a single Git revision or list the tags without a Git installation. Local repositories
//! still need git-upload-pack.
use gix::bstr::{BStr, BString, ByteSlice};
use gix::protocol::transport::client::blocking_io::{Transport, http};
use gix::remote::{Direction, fetch::Shallow};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::{Arc, Mutex, atomic::AtomicBool};

/// Check out `revision` from `url` in the empty directory `dest`, passing the
/// resolved commit to `verify` before writing any files. Returns that commit.
pub fn checkout(
    url: &str,
    dest: &Path,
    revision: &str,
    config: &[&str],
    verify: impl FnOnce(&str) -> Result<(), String>,
) -> Result<String, String> {
    let interrupt = AtomicBool::new(false);
    let (mut checkout, _) = gix::prepare_clone(url, dest)
        .map_err(describe)?
        .with_in_memory_config_overrides(config.iter().copied())
        .with_shallow(Shallow::DepthAtRemote(NonZeroU32::MIN))
        .with_revision(Some(revision))
        .map_err(|e| e.to_string())?
        .configure_connection(configure)
        .fetch_then_checkout(gix::progress::Discard, &interrupt)
        .map_err(describe)?;
    let commit = checkout
        .repo()
        .head_commit()
        .map_err(describe)?
        .id
        .to_string();
    verify(&commit)?;
    let (_, outcome) = checkout
        .main_worktree(gix::progress::Discard, &interrupt)
        .map_err(describe)?;
    match outcome.errors.first() {
        Some(error) => Err(format!("cannot write {}: {}", error.path, error.error)),
        None => Ok(commit),
    }
}

/// The commits that a remote repository offers by name.
pub struct References {
    /// The tip of the default branch.
    pub head: Option<String>,
    pub tags: BTreeMap<String, String>,
}

/// List the tags of `url` without fetching any objects.
pub fn references(url: &str, config: &[&str]) -> Result<References, String> {
    // Gix needs a repository to read the Git configuration.
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let list = || -> gix::Result<_> {
        gix::init_bare(dir.path())?;
        let mut options = gix::open::Options::default_for_level(gix::sec::Trust::Full)
            .config_overrides(config.iter().copied());
        options.permissions.config.git_binary = true;
        let repo = gix::open_opts(dir.path(), options)?;
        let remote = repo
            .remote_at(url)?
            .with_refspecs(["HEAD", "refs/tags/*:refs/tags/*"], Direction::Fetch)?;
        let mut connection = remote.connect(Direction::Fetch)?;
        configure(&mut connection)?;
        let (map, _) = connection.ref_map(gix::progress::Discard, Default::default())?;
        Ok(map.remote_refs)
    };
    let mut result = References {
        head: None,
        tags: BTreeMap::new(),
    };
    for reference in list().map_err(describe)? {
        // An annotated tag has an object of its own besides the commit.
        let (name, object, commit) = reference.unpack();
        let Some(commit) = commit.or(object).map(|id| id.to_string()) else {
            continue;
        };
        match name.to_str() {
            Ok("HEAD") => result.head = Some(commit),
            Ok(name) => {
                if let Some(tag) = name.strip_prefix("refs/tags/") {
                    result.tags.insert(tag.to_owned(), commit);
                }
            }
            Err(_) => (),
        }
    }
    Ok(result)
}

fn configure<T: Transport>(connection: &mut gix::remote::Connection<'_, '_, '_, T>) -> gix::Result {
    let remote = connection.remote();
    let Some(url) = remote.url(Direction::Fetch).map(|url| url.to_bstring()) else {
        return Ok(());
    };
    let mut repo = remote.repo().clone();
    apply_url_settings(&mut repo, url.as_slice().into())?;
    let name = remote.name().map(|name| name.as_bstr());
    let Some(options) = repo.transport_options(url.as_slice(), name)? else {
        return Ok(());
    };
    if let Ok(mut options) = options.downcast::<http::Options>() {
        let proxy = repo.config_snapshot().string("http.proxy");
        options.backend = Some(Arc::new(Mutex::new(client_options(
            options.ssl_ca_info.clone(),
            proxy.map(|value| value.to_string()),
        ))));
        connection.set_transport_options(options);
    }
    Ok(())
}

// Gix ignores http.<url>.* settings. Repeat the ones that match `url` in a final
// [http] section, where they override the general settings.
fn apply_url_settings(repo: &mut gix::Repository, url: &BStr) -> gix::Result<()> {
    const GENERAL: Rank = (0, 0, false);
    // Variables such as GIT_SSL_CAINFO override every file.
    const VARIABLE: Rank = (usize::MAX, usize::MAX, true);
    let url = gix::url::parse(url)?;
    let mut config = repo.config_snapshot_mut();
    let mut settings: BTreeMap<String, (Rank, Vec<BString>)> = BTreeMap::new();
    for section in config.sections_by_name("http").into_iter().flatten() {
        let meta = section.meta();
        let rank = match section.header().subsection_name() {
            Some(pattern) => url_rank(pattern, &url),
            None if meta.source == gix::config::Source::EnvOverride => Some(VARIABLE),
            None => Some(GENERAL),
        };
        let Some(rank) = rank.filter(|_| meta.trust == gix::sec::Trust::Full) else {
            continue;
        };
        let names: BTreeSet<_> = section
            .value_names()
            .map(|name| name.to_ascii_lowercase())
            .collect();
        for name in names {
            let mut values = section.values(&name);
            let (best, known) = settings.entry(name.clone()).or_insert((rank, Vec::new()));
            if rank < *best {
                continue;
            }
            // Headers add up. An empty value drops the ones before it.
            if name == "extraheader" {
                known.append(&mut values);
            } else {
                *known = values;
            }
            *best = rank;
        }
    }
    settings.retain(|_, (rank, _)| *rank > GENERAL);
    let mut section = config.new_section("http", None)?;
    for (name, (_, values)) in &settings {
        if name == "extraheader" {
            section.push(name, Some("".into()))?;
        }
        for value in values {
            section.push(name, Some(value.as_ref()))?;
        }
    }
    config.commit()?;
    Ok(())
}

// Git prefers the longest host, then the longest path, then a matching user.
type Rank = (usize, usize, bool);

fn url_rank(pattern: &BStr, url: &gix::Url) -> Option<Rank> {
    let (scheme, rest) = pattern.to_str().ok()?.split_once("://")?;
    let pattern = format!("{}://{rest}", scheme.to_ascii_lowercase());
    let pattern = gix::url::parse(pattern.as_str()).ok()?;
    let (pattern_host, host) = (pattern.host()?, url.host()?);
    let mut labels = host.split('.');
    let same_host = pattern_host.split('.').all(|label| {
        labels
            .next()
            .is_some_and(|name| label == "*" || label == name)
    }) && labels.next().is_none();
    let path = pattern.path.strip_suffix(b"/").unwrap_or(&pattern.path);
    let rest = url.path.strip_prefix(path)?;
    (pattern.scheme == url.scheme
        && pattern.port_or_default() == url.port_or_default()
        && same_host
        && (rest.is_empty() || rest.starts_with(b"/"))
        && (pattern.user().is_none() || pattern.user() == url.user()))
    .then_some((pattern_host.len(), path.len(), pattern.user().is_some()))
}

// The reqwest transport does not apply http.sslCAInfo or http.proxy and stops
// waiting for a response after 30 seconds, unlike Git.
fn client_options(
    ca_info: Option<std::path::PathBuf>,
    proxy: Option<String>,
) -> http::reqwest::Options {
    http::reqwest::Options {
        configure_client: Some(Box::new(move |mut client| {
            client = client.timeout(None);
            if let Some(path) = &ca_info {
                let failed = |e: String| {
                    gix::error::message!("cannot use http.sslCAInfo {}: {e}", path.display())
                };
                let bundle = std::fs::read(path).map_err(|e| failed(e.to_string()))?;
                let certificates = reqwest::Certificate::from_pem_bundle(&bundle)
                    .map_err(|e| failed(e.to_string()))?;
                // Git for Windows configures its own bundle by default. Keep
                // certificates from the Windows store in that case.
                client = if cfg!(windows) {
                    client.tls_certs_merge(certificates)
                } else {
                    client.tls_certs_only(certificates)
                };
            }
            // Without this setting reqwest reads the proxy environment variables.
            // An empty value disables them.
            match proxy.as_deref() {
                None => {}
                Some("") => client = client.no_proxy(),
                Some(url) => {
                    let proxy = reqwest::Proxy::all(url)
                        .map_err(|e| gix::error::message!("cannot use http.proxy: {e}"))?;
                    client = client.proxy(proxy.no_proxy(reqwest::NoProxy::from_env()));
                }
            }
            Ok(client)
        })),
        configure_request: None,
    }
}

// The outer error only names the failed step, such as the transport handshake.
fn describe(error: gix::Error) -> String {
    let mut messages: Vec<String> = Vec::new();
    for source in error.iter_errors() {
        let message = source.to_string();
        if !messages.iter().any(|known| known.contains(&message)) {
            messages.push(message);
        }
    }
    messages.join(": ")
}
