//! What a code generator tells the build, and where its commands run.

use super::{Need, Role, Step, Tool, arg};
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

/// A project file with a generator of its own. The constants hold for every
/// file of that kind; override the method when they depend on the file.
pub trait Input {
    /// The generator, followed by other tools it needs.
    const TOOLS: &[Tool] = &[];
    /// Libraries the generated code uses, even when no source includes them.
    const PACKAGES: &[Package<'static>] = &[];
    /// What the build does with the output.
    const ROLE: Role = Role::Source;
    /// What `easypp info` counts. Without it, every file has its own line.
    const COUNTED: Option<&str> = None;

    fn path(&self) -> &Path;

    fn role(&self) -> Role {
        Self::ROLE
    }

    /// Other project files the generator reads.
    fn imports(&self) -> impl Iterator<Item = &Path> {
        std::iter::empty()
    }

    fn tools(&self) -> impl Iterator<Item = Tool> {
        Self::TOOLS.iter().copied()
    }

    fn packages(&self) -> impl Iterator<Item = Package<'_>> {
        Self::PACKAGES.iter().copied()
    }

    fn label(&self) -> String {
        let tool = self.tools().next().expect("generator tool");
        format!("{} {}", tool.name(), self.path().display())
    }
}

/// All inputs of one kind in a component. Unused without files.
pub trait Generator {
    fn is_empty(&self) -> bool;
    fn files(&self) -> Box<dyn Iterator<Item = &Path> + '_>;
    /// Each required tool and the input to name if it is missing.
    fn needs(&self) -> Box<dyn Iterator<Item = Need<'_>> + '_>;
    fn packages(&self) -> Box<dyn Iterator<Item = (Package<'_>, &Path)> + '_>;
    fn produces(&self, role: Role) -> bool;
    fn summary(&self) -> Vec<String>;
}

impl<T: Input> Generator for Vec<T> {
    fn is_empty(&self) -> bool {
        Vec::is_empty(self)
    }

    fn files(&self) -> Box<dyn Iterator<Item = &Path> + '_> {
        Box::new(
            self.iter()
                .flat_map(|input| std::iter::once(input.path()).chain(input.imports())),
        )
    }

    fn needs(&self) -> Box<dyn Iterator<Item = Need<'_>> + '_> {
        Box::new(
            self.iter()
                .flat_map(|input| input.tools().map(move |tool| Need::new(tool, input.path()))),
        )
    }

    fn packages(&self) -> Box<dyn Iterator<Item = (Package<'_>, &Path)> + '_> {
        Box::new(
            self.iter()
                .flat_map(|input| input.packages().map(move |package| (package, input.path()))),
        )
    }

    fn produces(&self, role: Role) -> bool {
        self.iter().any(|input| input.role() == role)
    }

    fn summary(&self) -> Vec<String> {
        match (T::COUNTED, T::TOOLS) {
            (Some(unit), [tool, ..]) => vec![format!("{}: {} {unit}", tool.name(), self.len())],
            _ => self.iter().map(Input::label).collect(),
        }
    }
}

/// Where generator commands run: in this build, or in an exported CMake project.
pub trait Host {
    fn tool(&self, tool: Tool) -> PathBuf;

    /// moc for a generated header, unless the host finds such headers itself.
    fn moc(&self, header: &Path, output: PathBuf) -> Option<Step>;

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

    /// A shader and the files it includes, unless the host finds those itself.
    fn shader_files(&self, source: &Path) -> Vec<PathBuf> {
        vec![self.source(source)]
    }

    /// Run `tool` on `input` to write `output`.
    fn step(&self, tool: Tool, input: &Path, output: &Path) -> Step {
        Step::new(tool, self.tool(tool), input, output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Shader(PathBuf);

    impl Input for Shader {
        const TOOLS: &[Tool] = &[Tool::Qsb, Tool::Rcc];
        const ROLE: Role = Role::Resource;
        const COUNTED: Option<&str> = Some("shaders");

        fn path(&self) -> &Path {
            &self.0
        }
    }

    struct Schema(PathBuf, PathBuf);

    impl Input for Schema {
        const TOOLS: &[Tool] = &[Tool::KdWsdl2Cpp];

        fn path(&self) -> &Path {
            &self.0
        }

        fn imports(&self) -> impl Iterator<Item = &Path> {
            std::iter::once(self.1.as_path())
        }
    }

    #[test]
    fn describes_all_inputs_of_a_kind_together() {
        let shaders = vec![Shader("a.frag".into()), Shader("b.vert".into())];
        assert_eq!(
            shaders.needs().collect::<Vec<_>>(),
            [
                Need::new(Tool::Qsb, "a.frag"),
                Need::new(Tool::Rcc, "a.frag"),
                Need::new(Tool::Qsb, "b.vert"),
                Need::new(Tool::Rcc, "b.vert"),
            ]
        );
        assert!(shaders.produces(Role::Resource) && !shaders.produces(Role::Source));
        assert_eq!(shaders.summary(), ["qsb: 2 shaders"]);

        let schemas = vec![Schema("m.proto".into(), "other.proto".into())];
        assert_eq!(
            schemas.files().collect::<Vec<_>>(),
            [Path::new("m.proto"), Path::new("other.proto")]
        );
        assert!(schemas.produces(Role::Source));
        assert_eq!(schemas.summary(), ["kdwsdl2cpp m.proto"]);
    }
}
