//! The code-generation inputs of one library or program.

use super::{Build, Host, Need, Package, Plan, Role, Tool, Tools};
use crate::scripted::{self, CMakeUse, QmlModule, QmlResources};
use crate::system::{SysDep, System};
use easypp_core::{process, source::Lang};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone)]
pub struct Inputs {
    /// The commands that Lua scripts describe, in the order their objects are linked.
    pub scripted: Vec<scripted::Input>,
    /// Linker flags for the libraries of a QML module.
    pub link_flags: Vec<String>,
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
    pub build: Build<'a>,
}

impl Host for Context<'_> {
    fn tool(&self, tool: Tool) -> PathBuf {
        self.tools.path(tool).to_owned()
    }

    fn build(&self) -> Option<&Build<'_>> {
        Some(&self.build)
    }

    fn include(&self, dir: &Path, path: &Path) -> String {
        let project = "../".repeat(dir.components().count());
        format!("{project}{}", path.display())
    }

    fn only(&self, builds: &scripted::Only, word: OsString) -> Option<OsString> {
        let found = builds.program.as_deref().is_none_or(process::in_path);
        (builds.release == self.release && found).then_some(word)
    }

    fn tracks(&self) -> bool {
        true
    }
}

fn include_flag(dir: impl AsRef<Path>) -> String {
    format!("-I{}", dir.as_ref().display())
}

impl Inputs {
    pub fn is_empty(&self) -> bool {
        self.scripted.is_empty()
    }

    /// Project files that the generators read. Qt's CMake functions find those
    /// that their sources name.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.scripted.iter().flat_map(|input| {
            let imports = match input.cmake() {
                CMakeUse::Source => &[],
                CMakeUse::Run | CMakeUse::Skip => input.imports(),
            };
            std::iter::once(input.path()).chain(imports.iter().map(PathBuf::as_path))
        })
    }

    /// Generators these inputs run, in discovery order.
    pub fn needs(&self) -> impl Iterator<Item = Need<'_>> {
        let inputs = self.scripted.iter();
        inputs.filter_map(|input| Some(Need::new(input.tool()?, input.path())))
    }

    /// Project files that moc reads.
    pub fn moc_files(&self) -> impl Iterator<Item = &Path> {
        let moc = |input: &&scripted::Input| input.tool() == Some(Tool::Moc) && !input.follows();
        self.scripted.iter().filter(moc).map(scripted::Input::path)
    }

    /// Those that give a source of their own, unless another one includes it.
    pub fn moc_headers(&self) -> impl Iterator<Item = &Path> {
        self.moc_files().filter(|path| Lang::of(path).is_none())
    }

    /// The file with what moc found in them, for the QML modules of others.
    pub fn metatypes(&self) -> Option<&Path> {
        self.scripted.iter().find_map(scripted::Input::metatypes)
    }

    pub fn qml(&self) -> Option<&QmlResources> {
        self.scripted.iter().find_map(scripted::Input::qml)
    }

    pub fn qml_module(&self) -> Option<&QmlModule> {
        self.qml()?.module.as_ref()
    }

    /// Folders with the headers that the registration of QML types includes.
    pub fn qml_header_dirs(&self) -> BTreeSet<&Path> {
        self.moc_headers().filter_map(Path::parent).collect()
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
        self.scripted
            .iter()
            .any(|input| input.role() == Role::Source)
    }

    /// Generated resources register at startup even without a symbol reference.
    pub fn has_resources(&self) -> bool {
        self.scripted.iter().any(scripted::Input::is_resource)
    }

    /// Libraries the generated code uses, even when no source includes them.
    pub fn packages(&self, system: &System) -> Result<Vec<SysDep>, String> {
        let mut seen = BTreeSet::new();
        let mut packages = Vec::new();
        // Libraries that are only known by a header come last.
        let (headers, names): (Vec<_>, Vec<_>) = (self.scripted.iter())
            .flat_map(|input| input.packages().map(|package| (package, input.path())))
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
        if self.scripted.iter().any(scripted::Input::is_from_project) {
            flags.extend(["-iquote".into(), ".".into()]);
        }
        if self.qml_module().is_some() {
            flags.extend(self.qml_header_dirs().iter().map(include_flag));
        }
        flags
    }

    pub fn plan(&self, ctx: &Context) -> Plan {
        let mut plan = Plan::default();
        let component = ctx.gen_dir.to_string_lossy();
        for input in &self.scripted {
            // Joining an empty folder would add a separator.
            let dir = match input.directory() {
                "" => ctx.gen_dir.to_owned(),
                name => ctx.gen_dir.join(name),
            };
            input.plan(&mut plan, &dir, ctx, &component);
        }
        plan
    }

    /// One line per generator, for `easypp info`.
    pub fn summary(&self) -> Vec<String> {
        let listed = |qt| {
            let inputs = self.scripted.iter().filter(move |i| i.is_qt() == qt);
            inputs.filter(|i| i.counted().is_none() && !i.follows())
        };
        let mut qt = Vec::new();
        // These usually have many files.
        for tool in [Tool::Moc, Tool::Uic, Tool::Rcc] {
            let inputs = listed(true).filter(|input| input.tool() == Some(tool));
            let names = inputs.filter_map(|input| input.path().file_name());
            let names: Vec<_> = names.map(|name| name.to_string_lossy()).collect();
            if !names.is_empty() {
                qt.push(format!("{} {}", tool.name(), names.join(" ")));
            }
        }
        if let Some(qml) = self.qml() {
            qt.push(format!("qml: {} files", qml.files.len()));
        }
        let others = listed(true).filter(|input| {
            use Tool::{Moc, QmlTypeRegistrar, Rcc, Uic};
            !matches!(input.tool(), Some(Moc | Uic | Rcc | QmlTypeRegistrar))
        });
        qt.extend(others.map(scripted::Input::label));
        let mut counted = BTreeMap::<_, BTreeSet<_>>::new();
        for input in &self.scripted {
            if let Some(names) = input.counted() {
                let counted = counted.entry(names).or_default();
                counted.insert((input.path(), input.title()));
            }
        }
        for ((program, name), inputs) in counted {
            qt.push(format!("{program}: {} {name}", inputs.len()));
        }
        (!qt.is_empty())
            .then(|| format!("qt: {}", qt.join("; ")))
            .into_iter()
            .chain(listed(false).map(scripted::Input::label))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::HEADERS;

    #[test]
    fn plans_the_files_that_moc_generates() {
        let tools = Tools::from_paths([(Tool::Moc, "/qt/moc".into())]);
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        // The name in the #include belongs to the header in the same folder.
        std::fs::create_dir(path("c")).unwrap();
        std::fs::write(path("c/paint.cpp"), "#include \"moc_window.cpp\"\n").unwrap();
        let meta_objects = [
            "a/main.cpp",
            "b-c/window.hpp",
            "b/window.hpp",
            "a/window.hpp",
            "c/window.hpp",
        ]
        .map(path);
        let files = [&[path("c/paint.cpp")], &meta_objects[1..]].concat();
        let component = scripted::Component {
            base: dir.path(),
            files: &files,
            installed: &|_| false,
            soap: &[],
            meta_objects: &meta_objects,
            known: &Default::default(),
        };
        let mut includes = BTreeSet::from(["moc_window.cpp".to_owned()]);
        let scripts = [scripted::Script::built_in()];
        let inputs = Inputs {
            scripted: scripted::discover(&scripts, &component, &mut includes).unwrap(),
            ..Inputs::default()
        };
        let flags = [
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
        ]
        .map(String::from);
        let ctx = Context {
            release: true,
            tools: &tools,
            gen_dir: Path::new("gen"),
            build: Build {
                flags: &flags,
                link_flags: &[],
                predefines: Path::new("gen/moc_predefs.h"),
                metatypes: true,
                collect: false,
                library_metatypes: &[],
                options: &|path| {
                    let rule = path.ends_with("a/window.hpp");
                    rule.then(|| "-DRULE".to_owned()).into_iter().collect()
                },
                table: Default::default(),
            },
        };
        assert!(includes.is_empty());
        let plan = inputs.plan(&ctx);
        let after = |names: &[&str]| -> Vec<_> {
            let steps = plan.steps.iter().filter(|step| step.waits_for == names);
            steps
                .map(|step| (step.input.clone(), step.output.clone()))
                .collect()
        };
        assert_eq!(
            after(&[HEADERS]),
            [
                ("c/window.hpp", "gen/moc_window.cpp"),
                ("a/window.hpp", "gen/moc_window_2.cpp"),
                ("b/window.hpp", "gen/moc_window_3.cpp"),
                ("b-c/window.hpp", "gen/moc_window_4.cpp"),
            ]
            .map(|(input, output)| (path(input), PathBuf::from(output)))
        );
        // main.cpp can include moc_window.cpp. Writing both at once would leave
        // main.moc older than its input, and the next build would repeat it.
        assert_eq!(
            after(&[HEADERS, "moc"]),
            [(path("a/main.cpp"), PathBuf::from("gen/main.moc"))]
        );
        // Sources include the first one and main.moc.
        assert_eq!(
            plan.sources().collect::<Vec<_>>(),
            [
                "gen/moc_window_2.cpp",
                "gen/moc_window_3.cpp",
                "gen/moc_window_4.cpp"
            ]
            .map(Path::new)
        );
        let steps = &mut plan.steps.iter();
        let step = steps.find(|step| step.input.ends_with("a/window.hpp"));
        let step = step.unwrap();
        assert_eq!(
            step.cmd,
            [
                "/qt/moc",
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
                "--include",
                "gen/moc_predefs.h",
                "--output-dep-file",
                "--dep-file-path",
                "gen/moc_window_2.cpp.d",
                path("a/window.hpp").to_str().unwrap(),
                "-o",
                "gen/moc_window_2.cpp",
                "--output-json",
                "-DRULE",
            ]
        );
        assert_eq!(
            step.additional_outputs,
            ["gen/moc_window_2.cpp.d", "gen/moc_window_2.cpp.json"].map(Path::new)
        );
        assert_eq!(
            step.inputs,
            [path("a/window.hpp"), PathBuf::from("gen/moc_predefs.h")]
        );
    }

    #[test]
    fn resource_paths_follow_xml_text_and_ignore_comments() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("app.qrc");
        std::fs::write(
            &manifest,
            r#"<RCC><qresource>
                <!-- <file>unused.qml</file> -->
                <file alias="a>b">A &amp; B&#46;qml</file>
                <file>&unknown;.qml</file>
                <file><![CDATA[ data&more.txt ]]></file>
            </qresource></RCC>"#,
        )
        .unwrap();
        let component = scripted::Component {
            base: dir.path(),
            files: &[manifest],
            installed: &|_| false,
            soap: &[],
            meta_objects: &[],
            known: &Default::default(),
        };
        let scripts = [scripted::Script::built_in()];
        let inputs = scripted::discover(&scripts, &component, &mut BTreeSet::new()).unwrap();
        assert_eq!(
            inputs[0].imports(),
            ["A & B.qml", " data&more.txt "].map(|path| dir.path().join(path))
        );
    }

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
                        meta_objects: &[],
                        known: &Default::default(),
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
