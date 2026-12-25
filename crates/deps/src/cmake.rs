//! Imported targets of installed CMake packages, for libraries without
//! pkg-config metadata. Only literal properties are read. This never runs
//! CMake or interprets its language.

use crate::system::{Package, library_artifact_name};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Target {
    /// The package name for `find_package`.
    pub package: String,
    pub includes: Vec<String>,
    pub links: Vec<String>,
    pub definitions: Vec<String>,
    pub options: Vec<String>,
    pub location: Option<String>,
}

pub type Targets = BTreeMap<String, Target>;

impl Target {
    /// A property that only CMake itself can evaluate.
    pub fn expression(&self) -> Option<&str> {
        self.includes
            .iter()
            .chain(&self.links)
            .chain(&self.definitions)
            .chain(&self.location)
            .find(|value| value.contains('$'))
            .map(String::as_str)
    }

    /// Include folders that the compiler does not search by itself.
    fn own_folders(&self, compiler: &[PathBuf]) -> Vec<PathBuf> {
        self.includes
            .iter()
            .filter(|dir| !dir.contains('$'))
            .map(PathBuf::from)
            .filter(|dir| !compiler.contains(dir))
            .collect()
    }
}

/// A value that applies to one language only, `\$<\$<COMPILE_LANGUAGE:CXX>:NAME>`,
/// as if it applied to all. Sources of other languages ignore such macros.
fn without_language(value: &str) -> String {
    let plain = value.replace("\\$", "$");
    plain
        .strip_prefix("$<$<COMPILE_LANGUAGE:")
        .and_then(|rest| rest.strip_suffix('>')?.split_once(">:"))
        .map(|(_, name)| name)
        .filter(|name| !name.contains(['$', '<', '>']))
        .unwrap_or(value)
        .to_owned()
}

// Installed exports use one quoted, semicolon-separated property per line.
fn properties(text: &str, prefix: &Path, targets: &mut Targets) {
    for block in text.split("set_target_properties(").skip(1) {
        let Some((name, body)) = block.split_once(" PROPERTIES") else {
            continue;
        };
        let target = targets.entry(name.trim().to_string()).or_default();
        for line in body.lines().take_while(|line| line.trim() != ")") {
            let Some((key, value)) = line.trim().split_once(' ') else {
                continue;
            };
            let value = value
                .trim()
                .trim_matches('"')
                .replace("${_IMPORT_PREFIX}", &prefix.to_string_lossy());
            let values = || {
                value
                    .split(';')
                    .filter(|v| !v.is_empty())
                    .map(String::from)
                    .collect()
            };
            match key {
                "INTERFACE_INCLUDE_DIRECTORIES" => target.includes = values(),
                "INTERFACE_LINK_LIBRARIES" => target.links = values(),
                "INTERFACE_COMPILE_DEFINITIONS" => {
                    let definitions: Vec<String> = values();
                    target.definitions = definitions
                        .iter()
                        .map(|definition| without_language(definition))
                        .filter(|definition| !definition.is_empty())
                        .collect();
                }
                // Conditional options adjust warnings and exceptions per compiler.
                // The headers and the library work without them.
                "INTERFACE_COMPILE_OPTIONS" if !value.contains('$') => target.options = values(),
                k if k == "IMPORTED_LOCATION" || k.starts_with("IMPORTED_LOCATION_") => {
                    target.location = Some(value);
                }
                _ => {}
            }
        }
    }
}

/// /prefix/lib[/triplet]/cmake/Package: find the install prefix.
fn install_prefix(lib: &Path) -> &Path {
    let mut prefix = lib;
    while prefix
        .file_name()
        .is_some_and(|name| name != "lib" && name != "lib64")
    {
        let Some(parent) = prefix.parent() else { break };
        prefix = parent;
    }
    prefix.parent().unwrap_or(Path::new("/usr"))
}

/// The spelling `find_package` expects. A folder such as embree-4.4.1 adds a version.
fn package_name(folder: &str, files: &[PathBuf]) -> String {
    let mut names = files.iter().filter_map(|file| {
        let file = file.file_name()?.to_str()?;
        file.strip_suffix("Config.cmake")
            .or_else(|| file.strip_suffix("-config.cmake"))
    });
    let first = names.next();
    if first.is_some_and(|name| name != folder) && !names.any(|name| name == folder) {
        return first.unwrap().to_owned();
    }
    folder.to_owned()
}

/// Targets with include folders of their own, everything they link, and the
/// paths whose change makes this result stale.
pub(crate) fn installed(lib_dirs: &[PathBuf], compiler: &[PathBuf]) -> (Targets, Vec<PathBuf>) {
    let mut targets = Targets::new();
    let mut tracked = Vec::new();
    let mut files_of = BTreeMap::new();
    let mut visited = HashSet::new();
    for lib in lib_dirs {
        let lib = fs::canonicalize(lib).unwrap_or_else(|_| lib.clone());
        if !visited.insert(lib.clone()) {
            continue;
        }
        let root = lib.join("cmake");
        tracked.push(root.clone());
        let mut folders = entries(&root);
        folders.retain(|path| path.is_dir());
        for folder in folders {
            let Some(name) = folder.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let files = entries(&folder);
            let package = package_name(name, &files);
            tracked.push(folder.clone());
            let mut found = Targets::new();
            let mut read = Vec::new();
            for file in files {
                let exports = file
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.ends_with(".cmake") && name.to_ascii_lowercase().contains("targets")
                    });
                if exports && let Ok(text) = fs::read_to_string(&file) {
                    properties(&text, install_prefix(&lib), &mut found);
                    read.push(file);
                }
            }
            // pkg-config describes the modules of Qt 6. Qt 5 is not supported,
            // and its variant of a library can use the same target names.
            if found
                .values()
                .any(|target| target.links.iter().any(|link| link.starts_with("Qt5::")))
            {
                continue;
            }
            found.retain(|name, _| !name.starts_with("Qt6::"));
            for (name, mut target) in found {
                target.package.clone_from(&package);
                files_of.entry(name.clone()).or_insert(read.clone());
                targets.entry(name).or_insert(target);
            }
        }
    }

    let mut kept = BTreeSet::new();
    let mut pending: Vec<_> = targets
        .iter()
        .filter(|(_, target)| !target.own_folders(compiler).is_empty())
        .map(|(name, _)| name.clone())
        .collect();
    while let Some(name) = pending.pop() {
        if let Some(target) = targets.get(&name)
            && kept.insert(name)
        {
            pending.extend(target.links.iter().cloned());
        }
    }
    targets.retain(|name, _| kept.contains(name));
    let files: BTreeSet<_> = targets
        .keys()
        .filter_map(|name| files_of.remove(name))
        .flatten()
        .collect();
    tracked.extend(files);
    (targets, tracked)
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
}

/// Entries for the header lookup. Their flags are read when one is selected.
pub(crate) fn header_index(targets: &Targets, compiler: &[PathBuf]) -> Vec<Package> {
    targets
        .iter()
        .map(|(name, target)| Package {
            name: name.clone(),
            include_dirs: target.own_folders(compiler),
            declared_libraries: target
                .location
                .as_deref()
                .and_then(library_artifact_name)
                .map(str::to_owned)
                .into_iter()
                .collect(),
            ..Package::default()
        })
        .filter(|package| !package.include_dirs.is_empty())
        .collect()
}

/// The target and everything it links, including names of other packages.
pub(crate) fn closure<'a>(targets: &'a Targets, name: &'a str) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    let mut pending = vec![name];
    while let Some(name) = pending.pop() {
        if seen.insert(name)
            && let Some(target) = targets.get(name)
        {
            pending.extend(target.links.iter().map(String::as_str));
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_split_installed_exports_and_indented_closing_parenthesis() {
        let mut targets = Targets::new();
        properties(
            r#"set_target_properties(KF6::ConfigGui PROPERTIES
  IMPORTED_LOCATION_NOCONFIG "${_IMPORT_PREFIX}/lib/libKF6ConfigGui.so.6"
  )
"#,
            Path::new("/opt/kde"),
            &mut targets,
        );
        properties(
            r#"set_target_properties(KF6::ConfigGui PROPERTIES
  INTERFACE_INCLUDE_DIRECTORIES "${_IMPORT_PREFIX}/include/KF6/KConfig;${_IMPORT_PREFIX}/include/KF6/KConfigGui"
  INTERFACE_LINK_LIBRARIES "Qt6::Gui;KF6::ConfigCore"
)
"#,
            Path::new("/opt/kde"),
            &mut targets,
        );
        let t = &targets["KF6::ConfigGui"];
        assert_eq!(
            t.location.as_deref(),
            Some("/opt/kde/lib/libKF6ConfigGui.so.6")
        );
        assert_eq!(
            t.includes,
            [
                "/opt/kde/include/KF6/KConfig",
                "/opt/kde/include/KF6/KConfigGui"
            ]
        );
        assert_eq!(t.links, ["Qt6::Gui", "KF6::ConfigCore"]);
    }

    #[test]
    fn reads_definitions_for_one_language() {
        for (value, expected) in [
            ("\\$<\\$<COMPILE_LANGUAGE:CXX>:USES_PARTS>", "USES_PARTS"),
            ("$<$<COMPILE_LANGUAGE:C,CXX>:STEP=2>", "STEP=2"),
            ("$<$<COMPILE_LANGUAGE:CXX>:>", ""),
            ("PLAIN", "PLAIN"),
            ("$<$<CONFIG:Debug>:CHECKS>", "$<$<CONFIG:Debug>:CHECKS>"),
        ] {
            assert_eq!(without_language(value), expected);
        }
    }

    #[test]
    fn package_names_leave_out_the_version_of_the_folder() {
        let files = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        for (folder, configs, expected) in [
            ("embree-4.4.1", &["embree-config.cmake"][..], "embree"),
            ("KDSoap-qt6", &["KDSoap-qt6Config.cmake"], "KDSoap-qt6"),
            ("Both", &["AConfig.cmake", "BothConfig.cmake"], "Both"),
            ("None", &["NoneTargets.cmake"], "None"),
        ] {
            assert_eq!(package_name(folder, &files(configs)), expected);
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn keeps_only_targets_that_can_provide_a_header() {
        let dir = tempfile::tempdir().unwrap();
        let export = |folder: &str, targets: &[(&str, &str, &str)]| {
            let folder = dir.path().join("lib/cmake").join(folder);
            fs::create_dir_all(&folder).unwrap();
            let text: String = targets
                .iter()
                .map(|(name, include, link)| {
                    format!("set_target_properties({name} PROPERTIES\n  INTERFACE_INCLUDE_DIRECTORIES \"{include}\"\n  INTERFACE_LINK_LIBRARIES \"{link}\"\n)\n")
                })
                .collect();
            fs::write(folder.join("x-targets.cmake"), text).unwrap();
        };
        export("a", &[("A", "/sdk/a", "b::b"), ("Qt6::X", "/sdk/x", "")]);
        export("b", &[("b::b", "/usr/include", ""), ("c", "", "")]);
        export("old", &[("A", "/sdk/old", ""), ("O", "/o", "Qt5::Core")]);
        let compiler = [PathBuf::from("/usr/include")];
        let (targets, tracked) = installed(&[dir.path().join("lib")], &compiler);
        assert_eq!(targets.keys().collect::<Vec<_>>(), ["A", "b::b"]);
        assert_eq!(targets["A"].package, "a");
        // The three package folders, their parent and the two files read.
        assert_eq!(tracked.len(), 6);
        let index = header_index(&targets, &compiler);
        assert_eq!(index.len(), 1);
        assert_eq!(index[0].include_dirs, [Path::new("/sdk/a")]);
    }
}
