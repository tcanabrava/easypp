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

/// Fewer functions than this may be common names, such as DllRegisterServer.
const MIN_FUNCTIONS: usize = 3;

/// A library that exports a function has this prefix before its name.
const IMPORT: &[u8] = b"__imp_";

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
        let mut names = self.names_of(include, dir, names_in);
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
                    super::package_include_dirs(&flags)
                        .any(|other| other == dir || fs::canonicalize(other).ok() == canonical)
                })
            })
            .map(|name| SysDep::Pkg(name.clone()))
    }

    /// The import library with the functions of a header that comes with a
    /// Windows compiler: <winsock2.h> needs ws2_32. Neither the header nor a
    /// package says so, but the import libraries list what each DLL exports.
    pub(super) fn windows_library(&self, include: &str, dir: &Path) -> Option<SysDep> {
        if self.snapshot.default_libraries.is_empty() {
            return None;
        }
        let names = self.names_of(include, dir, functions_in);
        let linked = self.exported(&names, &self.snapshot.default_libraries, &[]);
        // <stdio.h> and <windows.h> work without another library. Their other
        // functions are macros, or belong to the libraries of several headers.
        if names.len() - linked.len() < MIN_FUNCTIONS || linked.len() * 20 > names.len() {
            return None;
        }
        let names: HashSet<&[u8]> = names.difference(&linked).map(String::as_bytes).collect();
        let mut found: Vec<_> = self
            .import_libraries
            .get_or_init(|| import_libraries(&self.snapshot.default_lib_dirs))
            .iter()
            .filter_map(|library| {
                let mut size = 0;
                let mut count = 0;
                for symbol in library.symbols.split(|&byte| byte == 0) {
                    size += 1;
                    let function = symbol.strip_prefix(IMPORT);
                    count += usize::from(function.is_some_and(|name| names.contains(name)));
                }
                (count >= MIN_FUNCTIONS).then_some((count, size, library))
            })
            .collect();
        // Some libraries, such as mincore, collect the functions of many others.
        let most = found.iter().map(|(count, ..)| *count).max()?;
        found.retain(|(count, ..)| count * 2 >= most);
        found.sort_by(|a, b| (a.1, &a.2.name).cmp(&(b.1, &b.2.name)));
        let (.., library) = found
            .iter()
            .find(|(.., library)| imports_dll(&library.path))?;
        Some(self.library(&library.name, library.path.parent()?, dir))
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
    fn names_of(
        &self,
        include: &str,
        dir: &Path,
        names_in: fn(&str) -> Option<BTreeSet<String>>,
    ) -> BTreeSet<String> {
        let mut level = vec![dir.join(include)];
        let mut seen: HashSet<_> = level.iter().cloned().collect();
        for _ in 0..MAX_FORWARDS {
            let mut names = BTreeSet::new();
            let mut next = Vec::new();
            for path in &level {
                let Ok(bytes) = fs::read(path) else { continue };
                let text = String::from_utf8_lossy(&bytes);
                let Some(found) = names_in(&text) else {
                    let tokens = include_tokens(&text, &host_platform().into());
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
                super::library_search_dirs(flags)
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

/// A static archive in a library folder of a Windows compiler.
pub(super) struct ImportLibrary {
    name: String,
    path: PathBuf,
    /// The null-terminated names in its index.
    symbols: Vec<u8>,
}

fn import_libraries(dirs: &[PathBuf]) -> Vec<ImportLibrary> {
    dirs.iter()
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flat_map(|entries| entries.flatten())
        .filter_map(|entry| {
            let file = entry.file_name();
            let name = file.to_str()?.strip_prefix("lib")?.strip_suffix(".a")?;
            let path = entry.path();
            Some(ImportLibrary {
                name: name.strip_suffix(".dll").unwrap_or(name).to_owned(),
                symbols: archive_symbols(&path)?,
                path,
            })
        })
        .collect()
}

/// Whether programs linked to this import library need a DLL. Those of drivers
/// need the kernel itself, ntoskrnl.exe, and no program can start with it.
fn imports_dll(path: &Path) -> bool {
    fs::read(path).is_ok_and(|data| {
        data.windows(4)
            .any(|bytes| bytes.eq_ignore_ascii_case(b".dll"))
    })
}

/// The lines of code in a header, or None if it only includes others. The
/// definition of a macro tends to use functions of other libraries.
fn code_in(text: &str) -> Option<Vec<String>> {
    let code = mask_comments_and_literals(text).replace("\\\n", " ");
    let lines: Vec<_> = code
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        // extern "C" {, whose literal is masked.
        .filter(|line| !line.split_whitespace().eq(["extern", "@", "{"]))
        .map(str::to_owned)
        .collect();
    let declares = lines.iter().any(|line| line.contains([';', '{']));
    declares.then_some(lines)
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Every name in the code of a header, or None if it only includes others.
/// Reading names instead of declarations also finds functions inside macros,
/// as in `PNG_EXPORT (1, int, png_foo, (void));`.
fn names_in(text: &str) -> Option<BTreeSet<String>> {
    let lines = code_in(text)?;
    let names = lines
        .iter()
        .flat_map(|line| line.split(|c| !is_name(c)))
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    Some(names.collect())
}

/// The names before a parenthesis, or None if the header only includes others.
fn functions_in(text: &str) -> Option<BTreeSet<String>> {
    let lines = code_in(text)?;
    let names = lines
        .iter()
        .flat_map(|line| line.match_indices('(').map(|(at, _)| line[..at].trim_end()))
        .filter_map(|before| before.rsplit(|c| !is_name(c)).next())
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    Some(names.collect())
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
        let forwards = "#ifdef __cplusplus\nextern \"C\" {\n#endif\n#include <a.h>\n}\n";
        assert_eq!(names_in(forwards), None);
        assert_eq!(
            functions_in(header).unwrap(),
            ["EXPORT", "thing_new"].map(str::to_owned).into()
        );
    }

    /// An archive with only an index, and the name of the file it imports.
    fn import_library(path: PathBuf, names: &[&str], file: &str) {
        let count = u32::try_from(names.len()).unwrap();
        let mut index = count.to_be_bytes().to_vec();
        index.resize(4 + names.len() * 4, 0);
        for name in names {
            index.extend_from_slice(name.as_bytes());
            index.push(0);
        }
        let mut data = format!("!<arch>\n{:<48}{:<10}`\n", "/", index.len()).into_bytes();
        data.extend(index);
        data.extend_from_slice(file.as_bytes());
        fs::write(path, data).unwrap();
    }

    #[test]
    fn windows_headers_select_the_library_that_exports_their_functions() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let sockets = [
            "__imp_WSAStartup",
            "__imp_socket",
            "__imp_connect",
            "__imp_send",
        ];
        let library = |name: &str, names: &[&str], file: &str| {
            import_library(root.join(format!("lib{name}.a")), names, file);
        };
        library("msvcrt", &["puts", "__imp_puts"], "msvcrt.dll");
        library("ws2_32", &sockets, "WS2_32.dll");
        library("old_socket", &sockets[..1], "OLD.dll");
        let many: Vec<_> = sockets
            .into_iter()
            .chain(["__imp_NtOpen", "__imp_NtRead", "__imp_NtClose"])
            .collect();
        library("collection", &many, "collection.dll");
        library("kernel", &many[4..], "ntoskrnl.exe");
        let write = |name: &str, text: &str| fs::write(root.join(name), text).unwrap();
        write(
            "sock.h",
            "extern int CALL WSAStartup(int);\nint socket (void);\nint connect(int);\nint send(int);\n",
        );
        write(
            "all.h",
            "#ifdef __cplusplus\nextern \"C\" {\n#endif\n#include <sock.h>\n}\n",
        );
        write(
            "io.h",
            "int puts(int);\nint a(int);\nint b(int);\nint c(int);\n",
        );
        write(
            "native.h",
            "int NtOpen(int);\nint NtRead(int);\nint NtClose(int);\n",
        );
        write("com.h", "int WSAStartup(int);\nint x(int);\nint y(int);\n");
        write(
            "types.h",
            "typedef int socket;\ntypedef int send;\ntypedef int connect;\n",
        );

        let mut snapshot = super::super::Snapshot {
            include_dirs: vec![root.to_owned()],
            lib_dirs: vec![root.to_owned()],
            default_lib_dirs: vec![root.to_owned()],
            default_libraries: vec!["msvcrt".into()],
            ..Default::default()
        };
        let system = System::new(snapshot.clone(), Default::default(), Default::default());
        let found = |include: &str| match system.resolve(include) {
            Some(SysDep::Lib { name, dir, .. }) => {
                assert_eq!(dir, None);
                Some(name)
            }
            None => None,
            other => panic!("{include}: {other:?}"),
        };
        assert_eq!(found("sock.h").as_deref(), Some("ws2_32"));
        assert_eq!(found("all.h").as_deref(), Some("ws2_32"));
        assert_eq!(found("native.h").as_deref(), Some("collection"));
        for include in ["io.h", "com.h", "types.h"] {
            assert_eq!(found(include), None, "{include}");
        }

        // Other systems do not split their C library like this.
        snapshot.default_libraries.clear();
        let system = System::new(snapshot, Default::default(), Default::default());
        assert_eq!(system.resolve("sock.h"), None);
    }
}
