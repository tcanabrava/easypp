//! What generated code needs, and where the commands for it run.

use super::{Tool, arg};
use crate::scripted::Only;
use crate::system::{SysDep, System};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The lookup rule is part of the requirement. A normalized name cannot
/// satisfy a generator that requires an exact pkg-config match.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Package<'a> {
    Normalized(&'a str),
    Exact(&'a str),
    ExactOrCMake(&'a str),
    /// The library of this header, if it needs one.
    OfHeader(&'a str),
}

impl Package<'_> {
    pub(super) fn resolve(self, system: &System, path: &Path) -> Result<Option<SysDep>, String> {
        let (name, found) = match self {
            Self::Normalized(name) => (name, system.package(name)),
            Self::Exact(name) => (name, system.exact_package(name)),
            Self::ExactOrCMake(name) => (name, system.named_provider(name)),
            Self::OfHeader(name) => return Ok(system.resolve(name)),
        };
        found
            .map(Some)
            .ok_or_else(|| format!("{} needs the {name} development package", path.display()))
    }
}

/// What moc needs from a build.
#[derive(Clone, Copy)]
pub struct Moc<'a> {
    /// The component's -I/-D flags, so moc sees macros and base classes.
    pub flags: &'a [String],
    /// A header with the macros that the compiler defines.
    pub predefines: &'a Path,
    /// Whether a QML module needs what moc finds in the component.
    pub metatypes: bool,
    /// Whether one of another component does.
    pub collect: bool,
    /// What moc found in the libraries of the component's QML module.
    pub foreign: &'a [PathBuf],
}

impl Default for Moc<'_> {
    fn default() -> Self {
        Self {
            flags: &[],
            predefines: Path::new(""),
            metatypes: false,
            collect: false,
            foreign: &[],
        }
    }
}

/// The preprocessor flags among `compile_flags`, in the spelling moc accepts.
pub fn moc_flags(compile_flags: &[String]) -> Vec<String> {
    use easypp_core::toolchain::{Flag, compile_args};
    let mut out = Vec::new();
    for (kind, value) in compile_args(compile_flags) {
        match kind {
            Flag::Include | Flag::System | Flag::Search => out.push(format!("-I{value}")),
            Flag::Framework => out.push(format!("-F{value}")),
            Flag::Define => out.push(format!("-D{value}")),
            Flag::Undefine => out.push(format!("-U{value}")),
            Flag::Header | Flag::Macros => out.extend(["--include".into(), value.into()]),
            Flag::Other | Flag::Sysroot => {}
        }
    }
    out
}

/// Where generator commands run: in this build, or in an exported CMake project.
pub trait Host {
    fn tool(&self, tool: Tool) -> PathBuf;

    /// What moc needs, unless the host runs it in another way.
    fn moc(&self) -> Moc<'_> {
        Moc::default()
    }

    /// A project file, as commands name it.
    fn source(&self, path: &Path) -> PathBuf {
        path.to_owned()
    }

    /// The input of a command, which can also be an installed file.
    fn input(&self, path: &Path) -> PathBuf {
        self.source(path)
    }

    /// A project file, as a source generated in `dir` includes it.
    fn include(&self, _dir: &Path, path: &Path) -> String {
        arg(self.source(path))
    }

    /// Text without a special meaning, to combine with other paths.
    fn literal(&self, text: &str) -> String {
        text.to_owned()
    }

    /// A program that has to be on PATH. This machine runs it as `executable`.
    fn program(&self, _name: &str, executable: &OsStr) -> PathBuf {
        executable.into()
    }

    /// A variable of an installed pkg-config package.
    fn package_variable(&self, _package: &str, _name: &str, value: &str) -> String {
        value.to_owned()
    }

    /// The file or folder `path` in the `share` folder that belongs to a
    /// program. Scripts call it `name`.
    fn share(
        &self,
        _program: &str,
        executable: &OsStr,
        _name: &str,
        path: &str,
    ) -> Option<PathBuf> {
        let prefix = Path::new(executable).parent().and_then(Path::parent);
        let prefixes = prefix.into_iter();
        let mut found = prefixes
            .chain(["/usr/local", "/usr"].map(Path::new))
            .map(|prefix| prefix.join("share").join(path.trim_end_matches('/')));
        found.find(|path| path.exists())
    }

    /// An argument that only some builds pass, as the host writes it. None leaves
    /// it out.
    fn only(&self, _builds: &Only, _word: OsString) -> Option<OsString> {
        None
    }

    /// Whether commands have to name all files whose changes run them again.
    fn tracks(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_flags_for_moc() {
        let flags = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            moc_flags(&flags(&[
                "-isystem",
                "/q",
                "-DA=1",
                "-fPIC",
                "-Isrc/libs",
                "-UA",
                "-D",
                "B",
                "-include",
                "config.h",
                "--define-macro=WITH_QT",
                "--undefine-macro",
                "B",
                "-Fframework",
                "--imacros=build.h",
            ])),
            [
                "-I/q",
                "-DA=1",
                "-Isrc/libs",
                "-UA",
                "-DB",
                "--include",
                "config.h",
                "-DWITH_QT",
                "-UB",
                "-Fframework",
                "--include",
                "build.h",
            ]
        );
    }
}
