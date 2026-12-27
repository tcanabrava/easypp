//! What a code generator tells the build, and where its commands run.

use super::{Need, Role, Step, Tool, arg};
use crate::soap::GsoapSupport;
use crate::system::{SysDep, System};
use std::path::{Path, PathBuf};

/// A project file with a generator of its own. The constants hold for every
/// file of that kind; override the method when they depend on the file.
pub trait Input {
    /// The generator, followed by other tools it needs.
    const TOOLS: &[Tool] = &[];
    /// Libraries the generated code uses, even when no source includes them.
    const PACKAGES: &[&str] = &[];
    /// Desktop generators accept normalized pkg-config names. Bindings
    /// can require exact names or allow installed CMake targets.
    const LOOKUP: fn(&System, &str) -> Option<SysDep> = System::package;
    /// What the build does with the output.
    const ROLE: Role = Role::Source;
    /// What `easypp info` counts. Without it, every file has its own line.
    const COUNTED: Option<&str> = None;
    /// The output folder with the headers that a library publishes.
    const PUBLIC_DIR: Option<&str> = None;

    fn path(&self) -> &Path;

    /// Other project files the generator reads.
    fn imports(&self) -> Vec<&Path> {
        Vec::new()
    }

    fn tools(&self) -> Vec<Tool> {
        Self::TOOLS.to_vec()
    }

    fn packages(&self) -> Vec<&'static str> {
        Self::PACKAGES.to_vec()
    }

    /// Published headers inside [`Input::PUBLIC_DIR`].
    fn headers(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    fn label(&self) -> String {
        format!("{} {}", self.tools()[0].name(), self.path().display())
    }
}

/// All inputs of one kind in a component. Unused without files.
pub trait Generator {
    fn files(&self) -> Vec<&Path>;
    fn needs(&self) -> Vec<Need>;
    fn packages(&self, system: &System) -> Result<Vec<SysDep>, String>;
    fn produces(&self, role: Role) -> bool;
    fn summary(&self) -> Vec<String>;

    fn public_dir(&self) -> Option<&'static str> {
        None
    }

    fn headers(&self) -> Vec<PathBuf> {
        Vec::new()
    }
}

impl<T: Input> Generator for Vec<T> {
    fn files(&self) -> Vec<&Path> {
        self.iter()
            .flat_map(|input| std::iter::once(input.path()).chain(input.imports()))
            .collect()
    }

    fn needs(&self) -> Vec<Need> {
        self.iter()
            .flat_map(|input| {
                let need = |tool| Need::new(tool, input.path().display().to_string());
                input.tools().into_iter().map(need)
            })
            .collect()
    }

    fn packages(&self, system: &System) -> Result<Vec<SysDep>, String> {
        self.iter()
            .flat_map(|input| input.packages().into_iter().map(move |name| (input, name)))
            .map(|(input, name)| {
                (T::LOOKUP)(system, name).ok_or_else(|| super::missing_package(name, input.path()))
            })
            .collect()
    }

    fn produces(&self, role: Role) -> bool {
        T::ROLE == role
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

    fn headers(&self) -> Vec<PathBuf> {
        self.iter().flat_map(Input::headers).collect()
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

    /// A project file, as a source generated in `dir` includes it.
    fn include(&self, _dir: &Path, path: &Path) -> String {
        arg(self.source(path))
    }

    /// Text without a special meaning, to combine with other paths.
    fn literal(&self, text: &str) -> String {
        text.to_owned()
    }

    fn gsoap_support(&self, wsdl2h: &Path) -> GsoapSupport {
        GsoapSupport::installed(wsdl2h)
    }

    /// Run `tool` on `input` to write `output`.
    fn step(&self, tool: Tool, input: &Path, output: &Path) -> Step {
        Step::new(tool.name(), self.tool(tool), input, output)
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
        const TOOLS: &[Tool] = &[Tool::Protoc];
        const PUBLIC_DIR: Option<&str> = Some("protobuf");

        fn path(&self) -> &Path {
            &self.0
        }

        fn imports(&self) -> Vec<&Path> {
            vec![&self.1]
        }

        fn headers(&self) -> Vec<PathBuf> {
            vec![self.0.with_extension("pb.h")]
        }
    }

    #[test]
    fn describes_all_inputs_of_a_kind_together() {
        let shaders = vec![Shader("a.frag".into()), Shader("b.vert".into())];
        let needs: Vec<_> = shaders
            .needs()
            .into_iter()
            .map(|need| (need.tool, need.feature))
            .collect();
        assert_eq!(
            needs[..2],
            [Tool::Qsb, Tool::Rcc].map(|t| (t, "a.frag".into()))
        );
        assert_eq!(needs.len(), 4);
        assert!(shaders.produces(Role::Resource) && !shaders.produces(Role::Source));
        assert_eq!(shaders.summary(), ["qsb: 2 shaders"]);
        assert_eq!(shaders.public_dir(), None);

        let schemas = vec![Schema("m.proto".into(), "other.proto".into())];
        assert_eq!(
            schemas.files(),
            [Path::new("m.proto"), Path::new("other.proto")]
        );
        assert!(schemas.produces(Role::Source));
        assert_eq!(schemas.summary(), ["protoc m.proto"]);
        assert_eq!(schemas.public_dir(), Some("protobuf"));
        assert_eq!(schemas.headers(), [Path::new("m.pb.h")]);
    }
}
