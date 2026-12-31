//! Source classification and lightweight scanning for project conventions.

use crate::cond::{Conditions, Known};
use crate::layout::{
    ExecutableSelection, LIBS_DIR, NameFilter, THIRDPARTY_DIR, sorted_entries, walk,
};
use crate::options::Options;
use crate::project_config::{Configuration, SourcePattern, excluded};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Lang {
    C,
    Cpp,
    Cuda,
    Hip,
}

impl Lang {
    /// Language by extension. Use `Options::language` for a selected build.
    pub fn of(path: &Path) -> Option<Lang> {
        Self::classify(path, &[])
    }

    pub(crate) fn classify(path: &Path, cuda_sources: &[SourcePattern]) -> Option<Lang> {
        match path.extension()?.to_str()? {
            "c" => return Some(Lang::C),
            "hip" => return Some(Lang::Hip),
            "cu" => return Some(Lang::Cuda),
            "cppm" | "ixx" | "ccm" | "cxxm" => return Some(Lang::Cpp),
            "cpp" | "cc" | "cxx" | "c++" | "CPP" | "C" => (),
            _ if Self::unrecognized_cpp(path) => (),
            _ => return None,
        }
        if cuda_sources.iter().any(|rule| rule.matches(path)) {
            Some(Lang::Cuda)
        } else {
            Some(Lang::Cpp)
        }
    }

    /// Whether GCC and CMake need to be told that the file is C++.
    pub fn unrecognized_cpp(path: &Path) -> bool {
        path.extension()
            .is_some_and(|ext| ext == "CC" || ext == "CXX" || ext == "C++")
    }
}

/// What `include_tokens()` reports for an include operand that needs macro expansion.
pub const MACRO_INCLUDE: &str = "#include macro";

/// What `include_tokens()` reports for a file that defines `main()`.
pub const DEFINES_MAIN: &str = "#defines main";

/// `int main(`, `int main (void)` or GNU style `main (` on its own line.
fn defines_main(line: &str) -> bool {
    let line = line.trim_start();
    let line = line.strip_prefix("int").map_or(line, str::trim_start);
    line.strip_prefix("main")
        .is_some_and(|rest| rest.trim_start().starts_with('('))
}

pub const OPENMP_PRAGMA: &str = "#pragma omp";

/// What `include_tokens()` reports for a file that declares a Qt meta-object.
pub const MOC_MARKER: &str = "#qt moc";
/// Lines that make a file need moc.
pub fn needs_moc(line: &str) -> bool {
    let line = line.trim_start();
    ["Q_OBJECT", "Q_GADGET", "Q_NAMESPACE"]
        .iter()
        .any(|m| line.starts_with(m))
}

pub(crate) fn directive(line: &str) -> Option<&str> {
    line.trim_start().strip_prefix('#').map(str::trim_start)
}

pub(crate) fn after_keyword<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(keyword)?;
    (!rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')).then(|| rest.trim_start())
}

/// Drop the byte-order mark that some editors write and compilers skip.
pub fn without_byte_order_mark(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

fn directive_text(text: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    let text = without_byte_order_mark(text);
    let text = if text.contains("\\\n") || text.contains("\\\r\n") {
        Cow::Owned(text.replace("\\\r\n", "").replace("\\\n", ""))
    } else {
        Cow::Borrowed(text)
    };
    if text.contains("/*") || text.contains("R\"") || text.contains("__has_include") {
        Cow::Owned(mask_source(&text, true))
    } else {
        text
    }
}

/// Literal operands of __has_include affect freshness even if no header is opened.
/// Keep these separate from includes so they never imply a link dependency.
pub fn include_presence_tests(text: &str) -> Vec<String> {
    if !text.contains("__has_include") {
        return Vec::new();
    }
    presence_operands(&directive_text(text))
        .flatten()
        .map(str::to_owned)
        .collect()
}

/// A macro operand could expand to any watched path.
pub fn may_test_header(text: &str, path: &Path) -> bool {
    presence_operands(&directive_text(text))
        .any(|token| token.is_none_or(|t| Path::new(include_target(t).0) == path))
}

fn presence_operands(text: &str) -> impl Iterator<Item = Option<&str>> {
    text.lines()
        .filter_map(directive)
        .flat_map(|line| line.split("__has_include").skip(1))
        .filter_map(|rest| rest.trim_start().strip_prefix('('))
        .map(|operand| {
            let operand = operand.trim_start();
            let end = match operand.as_bytes().first()? {
                b'"' => '"',
                b'<' => '>',
                _ => return None,
            };
            let (name, tail) = operand[1..].split_once(end)?;
            tail.trim_start()
                .starts_with(')')
                .then_some(&operand[..1 + name.len()])
        })
}

/// Extracts the targets of `#include "..."` and `#include <...>` lines,
/// skipping blocks that are certainly off with these `known` macros (`#ifdef _WIN32`,
/// `#if 0`; see [`crate::cond`]). Also reports, once per file each: a
/// `#pragma omp` line as [`OPENMP_PRAGMA`], a Q_OBJECT-style line as
/// [`MOC_MARKER`], and `#include MACRO` as [`MACRO_INCLUDE`].
///
/// Keep the opening delimiter so cached scans retain the include search mode.
pub fn include_tokens(text: &str, known: &Known) -> Vec<String> {
    scan_includes(text, known).0
}

/// The part of `include_tokens()` that directives decide. The code after the
/// last directive of a file does not matter, which saves most of the work.
pub fn included_tokens(text: &str, known: &Known) -> Vec<String> {
    let Some(last) = text.rfind('#') else {
        return Vec::new();
    };
    let mut end = last;
    for line in text[last..].split_inclusive('\n') {
        end += line.len();
        if !line.trim_end_matches(['\r', '\n']).ends_with('\\') {
            break;
        }
    }
    include_tokens(&text[..end], known)
}

/// The includes that appear only in `#if` blocks whose condition is unknown,
/// spelled like in `include_tokens()`.
pub fn conditional_includes(text: &str, known: &Known) -> BTreeSet<String> {
    let (tokens, certain) = scan_includes(text, known);
    tokens
        .into_iter()
        .filter(|token| !token.starts_with('#') && !certain.contains(token))
        .collect()
}

/// All tokens, and the includes that are certainly compiled.
fn scan_includes(text: &str, known: &Known) -> (Vec<String>, BTreeSet<String>) {
    let mut certain = BTreeSet::new();
    let text = directive_text(text);
    let mut conditions = Conditions::new(known);
    let (mut openmp, mut moc, mut macro_include, mut main) = (false, false, false, false);
    let mut out = Vec::new();
    for line in text.lines() {
        let directive = directive(line);
        if let Some(directive) = directive
            && conditions.directive(directive)
        {
            continue;
        }
        if !conditions.active() {
            continue;
        }
        let Some(directive) = directive else {
            moc = moc || needs_moc(line);
            main = main || defines_main(line);
            continue;
        };
        if after_keyword(directive, "pragma")
            .and_then(|pragma| after_keyword(pragma, "omp"))
            .is_some()
        {
            openmp = true;
            continue;
        }
        let Some(rest) = after_keyword(directive, "include") else {
            continue;
        };
        let close = match rest.chars().next() {
            Some('"') => '"',
            Some('<') => '>',
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                macro_include = true;
                continue;
            }
            _ => continue,
        };
        if let Some(end) = rest[1..].find(close) {
            let token = rest[..end + 1].to_owned();
            if !conditions.undecided() {
                certain.insert(token.clone());
            }
            out.push(token);
        }
    }
    if openmp {
        out.push(OPENMP_PRAGMA.into());
    }
    if moc {
        out.push(MOC_MARKER.into());
    }
    if macro_include {
        out.push(MACRO_INCLUDE.into());
    }
    if main {
        out.push(DEFINES_MAIN.into());
    }
    (out, certain)
}

pub fn include_target(token: &str) -> (&str, bool) {
    if let Some(name) = token.strip_prefix('<') {
        (name, false)
    } else {
        (token.strip_prefix('"').unwrap_or(token), true)
    }
}

pub fn is_header(path: &Path) -> bool {
    Lang::of(path).is_none()
}

/// Whether the file has a C, C++ or CUDA header or include-fragment extension.
pub fn has_header_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "h" | "hh" | "hpp" | "hxx" | "h++" | "cuh" | "inc" | "inl" | "ipp" | "tcc" | "tpp"
            )
        })
}

/// The executable name of a top-level source file or target directory.
pub fn executable_name(entry: &Path) -> Option<String> {
    let name = if entry.is_dir() {
        entry.file_name()
    } else if Lang::of(entry).is_some() {
        entry.file_stem()
    } else {
        None
    }?;
    Some(name.to_string_lossy().into_owned())
}

/// Candidate programs or tests in discovery order, before checking their contents.
pub fn executable_entries(dir: &Path) -> impl Iterator<Item = (PathBuf, String)> + use<> {
    sorted_entries(dir)
        .into_iter()
        .filter_map(|entry| executable_name(&entry).map(|name| (entry, name)))
}

pub fn entry_files(entry: &Path) -> Vec<PathBuf> {
    if entry.is_dir() {
        walk(entry)
    } else {
        vec![entry.to_path_buf()]
    }
}

fn target_files(dir: &Path, filter: &NameFilter) -> Vec<PathBuf> {
    // An unfiltered scan also sees shared headers directly in the target directory.
    if filter == &NameFilter::All {
        return walk(dir);
    }
    executable_entries(dir)
        .filter(|(_, name)| filter.matches(name))
        .flat_map(|(entry, _)| entry_files(&entry))
        .collect()
}

/// Markdown examples are documentation, even when they contain include directives.
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

/// Keep the library's files, pruning nested samples and test programs
/// even when a vendor ships them alongside its public headers.
pub fn thirdparty_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = sorted_entries(dir)
        .into_iter()
        .filter(|p| p.is_file())
        .collect();
    for sub in ["include", "src", "source"] {
        files.extend(crate::layout::vendor_files(&dir.join(sub)));
    }
    files
}

/// The folder that users of a third-party library include from: its `include/`
/// sub-folder, or its `src/` sub-folder when only that one holds headers, as
/// in Unity. Otherwise the library folder itself.
pub fn thirdparty_include_root(dir: &Path) -> PathBuf {
    let include = dir.join("include");
    if include.is_dir() {
        return include;
    }
    let has_headers = |dir: &Path| {
        sorted_entries(dir)
            .iter()
            .any(|path| path.is_file() && has_header_extension(path))
    };
    let src = dir.join("src");
    if !has_headers(dir) && has_headers(&src) {
        src
    } else {
        dir.to_path_buf()
    }
}

#[derive(Default)]
pub struct ProjectDependencies {
    pub headers: BTreeSet<String>,
    pub uses_cuda: bool,
    pub uses_hip: bool,
    /// The files that were read.
    pub files: Vec<PathBuf>,
    /// The folders shared by all of them for includes.
    pub include_dirs: Vec<PathBuf>,
}

pub fn project_dependencies(
    root: &Path,
    executables: &ExecutableSelection,
    config: &Configuration,
    opts: &Options,
) -> ProjectDependencies {
    let thirdparty = root.join(THIRDPARTY_DIR);
    let vendors = config.vendors(root);
    let files = walk(&root.join(LIBS_DIR))
        .into_iter()
        .chain(
            vendors
                .iter()
                .flat_map(|dir| thirdparty_files(dir))
                .filter(|file| Lang::of(file).is_some()),
        )
        .chain(
            executables
                .directories()
                .flat_map(|dir| target_files(&root.join(dir), &executables.filter)),
        )
        .filter(|file| {
            !is_markdown(file)
                && !excluded(&config.exclude, file.strip_prefix(root).unwrap_or(file))
        });

    let mut deps = ProjectDependencies::default();
    let mut local = vec![root.join(LIBS_DIR), thirdparty.clone()];
    let vendor_root = thirdparty.canonicalize().ok();
    local.extend(vendors.iter().map(|dir| thirdparty_include_root(dir)));
    // Before loading modules, follow vendor headers from the selected project
    // and compiled sources. Optional adapters are not independent entry points.
    let mut pending: Vec<_> = files.collect();
    let mut visited = BTreeSet::new();
    let mut shared = BTreeSet::new();
    while let Some(file) = pending.pop() {
        let tokens = fs::read_to_string(&file)
            .map(|text| include_tokens(&text, opts.known()))
            .unwrap_or_default();
        let language = opts.language(&file);
        if language.is_some()
            && file.starts_with(&thirdparty)
            && tokens.iter().any(|token| token == DEFINES_MAIN)
        {
            continue;
        }
        deps.uses_cuda |= language == Some(Lang::Cuda);
        deps.uses_hip |= language == Some(Lang::Hip);
        if let Some(parent) = file.parent() {
            for token in tokens {
                if token.starts_with('#') {
                    continue;
                }
                let (name, quoted) = include_target(&token);
                let beside = parent.join(name);
                let found = if quoted && beside.is_file() {
                    Some(beside)
                } else if shared.insert(name.to_owned()) {
                    local
                        .iter()
                        .map(|dir| dir.join(name))
                        .find(|path| path.is_file())
                } else {
                    continue;
                };
                if let Some(header) = found {
                    if let Some(vendor_root) = &vendor_root
                        && let Ok(path) = header.canonicalize()
                        && path.starts_with(vendor_root)
                        && visited.insert(path.clone())
                    {
                        pending.push(path);
                    }
                } else {
                    deps.headers.insert(name.to_owned());
                }
            }
        }
        deps.files.push(file);
    }
    deps.include_dirs = local;
    deps
}

pub const MPI_PACKAGES: &[&str] = &["ompi-c", "ompi", "ompi-cxx", "mpich", "mpi"];
pub const HIP_RUNTIME_HEADERS: [&str; 2] = ["hip/hip_runtime.h", "hip/hip_runtime_api.h"];
pub const CUDA_RUNTIME_HEADERS: [&str; 2] = ["cuda_runtime.h", "cuda_runtime_api.h"];
/// NVIDIA's library for communication between GPUs. The header includes <cuda_runtime.h>.
pub const NCCL_HEADER: &str = "nccl.h";

fn include_operand_end(prefix: &str, text: &str) -> Option<usize> {
    let end = match text.as_bytes().first()? {
        b'"' => '"',
        b'<' => '>',
        _ => return None,
    };
    let prefix = directive(prefix.rsplit('\n').next()?)?.trim_end();
    if prefix != "include"
        && !prefix
            .strip_suffix('(')
            .is_some_and(|p| p.trim_end().ends_with("__has_include"))
    {
        return None;
    }
    text.lines().next()?.get(1..)?.find(end).map(|i| i + 2)
}

fn in_number(prefix: &str) -> bool {
    prefix
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '\''))
        .last()
        .is_some_and(|c| c.is_ascii_digit())
}

/// Whether an `R"` after this text starts a raw string instead of ending a name.
fn raw_string_prefix(before: &str) -> bool {
    let name = before.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_');
    matches!(&before[name.len()..], "" | "u8" | "u" | "U" | "L")
}

/// Preserve newlines and quoted import operands while masking other literals.
pub fn mask_comments_and_literals(text: &str) -> String {
    mask_source(text, false)
}

fn mask_source(mut text: &str, keep_includes: bool) -> String {
    let mut output = String::with_capacity(text.len());
    while !text.is_empty() {
        if keep_includes && let Some(end) = include_operand_end(&output, text) {
            output.push_str(&text[..end]);
            text = &text[end..];
            continue;
        }
        let comment = text.starts_with("//") || text.starts_with("/*");
        let end = if text.starts_with("//") {
            text.find('\n').unwrap_or(text.len())
        } else if let Some(rest) = text.strip_prefix("/*") {
            rest.find("*/").map_or(text.len(), |n| n + 4)
        } else if let Some(rest) = text.strip_prefix("R\"")
            && raw_string_prefix(&output)
            && let Some((delimiter, body)) = rest.split_once('(')
            && delimiter.len() <= 16
            && !delimiter.contains(char::is_whitespace)
        {
            let closing = format!("){delimiter}\"");
            body.find(&closing)
                .map_or(text.len(), |i| 3 + delimiter.len() + i + closing.len())
        } else if text.starts_with('"') || (text.starts_with('\'') && !in_number(&output)) {
            let quote = text.as_bytes()[0];
            let mut escaped = false;
            let mut bytes = text.bytes().enumerate().skip(1);
            // A stray quote in inactive code or an #error ends with its line.
            bytes
                .find_map(|(i, byte)| {
                    let end = match byte {
                        _ if escaped => None,
                        b'\n' => Some(i),
                        _ => (byte == quote).then_some(i + 1),
                    };
                    escaped = !escaped && byte == b'\\';
                    end
                })
                .unwrap_or(text.len())
        } else {
            let ch = text.chars().next().unwrap();
            output.push(ch);
            text = &text[ch.len_utf8()..];
            continue;
        };
        let follows_import = output
            .trim_end()
            .strip_suffix("import")
            .is_some_and(|before| !before.ends_with(|c: char| c.is_alphanumeric() || c == '_'));
        if text.starts_with('"') && follows_import {
            output.push_str(&text[..end]);
        } else {
            output.push(if comment { ' ' } else { '@' });
            output.extend(text[..end].chars().filter(|&c| c == '\n'));
        }
        text = &text[end..];
    }
    output
}

#[cfg(test)]
mod tests {
    fn includes(text: &str) -> Vec<String> {
        include_tokens(text, &crate::cond::Platform::Linux.into())
            .into_iter()
            .map(|token| include_target(&token).0.to_owned())
            .collect()
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn dependency_discovery_resolves_quoted_headers_before_deduplication() {
        let project = tempfile::tempdir().unwrap();
        let libs = project.path().join(LIBS_DIR);
        for dir in ["one", "two"] {
            fs::create_dir_all(libs.join(dir)).unwrap();
            fs::write(
                libs.join(dir).join("main.c"),
                "#include \"local.h\"\n#include <common.h>\n",
            )
            .unwrap();
        }
        fs::write(libs.join("common.h"), "").unwrap();
        fs::write(libs.join("one/local.h"), "").unwrap();
        let scan = || {
            project_dependencies(
                project.path(),
                &ExecutableSelection::ALL,
                &Configuration::default(),
                &Options::default(),
            )
        };
        assert_eq!(scan().headers, BTreeSet::from(["local.h".into()]));
        fs::write(libs.join("two/local.h"), "").unwrap();
        assert!(scan().headers.is_empty());
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn dependency_discovery_uses_the_test_name_filter() {
        let project = tempfile::tempdir().unwrap();
        let tests = project.path().join(crate::layout::TESTS_DIR);
        fs::create_dir_all(tests.join("score_group")).unwrap();
        fs::write(tests.join("score_group/main.c"), "#include <group.h>\n").unwrap();
        fs::write(tests.join("first_score.c"), "#include <first.h>\n").unwrap();
        fs::write(tests.join("other.cu"), "#include <cuda_runtime.h>\n").unwrap();
        let selection = ExecutableSelection {
            tests: true,
            filter: NameFilter::Contains("score".into()),
            ..Default::default()
        };
        let deps = project_dependencies(
            project.path(),
            &selection,
            &Configuration::default(),
            &Options::default(),
        );
        assert_eq!(
            deps.headers,
            BTreeSet::from(["first.h".into(), "group.h".into()])
        );
        assert!(!deps.uses_cuda);
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn excluded_vendor_cannot_supply_a_header_to_module_discovery() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let vendor = root.join(THIRDPARTY_DIR).join("unused");
        fs::create_dir_all(vendor.join("include")).unwrap();
        fs::write(vendor.join("include/external.h"), "").unwrap();
        fs::write(vendor.join("unused.cu"), "").unwrap();
        fs::create_dir_all(root.join("src/bin")).unwrap();
        fs::write(root.join("src/bin/app.c"), "#include <external.h>\n").unwrap();
        fs::write(
            root.join("easypp.conf"),
            "exclude = ['src/thirdparty/unused']",
        )
        .unwrap();
        let config = crate::project_config::read(root).unwrap();
        let deps = project_dependencies(
            root,
            &ExecutableSelection::ALL,
            &config,
            &Options::default(),
        );
        assert_eq!(deps.headers, BTreeSet::from(["external.h".into()]));
        assert!(!deps.uses_cuda);
    }

    #[test]
    #[cfg_attr(miri, ignore = "requires filesystem access outside Miri isolation")]
    fn dependency_discovery_skips_vendored_examples() {
        let project = tempfile::tempdir().unwrap();
        let vendor = project.path().join(THIRDPARTY_DIR).join("vendor");
        fs::create_dir_all(vendor.join("examples")).unwrap();
        fs::write(
            vendor.join("examples/demo.cu"),
            "#include <cuda_runtime.h>\n",
        )
        .unwrap();
        fs::create_dir_all(vendor.join("src")).unwrap();
        fs::write(
            vendor.join("src/demo.hip"),
            "#include <hip/hip_runtime.h>\nint main() {}\n",
        )
        .unwrap();
        fs::write(
            vendor.join("src/vendor.c"),
            "#include <vendor_dependency.h>\n",
        )
        .unwrap();
        let executables = ExecutableSelection::ALL;

        let scan = || {
            project_dependencies(
                project.path(),
                &executables,
                &Configuration::default(),
                &Options::default(),
            )
        };
        let deps = scan();
        assert!(!deps.uses_cuda && !deps.uses_hip);
        assert_eq!(deps.headers, BTreeSet::from(["vendor_dependency.h".into()]));
        fs::create_dir_all(vendor.join("include/math/tests")).unwrap();
        fs::write(vendor.join("include/math/tests/test.cu"), "").unwrap();
        fs::write(vendor.join("include/math/fft.h"), "#include <fftw3.h>\n").unwrap();
        fs::write(
            vendor.join("include/math/gpu.h"),
            "#include <cuda_runtime.h>\n",
        )
        .unwrap();
        fs::write(vendor.join("include/math/core.h"), "#include \"fft.h\"\n").unwrap();
        fs::write(vendor.join("src/vendor.c"), "#include <math/core.h>\n").unwrap();
        let deps = scan();
        assert!(!deps.uses_cuda);
        assert_eq!(deps.headers, BTreeSet::from(["fftw3.h".into()]));
        fs::write(vendor.join("src/required.cu"), "").unwrap();
        assert!(scan().uses_cuda);
    }

    use super::*;

    #[test]
    fn parses_include_lines() {
        let text = "#include <vector>\n  #  include \"a/b.hpp\" // x\n#define X\n#include MACRO\n";
        assert_eq!(includes(text), vec!["vector", "a/b.hpp", MACRO_INCLUDE]);
    }

    #[test]
    fn reports_openmp_pragmas() {
        let text =
            "#include <cstdio>\n  #pragma omp parallel for\n#pragma once\n# pragma  omp simd\n";
        assert_eq!(includes(text), vec!["cstdio", OPENMP_PRAGMA]);
        assert!(includes("#pragma once\n").is_empty());
    }

    #[test]
    fn skips_blocks_for_other_platforms() {
        let text = "#ifndef GUARD_H\n#define GUARD_H\n#ifdef _WIN32\n#include <windows.h>\n\
                    #elif defined(__APPLE__)\n#include <mach/mach.h>\n#else\n#include <unistd.h>\n\
                    #endif\n#if 0\n#include \"old.hpp\"\n#endif\n#if defined(HAVE_X)\n#include <x.h>\n\
                    #endif\n#include CONFIG_HEADER\n#endif\n";
        assert_eq!(includes(text), vec!["unistd.h", "x.h", MACRO_INCLUDE]);
    }

    #[test]
    fn ignores_directives_and_entry_points_inside_comments_or_literals() {
        let text = r#"
/*
#include <mpi.h>
#pragma omp parallel
Q_OBJECT
int main() {}
*/
const char* description = R"example(
#include <omp.h>
#if 0
)example";
/* a comment */ #include /* another */ "real.hpp"
#include <dir//nested.hpp>
#if 0 /* an inactive block */
#include "disabled.hpp"
#endif
"#;
        assert_eq!(includes(text), vec!["real.hpp", "dir//nested.hpp"]);
    }

    #[test]
    fn unmatched_quotes_end_with_their_line() {
        for stray in ["#error You can't build this", "say \"hello"] {
            let text = format!(
                "/* License */\n#ifdef _WIN32\n{stray}\n#endif\n#include \"score.hpp\"\nint main() {{}}\n"
            );
            assert_eq!(includes(&text), ["score.hpp", DEFINES_MAIN], "{stray}");
        }
        assert_eq!(
            mask_comments_and_literals("a = \"one\\\ntwo\"; b"),
            "a = @\n; b"
        );
    }

    #[test]
    fn raw_strings_need_a_literal_prefix() {
        let include = "#include <score.hpp>\n";
        // In FOOR"(x", a macro name precedes an ordinary string.
        let text = format!("const char* s = FOOR\"(x\";\n{include}");
        assert_eq!(includes(&text), ["score.hpp"]);
        for prefix in ["", "u8", "u", "U", "L"] {
            let text = format!("auto s = {prefix}R\"(\n#include <no.h>\n)\";\n{include}");
            assert_eq!(includes(&text), ["score.hpp"], "{prefix}");
        }
    }

    #[test]
    fn a_byte_order_mark_does_not_hide_the_first_directive() {
        let text = "\u{feff}#include \"score.hpp\"\n";
        assert_eq!(includes(text), ["score.hpp"]);
        assert_eq!(
            include_presence_tests("\u{feff}#if __has_include(<one.h>)\n#endif\n"),
            ["<one.h"]
        );
    }

    #[test]
    fn matches_directive_names_as_tokens() {
        let text = "#include_next <vector>\n#pragma ompx parallel\n#include<actual.h>\n";
        assert_eq!(includes(text), vec!["actual.h"]);
    }

    #[test]
    fn splices_continued_includes_and_line_comments() {
        let text = concat!(
            "#include \\\r\n",
            "  \"project.hpp\"\n",
            "// example \\\n",
            "#include <mpi.h>\n",
        );
        assert_eq!(includes(text), ["project.hpp"]);
    }

    #[test]
    fn presence_checks_are_separate_from_includes() {
        let text = r#"
/* #if __has_include(<comment.h>) */
#if __has_include /* comment */ ("pkg/one.h") || \
    __has_include(<pkg/two.h>) // __has_include(<comment.h>)
#include <real.h>
#endif
"#;
        assert_eq!(include_presence_tests(text), ["\"pkg/one.h", "<pkg/two.h"]);
        assert_eq!(
            include_tokens(text, &crate::cond::Platform::Linux.into()),
            ["<real.h"]
        );
        assert!(may_test_header(text, Path::new("pkg/one.h")));
        assert!(!may_test_header(text, Path::new("comment.h")));
        assert!(may_test_header(
            "#if __has_include(HEADER)",
            Path::new("pkg/value.h")
        ));
    }

    #[test]
    fn reports_main() {
        assert_eq!(
            includes("int main(int argc, char** argv)\n{"),
            [DEFINES_MAIN]
        );
        assert_eq!(includes("int main (void) {"), [DEFINES_MAIN]);
        assert_eq!(includes("static int\nmain (int argc)\n"), [DEFINES_MAIN]);
        assert!(includes("int mainloop(void);\n// int main()\n").is_empty());
    }

    #[test]
    fn reports_qt_meta_objects() {
        let text = "#include <QObject>\nclass A : public QObject {\n    Q_OBJECT\n};\n";
        assert_eq!(includes(text), vec!["QObject", MOC_MARKER]);
    }

    #[test]
    fn language_by_extension() {
        assert_eq!(Lang::of(Path::new("a.c")), Some(Lang::C));
        assert_eq!(Lang::of(Path::new("a.cc")), Some(Lang::Cpp));
        assert_eq!(Lang::of(Path::new("a.C")), Some(Lang::Cpp));
        assert_eq!(Lang::of(Path::new("a.CPP")), Some(Lang::Cpp));
        assert_eq!(Lang::of(Path::new("a.CXX")), Some(Lang::Cpp));
        assert_eq!(Lang::of(Path::new("a.hpp")), None);
    }

    #[test]
    fn detects_meta_object_macros() {
        assert!(needs_moc("    Q_OBJECT"));
        assert!(needs_moc("Q_GADGET"));
        assert!(needs_moc("  Q_NAMESPACE_EXPORT(X)"));
        assert!(!needs_moc("// Q_OBJECT"));
        assert!(!needs_moc("class A : public QObject {"));
    }
}
