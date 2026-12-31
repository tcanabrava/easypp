//! The code-generation inputs of one library or program.

use super::{Generator, Host, Input, Need, Plan, Role, Step, Tool, Tools};
use crate::qt::{self, QtFiles, dbus, shaders, translations, wayland};
use crate::system::{SysDep, System};
use crate::{glib, grammar, kde, library_generator, protobuf, soap};
use easypp_core::{cond::Known, project_config::SoapBinding};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone)]
pub struct Inputs {
    /// moc, uic, rcc and QML inputs.
    pub qt: QtFiles,
    pub kconfig: Vec<kde::Config>,
    pub dbus: Vec<dbus::Input>,
    pub translations: Vec<translations::Input>,
    pub wayland: Vec<wayland::Input>,
    pub shaders: Vec<shaders::Input>,
    pub gresource: Vec<glib::Manifest>,
    pub gdbus: Vec<glib::DbusInput>,
    pub grammar: Vec<grammar::Input>,
    pub protobuf: Vec<protobuf::Input>,
    pub soap: Vec<soap::Input>,
    /// Files for the generators of installed libraries.
    pub library: Vec<library_generator::Input>,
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
        system: &System,
        soap_bindings: &[SoapBinding],
        known: &Known,
    ) -> Result<Self, String> {
        Ok(Self {
            quote_dirs: BTreeSet::new(),
            angle_dirs: BTreeSet::new(),
            kconfig: kde::discover(files)?,
            qt: QtFiles::from_files(base, files, moc, unresolved, known)?,
            dbus: dbus::discover(base, files, known)?,
            translations: translations::discover(base, files)?,
            wayland: wayland::discover(files, unresolved, system)?,
            shaders: shaders::discover(base, files),
            gresource: glib::manifests(files),
            gdbus: glib::discover_dbus(files, unresolved)?,
            grammar: grammar::discover(files)?,
            protobuf: protobuf::discover(base, files, unresolved),
            soap: soap::discover(base, files, unresolved, soap_bindings)?,
            library: Vec::new(),
        })
    }

    /// Every generator with inputs, in the order their packages are linked.
    fn generators(&self) -> impl DoubleEndedIterator<Item = &dyn Generator> {
        used([
            &self.wayland,
            &self.dbus,
            &self.qt,
            &self.translations,
            &self.shaders,
            &self.gresource,
            &self.gdbus,
            &self.protobuf,
            &self.kconfig,
            &self.soap,
            &self.grammar,
            &self.library,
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
        for (package, path) in self.generators().flat_map(Generator::packages) {
            if seen.insert(package) {
                packages.push(package.resolve(system, path)?);
            }
        }
        if !self.kconfig.is_empty() {
            packages.extend(system.resolve("KConfigSkeleton"));
        }
        for input in &self.library {
            for name in &input.packages {
                let package = system.exact_package(name).ok_or_else(|| {
                    let path = input.path().display();
                    format!("{path} needs the {name} development package")
                })?;
                packages.push(package);
            }
        }
        Ok(packages)
    }

    /// Include flags for the generated headers of a component, for itself and
    /// for everything that uses it.
    pub fn public_include_flags(&self, gen_dir: &Path) -> Vec<String> {
        let mut dirs = grammar::include_dirs(&self.grammar, &gen_dir.join("grammar"));
        if self.uses_qt() || !self.gresource.is_empty() {
            dirs.push(gen_dir.to_owned());
        }
        dirs.extend(self.binding_dirs().map(|dir| gen_dir.join(dir)));
        let mut flags: Vec<_> = dirs.iter().map(include_flag).collect();
        for dir in &self.quote_dirs {
            flags.extend(["-iquote".into(), dir.display().to_string()]);
        }
        flags
    }

    pub fn binding_dirs(&self) -> impl Iterator<Item = &'static str> {
        self.generators().rev().filter_map(Generator::public_dir)
    }

    /// Generated headers to publish, paired with their path inside the library's include directory.
    pub fn install_headers(&self) -> impl Iterator<Item = (&'static str, PathBuf)> {
        self.generators()
            .filter_map(|generator| Some((generator.public_dir()?, generator)))
            .flat_map(|(dir, generator)| generator.headers().map(move |header| (dir, header)))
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
        for input in &self.wayland {
            input.plan(&mut plan, ctx.gen_dir, input.path(), ctx);
        }
        for config in &self.kconfig {
            config.plan(&mut plan, ctx);
        }
        for input in &self.dbus {
            input.plan(&mut plan, &ctx.gen_dir.join("dbus"), ctx);
        }
        qt::plan(&mut plan, &self.qt, &self.translations, ctx);
        if !self.shaders.is_empty() {
            shaders::plan(&mut plan, self, ctx);
        }
        glib::plan(&mut plan, &self.gresource, ctx);
        for input in &self.grammar {
            plan.push(input.step(&ctx.gen_dir.join("grammar"), ctx));
        }
        self.plan_bindings(&mut plan, |name| ctx.gen_dir.join(name), ctx);
        plan
    }

    /// Both backends compile these sources with warnings suppressed.
    pub fn plan_bindings(&self, plan: &mut Plan, dir: impl Fn(&str) -> PathBuf, host: &dyn Host) {
        for input in &self.gdbus {
            input.plan(plan, &dir(glib::DBUS_OUTPUT_DIR), host);
        }
        for input in &self.protobuf {
            input.plan(plan, &dir(protobuf::OUTPUT_DIR), host);
        }
        for input in &self.soap {
            input.plan(plan, &dir(soap::OUTPUT_DIR), host);
        }
        for input in &self.library {
            input.plan(plan, &dir(library_generator::OUTPUT_DIR), host);
        }
    }

    /// One line per generator, for `easypp info`.
    pub fn summary(&self) -> Vec<String> {
        let qt: Vec<_> = used([
            &self.qt,
            &self.kconfig,
            &self.dbus,
            &self.translations,
            &self.wayland,
        ])
        .flat_map(Generator::summary)
        .collect();
        let others = used([
            &self.shaders,
            &self.gresource,
            &self.grammar,
            &self.gdbus,
            &self.protobuf,
            &self.soap,
            &self.library,
        ]);
        (!qt.is_empty())
            .then(|| format!("qt: {}", qt.join("; ")))
            .into_iter()
            .chain(others.flat_map(Generator::summary))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_queries_keep_the_path_that_requires_each_plugin() {
        let base = Path::new("app");
        let files = ["app/message.proto", "app/service.proto"].map(PathBuf::from);
        let mut includes = BTreeSet::from(["service.grpc.pb.h".into()]);
        let mut inputs = Inputs::default();
        assert!(inputs.is_empty());
        assert!(!inputs.uses(Tool::Protoc));
        inputs.protobuf = protobuf::discover(base, &files, &mut includes);
        assert!(inputs.generates_sources());
        assert!(!inputs.has_resources());
        assert!(inputs.uses(Tool::Protoc));
        assert!(inputs.uses(Tool::GrpcCppPlugin));
        assert!(!inputs.uses(Tool::ProtocGenC));
        assert!(!inputs.uses_qt());
        assert_eq!(inputs.files().collect::<Vec<_>>(), files);
        assert_eq!(
            inputs.install_headers().collect::<Vec<_>>(),
            ["message.pb.h", "service.pb.h", "service.grpc.pb.h"]
                .map(|name| (protobuf::OUTPUT_DIR, PathBuf::from(name)))
        );
        let needs: Vec<_> = inputs.needs().collect();
        assert_eq!(
            needs,
            [
                Need::new(Tool::Protoc, "app/message.proto"),
                Need::new(Tool::Protoc, "app/service.proto"),
                Need::new(Tool::GrpcCppPlugin, "app/service.proto"),
            ]
        );
    }
}
