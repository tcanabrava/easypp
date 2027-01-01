//! What generated code needs, and where the commands for it run.

use super::{Tool, arg};
use crate::scripted::{BuildTable, Only};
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

/// What a native build knows about a component once its libraries are found.
pub struct Build<'a> {
    /// The component's compiler flags, so moc sees macros and base classes.
    pub flags: &'a [String],
    /// Linker flags for its libraries. Only with a QML module, since easypp does
    /// not need those of static libraries otherwise.
    pub link_flags: &'a [String],
    /// A header with the macros that the compiler defines.
    pub predefines: &'a Path,
    /// Whether a QML module needs what moc finds in the component.
    pub metatypes: bool,
    /// Whether one of another component does.
    pub collect: bool,
    /// What moc found in the project's libraries that its QML module uses.
    pub library_metatypes: &'a [PathBuf],
    /// The options of the compile rules for a file.
    pub options: &'a dyn Fn(&Path) -> Vec<String>,
    /// All this for scripts, which share it between the commands.
    pub table: BuildTable,
}

/// Where generator commands run: in this build, or in an exported CMake project.
pub trait Host {
    fn tool(&self, tool: Tool) -> PathBuf;

    /// What the functions in commands learn. Only native builds know the flags.
    fn build(&self) -> Option<&Build<'_>> {
        None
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
