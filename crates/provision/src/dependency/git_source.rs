//! Turn the URL given to `deps add --git` into a pinned declaration.
use super::sources;
use easypp_core::layout::{LIBS_DIR, THIRDPARTY_DIR};
use easypp_core::project_config::{
    self, Configuration, SourceDependency, validate_git_url, validate_source,
};
use std::path::Path;

pub struct Request {
    pub url: String,
    pub name: Option<String>,
    pub tag: Option<String>,
    pub rev: Option<String>,
}

impl Request {
    /// The name and declaration of the library. An already declared one keeps its other settings.
    pub(super) fn resolve(
        self,
        root: &Path,
        config: &Configuration,
    ) -> Result<(String, SourceDependency), String> {
        let url = full_url(&self.url);
        validate_git_url(&url).map_err(|e| format!("{}: {e}", self.url))?;
        let repository = repository_name(&url);
        let name = self.name.unwrap_or_else(|| repository.to_owned());
        if !project_config::is_source_name(&name) {
            return Err(format!(
                "{name:?} cannot be the name of a library. Choose one with --name"
            ));
        }
        for base in [LIBS_DIR, THIRDPARTY_DIR] {
            let dir = Path::new(base).join(&name);
            if !project_config::excluded(&config.exclude, &dir) && root.join(&dir).is_dir() {
                return Err(format!(
                    "{} already defines a library named {name}. Give the Git library another name with --name",
                    dir.display()
                ));
            }
        }
        let mut source = SourceDependency {
            git: Some(url.clone()),
            tag: self.tag,
            rev: self.rev,
            path: None,
            files: Default::default(),
            build: None,
            build_options: Default::default(),
            with: Vec::new(),
        };
        if let Some(old) = config.dependencies.sources.get(&name) {
            if old.path.is_some() {
                return Err(format!(
                    "easypp.conf uses a local path for {name}. Remove its path to use the Git repository"
                ));
            }
            if let Some(other) = &old.git
                && !same_repository(root, other, &url)
            {
                return Err(format!(
                    "easypp.conf already has {name} from {other}. Give this library another name with --name"
                ));
            }
            source.files = old.files.clone();
            source.build = old.build.clone();
            source.build_options = old.build_options.clone();
            source.with = old.with.clone();
        }
        if source.rev.is_none() {
            let references = sources::references(root, &url).map_err(|e| e.to_string())?;
            let tags = &references.tags;
            let newest = newest(tags.keys(), repository);
            let tag = match (source.tag, newest) {
                (Some(tag), _) => tag,
                (None, Some(tag)) => tag.to_owned(),
                (None, None) => return Err(no_release(&url, &references)),
            };
            source.rev = Some(tags.get(&tag).cloned().ok_or_else(|| {
                let newest = newest.map(|tag| format!(". Its newest release is {tag}"));
                format!("{url} has no tag {tag}{}", newest.unwrap_or_default())
            })?);
            source.tag = Some(tag);
        }
        validate_source(&name, &source)?;
        Ok((name, source))
    }
}

/// Accept addresses without `https://`, as people write them.
fn full_url(url: &str) -> String {
    let url = url.trim_end_matches('/');
    let host = url.split('/').next().unwrap_or("");
    if url.contains("://") || !host.contains('.') || host.starts_with('.') {
        url.to_owned()
    } else {
        format!("https://{url}")
    }
}

fn without_suffix(url: &str) -> &str {
    let url = url.trim_end_matches('/');
    url.strip_suffix(".git").unwrap_or(url)
}

fn repository_name(url: &str) -> &str {
    let url = without_suffix(url);
    url.rsplit(['/', '\\']).next().unwrap_or(url)
}

fn same_repository(root: &Path, a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if a.starts_with("https://") && b.starts_with("https://") {
        return without_suffix(a) == without_suffix(b);
    }
    // A working tree and a neighbouring bare repository can be unrelated.
    // Keep file URLs literal, including any URL escapes.
    if a.contains("://") || b.contains("://") {
        return false;
    }
    matches!((root.join(a).canonicalize(), root.join(b).canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn no_release(url: &str, references: &crate::git::References) -> String {
    if references.tags.is_empty() {
        let head = references
            .head
            .as_ref()
            .map(|commit| format!(", such as the newest one: --rev {commit}"));
        return format!(
            "{url} has no tags. Choose a commit{}",
            head.unwrap_or_else(|| " with --rev".into())
        );
    }
    let some: Vec<_> = references.tags.keys().rev().take(5).cloned().collect();
    format!(
        "easypp cannot tell which tag of {url} is the newest release. Choose one with --tag. It has {}",
        some.join(", ")
    )
}

/// Prefer the highest dotted version. Fall back to single numbers when
/// there are no dotted versions. Skip release candidates and unrelated tags.
fn newest<'a>(tags: impl Iterator<Item = &'a String>, repository: &str) -> Option<&'a str> {
    tags.filter_map(|tag| Some((version(tag, repository)?, tag.as_str())))
        // A single number can be a date or a moving tag.
        .max_by(|(a, _), (b, _)| (a.len() > 1, a).cmp(&(b.len() > 1, b)))
        .map(|(_, tag)| tag)
}

/// Reads `1.2.3`, `v1.2.3`, `release-1.2.3`, `version-1.2.3` and `<repository>-1.2.3`.
fn version(tag: &str, repository: &str) -> Option<Vec<u64>> {
    let number = [repository, "release", "version"]
        .into_iter()
        .find_map(|prefix| {
            tag.get(..prefix.len())
                .filter(|start| start.eq_ignore_ascii_case(prefix))?;
            tag[prefix.len()..].strip_prefix(['-', '_', '/'])
        })
        .unwrap_or(tag);
    let number = number.strip_prefix(['v', 'V']).unwrap_or(number);
    number
        .split('.')
        .map(|part| {
            part.bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| part.parse().ok())?
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_release_ignores_other_tags() {
        for (tags, expected) in [
            (&["v0.9.0", "v0.10.0", "v0.10.1-rc1"][..], Some("v0.10.0")),
            (&["1.2", "1.2.1", "nightly"], Some("1.2.1")),
            (&["release-2.30.0", "release-2.4.0"], Some("release-2.30.0")),
            (&["Demo-1.9", "demo-1.10", "other-9.0"], Some("demo-1.10")),
            (&["20230101", "v3", "v2.1.0"], Some("v2.1.0")),
            (&["v2", "v1.2.3"], Some("v1.2.3")),
            (&["v2", "v10"], Some("v10")),
            (&["v1.0-beta", "latest", "v", "1..2", "+1.0", "é"], None),
            (&["99999999999999999999.1"], None),
            (&[], None),
        ] {
            let tags: Vec<String> = tags.iter().map(|tag| tag.to_string()).collect();
            assert_eq!(newest(tags.iter(), "demo"), expected, "{tags:?}");
        }
    }

    #[test]
    fn repository_addresses_can_omit_the_scheme() {
        for (typed, url, name) in [
            ("gitlab.com/a/multi/", "https://gitlab.com/a/multi", "multi"),
            ("https://host/a/b.git", "https://host/a/b.git", "b"),
            ("../some/repo", "../some/repo", "repo"),
            ("/srv/repo.git", "/srv/repo.git", "repo"),
            ("file:///srv/repo", "file:///srv/repo", "repo"),
        ] {
            assert_eq!(full_url(typed), url);
            assert_eq!(repository_name(url), name);
            assert!(validate_git_url(url).is_ok(), "{url}");
        }
        for typed in [
            "git@github.com:a/b.git",
            "http://host/a",
            "ssh://host/a",
            "a/b",
            "fmt",
        ] {
            assert!(validate_git_url(&full_url(typed)).is_err(), "{typed}");
        }
        let root = Path::new(".");
        assert!(same_repository(
            root,
            "https://host/a.git",
            "https://host/a/"
        ));
        assert!(!same_repository(
            root,
            "file:///srv/repo",
            "file:///srv/repo.git"
        ));
    }
}
