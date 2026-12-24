//! Find which of several packages that share an include folder has the code of
//! a header. GLib, GObject and GIO install into one folder that only GLib's
//! package names, and so do the libraries of GStreamer.

use super::{Package, SysDep, System, archive_symbols};
use easypp_core::source::{include_target, include_tokens, mask_comments_and_literals};
use easypp_core::toolchain::host_platform;
use object::{Object, ReadCache};
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Headers such as <gst/gl/gl.h> only include others, up to this many levels.
const MAX_FORWARDS: usize = 4;

pub(super) type Names = Rc<HashSet<String>>;

impl System {
    /// The package whose library exports the names in a header found in `dir`,
    /// when that is not the package `found` for the folder.
    pub(super) fn package_with_functions(
        &self,
        include: &str,
        found: &Package,
        dir: &Path,
    ) -> Option<SysDep> {
        let mut names = self.names_of(include, dir);
        if names.is_empty() {
            return None;
        }
        let own = self.flags_of(&SysDep::Pkg(found.name.clone())).1;
        let own = super::declared_library_names(&own);
        let own = self.exported(&names, &own, &found.libs);
        names.retain(|name| !own.contains(name));
        let packages = &self.snapshot.packages;
        let dependents = self.dependents(&found.name);
        let canonical = fs::canonicalize(dir).ok();
        let mut best: Vec<_> = packages
            .iter()
            .filter(|package| {
                let folders = &package.include_dirs;
                if dependents.contains(package.name.as_str()) {
                    // gio-2.0 names only /usr/include, above the folder of GLib.
                    folders.is_empty() || folders.iter().any(|folder| dir.starts_with(folder))
                } else {
                    // Shiboken names Python's folder too, but has its own.
                    let own = |folder: &PathBuf| {
                        folder != dir
                            && folder
                                .file_name()
                                .and_then(|name| name.to_str())
                                .is_some_and(|name| {
                                    super::normalize(name) == super::normalize(&package.name)
                                })
                    };
                    folders.iter().any(|folder| folder == dir) && !folders.iter().any(own)
                }
            })
            .map(|package| {
                let exported = self.exported(&names, &package.declared_libraries, &package.libs);
                (exported.len(), package)
            })
            // Headers also mention functions of the libraries they build on, but
            // not of those that build on them. So the dependent wins a tie.
            .filter(|(count, _)| *count > 0 && *count >= own.len())
            .collect();
        best.sort_by(|(left_count, left), (right_count, right)| {
            right_count
                .cmp(left_count)
                .then_with(|| super::compare_header_matches(include, &(left, dir), &(right, dir)))
        });
        best.into_iter()
            .map(|(_, package)| &package.name)
            .find(|name| {
                // Symbolic links and relative prefixes give a folder several names.
                self.try_flags_for(name).is_ok_and(|(flags, _)| {
                    super::flag_dirs(&flags, "-I")
                        .any(|other| other == dir || fs::canonicalize(other).ok() == canonical)
                })
            })
            .map(|name| SysDep::Pkg(name.clone()))
    }

    /// Packages that require `name`, directly or through others.
    fn dependents<'a>(&'a self, name: &'a str) -> BTreeSet<&'a str> {
        let mut found = BTreeSet::from([name]);
        loop {
            let before = found.len();
            for package in &self.snapshot.packages {
                if package.requires.iter().any(|r| found.contains(r.as_str())) {
                    found.insert(&package.name);
                }
            }
            if found.len() == before {
                return found;
            }
        }
    }

    /// The names in a header, or in the headers it forwards to.
    fn names_of(&self, include: &str, dir: &Path) -> BTreeSet<String> {
        let mut level = vec![dir.join(include)];
        let mut seen: HashSet<_> = level.iter().cloned().collect();
        for _ in 0..MAX_FORWARDS {
            let mut names = BTreeSet::new();
            let mut next = Vec::new();
            for path in &level {
                let Ok(bytes) = fs::read(path) else { continue };
                let text = String::from_utf8_lossy(&bytes);
                let Some(found) = names_in(&text) else {
                    let tokens = include_tokens(&text, host_platform());
                    next.extend(tokens.iter().filter_map(|token| {
                        let (name, quoted) = include_target(token);
                        let beside = path.with_file_name(name);
                        let header = if quoted && beside.is_file() {
                            beside
                        } else {
                            dir.join(name)
                        };
                        (header.is_file() && seen.insert(header.clone())).then_some(header)
                    }));
                    continue;
                };
                names.extend(found);
            }
            if !names.is_empty() || next.is_empty() {
                return names;
            }
            level = next;
        }
        BTreeSet::new()
    }

    /// The names that these libraries export.
    fn exported(
        &self,
        names: &BTreeSet<String>,
        libraries: &[String],
        flags: &[String],
    ) -> BTreeSet<String> {
        let exports: Vec<_> = libraries
            .iter()
            .filter_map(|library| {
                super::flag_dirs(flags, "-L")
                    .chain(self.snapshot.lib_dirs.iter().map(PathBuf::as_path))
                    .find_map(|dir| super::library_file(dir, library))
            })
            .map(|path| self.exports(path))
            .collect();
        names
            .iter()
            .filter(|name| exports.iter().any(|exports| exports.contains(*name)))
            .cloned()
            .collect()
    }

    fn exports(&self, path: PathBuf) -> Names {
        self.exports
            .borrow_mut()
            .entry(path)
            .or_insert_with_key(|path| Rc::new(library_exports(path).unwrap_or_default()))
            .clone()
    }
}

fn library_exports(path: &Path) -> Option<HashSet<String>> {
    if let Some(names) = archive_symbols(path) {
        let names = names.split(|&byte| byte == 0);
        return Some(
            names
                .filter_map(|name| Some(std::str::from_utf8(name).ok()?.to_owned()))
                .collect(),
        );
    }
    let data = ReadCache::new(fs::File::open(path).ok()?);
    let file = object::File::parse(&data).ok()?;
    // Mach-O puts an underscore before the names of C.
    let prefix = if file.format() == object::BinaryFormat::MachO {
        "_"
    } else {
        ""
    };
    let exports = file.exports().ok()?;
    Some(
        exports
            .iter()
            .filter_map(|export| {
                std::str::from_utf8(export.name())
                    .ok()?
                    .strip_prefix(prefix)
            })
            .map(str::to_owned)
            .collect(),
    )
}

/// Every name in the code of a header, or None if it only includes others.
/// Reading names instead of declarations also finds functions inside macros,
/// as in `PNG_EXPORT (1, int, png_foo, (void));`. The definition of a macro
/// tends to use functions of other libraries.
fn names_in(text: &str) -> Option<BTreeSet<String>> {
    let code = mask_comments_and_literals(text).replace("\\\n", " ");
    let lines = || {
        code.lines()
            .filter(|line| !line.trim_start().starts_with('#'))
    };
    lines().any(|line| line.contains([';', '{'])).then(|| {
        lines()
            .flat_map(|line| line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_'))
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_names_in_a_header() {
        let header = r#"
#include <base.h>
/* commented (void); */
#define thing_unref(x) \
    base_unref (x);
EXPORT (1, int, thing_size, (void));
int CALL thing_new (const char *name);
"#;
        let names = names_in(header).unwrap();
        assert!(names.contains("thing_size") && names.contains("thing_new"));
        assert!(!names.contains("commented") && !names.contains("base_unref"));
        assert_eq!(names_in("#include <thing/a.h>\nG_BEGIN_DECLS\n"), None);
    }
}
