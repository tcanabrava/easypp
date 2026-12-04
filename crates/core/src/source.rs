//! Source classification and lightweight scanning for project conventions.

use crate::cond::Conditions;
use crate::layout::{BIN_DIR, LIBS_DIR, TESTS_DIR, THIRDPARTY_DIR, walk};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    C,
    Cpp,
    Cuda,
}

impl Lang {
    /// The language of a translation unit, or `None` if the file is not one.
    pub fn of(path: &Path) -> Option<Lang> {
        match path.extension()?.to_str()? {
            "c" => Some(Lang::C),
            "cu" => Some(Lang::Cuda),
            "cpp" | "cc" | "cxx" | "c++" | "cppm" | "ixx" | "ccm" | "cxxm" => Some(Lang::Cpp),
            _ => None,
        }
    }
}

/// What `includes()` reports for `#include SOME_MACRO`, which cannot be followed.
pub const MACRO_INCLUDE: &str = "#include macro";

/// What `includes()` reports for a file that defines `main()`.
pub const DEFINES_MAIN: &str = "#defines main";

/// `int main(`, `int main (void)` or GNU style `main (` on its own line.
fn defines_main(line: &str) -> bool {
    let line = line.trim_start();
    let line = line.strip_prefix("int").map_or(line, str::trim_start);
    line.strip_prefix("main")
        .is_some_and(|rest| rest.trim_start().starts_with('('))
}

pub const OPENMP_PRAGMA: &str = "#pragma omp";

/// What `includes()` reports for a file that declares a Qt meta-object.
pub const MOC_MARKER: &str = "#qt moc";
/// Lines that make a file need moc.
pub fn needs_moc(line: &str) -> bool {
    let line = line.trim_start();
    ["Q_OBJECT", "Q_GADGET", "Q_NAMESPACE"]
        .iter()
        .any(|m| line.starts_with(m))
}

/// Extracts the targets of `#include "..."` and `#include <...>` lines,
/// skipping blocks that are certainly off on this platform (`#ifdef _WIN32`,
/// `#if 0`; see [`crate::cond`]). Also reports, once per file each: a
/// `#pragma omp` line as [`OPENMP_PRAGMA`], a Q_OBJECT-style line as
/// [`MOC_MARKER`], and `#include MACRO` as [`MACRO_INCLUDE`].
pub fn includes(text: &str) -> Vec<&str> {
    let mut conditions = Conditions::default();
    let (mut openmp, mut moc, mut macro_include, mut main) = (false, false, false, false);
    let mut out: Vec<&str> = Vec::new();
    for line in text.lines() {
        let directive = line.trim_start().strip_prefix('#').map(str::trim_start);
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
        if let Some(pragma) = directive.strip_prefix("pragma")
            && pragma.trim_start().starts_with("omp")
        {
            openmp = true;
            continue;
        }
        let Some(rest) = directive.strip_prefix("include") else {
            continue;
        };
        let rest = rest.trim_start();
        let close = match rest.chars().next() {
            Some('"') => '"',
            Some('<') => '>',
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                macro_include = true;
                continue;
            }
            _ => continue,
        };
        let rest = &rest[1..];
        if let Some(end) = rest.find(close) {
            out.push(&rest[..end]);
        }
    }
    if openmp {
        out.push(OPENMP_PRAGMA);
    }
    if moc {
        out.push(MOC_MARKER);
    }
    if macro_include {
        out.push(MACRO_INCLUDE);
    }
    if main {
        out.push(DEFINES_MAIN);
    }
    out
}

pub fn is_header(path: &Path) -> bool {
    Lang::of(path).is_none()
}

fn project_sources(root: &Path) -> impl Iterator<Item = PathBuf> {
    [BIN_DIR, LIBS_DIR, TESTS_DIR, THIRDPARTY_DIR]
        .into_iter()
        .flat_map(|dir| walk(&root.join(dir)))
}

pub fn uses_cuda(root: &Path) -> bool {
    project_sources(root).any(|file| Lang::of(&file) == Some(Lang::Cuda))
}

pub fn uses_mpi(root: &Path) -> bool {
    project_sources(root)
        .filter(|file| Lang::of(file).is_some() || is_header(file))
        .any(|file| {
            fs::read_to_string(file).is_ok_and(|source| includes(&source).contains(&"mpi.h"))
        })
}

fn in_number(prefix: &str) -> bool {
    prefix
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '\''))
        .last()
        .is_some_and(|c| c.is_ascii_digit())
}

/// Preserve newlines and quoted import operands while masking other literals.
pub fn mask_comments_and_literals(mut text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    while !text.is_empty() {
        let comment = text.starts_with("//") || text.starts_with("/*");
        let end = if text.starts_with("//") {
            text.find('\n').unwrap_or(text.len())
        } else if let Some(rest) = text.strip_prefix("/*") {
            rest.find("*/").map_or(text.len(), |n| n + 4)
        } else if let Some(rest) = text.strip_prefix("R\"")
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
            bytes
                .find_map(|(i, byte)| {
                    let closes = !escaped && byte == quote;
                    escaped = !escaped && byte == b'\\';
                    closes.then_some(i + 1)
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
        assert_eq!(includes("#pragma once\n"), Vec::<&str>::new());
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
    fn reports_main() {
        assert!(includes("int main(int argc, char** argv)\n{").contains(&DEFINES_MAIN));
        assert!(includes("int main (void) {").contains(&DEFINES_MAIN));
        assert!(includes("static int\nmain (int argc)\n").contains(&DEFINES_MAIN));
        assert!(!includes("int mainloop(void);\n// int main()\n").contains(&DEFINES_MAIN));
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
