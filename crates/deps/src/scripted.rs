//! Code generators that a Lua script describes: easypp's own for Flex, Bison,
//! GLib and gettext, and those that installed libraries ship. A script names
//! the files it recognizes and the commands for them. Easypp plans and runs
//! these like its other generators.

use crate::codegen::{self, Host, Package, Role, Stage, Step};
use crate::system::System;
use easypp_core::{
    layout, process,
    source::{Lang, has_header_extension},
};
use glob::Pattern;
use mlua::{Error, FromLua, Function, Lua, LuaOptions, StdLib, Table, Value, chunk::ChunkMode};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// The output folder for the generators of installed libraries.
pub const LIBRARY_DIR: &str = "library-generators";
/// The pkg-config variable that holds the path of a library's script.
pub const VARIABLE: &str = "easypp_generator";

/// The output folder with sources that `gdbus-codegen` writes.
pub const GDBUS_DIR: &str = "gdbus";

/// The fields of a `generator { ... }` declaration in any script.
const LIBRARY_FIELDS: [&str; 9] = [
    "command", "depfile", "describe", "files", "flags", "language", "name", "outputs", "packages",
];

/// Those that easypp's own scripts can also use.
const OWN_FIELDS: [&str; 10] = [
    // The output folder of the component. Without it, the component's own.
    "directory",
    // Project folders to search instead of a component's. `/**` includes the
    // folders inside. The outputs are data files, relative to `share`.
    "folders",
    // Set by `describe` for `together`: the folder that the command reads.
    "input",
    // What to install when the program is missing.
    "install",
    // A folder of its own, for a program that also writes undeclared files.
    "private",
    // Install the generated headers with a library.
    "public",
    // Run the program by its full path.
    "resolve",
    // The output registers itself when a program starts, so programs link it
    // even from a static library.
    "resource",
    // What easypp calls the inputs.
    "title",
    // One command for all files. `describe` gets a list of them.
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
    /// pkg-config packages that the generated code uses.
    packages: Vec<String>,
}

impl Script {
    /// The generators that easypp supports itself.
    pub fn built_in() -> Self {
        let chunks = [
            ("gettext.lua", include_str!("gettext.lua")),
            ("glib.lua", include_str!("glib.lua")),
            ("grammar.lua", include_str!("grammar.lua")),
        ];
        let fields = [&LIBRARY_FIELDS[..], &OWN_FIELDS].concat();
        let (lua, rules) = run(&chunks, fields.clone()).expect("valid built-in scripts");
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
            .filter(move |rule| rule.folders.is_empty() && rule.matches(name))
    }

    /// What `describe` learns about a file.
    fn file(&self, path: &Path) -> mlua::Result<Table> {
        let file = self.lua.create_table()?;
        file.set("name", text(path.file_name())?)?;
        file.set("stem", text(path.file_stem())?)?;
        let folder = path.parent().unwrap_or(Path::new(""));
        // Most scripts do not need it, so other encodings are not an error.
        let parts = folder.iter().map(OsStr::to_str).collect::<Option<Vec<_>>>();
        file.set("folder", parts.map(|parts| parts.join("/")))?;
        let source = path.to_owned();
        let read = self.lua.create_function(move |lua, ()| {
            lua.create_string(fs::read_to_string(&source).map_err(Error::external)?)
        })?;
        file.set("read", read)?;
        Ok(file)
    }

    /// The command for these files, unless the script skips them. There is
    /// only one unless the rule takes them together. `index` counts resources.
    fn describe(
        &self,
        rule: &Rule,
        files: &[PathBuf],
        index: usize,
    ) -> mlua::Result<Option<Input>> {
        let mut described = None;
        if let Some(describe) = rule.table.get::<Option<Function>>("describe")? {
            let tables = files.iter().map(|path| self.file(path));
            let table = if rule.together {
                let list = tables.collect::<mlua::Result<Vec<_>>>()?;
                describe.call::<Option<Table>>(list)?
            } else {
                describe.call(tables.collect::<mlua::Result<mlua::Variadic<_>>>()?)?
            };
            let Some(table) = table else {
                return Ok(None);
            };
            let fixed = ["describe", "files", "flags", "language"];
            for name in fixed {
                if table.contains_key(name)? {
                    let error = format!("describe cannot return the field '{name}'");
                    return Err(Error::runtime(error));
                }
            }
            check_fields(&table, &self.fields)?;
            described = Some(table);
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
        let folder = optional("input")?.map(PathBuf::from);
        let path = folder.as_ref().unwrap_or(&files[0]);
        let (name, stem) = (text(path.file_name())?, text(path.file_stem())?);
        let templates = Templates {
            script: self,
            fixed: [("name", name), ("stem", stem)],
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
        Ok(Some(Input {
            path: path.clone(),
            files: folder
                .iter()
                .flat_map(|folder| files_in(folder, files))
                .collect(),
            script: self.path.clone(),
            executable,
            name: name.unwrap_or_default(),
            title: optional("title")?,
            install: optional("install")?,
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
        }))
    }
}

impl Rule {
    fn matches(&self, name: &Path) -> bool {
        self.files.iter().any(|files| files.matches_path(name))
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
        found.retain(|path| {
            self.matches(Path::new(path.file_name().unwrap_or_default())) && path.is_file()
        });
        found
    }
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
            let files = strings("files", table.get("files")?)?
                .iter()
                .map(|pattern| Pattern::new(pattern).map_err(Error::external))
                .collect::<mlua::Result<_>>()?;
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
            Ok(Rule {
                files,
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
    fixed: [(&'static str, &'a str); 2],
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

/// The files that the scripts recognize. Headers they generate are removed
/// from `unresolved`.
pub fn discover(
    scripts: &[Script],
    files: &[PathBuf],
    unresolved: &mut BTreeSet<String>,
) -> Result<Vec<Input>, String> {
    let mut inputs = Vec::new();
    let mut names = BTreeSet::new();
    for script in scripts {
        for path in files {
            for rule in script.rules_for(path) {
                let index = inputs.iter().filter(|input: &&Input| input.is_resource());
                let index = index.count();
                let input = script.describe(rule, std::slice::from_ref(path), index);
                let input = input.map_err(|error| {
                    let (path, error) = (path.display(), message(&error));
                    match script.package {
                        Some(_) => {
                            format!("{} cannot handle {path}: {error}", script.path.display())
                        }
                        None => format!("{path}: {error}"),
                    }
                })?;
                let Some(input) = input else { continue };
                for output in &input.outputs {
                    if !names.insert((input.directory.clone(), output.clone())) {
                        return Err(format!(
                            "{} would generate a duplicate {} source for '{}'",
                            path.display(),
                            input.name,
                            path.file_stem().unwrap_or_default().display()
                        ));
                    }
                    unresolved.remove(&output.to_string_lossy().replace('\\', "/"));
                }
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
                let input = script.describe(rule, &files, 0);
                inputs.extend(input.map_err(|error| message(&error))?);
            }
            continue;
        }
        for path in files {
            let input = script.describe(rule, std::slice::from_ref(&path), 0);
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
    for input in inputs.iter().filter(|input| !input.is_resource()) {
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

    /// The program on this machine.
    pub fn executable(&self) -> &OsStr {
        &self.executable
    }

    pub(crate) fn check_program(&self) -> Result<(), String> {
        let path = self.path.display();
        if let Some(name) = self.program() {
            if process::in_path(name) {
                return Ok(());
            }
            let feature = match &self.title {
                Some(title) if self.data => title.clone(),
                _ => path.to_string(),
            };
            return Err(match &self.install {
                Some(package) => format!("{feature} needs {name}; install {package}"),
                None => {
                    format!("{feature} needs {name}; install {name} and make sure it is on PATH")
                }
            });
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
        let input = host.source(&self.path);
        let outputs: Vec<_> = self.outputs.iter().map(place).collect();
        let depfile = self.depfile.as_ref().map(place);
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
                    Piece::Index => word.push(self.resource.unwrap_or_default().to_string()),
                    Piece::Output(index) => word.push(&outputs[*index]),
                    Piece::OutputDir => word.push(dir),
                    Piece::Depfile => word.extend(depfile.iter().map(|path| path.as_os_str())),
                }
            }
            word
        };
        let program = match self.program() {
            Some(name) => host.program(name, &self.executable).into(),
            None => expand(&self.command[0]),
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
            step = step.writes_depfile(depfile.clone());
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

    fn packages(&self) -> impl Iterator<Item = Package<'_>> {
        let exact = self.package.is_some();
        self.packages.iter().map(move |name| match exact {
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
