//! `[options]`: the choices a project offers and the macros they define.

use super::{CompileRule, Configuration, FILE, MANAGED_SOURCES, SourcePattern, SwitchedOff};
use crate::cond::Known;
use crate::generated;
use crate::toolchain::{self, Flag};
use glob::Pattern;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use toml::Value;

/// The saved choices of one environment, in its build folder.
pub const SAVED_FILE: &str = "options.toml";

/// What a switch or one of several choices defines when it is selected.
#[derive(Clone, Debug, PartialEq)]
struct Macro {
    name: String,
    value: String,
    /// `!NAME` is defined while the switch is off.
    inverted: bool,
}

impl Macro {
    fn conventional(name: &str) -> Self {
        Self {
            name: format!("WITH_{}", name.replace('-', "_").to_ascii_uppercase()),
            value: "1".into(),
            inverted: false,
        }
    }

    fn parse(text: &str) -> Result<Self, String> {
        let (inverted, definition) = match text.strip_prefix('!') {
            Some(name) => (true, name),
            None => (false, text),
        };
        let (name, value) = definition
            .split_once('=')
            .map_or((definition, None), |(name, value)| (name, Some(value)));
        let word = |text: &str| {
            !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        };
        if !word(name) || name.as_bytes()[0].is_ascii_digit() {
            return Err(format!("{text:?} is not a macro name such as WITH_SSL"));
        }
        if value.is_some_and(|value| inverted || !word(value)) {
            return Err(format!(
                "{text:?} must be NAME, !NAME or NAME=VALUE, with a number or a word as the value"
            ));
        }
        Ok(Self {
            name: name.into(),
            value: value.unwrap_or("1").into(),
            inverted,
        })
    }
}

#[derive(Debug)]
enum Kind {
    Switch {
        on: bool,
        effect: Effect,
    },
    /// At least two names, and the index of the default.
    Choice {
        names: Vec<(String, Effect)>,
        default: usize,
    },
}

/// What changes with a switch or with one of several choices.
#[derive(Clone, Debug)]
struct Effect {
    define: Macro,
    /// Programs and other files that exist only while it is selected.
    paths: Vec<SourcePattern>,
    /// Existing C++ files compiled with NVCC while selected.
    cuda_sources: Vec<SourcePattern>,
    /// The packages that supply these headers while it is selected.
    headers: BTreeMap<String, String>,
}

/// The package that a choice takes a header from.
#[derive(Clone, Debug, PartialEq)]
pub struct HeaderPin {
    pub package: String,
    /// The choice, as in `blas=openblas`.
    pub option: String,
}

/// Checks a header and the name of a pkg-config package or CMake target.
pub fn validate_header_pin(header: &str, package: &str) -> Result<(), String> {
    if header.is_empty()
        || header.contains(['<', '>', '"', '\\', '\n', '\r', '\0'])
        || !Path::new(header)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(format!("invalid header name {header:?}"));
    }
    if package.is_empty()
        || package.starts_with('-')
        || !package
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"._+-:".contains(&ch))
    {
        return Err(format!("invalid package name {package:?}"));
    }
    Ok(())
}

impl Effect {
    fn parse(table: Option<&toml::Table>, name: &str) -> Result<Self, String> {
        let get = |key: &str| table.and_then(|table| table.get(key));
        let define = match get("define") {
            Some(text) => Macro::parse(&string(text, "define")?)?,
            None => Macro::conventional(name),
        };
        let patterns = |key: &str| -> Result<Vec<SourcePattern>, String> {
            let Some(value) = get(key) else {
                return Ok(Vec::new());
            };
            let list = value
                .as_array()
                .ok_or_else(|| format!("{key} must be a list such as [\"src/bin/viewer\"]"))?;
            let mut paths = Vec::new();
            for path in list {
                let pattern = SourcePattern::deserialize(path.clone())
                    .map_err(|error| format!("{key}: {}", error.message()))?;
                let path = pattern.0.as_str();
                if !(path.starts_with("src/") || key == "cuda_sources" && path == "src") {
                    return Err(format!("{key}: {path:?} is not inside src/"));
                }
                paths.push(pattern);
            }
            Ok(paths)
        };
        let mut headers = BTreeMap::new();
        if let Some(value) = get("headers") {
            let table = value
                .as_table()
                .ok_or("headers must be a table such as { \"cblas.h\" = \"openblas\" }")?;
            for (header, package) in table {
                let package = string(package, "the package of a header")?;
                validate_header_pin(header, &package).map_err(|e| format!("headers: {e}"))?;
                headers.insert(header.clone(), package);
            }
        }
        Ok(Self {
            define,
            paths: patterns("paths")?,
            cuda_sources: patterns("cuda_sources")?,
            headers,
        })
    }
}

#[derive(Debug)]
struct Declared {
    name: String,
    about: Option<String>,
    kind: Kind,
}

impl Declared {
    fn default(&self) -> Setting {
        match &self.kind {
            Kind::Switch { on, .. } => Setting::Switch(*on),
            Kind::Choice { names, default } => Setting::Choice(names[*default].0.clone()),
        }
    }

    fn allows(&self, setting: &Setting) -> bool {
        match (&self.kind, setting) {
            (Kind::Switch { .. }, Setting::Switch(_)) => true,
            (Kind::Choice { names, .. }, Setting::Choice(choice)) => {
                names.iter().any(|(name, _)| name == choice)
            }
            _ => false,
        }
    }

    /// The values that `easypp options NAME VALUE` accepts.
    fn values(&self) -> String {
        match &self.kind {
            Kind::Switch { .. } => "on, off or default".into(),
            Kind::Choice { names, .. } => {
                let names: Vec<_> = names.iter().map(|(name, _)| name.as_str()).collect();
                format!("{} or default", names.join(", "))
            }
        }
    }
}

/// The value of an option.
#[derive(Clone, Debug, Deserialize, Hash, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Setting {
    Switch(bool),
    Choice(String),
}

impl Setting {
    /// Selects the value for one command.
    pub fn argument(&self, option: &str) -> String {
        match self {
            Self::Switch(true) => format!("--with={option}"),
            Self::Switch(false) => format!("--without={option}"),
            Self::Choice(choice) => format!("--with={option}={choice}"),
        }
    }

    /// The option with its value, for messages.
    fn describe(&self, option: &str) -> String {
        match self {
            Self::Switch(true) => option.into(),
            Self::Switch(false) => format!("{option} off"),
            Self::Choice(choice) => format!("{option}={choice}"),
        }
    }
}

impl fmt::Display for Setting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Switch(true) => "on",
            Self::Switch(false) => "off",
            Self::Choice(choice) => choice,
        })
    }
}

/// The choices that `easypp options NAME VALUE` remembers.
pub type Saved = BTreeMap<String, Setting>;

/// Why an option has its value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Origin {
    Default,
    Saved,
    CommandLine,
}

/// One option, for `easypp options`.
#[derive(Debug)]
pub struct Description {
    pub name: String,
    pub about: Option<String>,
    pub setting: Setting,
    pub origin: Origin,
    pub default: Setting,
    /// Every value of a choice, or both values of a switch.
    pub values: Vec<Setting>,
    /// The macro of each value that defines one, as `NAME=VALUE`.
    pub defines: Vec<(Setting, String)>,
    /// The folders and files that exist only with a value.
    pub paths: Vec<(Setting, String)>,
    pub cuda_sources: Vec<(Setting, String)>,
    /// The headers that each choice takes from a package.
    pub headers: Vec<(Setting, String, String)>,
}

impl Description {
    /// The names of the macros, whatever the value is.
    pub fn macros(&self) -> impl Iterator<Item = &str> {
        self.defines
            .iter()
            .map(|(_, define)| define.split('=').next().unwrap_or(define))
    }
}

/// What sets this build of a project apart from one with other options.
#[derive(Clone, Debug, Default)]
pub struct Variant {
    /// Each macro of the options, with its value if it is defined.
    pub macros: BTreeMap<String, Option<String>>,
    /// The options that differ from their defaults.
    changed: Vec<(String, Setting)>,
}

impl Variant {
    /// The options that differ from their defaults, as in `ssl, ui=gtk`.
    pub fn options(&self) -> String {
        let options: Vec<_> = (self.changed.iter())
            .map(|(name, setting)| setting.describe(name))
            .collect();
        options.join(", ")
    }

    /// Tells the files of this variant from the ones with the defaults, as in
    /// `-ssl-ui-gtk`.
    pub fn suffix(&self) -> String {
        (self.changed.iter())
            .map(|(name, setting)| match setting {
                Setting::Switch(true) => format!("-{name}"),
                Setting::Switch(false) => format!("-no-{name}"),
                Setting::Choice(choice) => format!("-{name}-{choice}"),
            })
            .collect()
    }
}

/// The state of every declared option in one build.
#[derive(Debug, Default)]
pub struct Selected {
    /// Each macro of the options, with its value if it is defined.
    pub macros: BTreeMap<String, Option<String>>,
    pub settings: BTreeMap<String, Setting>,
    origins: BTreeMap<String, Origin>,
    /// The names of the options that differ from their defaults.
    differing: BTreeSet<String>,
    /// The words that the macros stand for with any selection.
    pub words: BTreeSet<String>,
    /// The options that differ from their defaults, for messages.
    pub changed: Vec<String>,
    /// Selects the same values in a copy of the project.
    pub arguments: Vec<String>,
    /// Why saved values are not used, for messages.
    pub outdated: Vec<String>,
    /// The files of everything that is not selected.
    pub off: Vec<SwitchedOff>,
    pub(crate) cuda_sources: Vec<SourcePattern>,
    /// Where the selected choices take headers from.
    pub headers: BTreeMap<String, HeaderPin>,
    /// The options of source dependencies.
    pub dependencies: Vec<DependencyOptions>,
    /// The option that owns each macro, for messages.
    owners: BTreeMap<String, String>,
}

/// The options that a source dependency declares, with their values.
#[derive(Clone, Debug, PartialEq)]
pub struct DependencyOptions {
    pub name: String,
    pub settings: BTreeMap<String, Setting>,
    /// Who asks for the value of an option.
    pub asked: BTreeMap<String, BTreeSet<String>>,
}

impl Selected {
    pub fn variant(&self) -> Variant {
        let differs = |(name, _): &(&String, &Setting)| self.differing.contains(*name);
        Variant {
            macros: self.macros.clone(),
            changed: (self.settings.iter())
                .filter(differs)
                .map(|(name, setting)| (name.clone(), setting.clone()))
                .collect(),
        }
    }

    fn leave_out(&mut self, option: String, effect: &Effect) {
        self.off.extend(effect.paths.iter().map(|path| SwitchedOff {
            path: path.clone(),
            select: format!("--with {option}"),
            option: option.clone(),
        }));
    }

    fn enable(&mut self, option: String, effect: &Effect) -> Result<(), String> {
        self.cuda_sources.extend_from_slice(&effect.cuda_sources);
        for (header, package) in &effect.headers {
            let pin = HeaderPin {
                package: package.clone(),
                option: option.clone(),
            };
            self.add_pin(header, pin)?;
        }
        Ok(())
    }

    fn add_pin(&mut self, header: &str, pin: HeaderPin) -> Result<(), String> {
        if let Some(before) = self.headers.insert(header.to_owned(), pin.clone())
            && before.package != pin.package
        {
            return Err(format!(
                "{} takes <{header}> from {}, but {} takes it from {}",
                before.option, before.package, pin.option, pin.package
            ));
        }
        Ok(())
    }

    /// Adds the options of a source dependency in `directory`. All code sees
    /// the same macros, because headers are shared.
    fn add_dependency(&mut self, directory: &Path, other: Selected) -> Result<(), String> {
        let name = dependency_name(directory);
        for (define, value) in other.macros {
            let owner = &other.owners[&define];
            if let Some(before) = self.macros.get(&define)
                && *before != value
            {
                let state = |value: &Option<String>| match value {
                    Some(value) => format!("defines it as {value}"),
                    None => "leaves it undefined".into(),
                };
                let first = &self.owners[&define];
                return Err(format!(
                    "option {owner} of {name} and option {first} both have the macro {define}, but {first} {} and {owner} of {name} {}. Give one of them another macro with define, or the same value",
                    state(before),
                    state(&value)
                ));
            }
            (self.owners)
                .entry(define.clone())
                .or_insert_with(|| format!("{owner} of {name}"));
            self.macros.insert(define, value);
        }
        self.words.extend(other.words);
        self.cuda_sources
            .extend(other.cuda_sources.iter().map(|path| path.inside(directory)));
        for (header, pin) in other.headers {
            let option = format!("{} of {name}", pin.option);
            self.add_pin(&header, HeaderPin { option, ..pin })?;
        }
        let managed = directory.starts_with(MANAGED_SOURCES);
        self.off
            .extend(other.off.into_iter().map(|off| SwitchedOff {
                path: off.path.inside(directory),
                select: if managed {
                    format!(
                        "with = [{:?}] for {name} in the [dependencies] of {FILE}",
                        off.option
                    )
                } else {
                    format!("its default in {}", directory.join(FILE).display())
                },
                option: off.option,
            }));
        Ok(())
    }
}

fn dependency_name(directory: &Path) -> String {
    let name = directory.file_name().unwrap_or(directory.as_os_str());
    name.to_string_lossy().into_owned()
}

/// Applies what the project and its libraries ask of the options of each
/// source dependency. A switch is on if anyone asks for it.
pub fn select_dependencies(
    selected: &mut Selected,
    configuration: &Configuration,
) -> Result<(), String> {
    let requests = &configuration.requests;
    let nothing = toml::Table::new();
    let mut libraries = configuration.library_options.clone();
    for name in requests.keys() {
        let directory = Path::new(MANAGED_SOURCES).join(name);
        libraries
            .entry(directory)
            .or_insert_with(|| nothing.clone());
    }
    for (directory, options) in &libraries {
        let name = dependency_name(directory);
        let declared = declarations(options)
            .map_err(|e| format!("{}: {e}", directory.join(FILE).display()))?;
        let mut asked = BTreeMap::<String, (Setting, BTreeSet<String>)>::new();
        let managed = directory.starts_with(MANAGED_SOURCES);
        for request in requests
            .get(&name)
            .filter(|_| managed)
            .into_iter()
            .flatten()
        {
            let error = |e: String| {
                format!(
                    "{} asks for {:?} of {name}: {e}",
                    request.from, request.option
                )
            };
            let (option, value) = match request.option.split_once('=') {
                Some((option, value)) => (option, Some(value)),
                None => (request.option.as_str(), None),
            };
            let Some(option) = declared.iter().find(|declared| declared.name == option) else {
                let names: Vec<_> = declared.iter().map(|option| option.name.as_str()).collect();
                return Err(error(if names.is_empty() {
                    format!("{name} declares no options in {FILE}")
                } else {
                    format!("{name} only has: {}", names.join(", "))
                }));
            };
            let setting =
                value.map_or(Setting::Switch(true), |value| Setting::Choice(value.into()));
            if !option.allows(&setting) {
                return Err(error(match &option.kind {
                    Kind::Switch { .. } => format!("it is a switch, so write {:?}", option.name),
                    Kind::Choice { names, .. } => {
                        let names: Vec<_> = (names.iter())
                            .map(|(choice, _)| format!("{:?}", format!("{}={choice}", option.name)))
                            .collect();
                        format!("write {}", names.join(" or "))
                    }
                }));
            }
            let (before, from) = asked
                .entry(option.name.clone())
                .or_insert_with(|| (setting.clone(), BTreeSet::new()));
            if *before != setting {
                return Err(error(format!(
                    "{} asks for {}, and a build can only have one of them",
                    from.iter().next().expect("the first request"),
                    before.describe(&option.name)
                )));
            }
            from.insert(request.from.clone());
        }
        if declared.is_empty() {
            continue;
        }
        let with: Vec<_> = (asked.iter())
            .map(|(option, (setting, _))| setting.describe(option))
            .collect();
        let own = select(options, &Saved::new(), &with, &[])?;
        selected.dependencies.push(DependencyOptions {
            name,
            settings: own.settings.clone(),
            asked: (asked.into_iter())
                .map(|(option, (_, from))| (option, from))
                .collect(),
        });
        selected.add_dependency(directory, own)?;
    }
    Ok(())
}

fn string(value: &Value, key: &str) -> Result<String, String> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{key} must be a string"))
}

fn is_name(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

fn choices(option: &str, value: &Value) -> Result<Vec<(String, Effect)>, String> {
    let effect = |table, name: &str| Effect::parse(table, &format!("{option}_{name}"));
    let mut names = Vec::new();
    match value {
        Value::Array(list) => {
            for name in list {
                let name = string(name, "each choice")?;
                let effect = effect(None, &name)?;
                names.push((name, effect));
            }
        }
        Value::Table(table) => {
            for (name, details) in table {
                let error = |e: String| format!("choices.{name}: {e}");
                let details = details
                    .as_table()
                    .ok_or_else(|| error("expected a table such as {}".into()))?;
                if let Some(key) = details.keys().find(|key| {
                    !["define", "headers", "paths", "cuda_sources"].contains(&key.as_str())
                }) {
                    return Err(error(format!(
                        "unknown key {key:?}, expected define, headers, paths or cuda_sources"
                    )));
                }
                let effect = effect(Some(details), name).map_err(error)?;
                if effect.define.inverted {
                    return Err(error("!NAME only works for a switch".into()));
                }
                names.push((name.clone(), effect));
            }
        }
        _ => return Err("choices must be a list of names or a table".into()),
    }
    let mut seen = BTreeSet::new();
    for (name, _) in &names {
        if !is_name(name) {
            return Err(format!(
                "invalid choice {name:?}, use letters, digits, - and _"
            ));
        }
        if name == "default" {
            return Err(
                "a choice cannot be named \"default\", which stands for the default choice".into(),
            );
        }
        if !seen.insert(name) {
            return Err(format!("{name:?} is listed twice"));
        }
    }
    if names.len() < 2 {
        return Err("list at least two choices, or use true or false for a switch".into());
    }
    Ok(names)
}

fn declare(name: &str, value: &Value) -> Result<Declared, String> {
    if !is_name(name) {
        return Err("use letters, digits, - and _ in the name".into());
    }
    let switch = |on, effect| Kind::Switch { on, effect };
    let mut about = None;
    let kind = match value {
        Value::Boolean(on) => switch(*on, Effect::parse(None, name)?),
        Value::Array(_) => Kind::Choice {
            names: choices(name, value)?,
            default: 0,
        },
        Value::Table(table) => {
            const KEYS: [&str; 6] = [
                "about",
                "choices",
                "default",
                "define",
                "paths",
                "cuda_sources",
            ];
            if let Some(key) = table.keys().find(|key| !KEYS.contains(&key.as_str())) {
                return Err(format!(
                    "unknown key {key:?}, expected one of {}",
                    KEYS.join(", ")
                ));
            }
            about = table
                .get("about")
                .map(|text| string(text, "about"))
                .transpose()?;
            let default = table.get("default");
            match table.get("choices") {
                Some(list) => {
                    if let Some(key) = ["define", "paths", "cuda_sources"]
                        .iter()
                        .find(|k| table.contains_key(**k))
                    {
                        return Err(format!(
                            "set {key} for each choice, as in choices.NAME = {{ {key} = ... }}"
                        ));
                    }
                    let names = choices(name, list)?;
                    let default = match default {
                        Some(default) => {
                            let wanted = string(default, "default")?;
                            names
                                .iter()
                                .position(|(name, _)| *name == wanted)
                                .ok_or_else(|| format!("default {wanted:?} is not a choice"))?
                        }
                        // The entries of a table have no order.
                        None if list.is_table() => {
                            return Err("set default to one of the choices".into());
                        }
                        None => 0,
                    };
                    Kind::Choice { names, default }
                }
                None => {
                    let on = match default {
                        None => false,
                        Some(Value::Boolean(on)) => *on,
                        Some(_) => {
                            return Err(
                                "default must be true or false, without quotes. Use choices to offer names"
                                    .into(),
                            );
                        }
                    };
                    switch(on, Effect::parse(Some(table), name)?)
                }
            }
        }
        _ => {
            return Err(
                "expected true, false, a list of choices or a table such as { default = false }"
                    .into(),
            );
        }
    };
    Ok(Declared {
        name: name.into(),
        about,
        kind,
    })
}

/// Reads all declarations and checks that no two of them share a macro.
fn declarations(options: &toml::Table) -> Result<Vec<Declared>, String> {
    let mut declared: Vec<Declared> = Vec::new();
    let mut owners = BTreeMap::<String, String>::new();
    let mut paths = BTreeMap::<String, String>::new();
    for (name, value) in options {
        let option = declare(name, value).map_err(|e| format!("options.{name}: {e}"))?;
        let mut own = BTreeSet::new();
        let effects: Vec<_> = match &option.kind {
            Kind::Switch { effect, .. } => vec![effect],
            Kind::Choice { names, .. } => names.iter().map(|(_, effect)| effect).collect(),
        };
        for Effect {
            define,
            paths: own_paths,
            ..
        } in effects
        {
            for path in own_paths {
                if let Some(other) = paths.insert(path.0.as_str().into(), name.clone()) {
                    return Err(format!(
                        "options.{name}: {} is already in the paths of {other}. A folder belongs to one option or choice",
                        path.0
                    ));
                }
            }
            if !own.insert((&define.name, &define.value)) {
                return Err(format!(
                    "options.{name}: two choices define {} with the same value",
                    define.name
                ));
            }
            if let Some(other) = owners.insert(define.name.clone(), name.clone())
                && other != *name
            {
                return Err(format!(
                    "options.{name} and options.{other} both define {}. Give one of them another name with define",
                    define.name
                ));
            }
        }
        declared.push(option);
    }
    Ok(declared)
}

pub(super) fn validate(options: &toml::Table) -> Result<(), String> {
    declarations(options).map(drop)
}

/// How to select each choice, for messages.
fn usage(name: &str, choices: &[(String, Effect)]) -> String {
    let choices: Vec<_> = choices
        .iter()
        .map(|(choice, _)| format!("--with {name}={choice}"))
        .collect();
    choices.join(" or ")
}

fn unknown(declared: &[Declared], name: &str) -> String {
    let names: Vec<_> = declared.iter().map(|option| option.name.as_str()).collect();
    if names.is_empty() {
        format!("there is no option {name:?}, because {FILE} has no [options]")
    } else {
        format!(
            "there is no option {name:?}. This project has: {}",
            names.join(", ")
        )
    }
}

/// The value that `--with` or `--without` asks for.
fn requested(option: &Declared, value: Option<&str>, on: bool) -> Result<Setting, String> {
    let name = &option.name;
    match (&option.kind, value) {
        (Kind::Switch { .. }, None) => Ok(Setting::Switch(on)),
        (Kind::Switch { .. }, Some(_)) => Err(format!(
            "option {name:?} is a switch. Use --with {name} or --without {name}"
        )),
        (Kind::Choice { names, .. }, Some(value)) if on => {
            let setting = Setting::Choice(value.into());
            if !option.allows(&setting) {
                return Err(format!(
                    "option {name:?} has no choice {value:?}. Use {}",
                    usage(name, names)
                ));
            }
            Ok(setting)
        }
        (Kind::Choice { names, .. }, _) => Err(format!(
            "option {name:?} needs one of its choices. Use {}",
            usage(name, names)
        )),
    }
}

/// The command line wins over a saved choice, which wins over the default.
pub fn select(
    options: &toml::Table,
    saved: &Saved,
    with: &[String],
    without: &[String],
) -> Result<Selected, String> {
    let declared = declarations(options)?;
    let mut requests = BTreeMap::<&str, (Option<&str>, bool)>::new();
    let on = with.iter().map(|request| (request, true));
    for (request, on) in on.chain(without.iter().map(|request| (request, false))) {
        let (name, value) = request
            .split_once('=')
            .map_or((request.as_str(), None), |(name, value)| {
                (name, Some(value))
            });
        if !declared.iter().any(|option| option.name == name) {
            return Err(unknown(&declared, name));
        }
        if let Some(before) = requests.insert(name, (value, on))
            && before != (value, on)
        {
            return Err(format!("option {name:?} is selected in two different ways"));
        }
    }
    let mut selected = Selected::default();
    for option in &declared {
        let name = &option.name;
        let default = option.default();
        let (setting, origin) = if let Some((value, on)) = requests.get(name.as_str()) {
            (requested(option, *value, *on)?, Origin::CommandLine)
        } else if let Some(setting) = saved.get(name) {
            if option.allows(setting) {
                (setting.clone(), Origin::Saved)
            } else {
                selected.outdated.push(format!(
                    "the saved value {setting} of option {name:?} no longer exists, so {default} is used. Change it with `easypp options {name} VALUE`, where VALUE is {}",
                    option.values()
                ));
                (default.clone(), Origin::Default)
            }
        } else {
            (default.clone(), Origin::Default)
        };
        if setting != default {
            let note = if origin == Origin::Saved {
                " (saved)"
            } else {
                ""
            };
            let described = setting.describe(name);
            selected.changed.push(format!("{described}{note}"));
            selected.arguments.push(setting.argument(name));
            selected.differing.insert(name.clone());
        }
        match &option.kind {
            Kind::Switch { effect, .. } => {
                let define = &effect.define;
                let state = setting == Setting::Switch(true);
                if state {
                    selected.enable(name.clone(), effect)?;
                } else {
                    selected.leave_out(name.clone(), effect);
                }
                selected.words.insert(define.value.clone());
                let value = (state != define.inverted).then(|| define.value.clone());
                selected.macros.insert(define.name.clone(), value);
                selected.owners.insert(define.name.clone(), name.clone());
            }
            Kind::Choice { names, .. } => {
                let mut chosen = None;
                for (choice, effect) in names {
                    let define = &effect.define;
                    selected.words.insert(define.value.clone());
                    selected.macros.entry(define.name.clone()).or_default();
                    selected.owners.insert(define.name.clone(), name.clone());
                    if setting == Setting::Choice(choice.clone()) {
                        chosen = Some(define);
                        selected.enable(format!("{name}={choice}"), effect)?;
                    } else {
                        selected.leave_out(format!("{name}={choice}"), effect);
                    }
                }
                let define = chosen.expect("a value that the option allows");
                selected
                    .macros
                    .insert(define.name.clone(), Some(define.value.clone()));
            }
        }
        selected.settings.insert(name.clone(), setting);
        selected.origins.insert(name.clone(), origin);
    }
    Ok(selected)
}

/// Reads the choices that are saved in a build folder.
pub fn read_saved(directory: &Path) -> Result<Saved, String> {
    let path = directory.join(SAVED_FILE);
    let text = match generated::read_text(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Saved::new()),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    // Never build with other options than the ones that were saved.
    toml::from_str(&text).map_err(|error| {
        format!(
            "{} is damaged: {}\nRemove the file and select the options again.",
            path.display(),
            error.message()
        )
    })
}

/// Remembers a value, or forgets the saved one if it is the default. Returns
/// the value that is now used.
pub fn save(root: &Path, directory: &Path, name: &str, value: &str) -> Result<Setting, String> {
    let declared = declarations(&super::read(root)?.options)?;
    let mut saved = read_saved(directory)?;
    let setting = match declared.iter().find(|option| option.name == name) {
        Some(option) => {
            let setting = match (&option.kind, value) {
                (_, "default") => option.default(),
                (Kind::Switch { .. }, "on") => Setting::Switch(true),
                (Kind::Switch { .. }, "off") => Setting::Switch(false),
                _ => Setting::Choice(value.into()),
            };
            if !option.allows(&setting) {
                return Err(format!(
                    "option {name:?} cannot be {value:?}. Use {}",
                    option.values()
                ));
            }
            if setting == option.default() {
                saved.remove(name);
            } else {
                saved.insert(name.into(), setting.clone());
            }
            setting
        }
        None => return Err(unknown(&declared, name)),
    };
    // Options that another branch declares keep their values.
    let path = directory.join(SAVED_FILE);
    let result = if saved.is_empty() {
        generated::remove_file(&path).or_else(|error| match error.kind() {
            ErrorKind::NotFound => Ok(()),
            _ => Err(error),
        })
    } else {
        let text = toml::to_string(&saved).map_err(|error| error.to_string())?;
        generated::ensure_directory(directory).and_then(|()| generated::publish(&path, &text, true))
    };
    result.map_err(|error| format!("cannot save {}: {error}", path.display()))?;
    Ok(setting)
}

/// Explains that a project has no such option.
pub fn unknown_option(root: &Path, name: &str) -> String {
    match super::read(root).and_then(|configuration| declarations(&configuration.options)) {
        Ok(declared) => unknown(&declared, name),
        Err(error) => error,
    }
}

/// Describes every option with the values of `selected`.
pub fn describe(root: &Path, selected: &Selected) -> Result<Vec<Description>, String> {
    let declared = declarations(&super::read(root)?.options)?;
    let describe = |option: Declared| {
        let default = option.default();
        let mut values = Vec::new();
        let mut defines = Vec::new();
        let mut paths = Vec::new();
        let mut cuda_sources = Vec::new();
        let mut headers = Vec::new();
        let mut add = |setting: Setting, effect: &Effect| {
            let define = &effect.define;
            let defined = match (&setting, define.inverted) {
                (Setting::Switch(on), true) => Setting::Switch(!on),
                _ => setting.clone(),
            };
            defines.push((defined, format!("{}={}", define.name, define.value)));
            paths.extend(
                (effect.paths.iter()).map(|path| (setting.clone(), path.0.as_str().to_owned())),
            );
            cuda_sources.extend(
                effect
                    .cuda_sources
                    .iter()
                    .map(|path| (setting.clone(), path.0.as_str().to_owned())),
            );
            headers.extend(
                (effect.headers.iter())
                    .map(|(header, package)| (setting.clone(), header.clone(), package.clone())),
            );
        };
        match &option.kind {
            Kind::Switch { effect, .. } => {
                add(Setting::Switch(true), effect);
                values.extend([Setting::Switch(true), Setting::Switch(false)]);
            }
            Kind::Choice { names, .. } => {
                for (name, effect) in names {
                    add(Setting::Choice(name.clone()), effect);
                    values.push(Setting::Choice(name.clone()));
                }
            }
        }
        Description {
            setting: (selected.settings.get(&option.name).cloned())
                .unwrap_or_else(|| default.clone()),
            origin: (selected.origins.get(&option.name).copied()).unwrap_or(Origin::Default),
            name: option.name,
            about: option.about,
            default,
            values,
            defines,
            paths,
            cuda_sources,
            headers,
        }
    };
    Ok(declared.into_iter().map(describe).collect())
}

impl Configuration {
    /// Passes the macros of the selected options to every source, through the
    /// same rules that `[[compile]]` uses.
    pub(super) fn define_options(&mut self, known: &Known) -> Result<(), String> {
        if known.options.is_empty() {
            return Ok(());
        }
        let check = |origin: &str, flags: &[String]| {
            let flags = toolchain::expanded_compile_flags(flags);
            let clash = toolchain::compile_args(&flags).find_map(|(kind, value)| {
                let name = value.split(['=', '(']).next().unwrap_or(value);
                (matches!(kind, Flag::Define | Flag::Undefine) && known.options.contains_key(name))
                    .then(|| name.to_owned())
            });
            match clash {
                Some(name) => Err(format!(
                    "{origin} sets {name}, which belongs to an option in {FILE}. Remove the flag and select the option with --with or --without"
                )),
                None => Ok(()),
            }
        };
        for rule in &self.compile {
            let origin = format!("[[compile]] in {}", rule.scope.join(FILE).display());
            check(&origin, &rule.flags)?;
        }
        for (lang, variables) in [
            (crate::source::Lang::C, "CPPFLAGS or CFLAGS"),
            (crate::source::Lang::Cpp, "CPPFLAGS or CXXFLAGS"),
        ] {
            let flags: Vec<_> = toolchain::compile_flags(lang).cloned().collect();
            check(variables, &flags)?;
        }
        let flags: Vec<_> = known
            .options
            .iter()
            .filter_map(|(name, value)| Some(format!("-D{name}={}", value.as_ref()?)))
            .collect();
        if !flags.is_empty() {
            let path = SourcePattern(Pattern::new("**").expect("a valid pattern"));
            self.compile.insert(
                0,
                CompileRule {
                    path,
                    flags,
                    scope: PathBuf::new(),
                },
            );
        }
        Ok(())
    }
}

/// The options of the project at `root`, with the choices saved in a build folder.
pub fn select_for(
    root: &Path,
    directory: &Path,
    with: &[String],
    without: &[String],
) -> Result<Selected, String> {
    let options = super::read(root)?.options;
    let saved = if options.is_empty() {
        Saved::new()
    } else {
        read_saved(&root.join(directory))?
    };
    select(&options, &saved, with, without)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(conf: &str, with: &[&str], without: &[&str]) -> Result<Selected, String> {
        let owned = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        super::select(
            &toml::from_str(conf).unwrap(),
            &Saved::new(),
            &owned(with),
            &owned(without),
        )
    }

    fn state(conf: &str, with: &[&str], without: &[&str]) -> String {
        let selected = select(conf, with, without).unwrap();
        let macros: Vec<_> = selected
            .macros
            .iter()
            .map(|(name, value)| format!("{name}={}", value.as_deref().unwrap_or("-")))
            .collect();
        format!("{} [{}]", macros.join(" "), selected.changed.join(", "))
    }

    #[test]
    fn switches_and_choices_define_their_macros() {
        let conf = "ssl = false\nfast-math = true\nui = ['qt', 'gtk']\n";
        assert_eq!(
            state(conf, &[], &[]),
            "WITH_FAST_MATH=1 WITH_SSL=- WITH_UI_GTK=- WITH_UI_QT=1 []"
        );
        assert_eq!(
            state(conf, &["ssl", "ui=gtk"], &["fast-math"]),
            "WITH_FAST_MATH=- WITH_SSL=1 WITH_UI_GTK=1 WITH_UI_QT=- [fast-math off, ssl, ui=gtk]"
        );
        // Asking for a default is not a change.
        assert!(state(conf, &["ui=qt", "ui=qt"], &["ssl"]).ends_with("[]"));
    }

    #[test]
    fn define_adopts_the_macros_of_an_existing_project() {
        let conf = "tls = { define = 'OUR_TLS', default = true, about = 'text' }\n\
                    zip = { define = '!NO_ZIP' }\n\
                    [db]\ndefault = 'lite'\nchoices.lite = { define = 'DB=1' }\n\
                    choices.big = { define = 'DB=2' }\nchoices.none = {}\n";
        assert_eq!(
            state(conf, &[], &[]),
            "DB=1 NO_ZIP=1 OUR_TLS=1 WITH_DB_NONE=- []"
        );
        assert_eq!(
            state(conf, &["zip", "db=big"], &["tls"]),
            "DB=2 NO_ZIP=- OUR_TLS=- WITH_DB_NONE=- [db=big, tls off, zip]"
        );
        assert!(
            state(conf, &["db=none"], &[]).starts_with("DB=- NO_ZIP=1 OUR_TLS=1 WITH_DB_NONE=1")
        );
    }

    #[test]
    fn mistakes_are_explained() {
        for (conf, expected) in [
            ("a = 'true'", "options.a: expected true, false, a list"),
            ("a = { default = 'true' }", "without quotes"),
            ("a = { path = 'x' }", "unknown key \"path\""),
            ("a = { define = '2X' }", "is not a macro name"),
            (
                "a = { define = '!X=1' }",
                "must be NAME, !NAME or NAME=VALUE",
            ),
            ("a = ['x']", "at least two choices"),
            ("a = ['x', 'x']", "listed twice"),
            ("a = ['x', 'y z']", "invalid choice"),
            (
                "a = { choices = ['x', 'y'], default = 'z' }",
                "is not a choice",
            ),
            (
                "a = { choices = ['x', 'y'], define = 'Z' }",
                "for each choice",
            ),
            ("a.choices = { x = {}, y = {} }", "set default"),
            (
                "a.default = 'x'\na.choices = { x = { define = 'M' }, y = { define = 'M' } }",
                "define M with the same value",
            ),
            (
                "a = { define = 'M' }\nb = { define = 'M' }",
                "options.b and options.a both define M",
            ),
            ("a = ['b', 'c']\na_b = true", "both define WITH_A_B"),
            ("a = { paths = 'src/bin/x' }", "paths must be a list"),
            ("a = { paths = ['../x'] }", "project-relative"),
            ("a = { paths = ['docs'] }", "is not inside src/"),
            (
                "a = { cuda_sources = 'src' }",
                "cuda_sources must be a list",
            ),
            (
                "a = { cuda_sources = ['src/../other'] }",
                "project-relative",
            ),
            ("a = { cuda_sources = ['docs'] }", "is not inside src/"),
            (
                "a = { paths = ['src/bin/x'] }\nb = { paths = ['src/bin/x'] }",
                "options.b: src/bin/x is already in the paths of a",
            ),
            (
                "a = { headers = { 'x.h' = 'x' } }",
                "unknown key \"headers\"",
            ),
            (
                "a.default = 'x'\na.choices = { x = { headers = ['x.h'] }, y = {} }",
                "headers must be a table",
            ),
            (
                "a.default = 'x'\na.choices = { x = { headers = { '<x.h>' = 'x' } }, y = {} }",
                "choices.x: headers: invalid header name",
            ),
            (
                "a.default = 'x'\na.choices = { x = { headers = { 'x.h' = '-lx' } }, y = {} }",
                "choices.x: headers: invalid package name",
            ),
            (
                "a.default = 'x'\na.choices = { x = { headers = { 'h.h' = 'one' } }, y = {} }\n\
                 b.default = 'x'\nb.choices = { x = { headers = { 'h.h' = 'two' } }, y = {} }",
                "a=x takes <h.h> from one, but b=x takes it from two",
            ),
        ] {
            let error = select(conf, &[], &[]).unwrap_err();
            assert!(error.contains(expected), "{conf}: {error}");
        }
        let conf = "ssl = false\nui = ['qt', 'gtk']\n";
        for (with, without, expected) in [
            (&["sll"][..], &[][..], "This project has: ssl, ui"),
            (
                &["ssl=on"],
                &[],
                "is a switch. Use --with ssl or --without ssl",
            ),
            (&["ui"], &[], "Use --with ui=qt or --with ui=gtk"),
            (&[], &["ui"], "Use --with ui=qt or --with ui=gtk"),
            (&["ui=x11"], &[], "has no choice \"x11\""),
            (&["ssl"], &["ssl"], "in two different ways"),
            (&["ui=qt", "ui=gtk"], &[], "in two different ways"),
        ] {
            let error = select(conf, with, without).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        assert!(
            select("", &["x"], &[])
                .unwrap_err()
                .contains("has no [options]")
        );
    }
}
