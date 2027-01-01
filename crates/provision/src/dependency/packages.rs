//! Translate simple package lists into the existing manifest-based workflows.
use super::{Kind, MANIFESTS, name};
use easypp_core::{
    options::Options,
    project_config::{Configuration, SourceDependency},
};
use std::collections::BTreeMap;
use std::path::Path;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value, value};

pub(super) fn select(
    config: &Configuration,
    target: Option<&easypp_core::cross::Target>,
) -> Result<Option<(Kind, Vec<String>)>, String> {
    let packages = match target {
        Some(target) => {
            let Some(group) = config.target.get(&target.triple) else {
                return Ok(None);
            };
            &group.packages
        }
        None => &config.dependencies.packages,
    };
    let Some((&kind, specs)) = packages.first_key_value() else {
        return Ok(None);
    };
    if packages.len() != 1 || kind == Kind::None || specs.is_empty() {
        return Err(
            "easypp.conf: declare one package provider with a nonempty list per target".into(),
        );
    }
    if kind == Kind::Mxe && target.is_none_or(|t| t.mxe.is_none()) {
        return Err("MXE requires a target such as --target x86_64-w64-mingw32.static".into());
    }
    let mut unique = BTreeMap::new();
    for spec in specs {
        let key = package_name(kind, spec)?;
        if let Some(previous) = unique.insert(key, spec)
            && previous != spec
        {
            return Err(format!(
                "conflicting {} packages: {previous} and {spec}",
                name(kind)
            ));
        }
    }
    Ok(Some((kind, unique.into_values().cloned().collect())))
}

pub(super) fn package_name(kind: Kind, spec: &str) -> Result<&str, String> {
    let invalid = || format!("invalid {} package specification {spec:?}", name(kind));
    if spec.chars().any(char::is_control) || spec.trim() != spec {
        return Err(invalid());
    }
    let key = match kind {
        Kind::Conan => {
            let (key, version) = spec.split_once('/').ok_or_else(invalid)?;
            if version.is_empty() {
                return Err(invalid());
            }
            key
        }
        Kind::Spack => spec.split(['@', '+', '~', '%', ' ', '^']).next().unwrap(),
        _ => spec,
    };
    valid_package_name(key).then_some(key).ok_or_else(invalid)
}

pub(super) fn valid_package_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.+".contains(&c))
}

pub(super) fn manifest(kind: Kind, specs: &[String]) -> (&'static str, String) {
    let contents = match kind {
        Kind::Conan => format!("[requires]\n{}\n", specs.join("\n")),
        Kind::Vcpkg => serde_json::json!({"dependencies": specs}).to_string(),
        // JSON arrays are valid YAML flow sequences, including quoted specs.
        Kind::Spack => format!(
            "spack:\n  specs: {}\n  view: true\n",
            serde_json::json!(specs)
        ),
        _ => unreachable!(),
    };
    (
        MANIFESTS.iter().find(|(k, _)| *k == kind).unwrap().1,
        contents,
    )
}

pub(super) fn check_manifest(
    root: &Path,
    config: &Configuration,
    kind: Kind,
) -> Result<(), String> {
    if config
        .dependency_manager
        .is_some_and(|selected| selected != kind)
    {
        return Err(
            "dependency_manager conflicts with the package list in [dependencies] of easypp.conf"
                .into(),
        );
    }
    for (provider, file) in MANIFESTS {
        if root.join(file).is_file() && (provider == kind || config.dependency_manager.is_none()) {
            return Err(format!(
                "use either {file} or the package list in [dependencies] of easypp.conf for this build"
            ));
        }
    }
    Ok(())
}

/// Only publish a requested edit after the provider has installed it.
pub(super) struct Edit {
    path: std::path::PathBuf,
    before: Option<String>,
    after: String,
}

pub(super) fn contents(path: &Path) -> Result<Option<String>, String> {
    match easypp_core::generated::read_text(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// The table at `scope`, which ends in `dependencies`.
fn dependencies<'a>(
    document: &'a mut DocumentMut,
    scope: &[&str],
) -> Result<&'a mut Table, String> {
    let mut table = document.as_table_mut();
    for &key in scope {
        table = table
            .entry(key)
            .or_insert_with(|| {
                let mut child = Table::new();
                child.set_implicit(key != "dependencies");
                Item::Table(child)
            })
            .as_table_mut()
            .ok_or_else(|| format!("use a table for {key} in easypp.conf"))?;
    }
    Ok(table)
}

impl Edit {
    fn open(root: &Path) -> Result<(Self, DocumentMut), String> {
        let path = root.join(easypp_core::project_config::FILE);
        let before = contents(&path)?;
        let document = before
            .as_deref()
            .unwrap_or("")
            .parse()
            .map_err(|e| format!("invalid easypp.conf: {e}"))?;
        let edit = Self {
            path,
            before,
            after: String::new(),
        };
        Ok((edit, document))
    }

    /// Declare a Git library, or change the version of a declared one.
    pub(super) fn source(
        root: &Path,
        name: &str,
        source: &SourceDependency,
    ) -> Result<Self, String> {
        let (mut edit, mut document) = Self::open(root)?;
        let entry = dependencies(&mut document, &["dependencies"])?
            .entry(name)
            .or_insert_with(|| value(InlineTable::new()))
            .as_table_like_mut()
            .ok_or_else(|| {
                format!(
                    "easypp.conf lists {name} packages. Give the library another name with --name"
                )
            })?;
        for (key, new) in [
            ("git", &source.git),
            ("tag", &source.tag),
            ("rev", &source.rev),
        ] {
            let Some(new) = new else {
                entry.remove(key);
                continue;
            };
            match entry.get_mut(key).and_then(Item::as_value_mut) {
                Some(old) if old.as_str() == Some(new) => (),
                // Keep comments and spacing.
                Some(old) => {
                    let decor = old.decor().clone();
                    *old = Value::from(new.as_str());
                    *old.decor_mut() = decor;
                }
                None => {
                    entry.insert(key, value(new.as_str()));
                }
            }
        }
        edit.after = document.to_string();
        Ok(edit)
    }

    pub(super) fn prepare(
        root: &Path,
        opts: &Options,
        config: &mut Configuration,
        kind: Kind,
        specs: &[String],
    ) -> Result<Self, String> {
        let (mut edit, mut document) = Self::open(root)?;
        let mut scope = Vec::new();
        let packages = match (&opts.cross, kind) {
            (Some(t), Kind::Mxe) if t.mxe.is_some() => {
                scope.extend(["target", t.triple.as_str()]);
                &mut config.target.entry(t.triple.clone()).or_default().packages
            }
            (_, Kind::Mxe) => {
                return Err(
                    "--mxe requires --target x86_64-w64-mingw32.static or another MXE target"
                        .into(),
                );
            }
            (Some(_), _) => return Err("only --mxe supports cross-target packages".into()),
            (None, _) => match opts.named_environment() {
                Some(name) => {
                    scope.extend(["environment", name]);
                    config
                        .environment
                        .get_mut(name)
                        .ok_or_else(|| format!("unknown environment {name:?}"))?
                        .packages
                        .get_or_insert_default()
                }
                None => &mut config.dependencies.packages,
            },
        };
        scope.push("dependencies");
        let key = name(kind).to_ascii_lowercase();
        let array = dependencies(&mut document, &scope)?
            .entry(&key)
            .or_insert_with(|| value(Array::new()))
            .as_array_mut()
            .ok_or_else(|| {
                format!(
                    "easypp.conf declares a source library named {key}. \
                     Rename it to list {} packages",
                    name(kind)
                )
            })?;
        let list = packages.entry(kind).or_default();
        if !array
            .iter()
            .map(|v| v.as_str())
            .eq(list.iter().map(|s| Some(s.as_str())))
        {
            return Err("easypp.conf changed while preparing deps add".into());
        }
        for spec in specs {
            let key = package_name(kind, spec)?;
            if let Some(i) = list
                .iter()
                .position(|old| package_name(kind, old) == Ok(key))
            {
                if list[i] != *spec {
                    array.replace(i, spec.as_str());
                    list[i] = spec.clone();
                }
            } else {
                array.push(spec.as_str());
                list.push(spec.clone());
            }
        }
        edit.after = document.to_string();
        Ok(edit)
    }

    pub(super) fn replacement(&self) -> Option<&str> {
        (self.before.as_ref() != Some(&self.after)).then_some(&self.after)
    }

    /// Whether the file changed.
    pub(super) fn publish(self) -> Result<bool, String> {
        if contents(&self.path)? != self.before {
            return Err("easypp.conf changed during installation. Retry deps add.".into());
        }
        if self.replacement().is_none() {
            return Ok(false);
        }
        easypp_core::generated::publish(&self.path, &self.after, self.before.is_some())
            .map_err(|e| format!("cannot update easypp.conf: {e}"))?;
        Ok(true)
    }
}
