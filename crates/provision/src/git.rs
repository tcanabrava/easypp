//! Fetch a single Git revision without a Git installation. Local repositories
//! still need git-upload-pack.
use gix::protocol::transport::client::blocking_io::http;
use gix::remote::{Direction, fetch::Shallow};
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
        .configure_connection(|connection| {
            let remote = connection.remote();
            let Some(url) = remote.url(Direction::Fetch).map(|url| url.to_bstring()) else {
                return Ok(());
            };
            let repo = remote.repo();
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
        })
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
