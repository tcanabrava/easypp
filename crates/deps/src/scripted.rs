//! Code generators that a Lua script describes: easypp's own for Flex, Bison,
//! GLib, gettext, Protocol Buffers, Wayland, KConfig, SOAP, Qt D-Bus, Qt
//! translations and Qt shaders, and those that installed libraries ship. A
//! script names the files it recognizes and the commands for them. Easypp plans
//! and runs these like its other generators.

use crate::codegen::{self, DepfileFormat, Host, Package, Plan, Role, Stage, Step, Tool};
use crate::qt;
use crate::system::System;
use easypp_core::{
    layout, process,
    project_config::{SoapBackend, SoapBinding},
    source::{Lang, has_header_extension},
};
use glob::Pattern;
use mlua::{Error, FromLua, Function, Lua, LuaOptions, StdLib, Table, Value, chunk::ChunkMode};
use quick_xml::{Reader, XmlVersion, events::Event};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{self, Path, PathBuf};

/// The output folder for the generators of installed libraries.
pub const LIBRARY_DIR: &str = "library-generators";
/// The pkg-config variable that holds the path of a library's script.
pub const VARIABLE: &str = "easypp_generator";

/// The output folder with sources that `gdbus-codegen` writes.
pub const GDBUS_DIR: &str = "gdbus";
/// The output folder with sources that `protoc` writes.
pub const PROTOBUF_DIR: &str = "protobuf";
/// The output folder with SOAP bindings.
pub const SOAP_DIR: &str = "soap";

/// The fields of a `generator { ... }` declaration in any script.
const LIBRARY_FIELDS: [&str; 9] = [
    "command", "depfile", "describe", "files", "flags", "language", "name", "outputs", "packages",
];

/// Those that easypp's own scripts can also use.
const OWN_FIELDS: [&str; 31] = [
    // The output folder in CMake builds, if it has another name there.
    "cmake_directory",
    // A CMake package and its function that adds the generated sources to a
    // variable. CMake builds then use it instead of the command.
    "cmake_function",
    // For `easypp info`: a program and what to call its inputs. It then prints
    // their number instead of a line for each.
    "counted",
    // The program that wrote the depfile, if it has a format of its own.
    "depfile_format",
    // The output folder of the component. Without it, the component's own.
    "directory",
    // Find `packages` only by their exact names. "cmake" also finds the targets
    // of CMake packages.
    "exact",
    // Project folders to search instead of a component's. `/**` includes the
    // folders inside. The outputs are data files, relative to `share`.
    "folders",
    // An output of an earlier command, or a file from `writes`, that this one
    // reads instead of `input`.
    "from",
    // The generated source includes files by their path from the project folder.
    "from_project",
    // Other project files that the command reads, as `{import1}` and so on. A
    // generated source includes them as `{include1}`.
    "imports",
    // Describe `files` together, even without any, if the component includes a
    // header with such a name.
    "includes",
    // The generated source includes the output of moc itself.
    "includes_moc",
    // Set by `describe` for `together`: the file or folder that the command reads.
    "input",
    // What to install when the program is missing.
    "install",
    // What moc writes for the generated header.
    "moc",
    // A second program that the first one runs, and what to install for it.
    "plugin",
    // A folder of its own, for a program that also writes undeclared files.
    "private",
    // Headers of `packages` that need no other library.
    "provides",
    // Install the generated headers with a library.
    "public",
    // The generated code belongs to Qt's. It is made and linked before that of
    // the other scripts.
    "qt",
    // Other outputs of earlier commands that this one also reads.
    "reads",
    // Run the program by its full path.
    "resolve",
    // The output registers itself when a program starts, so programs link it
    // even from a static library. The other commands of a `together` belong to it.
    "resource",
    // The folder that inputs name each other from. Outputs can then use the
    // path from there, as `{relative}`, and are included by that path.
    "root",
    // The table in easypp.conf with settings for `component.settings`.
    "settings",
    // Files that the program's installation has in `share`, as placeholders. A
    // name that ends in a slash is a folder. A list inside `command` is left
    // out if one of its files is missing.
    "share",
    // The program writes the output to its standard output.
    "stdout",
    // What easypp calls the inputs. `counted` counts those with another title
    // separately, even for the same file.
    "title",
    // `describe` gets a list of all files, and what the component includes. It
    // returns one command or a list of them.
    "together",
    // For `together`: take only files from this folder of a component.
    "within",
    // Other files to write, with their contents.
    "writes",
];

/// The loaded script of one library, or one of easypp's own.
pub struct Script {
    /// The pkg-config package that ships it.
    package: Option<String>,
    path: PathBuf,
    /// Variables of the library's `.pc` file.
    variables: BTreeMap<String, String>,
    /// The fields that a declaration can have.
    fields: Vec<&'static str>,
    rules: Vec<Rule>,
    /// The tables in `rules` belong to this state.
    lua: Lua,
}

struct Rule {
    files: Vec<Pattern>,
    /// The language of the code inside the files.
    language: Option<Lang>,
    /// Compiler flags for the generated sources.
    flags: Vec<String>,
    folders: Vec<String>,
    includes: Vec<Pattern>,
    settings: bool,
    together: bool,
    resource: bool,
    within: Option<String>,
    table: Table,
}

/// A part of a command. The host decides how to write paths and variables.
#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Text(String),
    Variable {
        name: String,
        value: String,
    },
    Input,
    InputDir,
    Output(usize),
    OutputDir,
    Depfile,
    /// A C identifier for the component, and the number of the resource in it.
    Component,
    Index,
    /// A longer identifier that no other component can have.
    ComponentId,
    Plugin,
    Root,
    Import(usize),
    /// An import, as the generated source includes it.
    Include(usize),
    /// A file from the program's `share` folder.
    Share(String),
}

/// An argument of a command.
#[derive(Clone, Debug)]
struct Word {
    pieces: Vec<Piece>,
    /// The files from `share` that it needs. Without them it is left out.
    share: Vec<String>,
    only: Option<Only>,
}

/// The builds that an argument is for.
#[derive(Clone, Debug)]
pub struct Only {
    pub release: bool,
    /// A program that must also be on PATH.
    pub program: Option<String>,
}

/// A program that has to be on PATH.
#[derive(Clone, Debug)]
struct Program {
    name: String,
    /// What to install when it is missing.
    install: String,
    path: OsString,
}

/// One project file and the command that turns it into code or data.
#[derive(Clone, Debug)]
pub struct Input {
    path: PathBuf,
    /// The files that the command reads if `path` is a folder.
    files: Vec<PathBuf>,
    script: PathBuf,
    executable: OsString,
    name: String,
    title: Option<String>,
    install: Option<String>,
    /// A program that easypp looks up in the folders of its framework.
    tool: Option<Tool>,
    counted: Option<(String, String)>,
    cmake_directory: Option<String>,
    cmake_function: Option<(String, String)>,
    /// Whether it belongs to the generators of Qt.
    qt: bool,
    /// Other project files that the command reads.
    imports: Vec<PathBuf>,
    /// The generated file that it reads instead of `path`.
    from: Option<PathBuf>,
    /// Other generated files that it reads.
    reads: Vec<PathBuf>,
    stage: Stage,
    from_project: bool,
    moc: Option<PathBuf>,
    includes_moc: bool,
    provides: Vec<String>,
    /// Files in the `share` folder of the program's installation.
    share: BTreeMap<String, String>,
    writes: Vec<(PathBuf, String)>,
    stdout: bool,
    package: Option<String>,
    /// The folder for its outputs. Empty for that of the component.
    directory: String,
    /// The outputs are data files of the project.
    data: bool,
    public: bool,
    resource: Option<usize>,
    language: Option<Lang>,
    flags: Vec<String>,
    command: Vec<Word>,
    /// Relative to the output folder.
    outputs: Vec<PathBuf>,
    depfile: Option<PathBuf>,
    /// A folder of its own, for a program that also writes undeclared files.
    private: Option<PathBuf>,
    plugin: Option<Program>,
    root: Option<PathBuf>,
    depfile_format: DepfileFormat,
    exact: Exact,
    /// pkg-config packages that the generated code uses, or a header of one in
    /// angle brackets.
    packages: Vec<String>,
}

/// How to find a package by its name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Exact {
    No,
    Yes,
    /// Also the targets of CMake packages.
    CMake,
}

/// What the scripts can learn about a component.
pub struct Component<'a> {
    pub base: &'a Path,
    /// The files it owns.
    pub files: &'a [PathBuf],
    /// Whether a library has a header.
    pub installed: &'a dyn Fn(&str) -> bool,
    pub soap: &'a [SoapBinding],
    /// The name of its QML module.
    pub qml_module: Option<&'a str>,
}

impl Component<'_> {
    /// The `[[soap]]` entries for this component.
    fn settings(&self) -> impl Iterator<Item = &SoapBinding> {
        self.soap
            .iter()
            .filter(|entry| match entry.component.as_deref() {
                Some(component) => component == self.base,
                None => self.files.contains(&entry.wsdl),
            })
    }
}

impl Script {
    /// The generators that easypp supports itself.
    pub fn built_in() -> Self {
        // Their commands run, and their objects are linked, in this order.
        let chunks = [
            ("common.lua", include_str!("common.lua")),
            ("wayland.lua", include_str!("wayland.lua")),
            ("kconfig.lua", include_str!("kconfig.lua")),
            ("dbus.lua", include_str!("dbus.lua")),
            ("translations.lua", include_str!("translations.lua")),
            ("shaders.lua", include_str!("shaders.lua")),
            ("gettext.lua", include_str!("gettext.lua")),
            ("grammar.lua", include_str!("grammar.lua")),
            ("glib.lua", include_str!("glib.lua")),
            ("protobuf.lua", include_str!("protobuf.lua")),
            ("soap.lua", include_str!("soap.lua")),
        ];
        let fields = [&LIBRARY_FIELDS[..], &OWN_FIELDS].concat();
        let (lua, rules) = run(&chunks, fields.clone()).expect("valid built-in scripts");
        add_helpers(&lua).expect("a new Lua state");
        Self {
            package: None,
            path: PathBuf::new(),
            variables: BTreeMap::new(),
            fields,
            rules,
            lua,
        }
    }

    /// Load the generator of the pkg-config package `package`.
    pub fn load(package: &str, system: &System) -> Result<Self, String> {
        let variables = &system
            .snapshot()
            .packages
            .iter()
            .find(|found| found.name == package)
            .ok_or_else(|| {
                format!(
                    "generators: pkg-config cannot find {package}. Install its development package"
                )
            })?
            .generator;
        let path = variables.get(VARIABLE).map(PathBuf::from).ok_or_else(|| {
            format!(
                "generators: {package} ships no generator. Its {package}.pc does not set {VARIABLE}"
            )
        })?;
        let fail = |error: String| {
            format!(
                "generators: cannot load {} of {package}: {error}",
                path.display()
            )
        };
        if !path.is_absolute() {
            return Err(fail(format!("{VARIABLE} must be an absolute path")));
        }
        let text = fs::read_to_string(&path).map_err(|error| fail(error.to_string()))?;
        let (lua, rules) = run(&[(&path.to_string_lossy(), &text)], LIBRARY_FIELDS.to_vec())
            .map_err(|error| fail(message(&error)))?;
        Ok(Self {
            package: Some(package.to_owned()),
            path,
            variables: variables.clone(),
            fields: LIBRARY_FIELDS.to_vec(),
            rules,
            lua,
        })
    }

    fn rules_for(&self, path: &Path) -> impl Iterator<Item = &Rule> {
        self.rules.iter().filter(|rule| rule.recognizes(path))
    }

    /// The command for a file, unless the script skips it. `index` counts
    /// resources.
    fn describe(&self, rule: &Rule, path: &Path, index: usize) -> mlua::Result<Option<Input>> {
        let files = [path.to_owned()];
        let Some(describe) = rule.table.get::<Option<Function>>("describe")? else {
            return self.input(rule, None, &files, index).map(Some);
        };
        let described = describe.call::<Option<Table>>(file_table(&self.lua, path)?)?;
        described
            .map(|table| self.input(rule, Some(table), &files, index))
            .transpose()
    }

    /// What `describe` learns about a component: its folder, and the headers it
    /// includes that the project does not have. Of those that the rule asks for,
    /// `installed` has the ones of a library. `files()` lists all files of the
    /// component, `settings` has its settings from easypp.conf, and `qml_module`
    /// is the name of its QML module.
    fn component(
        &self,
        rule: &Rule,
        of: &Component,
        unresolved: &BTreeSet<String>,
    ) -> mlua::Result<Table> {
        let component = self.lua.create_table()?;
        let folder = of.base.to_str().map(|base| base.replace('\\', "/"));
        component.set("folder", folder)?;
        component.set("qml_module", of.qml_module)?;
        let includes = unresolved.iter().map(|name| (name.as_str(), true));
        component.set("includes", self.lua.create_table_from(includes)?)?;
        let installed = unresolved
            .iter()
            .filter(|name| rule.includes(name) && (of.installed)(name))
            .map(|name| (name.as_str(), true));
        component.set("installed", self.lua.create_table_from(installed)?)?;
        if rule.settings {
            let settings = of.settings().map(|setting| {
                let table = file_table(&self.lua, &setting.wsdl)?;
                let backend = match setting.backend {
                    SoapBackend::Kdsoap => "kdsoap",
                    SoapBackend::Gsoap => "gsoap",
                };
                table.set("backend", backend)?;
                table.set("header", setting.header.as_deref())?;
                Ok(table)
            });
            component.set("settings", settings.collect::<mlua::Result<Vec<_>>>()?)?;
        }
        let files = of.files.to_vec();
        let files = self.lua.create_function(move |lua, ()| {
            let files = files.iter().filter(|path| path.to_str().is_some());
            let tables = files.map(|path| {
                let file = file_table(lua, path)?;
                let language = match Lang::of(path) {
                    Some(Lang::C) => Some("c"),
                    Some(Lang::Cpp) => Some("c++"),
                    _ => None,
                };
                file.set("language", language)?;
                file.set("header", has_header_extension(path))?;
                Ok(file)
            });
            tables.collect::<mlua::Result<Vec<_>>>()
        })?;
        component.set("files", files)?;
        Ok(component)
    }

    /// The commands for all these files.
    fn describe_together(
        &self,
        rule: &Rule,
        files: &[PathBuf],
        component: Option<Table>,
    ) -> mlua::Result<Vec<Input>> {
        let tables = files.iter().map(|path| {
            if path.to_str().is_some() {
                return file_table(&self.lua, path);
            }
            let error = format!("the path {} is not valid UTF-8", path.display());
            Err(Error::runtime(error))
        });
        let tables = tables.collect::<mlua::Result<Vec<_>>>()?;
        let describe = rule.table.get::<Function>("describe")?;
        let Some(described) = describe.call::<Option<Table>>((tables, component))? else {
            return Ok(Vec::new());
        };
        let commands = if described.contains_key("input")? {
            vec![described]
        } else {
            described.sequence_values().collect::<mlua::Result<_>>()?
        };
        let commands = commands.into_iter();
        let mut commands = commands
            .map(|table| self.input(rule, Some(table), files, 0))
            .collect::<mlua::Result<Vec<_>>>()?;
        // Commands that read an output run in a later stage than its command.
        let read = commands.iter().flat_map(Input::generated).cloned();
        let read: BTreeSet<_> = read.collect();
        let mut made = BTreeMap::new();
        for command in &mut commands {
            if command.outputs.iter().any(|path| read.contains(path)) {
                command.stage = Stage::Input;
            }
            let after = command.generated().filter_map(|path| made.get(path)).max();
            command.stage = command.stage.max(match after {
                None => Stage::Input,
                Some(Stage::Input) => Stage::Prepare,
                Some(_) => Stage::Generate,
            });
            let outputs = command.outputs.iter().cloned();
            made.extend(outputs.map(|path| (path, command.stage)));
        }
        Ok(commands)
    }

    fn input(
        &self,
        rule: &Rule,
        described: Option<Table>,
        files: &[PathBuf],
        index: usize,
    ) -> mlua::Result<Input> {
        if let Some(table) = &described {
            let fixed = ["describe", "files", "flags", "language"];
            for name in fixed {
                if table.contains_key(name)? {
                    let error = format!("describe cannot return the field '{name}'");
                    return Err(Error::runtime(error));
                }
            }
            check_fields(table, &self.fields)?;
        }
        let get = |field: &str| -> mlua::Result<Value> {
            let own = described.as_ref().map(|table| table.get(field));
            match own.transpose()? {
                None | Some(Value::Nil) => rule.table.get(field),
                Some(value) => Ok(value),
            }
        };
        let list = |field: &str| -> mlua::Result<Vec<String>> {
            match get(field)? {
                Value::Nil => Ok(Vec::new()),
                value => strings(field, value),
            }
        };
        let optional = |field: &str| -> mlua::Result<Option<String>> {
            match get(field)? {
                Value::Nil => Ok(None),
                value => string(field, value).map(Some),
            }
        };
        let flag = |field: &str| -> mlua::Result<bool> { bool::from_lua(get(field)?, &self.lua) };
        let input = optional("input")?.map(PathBuf::from);
        let path = input.as_ref().unwrap_or_else(|| &files[0]);
        let (name, stem) = (text(path.file_name())?, text(path.file_stem())?);
        let mut fixed = vec![("name", name), ("stem", stem)];
        let root = optional("root")?.map(PathBuf::from);
        let relative = root.as_ref().and_then(|root| path.strip_prefix(root).ok());
        let relative = relative.map(|path| path.with_extension(""));
        if let Some(relative) = &relative {
            fixed.push(("relative", text(Some(relative.as_os_str()))?));
        }
        let plugin = match list("plugin")?.as_slice() {
            [name, install] => Some(Program {
                name: name.clone(),
                install: install.clone(),
                path: process::executable_in_path(name)
                    .map_or_else(|| name.into(), PathBuf::into_os_string),
            }),
            _ => None,
        };
        let imports: Vec<_> = list("imports")?.into_iter().map(PathBuf::from).collect();
        let table = |field: &str| -> mlua::Result<BTreeMap<String, String>> {
            Ok(Option::from_lua(get(field)?, &self.lua)?.unwrap_or_default())
        };
        let share = table("share")?;
        let templates = Templates {
            script: self,
            fixed,
            imports: imports.len(),
            share: share.keys().cloned().collect(),
            has_plugin: plugin.is_some(),
            has_root: root.is_some(),
            index: rule.resource.then_some(index),
        };

        let outputs = list("outputs")?
            .iter()
            .map(|output| templates.output(output))
            .collect::<mlua::Result<Vec<_>>>()?;
        if outputs.is_empty() {
            return Err(Error::runtime("outputs must name at least one file"));
        }
        let output = |field: &str| -> mlua::Result<Option<PathBuf>> {
            let path = optional(field)?;
            path.map(|path| templates.output(&path)).transpose()
        };
        let depfile = output("depfile")?;
        let mut command = Vec::new();
        for words in self.words(get("command")?)? {
            let group = matches!(words, Words::Group(..));
            let (words, only) = match words {
                Words::One(word) => (vec![word], None),
                Words::Group(words, only) => (words, only),
            };
            let words = words
                .iter()
                .map(|word| templates.word(word, outputs.len(), depfile.is_some()))
                .collect::<mlua::Result<Vec<_>>>()?;
            let share = words.iter().flatten().filter_map(|piece| match piece {
                Piece::Share(name) if group => Some(name.clone()),
                _ => None,
            });
            let share: Vec<_> = share.collect();
            command.extend(words.into_iter().map(|pieces| Word {
                pieces,
                share: share.clone(),
                only: only.clone(),
            }));
        }
        let mut executable = executable(command.first().map(|word| &word.pieces))?;
        let tool = match self.package {
            Some(_) => None,
            None => executable.to_str().and_then(Tool::named),
        };
        if flag("resolve")?
            && let Some(path) = executable.to_str().and_then(process::executable_in_path)
        {
            executable = path.into();
        }
        let pair = |field: &str| -> mlua::Result<Option<(String, String)>> {
            Ok(match list(field)?.as_slice() {
                [first, second] => Some((first.clone(), second.clone())),
                _ => None,
            })
        };
        let exact = match (&self.package, get("exact")?) {
            (Some(_), _) => Exact::Yes,
            (None, Value::String(_)) => Exact::CMake,
            (None, Value::Boolean(true)) => Exact::Yes,
            _ => Exact::No,
        };
        let name = optional("name")?.or_else(|| self.package.clone());
        let directory = match self.package {
            Some(_) => Some(LIBRARY_DIR.to_owned()),
            None => optional("directory")?,
        };
        Ok(Input {
            path: path.clone(),
            files: input
                .iter()
                .flat_map(|folder| files_in(folder, files))
                .collect(),
            script: self.path.clone(),
            executable,
            name: name.unwrap_or_default(),
            title: optional("title")?,
            install: optional("install")?,
            tool,
            counted: pair("counted")?,
            cmake_directory: optional("cmake_directory")?,
            cmake_function: pair("cmake_function")?,
            qt: flag("qt")?,
            imports,
            from: output("from")?,
            reads: list("reads")?
                .iter()
                .map(|path| templates.output(path))
                .collect::<mlua::Result<_>>()?,
            stage: match rule.resource {
                true => Stage::Generate,
                false => Stage::Prepare,
            },
            from_project: flag("from_project")?,
            moc: output("moc")?,
            includes_moc: flag("includes_moc")?,
            provides: list("provides")?,
            share,
            writes: table("writes")?
                .into_iter()
                .map(|(path, text)| Ok((templates.output(&path)?, text)))
                .collect::<mlua::Result<_>>()?,
            stdout: flag("stdout")?,
            package: self.package.clone(),
            directory: directory.unwrap_or_default(),
            data: !rule.folders.is_empty(),
            public: self.package.is_some() || flag("public")?,
            resource: rule.resource.then_some(index),
            language: rule.language,
            flags: rule.flags.clone(),
            command,
            outputs,
            depfile,
            packages: list("packages")?,
            private: output("private")?,
            plugin,
            root,
            depfile_format: match optional("depfile_format")?.as_deref() {
                Some("glib") => DepfileFormat::Glib,
                Some("protoc") => DepfileFormat::Protoc,
                Some("qsb") => DepfileFormat::Qsb,
                _ => DepfileFormat::Make,
            },
            exact,
        })
    }

    /// The words of a command. Easypp's own scripts can group some in a list.
    /// With `build` as "debug" or "release", only such builds pass them, and
    /// with `program` only if that one is on PATH too.
    fn words(&self, command: Value) -> mlua::Result<Vec<Words>> {
        match command {
            Value::Table(list) if self.package.is_none() => list
                .sequence_values()
                .map(|word| match word? {
                    Value::Table(words) => {
                        let build = words.get::<Option<String>>("build")?;
                        let only = match build.as_deref() {
                            None => None,
                            Some(build @ ("debug" | "release")) => Some(Only {
                                release: build == "release",
                                program: words.get("program")?,
                            }),
                            Some(other) => {
                                let error = format!("unknown build type \"{other}\"");
                                return Err(Error::runtime(error));
                            }
                        };
                        Ok(Words::Group(strings("command", Value::Table(words))?, only))
                    }
                    word => string("command", word).map(Words::One),
                })
                .collect(),
            Value::Nil => Ok(Vec::new()),
            command => Ok(strings("command", command)?
                .into_iter()
                .map(Words::One)
                .collect()),
        }
    }
}

enum Words {
    One(String),
    Group(Vec<String>, Option<Only>),
}

impl Rule {
    fn matches(&self, name: &Path) -> bool {
        self.files.iter().any(|files| files.matches_path(name))
    }

    fn matches_path(&self, path: &Path) -> bool {
        self.matches(Path::new(path.file_name().unwrap_or_default()))
    }

    /// Whether it describes this file of a component on its own.
    fn recognizes(&self, path: &Path) -> bool {
        self.folders.is_empty() && !self.together && self.matches_path(path)
    }

    /// Whether it describes this file of a component together with others.
    fn takes(&self, base: &Path, path: &Path) -> bool {
        let Some(folder) = &self.within else {
            return self.matches_path(path);
        };
        // Other encodings are an error here, instead of a file that is missing.
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        path.starts_with(base.join(folder)) && self.matches(Path::new(&*name))
    }

    fn includes(&self, header: &str) -> bool {
        self.includes.iter().any(|headers| headers.matches(header))
    }

    /// The files in the project folders of the rule.
    fn project_files(&self) -> Vec<PathBuf> {
        let mut found: Vec<_> = self
            .folders
            .iter()
            .flat_map(|folder| match folder.strip_suffix("/**") {
                Some(root) => layout::walk(Path::new(root)),
                None => layout::sorted_entries(Path::new(folder)),
            })
            .collect();
        found.retain(|path| self.matches_path(path) && path.is_file());
        found
    }
}

/// What `describe` learns about a file.
fn file_table(lua: &Lua, path: &Path) -> mlua::Result<Table> {
    let file = lua.create_table()?;
    file.set("name", text(path.file_name())?)?;
    file.set("stem", text(path.file_stem())?)?;
    file.set("path", path.to_str())?;
    // Most scripts do not need it, so other encodings are not an error.
    let folder = path.parent().unwrap_or(Path::new(""));
    let parts = folder.iter().map(OsStr::to_str).collect::<Option<Vec<_>>>();
    file.set("folder", parts.map(|parts| parts.join("/")))?;
    let source = path.to_owned();
    let read = lua.create_function(move |lua, ()| {
        lua.create_string(fs::read_to_string(&source).map_err(Error::external)?)
    })?;
    file.set("read", read)?;
    Ok(file)
}

fn text(part: Option<&OsStr>) -> mlua::Result<&str> {
    part.and_then(OsStr::to_str)
        .ok_or_else(|| Error::runtime("the filename is not valid UTF-8"))
}

fn files_in(folder: &Path, files: &[PathBuf]) -> impl Iterator<Item = PathBuf> {
    let files = files
        .iter()
        .filter(move |path| path.parent() == Some(folder));
    files.cloned()
}

/// Run scripts and collect their `generator { ... }` declarations. They only
/// describe commands, so they can neither start programs nor read other files.
fn run(chunks: &[(&str, &str)], fields: Vec<&'static str>) -> mlua::Result<(Lua, Vec<Rule>)> {
    let lua = Lua::new_with(StdLib::STRING | StdLib::TABLE, LuaOptions::default())?;
    let globals = lua.globals();
    // Standard output belongs to easypp.
    for name in ["dofile", "loadfile", "load", "print"] {
        globals.set(name, Value::Nil)?;
    }
    let declared = lua.create_table()?;
    let tables = declared.clone();
    globals.set(
        "generator",
        lua.create_function(move |_, table: Table| {
            check_fields(&table, &fields)?;
            tables.push(table)
        })?,
    )?;
    for (path, text) in chunks {
        lua.load(*text)
            .set_name(format!("@{path}"))
            .set_mode(ChunkMode::Text)
            .exec()?;
    }
    let rules = declared
        .sequence_values::<Table>()
        .map(|table| {
            let table = table?;
            let language = match table.get("language")? {
                Value::Nil => None,
                value => Some(match string("language", value)?.as_str() {
                    "c" => Lang::C,
                    "c++" => Lang::Cpp,
                    other => {
                        let error = format!("language must be \"c\" or \"c++\", not \"{other}\"");
                        return Err(Error::runtime(error));
                    }
                }),
            };
            let list = |field: &str| match table.get(field)? {
                Value::Nil => Ok(Vec::new()),
                value => strings(field, value),
            };
            let patterns = |names: Vec<String>| {
                let patterns = names.iter().map(|name| Pattern::new(name));
                patterns.collect::<Result<_, _>>().map_err(Error::external)
            };
            Ok(Rule {
                files: patterns(strings("files", table.get("files")?)?)?,
                includes: patterns(list("includes")?)?,
                language,
                flags: list("flags")?,
                folders: list("folders")?,
                settings: table.contains_key("settings")?,
                together: table.get("together")?,
                resource: table.get("resource")?,
                within: table.get("within")?,
                table,
            })
        })
        .collect::<mlua::Result<Vec<_>>>()?;
    if rules.is_empty() {
        return Err(Error::runtime("the script declares no generator"));
    }
    Ok((lua, rules))
}

/// Functions for easypp's own scripts.
fn add_helpers(lua: &Lua) -> mlua::Result<()> {
    // xml(path, { tag = attributes, ... }) lists the elements with these
    // attributes. `root` is the tag of the first element. Without a list, nil,
    // the reason and whether the file is readable.
    let xml = lua.create_function(|lua, (path, wanted): (String, Table)| {
        let mut tags = BTreeMap::new();
        for pair in wanted.pairs::<String, Value>() {
            let (tag, attributes) = pair?;
            tags.insert(tag, strings("xml", attributes)?);
        }
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => return Ok((None, Some(error.to_string()), false)),
        };
        let (root, found) = match xml_elements(&text, &tags) {
            Ok(found) => found,
            Err(error) => return Ok((None, Some(error.to_string()), true)),
        };
        let elements = lua.create_table()?;
        elements.set("root", root)?;
        for (tag, value) in found {
            elements.push(lua.create_table_from([("tag", tag), ("value", value)])?)?;
        }
        Ok((Some(elements), None, true))
    })?;
    lua.globals().set("xml", xml)?;
    // project_file(folder, name) is the file that others in `folder` call
    // `name`, and its path. `real` is where it is in the project, unless it is
    // outside. Without a file, nil, the path and the reason.
    let project_file = lua.create_function(|lua, (folder, name): (String, String)| {
        let path = Path::new(&folder).join(name);
        let shown = path.to_string_lossy().into_owned();
        let real = match path.canonicalize() {
            Ok(real) if real.is_file() => real,
            Ok(_) => return Ok((None, shown, Some("it is not a file".to_owned()))),
            Err(error) => return Ok((None, shown, Some(error.to_string()))),
        };
        let file = file_table(lua, &path)?;
        let root = env::current_dir().and_then(|root| root.canonicalize());
        let root = root.map_err(Error::external)?;
        if let Ok(inside) = real.strip_prefix(root) {
            let inside = inside.to_str().map(|path| path.replace('\\', "/"));
            file.set("real", inside)?;
        }
        Ok((Some(file), shown, None))
    })?;
    lua.globals().set("project_file", project_file)?;
    // data_files(packages, folders, pattern) lists installed data files, first
    // those in the `pkgdatadir` of the pkg-config packages, then those in the
    // folders with these names in XDG_DATA_DIRS.
    let data_files = lua.create_function(
        |lua, (packages, folders, files): (Vec<String>, Vec<String>, String)| {
            let folders = folders.iter().map(|name| Pattern::new(name));
            let folders = folders
                .collect::<Result<Vec<_>, _>>()
                .map_err(Error::external)?;
            let files = Pattern::new(&files).map_err(Error::external)?;
            let found = data_folders(&packages, &folders)
                .into_iter()
                .flat_map(|folder| layout::walk(&folder))
                .filter(|path| files.matches_path(Path::new(path.file_name().unwrap_or_default())))
                .filter(|path| path.to_str().is_some());
            found
                .map(|path| file_table(lua, &path))
                .collect::<mlua::Result<Vec<_>>>()
        },
    )?;
    lua.globals().set("data_files", data_files)
}

/// The tag of the first element, and the tags and values of the wanted
/// attributes in document order. Namespaces of tags are ignored.
#[expect(clippy::type_complexity, reason = "pairs of tags and values")]
fn xml_elements(
    text: &str,
    wanted: &BTreeMap<String, Vec<String>>,
) -> Result<(Option<String>, Vec<(String, String)>), quick_xml::Error> {
    let mut reader = Reader::from_str(text);
    let mut root = None;
    let mut found = Vec::new();
    loop {
        match reader.read_event()? {
            Event::Start(node) | Event::Empty(node) => {
                let tag = node.local_name();
                let tag: &str = tag.as_ref();
                root.get_or_insert_with(|| tag.to_owned());
                let Some(names) = wanted.get(tag) else {
                    continue;
                };
                for attribute in node.attributes() {
                    let attribute = attribute?;
                    let name: &str = attribute.key.as_ref();
                    if names.iter().any(|wanted| wanted == name) {
                        let value = attribute.normalized_value(XmlVersion::Implicit1_0)?;
                        found.push((tag.to_owned(), value.into_owned()));
                    }
                }
            }
            Event::Eof => return Ok((root, found)),
            _ => {}
        }
    }
}

fn data_folders(packages: &[String], names: &[Pattern]) -> Vec<PathBuf> {
    let mut folders: Vec<_> = packages
        .iter()
        .filter_map(|name| {
            let bytes = crate::system::pkg_variable(name, "pkgdatadir")?;
            let dir = std::str::from_utf8(&bytes).ok()?;
            (!dir.trim().is_empty()).then(|| PathBuf::from(dir.trim()))
        })
        .collect();
    let data_dirs = env::var_os("XDG_DATA_DIRS")
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    for data_dir in env::split_paths(&data_dirs).filter(|dir| dir.is_absolute()) {
        let mut found: Vec<_> = fs::read_dir(data_dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| {
                let name = entry.file_name();
                names
                    .iter()
                    .any(|names| names.matches_path(Path::new(&name)))
            })
            .map(|entry| entry.path())
            .collect();
        found.sort();
        folders.extend(found);
    }
    folders
}

fn check_fields(table: &Table, fields: &[&str]) -> mlua::Result<()> {
    for pair in table.pairs::<Value, Value>() {
        let name = pair?.0.to_string()?;
        if !fields.contains(&name.as_str()) {
            return Err(Error::runtime(format!(
                "unknown field '{name}' in a generator. Use {}",
                fields.join(", ")
            )));
        }
    }
    Ok(())
}

fn string(field: &str, value: Value) -> mlua::Result<String> {
    match value {
        Value::String(text) => Ok(text.to_str()?.to_owned()),
        other => Err(Error::runtime(format!(
            "{field} must be a string, not a {}",
            other.type_name()
        ))),
    }
}

/// One string, or a list of them.
fn strings(field: &str, value: Value) -> mlua::Result<Vec<String>> {
    match value {
        Value::Table(list) => list
            .sequence_values()
            .map(|item| string(field, item?))
            .collect(),
        value => Ok(vec![string(field, value)?]),
    }
}

/// Lua's own message already names the script and the line.
fn message(error: &Error) -> String {
    match error {
        Error::RuntimeError(text) => text.clone(),
        Error::CallbackError { cause, .. } => message(cause),
        other => other.to_string(),
    }
    .split("\nstack traceback:")
    .next()
    .unwrap_or_default()
    .to_owned()
}

struct Templates<'a> {
    script: &'a Script,
    fixed: Vec<(&'static str, &'a str)>,
    imports: usize,
    share: Vec<String>,
    has_plugin: bool,
    has_root: bool,
    /// The number of a resource in its component.
    index: Option<usize>,
}

impl Templates<'_> {
    /// Split `text` at its `{placeholders}`. `{{` and `}}` are plain braces.
    fn parse(
        &self,
        text: &str,
        resolve: impl Fn(&str) -> Option<Piece>,
    ) -> mlua::Result<Vec<Piece>> {
        let mut pieces = Vec::new();
        let mut plain = String::new();
        let mut rest = text;
        while let Some(at) = rest.find(['{', '}']) {
            plain.push_str(&rest[..at]);
            let brace = &rest[at..=at];
            rest = &rest[at + 1..];
            if let Some(after) = rest.strip_prefix(brace) {
                plain.push_str(brace);
                rest = after;
                continue;
            }
            let (name, after) = Some(rest)
                .filter(|_| brace == "{")
                .and_then(|rest| rest.split_once('}'))
                .ok_or_else(|| {
                    Error::runtime(format!(
                        "unmatched brace in \"{text}\". Write {{{{ or }}}} for a plain one"
                    ))
                })?;
            rest = after;
            if let Some((_, value)) = self.fixed.iter().find(|(fixed, _)| *fixed == name) {
                plain.push_str(value);
                continue;
            }
            let piece = resolve(name).ok_or_else(|| {
                Error::runtime(format!("unknown placeholder {{{name}}} in \"{text}\""))
            })?;
            if !plain.is_empty() {
                pieces.push(Piece::Text(std::mem::take(&mut plain)));
            }
            pieces.push(piece);
        }
        plain.push_str(rest);
        if !plain.is_empty() {
            pieces.push(Piece::Text(plain));
        }
        Ok(pieces)
    }

    fn output(&self, text: &str) -> mlua::Result<PathBuf> {
        let index = |name: &str| {
            let index = self.index.filter(|_| name == "index")?;
            Some(Piece::Text(index.to_string()))
        };
        let pieces = self.parse(text, index)?;
        let text_of = |piece| match piece {
            Piece::Text(text) => text,
            _ => unreachable!("outputs are plain text"),
        };
        let path = PathBuf::from(pieces.into_iter().map(text_of).collect::<String>());
        let inside = path
            .components()
            .all(|part| matches!(part, path::Component::Normal(_)));
        if path.as_os_str().is_empty() || !inside {
            return Err(Error::runtime(format!(
                "\"{text}\" must be a path inside the output folder"
            )));
        }
        Ok(path)
    }

    fn word(&self, text: &str, outputs: usize, depfile: bool) -> mlua::Result<Vec<Piece>> {
        self.parse(text, |name| match name {
            "input" => Some(Piece::Input),
            "input_dir" => Some(Piece::InputDir),
            "component" => self.index.map(|_| Piece::Component),
            "component_id" => self.index.map(|_| Piece::ComponentId),
            "index" => self.index.map(|_| Piece::Index),
            "plugin" => self.has_plugin.then_some(Piece::Plugin),
            "root" => self.has_root.then_some(Piece::Root),
            "output_dir" => Some(Piece::OutputDir),
            "depfile" => depfile.then_some(Piece::Depfile),
            _ => {
                if let Some(index) = name.strip_prefix("output").and_then(|n| n.parse().ok()) {
                    return (1..=outputs)
                        .contains(&index)
                        .then_some(Piece::Output(index - 1));
                }
                for (prefix, piece) in [
                    ("import", Piece::Import as fn(usize) -> Piece),
                    ("include", Piece::Include),
                ] {
                    if let Some(index) = name.strip_prefix(prefix).and_then(|n| n.parse().ok()) {
                        return (1..=self.imports)
                            .contains(&index)
                            .then(|| piece(index - 1));
                    }
                }
                if self.share.iter().any(|file| file == name) {
                    return Some(Piece::Share(name.to_owned()));
                }
                let value = self.script.variables.get(name)?;
                Some(Piece::Variable {
                    name: name.to_owned(),
                    value: value.clone(),
                })
            }
        })
    }
}

/// The name of a program that has to be found on PATH.
fn bare_name(word: &[Piece]) -> Option<&str> {
    match word {
        [Piece::Text(name)] if !name.contains(['/', '\\']) => Some(name),
        _ => None,
    }
}

/// The program of a command on this machine.
fn executable(word: Option<&Vec<Piece>>) -> mlua::Result<OsString> {
    let mut program = OsString::new();
    for piece in word.into_iter().flatten() {
        match piece {
            Piece::Text(text) => program.push(text),
            Piece::Variable { value, .. } => program.push(value),
            _ => program.clear(),
        }
    }
    if program.is_empty() {
        return Err(Error::runtime("command must start with a program"));
    }
    Ok(program)
}

/// The language of the code inside a file that some script recognizes.
pub fn language(scripts: &[Script], path: &Path) -> Option<Lang> {
    scripts
        .iter()
        .flat_map(|script| script.rules_for(path))
        .find_map(|rule| rule.language)
}

/// The files that the scripts recognize among those of a component. Headers
/// they generate are removed from `unresolved`.
pub fn discover(
    scripts: &[Script],
    component: &Component,
    unresolved: &mut BTreeSet<String>,
) -> Result<Vec<Input>, String> {
    let files = component.files;
    let mut inputs = Vec::new();
    let mut names = BTreeSet::new();
    let mut add = |input: &Input, unresolved: &mut BTreeSet<String>| {
        for output in input.written() {
            if !names.insert((input.directory.clone(), output.clone())) {
                return Err(format!(
                    "{} would generate a duplicate {} source for '{}'",
                    input.path.display(),
                    input.name,
                    input.path.file_stem().unwrap_or_default().display()
                ));
            }
            unresolved.remove(&output.to_string_lossy().replace('\\', "/"));
        }
        for header in &input.provides {
            unresolved.remove(header);
        }
        Ok(())
    };
    // Rules apply in the order of the script, those for single files together.
    let groups = scripts.iter().flat_map(|script| {
        let groups = script.rules.chunk_by(|a, b| !a.together && !b.together);
        groups.map(move |rules| (script, rules))
    });
    for (script, rules) in groups {
        for path in files {
            for rule in rules.iter().filter(|rule| rule.recognizes(path)) {
                let resource = |input: &&Input| input.is_resource() && !input.is_qt();
                let index = inputs.iter().filter(resource).count();
                let input = script.describe(rule, path, index).map_err(|error| {
                    let (path, error) = (path.display(), message(&error));
                    match script.package {
                        Some(_) => {
                            format!("{} cannot handle {path}: {error}", script.path.display())
                        }
                        None => format!("{path}: {error}"),
                    }
                })?;
                let Some(input) = input else { continue };
                add(&input, unresolved)?;
                inputs.push(input);
            }
        }
        let together = |rule: &&Rule| rule.together && rule.folders.is_empty();
        for rule in rules.iter().filter(together) {
            let files: Vec<_> = files
                .iter()
                .filter(|path| rule.takes(component.base, path))
                .cloned()
                .collect();
            let wanted = if rule.includes.is_empty() {
                !files.is_empty() || rule.settings && component.settings().next().is_some()
            } else {
                unresolved.iter().any(|name| rule.includes(name))
            };
            if !wanted {
                continue;
            }
            let described = script
                .component(rule, component, unresolved)
                .and_then(|component| script.describe_together(rule, &files, Some(component)));
            for input in described.map_err(|error| message(&error))? {
                add(&input, unresolved)?;
                inputs.push(input);
            }
        }
    }
    Ok(inputs)
}

/// The data files that easypp's own `script` generates for the whole project.
pub fn discover_data(script: &Script) -> Result<Vec<Input>, String> {
    let mut inputs = Vec::new();
    for rule in script.rules.iter().filter(|rule| !rule.folders.is_empty()) {
        let files = rule.project_files();
        if rule.together {
            if !files.is_empty() {
                let described = script.describe_together(rule, &files, None);
                inputs.extend(described.map_err(|error| message(&error))?);
            }
            continue;
        }
        for path in files {
            let input = script.describe(rule, &path, 0);
            inputs
                .extend(input.map_err(|error| format!("{}: {}", path.display(), message(&error)))?);
        }
    }
    Ok(inputs)
}

/// The folders with generated headers. A program with undeclared outputs has
/// its own.
pub(crate) fn include_dirs(inputs: &[Input], gen_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    // The component's own output folder is not only for scripts.
    for input in inputs.iter().filter(|input| !input.directory.is_empty()) {
        let shared = gen_dir.join(&input.directory);
        let private = input.private.as_ref().map(|dir| shared.join(dir));
        for dir in std::iter::once(shared).chain(private) {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    dirs
}

impl Input {
    /// The name of a program that has to be found on PATH.
    pub fn program(&self) -> Option<&str> {
        bare_name(&self.command.first()?.pieces)
    }

    /// The pkg-config package of the generator and the variables it uses.
    pub fn variables(&self) -> impl Iterator<Item = (&str, &str)> {
        self.command
            .iter()
            .flat_map(|word| &word.pieces)
            .filter_map(|piece| match piece {
                Piece::Variable { name, .. } => Some((self.package()?, name.as_str())),
                _ => None,
            })
    }

    /// The library that ships the generator, unless it belongs to easypp.
    pub fn package(&self) -> Option<&str> {
        self.package.as_deref()
    }

    /// The names of the programs that have to be on PATH, and where this
    /// machine has them.
    pub fn programs(&self) -> impl Iterator<Item = (&str, &OsStr)> {
        let program = self.program().filter(|_| self.tool.is_none());
        let program = program.map(|name| (name, self.executable()));
        let plugin = self.plugin.as_ref();
        program
            .into_iter()
            .chain(plugin.map(|plugin| (plugin.name.as_str(), plugin.path.as_os_str())))
    }

    /// Whether the command names its program by a path.
    pub(crate) fn is_path(&self) -> bool {
        self.program().is_none()
    }

    /// Whether generated files include each other by paths from the folder
    /// they are installed in.
    pub fn needs_include_folder(&self) -> bool {
        (self.package.is_some() || self.root.is_some()) && self.public_headers().next().is_some()
    }

    /// The program on this machine.
    pub fn executable(&self) -> &OsStr {
        &self.executable
    }

    pub(crate) fn check_programs(&self) -> Result<(), String> {
        if self.tool.is_some() {
            return Ok(());
        }
        let path = self.path.display();
        let missing = |name: &str, install: Option<&str>| {
            if process::in_path(name) {
                return Ok(());
            }
            let feature = match &self.title {
                Some(title) if self.data => title.clone(),
                _ => path.to_string(),
            };
            Err(match install {
                Some(package) => format!("{feature} needs {name}; install {package}"),
                None => {
                    format!("{feature} needs {name}; install {name} and make sure it is on PATH")
                }
            })
        };
        if let Some(plugin) = &self.plugin {
            missing(self.program().unwrap_or_default(), self.install.as_deref())?;
            return missing(&plugin.name, Some(&plugin.install));
        }
        if let Some(name) = self.program() {
            return missing(name, self.install.as_deref());
        }
        // Windows accepts a program without its extension.
        let program = Path::new(&self.executable);
        if program.is_file() || (cfg!(windows) && program.with_added_extension("exe").is_file()) {
            return Ok(());
        }
        Err(format!(
            "{path} needs {}, which does not exist",
            program.display()
        ))
    }

    /// The arguments that are only for some builds.
    pub fn only(&self) -> impl Iterator<Item = &Only> {
        self.command.iter().filter_map(|word| word.only.as_ref())
    }

    pub fn depfile_format(&self) -> DepfileFormat {
        self.depfile_format
    }

    /// Whether the program also writes files that the script does not name.
    pub fn has_private_folder(&self) -> bool {
        self.private.is_some()
    }

    /// The outputs that a native build compiles.
    pub fn sources(&self, gen_dir: &Path) -> impl Iterator<Item = PathBuf> {
        let private = self.private.as_deref().unwrap_or(Path::new(""));
        let dir = gen_dir.join(&self.directory).join(private);
        let sources = self.outputs.iter().filter(|path| Lang::of(path).is_some());
        sources.map(move |path| dir.join(path))
    }

    pub fn directory(&self) -> &str {
        &self.directory
    }

    /// The output folder in CMake builds.
    pub fn cmake_directory(&self) -> &str {
        self.cmake_directory.as_deref().unwrap_or(&self.directory)
    }

    pub fn counted(&self) -> Option<&(String, String)> {
        self.counted.as_ref()
    }

    /// Whether it belongs to the generators of Qt.
    pub fn is_qt(&self) -> bool {
        self.qt
    }

    /// Whether it continues what another command of the same input started.
    pub fn follows(&self) -> bool {
        self.from.is_some()
    }

    /// Whether the generated source includes files by their path from the
    /// project folder.
    pub(crate) fn is_from_project(&self) -> bool {
        self.from_project
    }

    /// The generated files that the command reads.
    fn generated(&self) -> impl Iterator<Item = &PathBuf> {
        self.from.iter().chain(&self.reads)
    }

    /// What `easypp info` calls the input, if it counts them.
    pub(crate) fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// The CMake package and function that CMake builds use instead.
    pub fn cmake_function(&self) -> Option<&(String, String)> {
        self.cmake_function.as_ref()
    }

    /// The program that has these files in its `share` folder, their names and
    /// their paths there.
    pub fn share(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        let program = self.program();
        let files = self.share.iter();
        files.filter_map(move |(name, path)| Some((program?, name.as_str(), path.as_str())))
    }

    /// The outputs of the command, and the files that easypp writes itself.
    fn written(&self) -> impl Iterator<Item = &PathBuf> {
        let writes = self.writes.iter().map(|(path, _)| path);
        self.outputs.iter().chain(writes)
    }

    /// Whether programs link the output even from a static library.
    pub fn is_resource(&self) -> bool {
        self.resource.is_some()
    }

    /// This resource as number `index` of a program that also links those of
    /// its static libraries.
    pub fn numbered(&self, index: usize) -> Self {
        Self {
            resource: Some(index),
            ..self.clone()
        }
    }

    /// Relative to the output folder.
    pub fn outputs(&self) -> &[PathBuf] {
        &self.outputs
    }

    /// The project files that the command reads.
    pub fn files(&self) -> &[PathBuf] {
        if self.files.is_empty() {
            std::slice::from_ref(&self.path)
        } else {
            &self.files
        }
    }

    /// The language of the code inside the input. Compile rules for the input
    /// then also apply to the generated sources.
    pub fn language(&self) -> Option<Lang> {
        self.language
    }

    /// Compiler flags for the generated sources. Without any, they compile
    /// without warnings.
    pub fn flags(&self) -> &[String] {
        &self.flags
    }

    /// Generated headers that are installed with a library.
    pub fn public_headers(&self) -> impl Iterator<Item = &PathBuf> {
        // Easypp's own scripts also generate headers with other extensions.
        let own = self.package.is_none();
        self.written().filter(move |path| {
            self.public && (has_header_extension(path) || own && Lang::of(path).is_none())
        })
    }

    pub fn script(&self) -> &Path {
        &self.script
    }

    /// The command and everything that goes with it, with outputs in `dir`.
    pub fn plan(&self, plan: &mut Plan, dir: &Path, host: &dyn Host, component: &str) {
        let step = self.step(dir, host, component);
        let header = step.outputs().find(|path| has_header_extension(path));
        let moc = header.zip(self.moc.as_ref()).and_then(|(header, moc)| {
            let role = match self.includes_moc {
                true => Role::Other,
                false => Role::Source,
            };
            Some(host.moc(header, dir.join(moc))?.role(role))
        });
        plan.push(step);
        plan.steps.extend(moc);
        for (path, text) in &self.writes {
            plan.write(dir.join(path), text.clone(), self.role_of(path));
        }
    }

    fn role_of(&self, output: &Path) -> Role {
        match Lang::of(output) {
            None => Role::Other,
            Some(_) if self.is_resource() => Role::Resource,
            Some(_) => Role::Source,
        }
    }

    /// The command, with outputs in `dir`.
    pub fn step(&self, dir: &Path, host: &dyn Host, component: &str) -> Step {
        let private = self
            .private
            .as_ref()
            .map(|path| dir.join(host.literal(&path.to_string_lossy())));
        let dir = private.as_deref().unwrap_or(dir);
        let place = |path: &PathBuf| dir.join(host.literal(&path.to_string_lossy()));
        let input = match &self.from {
            Some(from) => place(from),
            None => host.input(&self.path),
        };
        let outputs: Vec<_> = self.outputs.iter().map(place).collect();
        let depfile = self.depfile.as_ref().map(place);
        let root = self.root.as_ref().map(|root| host.source(root));
        let plugin = self.plugin.as_ref();
        let plugin = plugin.map(|plugin| host.program(&plugin.name, &plugin.path));
        let program = self.program().unwrap_or_default();
        let share: BTreeMap<_, _> = self
            .share
            .iter()
            .filter_map(|(name, path)| {
                let found = host.share(program, &self.executable, name, path)?;
                Some((name, (found, path.ends_with('/'))))
            })
            .collect();
        let imports: Vec<_> = self.imports.iter().map(|path| host.source(path)).collect();
        let expand = |word: &Word| {
            let pieces = &word.pieces;
            let mut word = OsString::new();
            for piece in pieces {
                match piece {
                    Piece::Text(text) => word.push(host.literal(text)),
                    Piece::Variable { name, value } => {
                        let package = self.package().expect("a library's variable");
                        word.push(host.package_variable(package, name, value));
                    }
                    Piece::Input => word.push(&input),
                    Piece::InputDir => word.push(input.parent().unwrap_or(Path::new(""))),
                    Piece::Component => {
                        let plain = |c: char| !c.is_ascii_alphanumeric();
                        word.push(component.replace(plain, "_"));
                    }
                    Piece::Plugin => word.extend(plugin.iter().map(|path| path.as_os_str())),
                    Piece::Root => word.extend(root.iter().map(|path| path.as_os_str())),
                    Piece::ComponentId => word.push(qt::component_identifier(Path::new(component))),
                    Piece::Import(index) => word.push(&imports[*index]),
                    Piece::Include(index) => {
                        let from = outputs[0].parent().unwrap_or(dir);
                        word.push(host.include(from, &self.imports[*index]));
                    }
                    Piece::Share(name) => {
                        word.extend(share.get(name).iter().map(|(path, _)| path.as_os_str()));
                    }
                    Piece::Index => word.push(self.resource.unwrap_or_default().to_string()),
                    Piece::Output(index) => word.push(&outputs[*index]),
                    Piece::OutputDir => word.push(dir),
                    Piece::Depfile => word.extend(depfile.iter().map(|path| path.as_os_str())),
                }
            }
            word
        };
        let program = match (self.tool, self.program()) {
            (Some(tool), _) => host.tool(tool).into(),
            (None, Some(name)) => host.program(name, &self.executable).into(),
            (None, None) => expand(&self.command[0]),
        };
        let compiled = |path: &PathBuf| Lang::of(path).is_some();
        let (first, others) = outputs.split_first().expect("a described output");
        let mut step = Step::command(self.name.clone(), program, &input, first)
            .track_auxiliary(private.is_some())
            .role(self.role_of(&self.outputs[0]))
            .stage(self.stage)
            .args(
                self.command[1..]
                    .iter()
                    .filter(|word| word.share.iter().all(|name| share.contains_key(name)))
                    .filter_map(|word| match &word.only {
                        Some(only) => host.only(only, expand(word)),
                        None => Some(expand(word)),
                    }),
            );
        let share = share.values().filter(|(_, folder)| !folder);
        for path in share.map(|(path, _)| path).chain(&imports) {
            step = step.depends_on(path);
        }
        for path in &self.reads {
            step = step.depends_on(place(path));
        }
        for output in others {
            step = if compiled(output) {
                step.also_compiles(output.clone())
            } else {
                step.also_writes(output)
            };
        }
        if let Some(depfile) = &depfile {
            step = step.writes_depfile(depfile.clone(), self.depfile_format);
        }
        if self.depfile_format == DepfileFormat::Qsb {
            step = step.dependencies(host.shader_files(&self.path));
        }
        step.tool = self.tool;
        step.stdout = self.stdout;
        if let Some(plugin) = plugin {
            step = step.depends_on(plugin);
        }
        if !self.files.is_empty() {
            // The folder itself changes when a file is added or removed.
            let files = self.files.iter().chain([&self.path]);
            step = step.dependencies(files.map(|path| host.source(path)));
        }
        step
    }
}

impl codegen::Input for Input {
    fn path(&self) -> &Path {
        &self.path
    }

    fn imports(&self) -> impl Iterator<Item = &Path> {
        self.imports.iter().map(PathBuf::as_path)
    }

    fn tools(&self) -> impl Iterator<Item = Tool> {
        let moc = self.moc.as_ref().map(|_| Tool::Moc);
        self.tool.into_iter().chain(moc)
    }

    fn packages(&self) -> impl Iterator<Item = Package<'_>> {
        self.packages.iter().map(|name| {
            let header = name.strip_prefix('<').and_then(|n| n.strip_suffix('>'));
            match (header, self.exact) {
                (Some(header), _) => Package::OfHeader(header),
                (None, Exact::CMake) => Package::ExactOrCMake(name),
                (None, Exact::Yes) => Package::Exact(name),
                (None, Exact::No) => Package::Normalized(name),
            }
        })
    }

    fn role(&self) -> Role {
        if self.is_resource() {
            Role::Resource
        } else if self.outputs.iter().any(|path| Lang::of(path).is_some()) {
            Role::Source
        } else {
            Role::Other
        }
    }

    fn label(&self) -> String {
        let title = self.title.as_ref().unwrap_or(&self.name);
        let path = match self.path.file_name() {
            Some(name) if self.qt => Path::new(name),
            _ => &self.path,
        };
        format!("{title} {}", path.display())
    }
}
