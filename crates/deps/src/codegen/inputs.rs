//! The code-generation inputs of one library or program.

use super::{Generator, Host, Input, Need, Package, Plan, Role, Step, Tool, Tools};
use crate::qt::{self, QtFiles, dbus, shaders, translations};
use crate::scripted;
use crate::system::{SysDep, System};
use easypp_core::cond::Known;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone)]
pub struct Inputs {
    /// moc, uic, rcc and QML inputs.
    pub qt: QtFiles,
    pub dbus: Vec<dbus::Input>,
    pub translations: Vec<translations::Input>,
    pub shaders: Vec<shaders::Input>,
    /// Files for Flex, Bison, GLib and the generators of installed libraries.
    pub scripted: Vec<scripted::Input>,
    /// Project folders with headers that generated files name without a folder.
    pub quote_dirs: BTreeSet<PathBuf>,
    /// Folders of the component with headers that its files include as <config.h>.
    pub angle_dirs: BTreeSet<PathBuf>,
}

/// What a component's generators need to plan their commands.
pub struct Context<'a> {
    pub release: bool,
    pub tools: &'a Tools,
    /// The component's private output directory.
    pub gen_dir: &'a Path,
    /// The component's -I/-D flags, so moc sees macros and base classes.
    pub moc_flags: &'a [String],
    pub moc_predefines: &'a Path,
    pub collect_qml_metatypes: bool,
    pub foreign_qml_metatypes: &'a [PathBuf],
}

impl Host for Context<'_> {
    fn tool(&self, tool: Tool) -> PathBuf {
        self.tools.path(tool).to_owned()
    }

    fn moc(&self, header: &Path, output: PathBuf) -> Option<Step> {
        Some(qt::moc_step(self, header, &output))
    }

    fn include(&self, dir: &Path, path: &Path) -> String {
        let project = "../".repeat(dir.components().count());
        format!("{project}{}", path.display())
    }
}

fn include_flag(dir: impl AsRef<Path>) -> String {
    format!("-I{}", dir.as_ref().display())
}

/// The generators among these that have inputs.
fn used<const N: usize>(
    generators: [&dyn Generator; N],
) -> impl DoubleEndedIterator<Item = &dyn Generator> {
    generators
        .into_iter()
        .filter(|generator| !generator.is_empty())
}

impl Inputs {
    /// `files` are the files the component owns under `base`. Headers that
    /// code generation provides are removed from `unresolved`.
    pub fn discover(
        base: &Path,
        files: &[PathBuf],
        moc: Vec<PathBuf>,
        unresolved: &mut BTreeSet<String>,
        known: &Known,
    ) -> Result<Self, String> {
        Ok(Self {
            quote_dirs: BTreeSet::new(),
            angle_dirs: BTreeSet::new(),
            qt: QtFiles::from_files(base, files, moc, unresolved, known)?,
            dbus: dbus::discover(base, files, known)?,
            translations: translations::discover(base, files)?,
            shaders: shaders::discover(base, files),
            scripted: Vec::new(),
        })
    }

    /// Every generator with inputs, in the order their packages are linked.
    fn generators(&self) -> impl DoubleEndedIterator<Item = &dyn Generator> {
        used([
            &self.dbus,
            &self.qt,
            &self.translations,
            &self.shaders,
            &self.scripted,
        ])
    }

    pub fn is_empty(&self) -> bool {
        self.generators().next().is_none()
    }

    /// Project files that the generators read.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.generators().flat_map(Generator::files)
    }

    /// Generators these inputs run, in discovery order.
    pub fn needs(&self) -> impl Iterator<Item = Need<'_>> {
        self.generators().flat_map(Generator::needs)
    }

    pub fn uses(&self, tool: Tool) -> bool {
        self.needs().any(|need| need.tool == tool)
    }

    /// Whether any input is generated with Qt or KDE tools.
    pub fn uses_qt(&self) -> bool {
        self.needs().any(|need| need.tool.is_qt())
    }

    /// Sources that contribute objects even to static archives.
    pub fn generates_sources(&self) -> bool {
        self.generators().any(|g| g.produces(Role::Source))
    }

    /// Generated resources register at startup even without a symbol reference.
    pub fn has_resources(&self) -> bool {
        self.generators().any(|g| g.produces(Role::Resource))
    }

    /// Libraries the generated code uses, even when no source includes them.
    pub fn packages(&self, system: &System) -> Result<Vec<SysDep>, String> {
        let mut seen = BTreeSet::new();
        let mut packages = Vec::new();
        // Libraries that are only known by a header come last.
        let all = self.scripted(true);
        let all = all.flat_map(|i| Input::packages(i).map(|p| (p, i.path())));
        let (headers, names): (Vec<_>, Vec<_>) = all
            .chain(self.generators().flat_map(Generator::packages))
            .partition(|(package, _)| matches!(package, Package::OfHeader(_)));
        for (package, path) in names.into_iter().chain(headers) {
            if seen.insert(package) {
                packages.extend(package.resolve(system, path)?);
            }
        }
        Ok(packages)
    }

    /// Include flags for the generated headers of a component, for itself and
    /// for everything that uses it.
    pub fn public_include_flags(&self, gen_dir: &Path) -> Vec<String> {
        // The component's own folder comes before the bindings of schemas.
        let schemas = [scripted::PROTOBUF_DIR, scripted::SOAP_DIR];
        let (bindings, mut dirs): (Vec<_>, Vec<_>) =
            scripted::include_dirs(&self.scripted, gen_dir)
                .into_iter()
                .partition(|dir| schemas.iter().any(|name| *dir == gen_dir.join(name)));
        if self.uses_qt() || self.scripted.iter().any(scripted::Input::is_resource) {
            dirs.push(gen_dir.to_owned());
        }
        dirs.extend(bindings.into_iter().rev());
        let mut flags: Vec<_> = dirs.iter().map(include_flag).collect();
        for dir in &self.quote_dirs {
            flags.extend(["-iquote".into(), dir.display().to_string()]);
        }
        flags
    }

    /// Generated headers to publish, paired with their path inside the library's include directory.
    pub fn install_headers(&self) -> impl Iterator<Item = (&str, PathBuf)> {
        self.scripted.iter().flat_map(|input| {
            let headers = input.public_headers().cloned();
            headers.map(|header| (input.directory(), header))
        })
    }

    /// Include flags the component's own sources compile with.
    pub fn include_flags(&self, gen_dir: &Path) -> Vec<String> {
        let mut flags = self.public_include_flags(gen_dir);
        flags.extend(self.angle_dirs.iter().map(include_flag));
        if !self.dbus.is_empty() {
            // qdbusxml2cpp names its generated header relative to the project root.
            flags.extend(["-iquote".into(), ".".into()]);
        }
        if self.qt.qml_module().is_some() {
            flags.extend(self.qt.qml_header_dirs().iter().map(include_flag));
        }
        flags
    }

    pub fn plan(&self, ctx: &Context) -> Plan {
        let mut plan = Plan::default();
        self.plan_scripted(&mut plan, true, ctx);
        for input in &self.dbus {
            input.plan(&mut plan, &ctx.gen_dir.join("dbus"), ctx);
        }
        qt::plan(&mut plan, &self.qt, &self.translations, ctx);
        if !self.shaders.is_empty() {
            shaders::plan(&mut plan, self, ctx);
        }
        self.plan_scripted(&mut plan, false, ctx);
        plan
    }

    /// The inputs of scripts that belong to the generators of Qt, or the others.
    fn scripted(&self, qt: bool) -> impl Iterator<Item = &scripted::Input> {
        self.scripted
            .iter()
            .filter(move |input| input.is_qt() == qt)
    }

    fn plan_scripted(&self, plan: &mut Plan, qt: bool, ctx: &Context) {
        let component = ctx.gen_dir.to_string_lossy();
        for input in self.scripted(qt) {
            // Joining an empty folder would add a separator.
            let dir = match input.directory() {
                "" => ctx.gen_dir.to_owned(),
                name => ctx.gen_dir.join(name),
            };
            input.plan(plan, &dir, ctx, &component);
        }
    }

    /// One line per generator, for `easypp info`.
    pub fn summary(&self) -> Vec<String> {
        let listed = |input: &&scripted::Input| input.counted().is_none() && !input.follows();
        let mut qt: Vec<_> = used([&self.qt])
            .flat_map(Generator::summary)
            .chain(self.scripted(true).filter(listed).map(Input::label))
            .chain(used([&self.dbus, &self.translations]).flat_map(Generator::summary))
            .collect();
        let mut counted = BTreeMap::<_, BTreeSet<_>>::new();
        for input in &self.scripted {
            if let Some(names) = input.counted() {
                counted.entry(names).or_default().insert(input.path());
            }
        }
        for ((program, inputs), paths) in counted {
            qt.push(format!("{program}: {} {inputs}", paths.len()));
        }
        (!qt.is_empty())
            .then(|| format!("qt: {}", qt.join("; ")))
            .into_iter()
            .chain(used([&self.shaders]).flat_map(Generator::summary))
            .chain(self.scripted(false).filter(listed).map(Input::label))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemas_need_the_programs_of_the_bindings_that_are_included() {
        let files = ["app/message.proto", "app/service.proto"].map(PathBuf::from);
        let discover = |headers: &[&str]| {
            let mut includes = headers.iter().map(|name| (*name).to_owned()).collect();
            let scripts = [scripted::Script::built_in()];
            Inputs {
                scripted: scripted::discover(
                    &scripts,
                    &scripted::Component {
                        base: Path::new("app"),
                        files: &files,
                        installed: &|_| false,
                        soap: &[],
                    },
                    &mut includes,
                )
                .unwrap(),
                ..Inputs::default()
            }
        };
        let programs = |inputs: &Inputs| -> Vec<(PathBuf, Vec<String>)> {
            let programs = |input: &scripted::Input| {
                let names = input.programs().map(|(name, _)| name.to_owned());
                (input.path().to_owned(), names.collect())
            };
            inputs.scripted.iter().map(programs).collect()
        };
        assert!(discover(&["other.h"]).is_empty());

        let inputs = discover(&["service.grpc.pb.h"]);
        assert!(inputs.generates_sources());
        assert!(!inputs.has_resources());
        assert!(!inputs.uses_qt());
        assert_eq!(inputs.files().collect::<Vec<_>>(), files);
        assert_eq!(
            inputs.install_headers().collect::<Vec<_>>(),
            ["message.pb.h", "service.pb.h", "service.grpc.pb.h"]
                .map(|name| (scripted::PROTOBUF_DIR, PathBuf::from(name)))
        );
        assert_eq!(
            programs(&inputs),
            [
                (files[0].clone(), vec!["protoc".to_owned()]),
                (
                    files[1].clone(),
                    vec!["protoc".to_owned(), "grpc_cpp_plugin".to_owned()]
                ),
            ]
        );

        let inputs = discover(&["message.pb-c.h"]);
        let c = vec!["protoc".to_owned(), "protoc-gen-c".to_owned()];
        assert_eq!(
            programs(&inputs),
            [(files[0].clone(), c.clone()), (files[1].clone(), c)]
        );
    }
}
