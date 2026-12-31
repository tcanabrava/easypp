//! Code generators that a Lua script describes: Flex and Bison, and those that
//! installed libraries ship. A script names the files it recognizes and the
//! commands for them. Easypp plans and runs these like its other generators.

use crate::codegen::{self, Host, Role, Step};
use crate::system::System;
use easypp_core::{
    process,
    source::{Lang, has_header_extension},
};
use glob::Pattern;
use mlua::{Error, Function, Lua, LuaOptions, StdLib, Table, Value, chunk::ChunkMode};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// The output folder for the generators of installed libraries.
pub const LIBRARY_DIR: &str = "library-generators";
/// The pkg-config variable that holds the path of a library's script.
pub const VARIABLE: &str = "easypp_generator";

/// The fields of a `generator { ... }` declaration. The last one is only for
/// easypp's own scripts.
const FIELDS: [&str; 10] = [
    "command", "depfile", "describe", "files", "flags", "language", "name", "outputs", "packages",
    "private",
];
const LIBRARY_FIELDS: usize = FIELDS.len() - 1;

/// The loaded script of one library, or one of easypp's own.
pub struct Script {
    /// The pkg-config package that ships it.
    package: Option<String>,
    path: PathBuf,
    directory: &'static str,
    /// Variables of the library's `.pc` file.
    variables: BTreeMap<String, String>,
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
    table: Table,
}

/// A part of a command. The host decides how to write paths and variables.
#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Text(String),
    Variable { name: String, value: String },
    Input,
    Output(usize),
    OutputDir,
    Depfile,
}

/// One project file and the command that turns it into code.
#[derive(Clone, Debug)]
pub struct Input {
    path: PathBuf,
    script: PathBuf,
    executable: OsString,
    name: String,
    package: Option<String>,
    /// The folder for the output of its script.
    directory: &'static str,
    language: Option<Lang>,
    flags: Vec<String>,
    command: Vec<Vec<Piece>>,
    /// Relative to the output folder.
    outputs: Vec<PathBuf>,
    depfile: Option<PathBuf>,
    /// A folder of its own, for a program that also writes undeclared files.
    private: Option<PathBuf>,
    /// pkg-config packages that the generated code uses.
    pub packages: Vec<String>,
}

impl Script {
    /// Flex and Bison.
    pub fn built_in() -> Self {
        let path = PathBuf::from("grammar.lua");
        let (lua, rules) =
            run(&path, include_str!("grammar.lua"), &FIELDS).expect("a valid built-in script");
        Self {
            package: None,
            path,
            directory: "grammar",
            variables: BTreeMap::new(),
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
        let (lua, rules) =
            run(&path, &text, &FIELDS[..LIBRARY_FIELDS]).map_err(|error| fail(message(&error)))?;
        Ok(Self {
            package: Some(package.to_owned()),
            path,
            directory: LIBRARY_DIR,
            variables: variables.clone(),
            rules,
            lua,
        })
    }

    fn rules_for(&self, path: &Path) -> impl Iterator<Item = &Rule> {
        let name = Path::new(path.file_name().unwrap_or_default());
        self.rules
            .iter()
            .filter(move |rule| rule.files.iter().any(|files| files.matches_path(name)))
    }

    fn fields(&self) -> &'static [&'static str] {
        match self.package {
            Some(_) => &FIELDS[..LIBRARY_FIELDS],
            None => &FIELDS,
        }
    }

    /// The command for `path`, unless the script skips this file.
    fn describe(&self, rule: &Rule, path: &Path) -> mlua::Result<Option<Input>> {
        let text = |part: Option<&OsStr>| {
            part.and_then(|part| part.to_str().map(str::to_owned))
                .ok_or_else(|| Error::runtime("the filename is not valid UTF-8"))
        };
        let (name, stem) = (text(path.file_name())?, text(path.file_stem())?);
        let mut described = None;
        if let Some(describe) = rule.table.get::<Option<Function>>("describe")? {
            let file = self.lua.create_table()?;
            file.set("name", name.as_str())?;
            file.set("stem", stem.as_str())?;
            let source = path.to_owned();
            let read = self.lua.create_function(move |lua, ()| {
                lua.create_string(fs::read_to_string(&source).map_err(Error::external)?)
            })?;
            file.set("read", read)?;
            let Some(table) = describe.call::<Option<Table>>(file)? else {
                return Ok(None);
            };
            let fixed = ["describe", "files", "flags", "language"];
            for name in fixed {
                if table.contains_key(name)? {
                    let error = format!("describe cannot return the field '{name}'");
                    return Err(Error::runtime(error));
                }
            }
            check_fields(&table, self.fields())?;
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
        let templates = Templates {
            script: self,
            fixed: [("name", name.as_str()), ("stem", stem.as_str())],
        };

        let outputs = list("outputs")?
            .iter()
            .map(|output| templates.output(output))
            .collect::<mlua::Result<Vec<_>>>()?;
        if outputs.is_empty() {
            return Err(Error::runtime("outputs must name at least one file"));
        }
        let depfile = match get("depfile")? {
            Value::Nil => None,
            value => Some(templates.output(&string("depfile", value)?)?),
        };
        let command = list("command")?
            .iter()
            .map(|word| templates.word(word, outputs.len(), depfile.is_some()))
            .collect::<mlua::Result<Vec<_>>>()?;
        Ok(Some(Input {
            path: path.to_owned(),
            script: self.path.clone(),
            executable: executable(command.first())?,
            name: match get("name")? {
                Value::Nil => self.package.clone().unwrap_or_default(),
                value => string("name", value)?,
            },
            package: self.package.clone(),
            directory: self.directory,
            language: rule.language,
            flags: rule.flags.clone(),
            command,
            outputs,
            depfile,
            packages: list("packages")?,
            private: match get("private")? {
                Value::Nil => None,
                value => Some(templates.output(&string("private", value)?)?),
            },
        }))
    }
}

/// Run a script and collect its `generator { ... }` declarations. It only
/// describes commands, so it can neither start programs nor read other files.
fn run(path: &Path, text: &str, fields: &'static [&'static str]) -> mlua::Result<(Lua, Vec<Rule>)> {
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
            check_fields(&table, fields)?;
            tables.push(table)
        })?,
    )?;
    lua.load(text)
        .set_name(format!("@{}", path.display()))
        .set_mode(ChunkMode::Text)
        .exec()?;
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
            let flags = match table.get("flags")? {
                Value::Nil => Vec::new(),
                value => strings("flags", value)?,
            };
            Ok(Rule {
                files,
                language,
                flags,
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
        let path = match self.parse(text, |_| None)?.as_slice() {
            [Piece::Text(path)] => PathBuf::from(path),
            _ => PathBuf::new(),
        };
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
                let input = script.describe(rule, path).map_err(|error| {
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
                    if !names.insert((script.directory, output.clone())) {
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

/// The folders with generated headers. A program with undeclared outputs has
/// its own.
pub(crate) fn include_dirs(inputs: &[Input], gen_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for input in inputs {
        let shared = gen_dir.join(input.directory);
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
            return if process::in_path(name) {
                Ok(())
            } else {
                Err(format!(
                    "{path} needs {name}; install {name} and make sure it is on PATH"
                ))
            };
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
        let dir = gen_dir.join(self.directory).join(private);
        let sources = self.outputs.iter().filter(|path| Lang::of(path).is_some());
        sources.map(move |path| dir.join(path))
    }

    pub fn directory(&self) -> &'static str {
        self.directory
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
            .filter(|path| self.package.is_some() && has_header_extension(path))
    }

    pub fn script(&self) -> &Path {
        &self.script
    }

    /// The command, with outputs in `dir`.
    pub fn step(&self, dir: &Path, host: &dyn Host) -> Step {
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
                    Piece::Output(index) => word.push(&outputs[*index]),
                    Piece::OutputDir => word.push(dir),
                    Piece::Depfile => word.extend(depfile.iter().map(|path| path.as_os_str())),
                }
            }
            word
        };
        let program = match self.program() {
            Some(name) => host.program(name).into(),
            None => expand(&self.command[0]),
        };
        let compiled = |path: &PathBuf| Lang::of(path).is_some();
        let (first, others) = outputs.split_first().expect("a described output");
        let mut step = Step::command(self.name.clone(), program, &input, first)
            .track_auxiliary(private.is_some())
            .role(if compiled(first) {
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
        step
    }
}

impl codegen::Input for Input {
    fn path(&self) -> &Path {
        &self.path
    }

    fn role(&self) -> Role {
        if self.outputs.iter().any(|path| Lang::of(path).is_some()) {
            Role::Source
        } else {
            Role::Other
        }
    }

    fn label(&self) -> String {
        format!("{} {}", self.name, self.path.display())
    }
}
