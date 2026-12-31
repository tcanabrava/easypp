//! What a code generator tells the build, and where its commands run.

use super::{Need, Role, Step, Tool, arg};
use crate::soap::GsoapSupport;
use crate::system::{SysDep, System};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The lookup rule is part of the requirement. A normalized name cannot
/// satisfy a generator that requires an exact pkg-config match.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Package<'a> {
    Normalized(&'a str),
    Exact(&'a str),
    ExactOrCMake(&'a str),
}

impl Package<'_> {
    pub(super) fn resolve(self, system: &System, path: &Path) -> Result<SysDep, String> {
        let (name, found) = match self {
            Self::Normalized(name) => (name, system.package(name)),
            Self::Exact(name) => (name, system.exact_package(name)),
            Self::ExactOrCMake(name) => (name, system.named_provider(name)),
        };
        found.ok_or_else(|| format!("{} needs the {name} development package", path.display()))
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
    /// The output folder with the headers that a library publishes.
    const PUBLIC_DIR: Option<&str> = None;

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

    /// Published headers inside [`Input::PUBLIC_DIR`].
    fn headers(&self) -> impl Iterator<Item = PathBuf> {
        std::iter::empty()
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

    fn public_dir(&self) -> Option<&'static str> {
        None
    }

    fn headers(&self) -> Box<dyn Iterator<Item = PathBuf> + '_> {
        Box::new(std::iter::empty())
    }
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

    fn public_dir(&self) -> Option<&'static str> {
        T::PUBLIC_DIR
    }

    fn headers(&self) -> Box<dyn Iterator<Item = PathBuf> + '_> {
        Box::new(self.iter().flat_map(Input::headers))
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

    fn gsoap_support(&self, wsdl2h: &Path) -> GsoapSupport {
        GsoapSupport::installed(wsdl2h)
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
        const TOOLS: &[Tool] = &[Tool::Wsdl2h];
        const PUBLIC_DIR: Option<&str> = Some("protobuf");

        fn path(&self) -> &Path {
            &self.0
        }

        fn imports(&self) -> impl Iterator<Item = &Path> {
            std::iter::once(self.1.as_path())
        }

        fn headers(&self) -> impl Iterator<Item = PathBuf> {
            std::iter::once(self.0.with_extension("pb.h"))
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
        assert_eq!(shaders.public_dir(), None);

        let schemas = vec![Schema("m.proto".into(), "other.proto".into())];
        assert_eq!(
            schemas.files().collect::<Vec<_>>(),
            [Path::new("m.proto"), Path::new("other.proto")]
        );
        assert!(schemas.produces(Role::Source));
        assert_eq!(schemas.summary(), ["wsdl2h m.proto"]);
        assert_eq!(schemas.public_dir(), Some("protobuf"));
        assert_eq!(schemas.headers().collect::<Vec<_>>(), [Path::new("m.pb.h")]);
    }
}
