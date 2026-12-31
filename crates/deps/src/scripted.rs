//! Code generators that a Lua script describes: easypp's own for Flex, Bison,
//! GLib, gettext, Protocol Buffers and Wayland, and those that installed
//! libraries ship. A script names the files it recognizes and the commands for
//! them. Easypp plans and runs these like its other generators.

use crate::codegen::{self, DepfileFormat, Host, Package, Role, Stage, Step, Tool};
use crate::system::System;
use easypp_core::{
    layout, process,
    source::{Lang, has_header_extension},
};
use glob::Pattern;
use mlua::{Error, FromLua, Function, Lua, LuaOptions, StdLib, Table, Value, chunk::ChunkMode};
use quick_xml::{Reader, XmlVersion, events::Event};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// The output folder for the generators of installed libraries.
pub const LIBRARY_DIR: &str = "library-generators";
/// The pkg-config variable that holds the path of a library's script.
pub const VARIABLE: &str = "easypp_generator";

/// The output folder with sources that `gdbus-codegen` writes.
pub const GDBUS_DIR: &str = "gdbus";
/// The output folder with sources that `protoc` writes.
pub const PROTOBUF_DIR: &str = "protobuf";

/// The fields of a `generator { ... }` declaration in any script.
const LIBRARY_FIELDS: [&str; 9] = [
    "command", "depfile", "describe", "files", "flags", "language", "name", "outputs", "packages",
];

/// Those that easypp's own scripts can also use.
const OWN_FIELDS: [&str; 18] = [
    // The output folder in CMake builds, if it has another name there.
    "cmake_directory",
    // For `easypp info`: a program and what to call its inputs. It then prints
    // their number instead of a line for each.
    "counted",
    // The program that wrote the depfile, if it has a format of its own.
    "depfile_format",
    // The output folder of the component. Without it, the component's own.
    "directory",
    // Find `packages` only by their exact names.
    "exact",
    // Project folders to search instead of a component's. `/**` includes the
    // folders inside. The outputs are data files, relative to `share`.
    "folders",
    // Describe `files` together, even without any, if the component includes a
    // header with such a name.
    "includes",
    // Set by `describe` for `together`: the file or folder that the command reads.
    "input",
    // What to install when the program is missing.
    "install",
    // A second program that the first one runs, and what to install for it.
    "plugin",
    // A folder of its own, for a program that also writes undeclared files.
    "private",
    // Install the generated headers with a library.
    "public",
    // Run the program by its full path.
    "resolve",
    // The output registers itself when a program starts, so programs link it
    // even from a static library.
    "resource",
    // The folder that inputs name each other from. Outputs can then use the
    // path from there, as `{relative}`, and are included by that path.
    "root",
    // The program writes the output to its standard output.
    "stdout",
    // What easypp calls the inputs.
    "title",
    // `describe` gets a list of all files, and what the component includes. It
    // returns one command or a list of them.
    "together",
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
    together: bool,
    resource: bool,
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
    Plugin,
    Root,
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
    command: Vec<Vec<Piece>>,
    /// Relative to the output folder.
    outputs: Vec<PathBuf>,
    depfile: Option<PathBuf>,
    /// A folder of its own, for a program that also writes undeclared files.
    private: Option<PathBuf>,
    plugin: Option<Program>,
    root: Option<PathBuf>,
    depfile_format: DepfileFormat,
    exact: bool,
    /// pkg-config packages that the generated code uses.
    packages: Vec<String>,
}

impl Script {
    /// The generators that easypp supports itself.
    pub fn built_in() -> Self {
        // Their commands run, and their objects are linked, in this order.
        let chunks = [
            ("wayland.lua", include_str!("wayland.lua")),
            ("gettext.lua", include_str!("gettext.lua")),
            ("glib.lua", include_str!("glib.lua")),
            ("grammar.lua", include_str!("grammar.lua")),
            ("protobuf.lua", include_str!("protobuf.lua")),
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
        let name = Path::new(path.file_name().unwrap_or_default());
        self.rules
            .iter()
            .filter(move |rule| rule.folders.is_empty() && !rule.together && rule.matches(name))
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
    /// `installed` has the ones of a library.
    fn component(
        &self,
        rule: &Rule,
        base: &Path,
        unresolved: &BTreeSet<String>,
        installed: &dyn Fn(&str) -> bool,
    ) -> mlua::Result<Table> {
        let component = self.lua.create_table()?;
        component.set("folder", base.to_str().map(|base| base.replace('\\', "/")))?;
        let includes = unresolved.iter().map(|name| (name.as_str(), true));
        component.set("includes", self.lua.create_table_from(includes)?)?;
        let installed = unresolved
            .iter()
            .filter(|name| rule.includes(name) && installed(name))
            .map(|name| (name.as_str(), true));
        component.set("installed", self.lua.create_table_from(installed)?)?;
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
            let file = file_table(&self.lua, path)?;
            if file.contains_key("folder")? {
                return Ok(file);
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
        commands
            .map(|table| self.input(rule, Some(table), files, 0))
            .collect()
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
        let templates = Templates {
            script: self,
            fixed,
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
        let command = list("command")?
            .iter()
            .map(|word| templates.word(word, outputs.len(), depfile.is_some()))
            .collect::<mlua::Result<Vec<_>>>()?;
        let mut executable = executable(command.first())?;
        let tool = match self.package {
            Some(_) => None,
            None => executable.to_str().and_then(Tool::named),
        };
        if flag("resolve")?
            && let Some(path) = executable.to_str().and_then(process::executable_in_path)
        {
            executable = path.into();
        }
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
            counted: match list("counted")?.as_slice() {
                [program, inputs] => Some((program.clone(), inputs.clone())),
                _ => None,
            },
            cmake_directory: optional("cmake_directory")?,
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
                _ => DepfileFormat::Make,
            },
            exact: self.package.is_some() || flag("exact")?,
        })
    }
}

impl Rule {
    fn matches(&self, name: &Path) -> bool {
        self.files.iter().any(|files| files.matches_path(name))
    }

    fn matches_path(&self, path: &Path) -> bool {
        self.matches(Path::new(path.file_name().unwrap_or_default()))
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
                together: table.get("together")?,
                resource: table.get("resource")?,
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
    // xml(path, root, { tag = attribute, ... }) lists the elements with these
    // attributes, starting with the root. nil if the root is another one.
    let xml = lua.create_function(
        |lua, (path, root, wanted): (String, String, BTreeMap<String, String>)| {
            let Some(found) = xml_elements(Path::new(&path), &root, &wanted)
                .map_err(|error| Error::runtime(format!("{path}: {error}")))?
            else {
                return Ok(None);
            };
            let elements = found
                .into_iter()
                .map(|(tag, value)| lua.create_table_from([("tag", tag), ("value", value)]));
            elements.collect::<mlua::Result<Vec<_>>>().map(Some)
        },
    )?;
    lua.globals().set("xml", xml)?;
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

/// The tag and the value of the wanted attribute, in document order.
fn xml_elements(
    path: &Path,
    root: &str,
    wanted: &BTreeMap<String, String>,
) -> Result<Option<Vec<(String, String)>>, quick_xml::Error> {
    let mut reader = Reader::from_file(path)?;
    let mut buffer = Vec::new();
    let mut found = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(node) | Event::Empty(node) => {
                let tag = node.name();
                let tag: &str = tag.as_ref();
                let first = found.is_empty();
                if first && tag != root {
                    return Ok(None);
                }
                let value = match wanted.get(tag) {
                    Some(name) => node.try_get_attribute(name.as_str())?,
                    None => None,
                };
                match value {
                    Some(value) => {
                        let value = value.normalized_value(XmlVersion::Implicit1_0)?;
                        found.push((tag.to_owned(), value.into_owned()));
                    }
                    None if first => return Ok(None),
                    None => {}
                }
            }
            Event::Eof => return Ok((!found.is_empty()).then_some(found)),
            _ => {}
        }
        buffer.clear();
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
            .all(|part| matches!(part, Component::Normal(_)));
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

/// The files that the scripts recognize among those of the component in
/// `base`. Headers they generate are removed from `unresolved`. `installed`
/// tells whether a library has a header.
pub fn discover(
    scripts: &[Script],
    base: &Path,
    files: &[PathBuf],
    unresolved: &mut BTreeSet<String>,
    installed: &dyn Fn(&str) -> bool,
) -> Result<Vec<Input>, String> {
    let mut inputs = Vec::new();
    let mut names = BTreeSet::new();
    let mut add = |input: &Input, unresolved: &mut BTreeSet<String>| {
        for output in &input.outputs {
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
        Ok(())
    };
    for script in scripts {
        for path in files {
            for rule in script.rules_for(path) {
                let index = inputs.iter().filter(|input: &&Input| input.is_resource());
                let index = index.count();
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
        for rule in script.rules.iter().filter(together) {
            let files: Vec<_> = files
                .iter()
                .filter(|path| rule.matches_path(path))
                .cloned()
                .collect();
            let wanted = if rule.includes.is_empty() {
                !files.is_empty()
            } else {
                unresolved.iter().any(|name| rule.includes(name))
            };
            if !wanted {
                continue;
            }
            let described = script
                .component(rule, base, unresolved, installed)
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
        bare_name(self.command.first()?)
    }

    /// The pkg-config package of the generator and the variables it uses.
    pub fn variables(&self) -> impl Iterator<Item = (&str, &str)> {
        self.command
            .iter()
            .flatten()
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
        self.outputs
            .iter()
            .filter(|path| self.public && has_header_extension(path))
    }

    pub fn script(&self) -> &Path {
        &self.script
    }

    /// The command, with outputs in `dir`.
    pub fn step(&self, dir: &Path, host: &dyn Host, component: &str) -> Step {
        let private = self
            .private
            .as_ref()
            .map(|path| dir.join(host.literal(&path.to_string_lossy())));
        let dir = private.as_deref().unwrap_or(dir);
        let place = |path: &PathBuf| dir.join(host.literal(&path.to_string_lossy()));
        let input = host.input(&self.path);
        let outputs: Vec<_> = self.outputs.iter().map(place).collect();
        let depfile = self.depfile.as_ref().map(place);
        let root = self.root.as_ref().map(|root| host.source(root));
        let plugin = self.plugin.as_ref();
        let plugin = plugin.map(|plugin| host.program(&plugin.name, &plugin.path));
        let expand = |pieces: &Vec<Piece>| {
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
            .role(if self.is_resource() {
                Role::Resource
            } else if compiled(first) {
                Role::Source
            } else {
                Role::Other
            })
            .args(self.command[1..].iter().map(expand));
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
        step.tool = self.tool;
        step.stdout = self.stdout;
        if let Some(plugin) = plugin {
            step = step.depends_on(plugin);
        }
        if self.is_resource() {
            step = step.stage(Stage::Generate);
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

    fn tools(&self) -> impl Iterator<Item = Tool> {
        self.tool.into_iter()
    }

    fn packages(&self) -> impl Iterator<Item = Package<'_>> {
        self.packages.iter().map(|name| match self.exact {
            true => Package::Exact(name),
            false => Package::Normalized(name),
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
        format!("{title} {}", self.path.display())
    }
}
