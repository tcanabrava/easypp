//! `[options]`: the choices a project offers and the macros they define.

use super::{CompileRule, Configuration, FILE};
use crate::cond::Known;
use crate::toolchain::{self, Flag};
use glob::Pattern;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use toml::Value;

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
        define: Macro,
    },
    /// At least two names, and the index of the default.
    Choice {
        names: Vec<(String, Macro)>,
        default: usize,
    },
}

#[derive(Debug)]
struct Declared {
    name: String,
    kind: Kind,
}

/// The state of every declared option in one build.
#[derive(Debug, Default)]
pub struct Selected {
    /// Each macro of the options, with its value if it is defined.
    pub macros: BTreeMap<String, Option<String>>,
    /// The options that differ from their defaults, for messages.
    pub changed: Vec<String>,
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

fn choices(option: &str, value: &Value) -> Result<Vec<(String, Macro)>, String> {
    let conventional = |name: &str| Macro::conventional(&format!("{option}_{name}"));
    let mut names = Vec::new();
    match value {
        Value::Array(list) => {
            for name in list {
                let name = string(name, "each choice")?;
                let define = conventional(&name);
                names.push((name, define));
            }
        }
        Value::Table(table) => {
            for (name, details) in table {
                let error = |e: String| format!("choices.{name}: {e}");
                let details = details
                    .as_table()
                    .ok_or_else(|| error("expected a table such as {}".into()))?;
                if let Some(key) = details.keys().find(|key| *key != "define") {
                    return Err(error(format!("unknown key {key:?}, expected define")));
                }
                let define = match details.get("define") {
                    Some(text) => {
                        let define = Macro::parse(&string(text, "define").map_err(error)?);
                        let define = define.map_err(error)?;
                        if define.inverted {
                            return Err(error("!NAME only works for a switch".into()));
                        }
                        define
                    }
                    None => conventional(name),
                };
                names.push((name.clone(), define));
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
    let switch = |on, define| Kind::Switch { on, define };
    let kind = match value {
        Value::Boolean(on) => switch(*on, Macro::conventional(name)),
        Value::Array(_) => Kind::Choice {
            names: choices(name, value)?,
            default: 0,
        },
        Value::Table(table) => {
            const KEYS: [&str; 4] = ["about", "choices", "default", "define"];
            if let Some(key) = table.keys().find(|key| !KEYS.contains(&key.as_str())) {
                return Err(format!(
                    "unknown key {key:?}, expected one of {}",
                    KEYS.join(", ")
                ));
            }
            if let Some(about) = table.get("about") {
                string(about, "about")?;
            }
            let default = table.get("default");
            match table.get("choices") {
                Some(list) => {
                    if table.contains_key("define") {
                        return Err(
                            "set define for each choice, as in choices.NAME = { define = \"MACRO\" }"
                                .into(),
                        );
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
                    let define = match table.get("define") {
                        Some(text) => Macro::parse(&string(text, "define")?)?,
                        None => Macro::conventional(name),
                    };
                    switch(on, define)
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
        kind,
    })
}

/// Reads all declarations and checks that no two of them share a macro.
fn declarations(options: &toml::Table) -> Result<Vec<Declared>, String> {
    let mut declared: Vec<Declared> = Vec::new();
    let mut owners = BTreeMap::<String, String>::new();
    for (name, value) in options {
        let option = declare(name, value).map_err(|e| format!("options.{name}: {e}"))?;
        let mut own = BTreeSet::new();
        let defines: Vec<_> = match &option.kind {
            Kind::Switch { define, .. } => vec![define],
            Kind::Choice { names, .. } => names.iter().map(|(_, define)| define).collect(),
        };
        for define in defines {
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
fn usage(name: &str, choices: &[(String, Macro)]) -> String {
    let choices: Vec<_> = choices
        .iter()
        .map(|(choice, _)| format!("--with {name}={choice}"))
        .collect();
    choices.join(" or ")
}

/// Applies `--with` and `--without` to the defaults of a project.
pub fn select(
    options: &toml::Table,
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
            let names: Vec<_> = declared.iter().map(|option| option.name.as_str()).collect();
            return Err(if names.is_empty() {
                format!("there is no option {name:?}, because {FILE} has no [options]")
            } else {
                format!(
                    "there is no option {name:?}. This project has: {}",
                    names.join(", ")
                )
            });
        }
        if let Some(before) = requests.insert(name, (value, on))
            && before != (value, on)
        {
            return Err(format!("option {name:?} is selected in two different ways"));
        }
    }
    let mut selected = Selected::default();
    for Declared { name, kind } in &declared {
        let request = requests.get(name.as_str());
        match kind {
            Kind::Switch { on, define } => {
                let state = match request {
                    None => *on,
                    Some((None, state)) => *state,
                    Some((Some(_), _)) => {
                        return Err(format!(
                            "option {name:?} is a switch. Use --with {name} or --without {name}"
                        ));
                    }
                };
                if state != *on {
                    let state = if state { "" } else { " off" };
                    selected.changed.push(format!("{name}{state}"));
                }
                let value = (state != define.inverted).then(|| define.value.clone());
                selected.macros.insert(define.name.clone(), value);
            }
            Kind::Choice { names, default } => {
                let index = match request {
                    None => *default,
                    Some((Some(value), true)) => names
                        .iter()
                        .position(|(choice, _)| choice == value)
                        .ok_or_else(|| {
                            format!(
                                "option {name:?} has no choice {value:?}. Use {}",
                                usage(name, names)
                            )
                        })?,
                    Some(_) => {
                        return Err(format!(
                            "option {name:?} needs one of its choices. Use {}",
                            usage(name, names)
                        ));
                    }
                };
                let (choice, chosen) = &names[index];
                if index != *default {
                    selected.changed.push(format!("{name}={choice}"));
                }
                for (_, define) in names {
                    selected.macros.entry(define.name.clone()).or_default();
                }
                selected
                    .macros
                    .insert(chosen.name.clone(), Some(chosen.value.clone()));
            }
        }
    }
    Ok(selected)
}

impl Configuration {
    /// Passes the macros of the selected options to every source, through the
    /// same rules that `[[compile]]` uses.
    pub fn define_options(&mut self, known: &Known) -> Result<(), String> {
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
            let path = super::SourcePattern(Pattern::new("**").expect("a valid pattern"));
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

/// The options of the project at `root`.
pub fn select_for(root: &Path, with: &[String], without: &[String]) -> Result<Selected, String> {
    select(&super::read(root)?.options, with, without)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(conf: &str, with: &[&str], without: &[&str]) -> Result<Selected, String> {
        let owned = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        super::select(
            &toml::from_str(conf).unwrap(),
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
