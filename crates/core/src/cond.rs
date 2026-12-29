//! Just enough of the preprocessor to skip includes in blocks that are
//! certainly off on the target platform (`#ifdef _WIN32`, `#if 0`, ...).
//!
//! Conditions are evaluated with three values. A macro known to be defined on
//! the platform is true, one known not to be is false, anything else is
//! unknown. Only a block that is *certainly* false is skipped; unknown blocks
//! are scanned as before, so header guards and feature macros keep working.
//! The macros of the options that a project declares are always known.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The system a source file is compiled for.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum Platform {
    Linux,
    MacOs,
    Windows,
    /// Bare metal, or a system without a list of known macros.
    #[default]
    Other,
}

impl Platform {
    pub const HOST: Self = if cfg!(target_os = "linux") {
        Self::Linux
    } else if cfg!(target_os = "macos") {
        Self::MacOs
    } else if cfg!(windows) {
        Self::Windows
    } else {
        Self::Other
    };

    /// The system named in a target triple, or in the target prefix of a
    /// compiler such as `x86_64-w64-mingw32-g++`.
    pub fn named_in(text: &str) -> Option<Self> {
        let mut found = None;
        for part in text.split('-') {
            let starts = |names: &[&str]| names.iter().any(|name| part.starts_with(name));
            // Android triples also contain "linux".
            if starts(&["android"]) {
                return Some(Self::Other);
            }
            if starts(&["none", "elf"]) {
                found = found.or(Some(Self::Other));
            } else if starts(&["linux"]) {
                found = Some(Self::Linux);
            } else if starts(&["mingw", "windows"]) {
                found = Some(Self::Windows);
            } else if starts(&["darwin", "macos"]) {
                found = Some(Self::MacOs);
            }
        }
        found
    }

    /// What the system expects at the end of a program's file name.
    pub fn exe_suffix(self) -> &'static str {
        if self == Self::Windows { ".exe" } else { "" }
    }

    /// Whether the supported compilers define `name` for this platform.
    fn defines(self, name: &str) -> Truth {
        let on = |platform| match self {
            Self::Other => Truth::Unknown,
            _ if self == platform => Truth::True,
            _ => Truth::False,
        };
        match name {
            "__linux__" | "__linux" | "__unix__" | "__unix" | "__ELF__" => on(Self::Linux),
            "_WIN32" | "_MSC_VER" | "__APPLE__" if self == Self::Other => Truth::False,
            "__APPLE__" | "__MACH__" => on(Self::MacOs),
            "_WIN32" => on(Self::Windows),
            // Windows compilers differ in these.
            "_WIN64" | "WIN32" | "_MSC_VER" | "__MINGW32__" | "__MINGW64__"
                if self == Self::Windows =>
            {
                Truth::Unknown
            }
            "__GNUC__" if matches!(self, Self::Linux | Self::MacOs) => Truth::True,
            "_WIN64" | "WIN32" | "_MSC_VER" | "__MINGW32__" | "__MINGW64__" | "__CYGWIN__"
            | "__FreeBSD__" | "__OpenBSD__" | "__NetBSD__" | "__DragonFly__" | "__ANDROID__"
            | "__EMSCRIPTEN__" | "__HAIKU__" | "__sun" | "_AIX"
                if self != Self::Other =>
            {
                Truth::False
            }
            _ => Truth::Unknown,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Truth {
    True,
    False,
    Unknown,
}

impl From<bool> for Truth {
    fn from(value: bool) -> Self {
        if value { Truth::True } else { Truth::False }
    }
}

impl Truth {
    fn not(self) -> Truth {
        match self {
            Truth::True => Truth::False,
            Truth::False => Truth::True,
            Truth::Unknown => Truth::Unknown,
        }
    }

    fn and(self, other: Truth) -> Truth {
        match (self, other) {
            (Truth::False, _) | (_, Truth::False) => Truth::False,
            (Truth::True, Truth::True) => Truth::True,
            _ => Truth::Unknown,
        }
    }

    fn or(self, other: Truth) -> Truth {
        match (self, other) {
            (Truth::True, _) | (_, Truth::True) => Truth::True,
            (Truth::False, Truth::False) => Truth::False,
            _ => Truth::Unknown,
        }
    }
}

/// What is known about macros before reading a file.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Known {
    pub platform: Platform,
    /// The macros of the project's options, with their values if defined.
    pub options: BTreeMap<String, Option<String>>,
}

impl From<Platform> for Known {
    fn from(platform: Platform) -> Self {
        Self {
            platform,
            options: BTreeMap::new(),
        }
    }
}

impl Known {
    fn defines(&self, name: &str) -> Truth {
        match self.options.get(name) {
            Some(value) => Truth::from(value.is_some()),
            None => self.platform.defines(name),
        }
    }
}

/// The known macros, except those that the file changes itself.
struct Macros<'a> {
    known: &'a Known,
    changed: BTreeSet<String>,
}

impl Macros<'_> {
    fn defined(&self, name: &str) -> Truth {
        if self.changed.contains(name) {
            Truth::Unknown
        } else {
            self.known.defines(name)
        }
    }

    /// The number that an option's macro stands for in `#if`.
    fn number(&self, name: &str) -> Option<i64> {
        if self.changed.contains(name) {
            return None;
        }
        match self.known.options.get(name)? {
            Some(value) => value.parse().ok(),
            None => Some(0),
        }
    }

    /// Forget what is known about the macro in `#define X ...` or `#undef X`.
    fn change(&mut self, operand: &str) {
        let name = operand
            .trim_start()
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .next()
            .unwrap_or_default();
        if self.known.defines(name) != Truth::Unknown {
            self.changed.insert(name.to_owned());
        }
    }

    /// Evaluates an `#if` expression: `defined(X)`, `defined X`, `!`, `&&`,
    /// `||`, parentheses, integer literals and macro names, and `==` or `!=`
    /// between numbers and options. Anything else (other comparisons,
    /// arithmetic) makes the whole expression unknown.
    fn eval(&self, expr: &str) -> Truth {
        let mut parser = Parser {
            input: expr.split("//").next().unwrap_or_default(),
            macros: self,
        };
        match parser.or() {
            Some(value) if parser.input.trim().is_empty() => value,
            _ => Truth::Unknown,
        }
    }

    /// `#ifdef X` / `#ifndef X`.
    fn ifdef(&self, name: &str, negate: bool) -> Truth {
        let value = self.defined(name.split_whitespace().next().unwrap_or(""));
        if negate { value.not() } else { value }
    }
}

/// Consume the supported grammar directly, leaving unsupported operators
/// in the input so `Macros::eval` treats the whole expression as unknown.
struct Parser<'a> {
    input: &'a str,
    macros: &'a Macros<'a>,
}

impl<'a> Parser<'a> {
    fn eat(&mut self, token: &str) -> bool {
        if let Some(rest) = self.input.trim_start().strip_prefix(token) {
            self.input = rest;
            true
        } else {
            false
        }
    }

    fn word(&mut self) -> Option<&'a str> {
        let input = self.input.trim_start();
        let end = input
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(input.len());
        let (word, rest) = input.split_at(end);
        self.input = rest;
        (!word.is_empty()).then_some(word)
    }

    fn or(&mut self) -> Option<Truth> {
        let mut value = self.and()?;
        while self.eat("||") {
            value = value.or(self.and()?);
        }
        Some(value)
    }

    fn and(&mut self) -> Option<Truth> {
        let mut value = self.comparison()?;
        while self.eat("&&") {
            value = value.and(self.comparison()?);
        }
        Some(value)
    }

    /// `!` binds tighter, so `!X == 1` does not compare X itself. It stays
    /// unknown, because the comparison is left in the input.
    fn comparison(&mut self) -> Option<Truth> {
        let start = self.input;
        if let Some(token) = self.word()
            && let Some(number) = self.number(token)
        {
            let equal = self.eat("==");
            if equal || self.eat("!=") {
                let other = self.word()?;
                let options = &self.macros.known.options;
                return (options.contains_key(token) || options.contains_key(other))
                    .then_some((number == self.number(other)?) == equal)
                    .map(Truth::from);
            }
        }
        self.input = start;
        self.unary()
    }

    fn unary(&mut self) -> Option<Truth> {
        if self.eat("!") {
            return Some(self.unary()?.not());
        }
        if self.eat("(") {
            let value = self.or()?;
            return self.eat(")").then_some(value);
        }
        let token = self.word()?;
        if token == "defined" {
            let paren = self.eat("(");
            let name = self.word()?;
            if paren && !self.eat(")") {
                return None;
            }
            return Some(self.macros.defined(name));
        }
        if let Some(number) = self.number(token) {
            return Some(Truth::from(number != 0));
        }
        // An option can stand for a word, whose own value is not known.
        if self.macros.known.options.contains_key(token) {
            return Some(Truth::Unknown);
        }
        token
            .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            .then(|| self.macros.defined(token))
    }

    fn number(&self, token: &str) -> Option<i64> {
        let literal = token.trim_end_matches(['L', 'l', 'U', 'u']).parse().ok();
        literal.or_else(|| self.macros.number(token))
    }
}

/// Tracks nested `#if` blocks while reading a file line by line.
pub struct Conditions<'a> {
    /// Per open `#if`: (this branch's truth, some earlier branch was certainly taken).
    stack: Vec<(Truth, bool)>,
    /// Depth of the outermost open `#if` that must not count as undecided,
    /// because its answer changes with installed packages or the profile.
    varies: Option<usize>,
    macros: Macros<'a>,
    /// The macro of an outermost `#ifndef X` just before its `#define X`.
    guard: Option<String>,
    guarded: bool,
}

impl<'a> Conditions<'a> {
    pub fn new(known: &'a Known) -> Self {
        Self {
            stack: Vec::new(),
            varies: None,
            macros: Macros {
                known,
                changed: BTreeSet::new(),
            },
            guard: None,
            guarded: false,
        }
    }

    /// Feeds a directive (the text after `#`). Returns true if it was a
    /// conditional directive.
    pub fn directive(&mut self, directive: &str) -> bool {
        let (word, rest) = directive
            .split_once(|c: char| c.is_whitespace() || c == '(' || c == '!')
            .map_or((directive, ""), |(w, _)| (w, &directive[w.len()..]));
        let guard = self.guard.take();
        let varies = ["__has_include", "NDEBUG"]
            .iter()
            .any(|name| rest.contains(name));
        match word {
            "if" => {
                if self.stack.is_empty() {
                    let negated = rest.trim_start().strip_prefix('!').map(str::trim_start);
                    self.guard = negated
                        .and_then(|rest| rest.strip_prefix("defined"))
                        .map(|name| name.trim_matches([' ', '\t', '(', ')']).to_owned());
                }
                self.open(self.macros.eval(rest));
            }
            "ifdef" => self.open(self.macros.ifdef(rest, false)),
            "ifndef" => {
                if self.stack.is_empty() {
                    self.guard = rest.split_whitespace().next().map(str::to_owned);
                }
                self.open(self.macros.ifdef(rest, true));
            }
            "elif" | "elifdef" | "elifndef" => {
                self.leave_guard();
                let value = match word {
                    "elif" => self.macros.eval(rest),
                    "elifdef" => self.macros.ifdef(rest, false),
                    _ => self.macros.ifdef(rest, true),
                };
                if let Some((current, taken)) = self.stack.last_mut() {
                    let taken_before = *taken || *current == Truth::True;
                    *current = if taken_before { Truth::False } else { value };
                    *taken = taken_before;
                }
            }
            "else" => {
                self.leave_guard();
                if let Some((current, taken)) = self.stack.last_mut() {
                    let taken_before = *taken || *current == Truth::True;
                    *current = if taken_before {
                        Truth::False
                    } else if *current == Truth::False {
                        Truth::True
                    } else {
                        Truth::Unknown
                    };
                    *taken = taken_before;
                }
            }
            "endif" => {
                self.leave_guard();
                self.stack.pop();
                self.varies = self.varies.filter(|depth| *depth <= self.stack.len());
            }
            "define" | "undef" => {
                self.guarded |=
                    word == "define" && guard.as_deref() == rest.split_whitespace().next();
                if self.active() {
                    self.macros.change(rest);
                }
                return false;
            }
            _ => return false,
        }
        if varies && self.varies.is_none() && !self.stack.is_empty() {
            self.varies = Some(self.stack.len());
        }
        true
    }

    fn open(&mut self, value: Truth) {
        self.stack.push((value, false));
    }

    fn leave_guard(&mut self) {
        if self.stack.len() == 1 {
            self.guarded = false;
        }
    }

    /// Whether some open block depends on a macro that only the compiler
    /// knows. Header guards do not count, nor do checks for an installed
    /// header or a debug build, whose answer can differ in the next build.
    pub fn undecided(&self) -> bool {
        self.varies.is_none()
            && self
                .stack
                .iter()
                .skip(usize::from(self.guarded))
                .any(|(truth, _)| *truth == Truth::Unknown)
    }

    /// False inside a block that is certainly not compiled.
    pub fn active(&self) -> bool {
        self.stack.iter().all(|(t, _)| *t != Truth::False)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_expressions() {
        let macros = Macros {
            known: &Platform::Linux.into(),
            changed: BTreeSet::new(),
        };
        let eval = |expr| macros.eval(expr);
        assert_eq!(eval("0"), Truth::False);
        assert_eq!(eval("1"), Truth::True);
        assert_eq!(eval("defined(_WIN32)"), Truth::False);
        assert_eq!(eval("defined __linux__"), Truth::True);
        assert_eq!(eval("defined(_WIN32) || defined(__APPLE__)"), Truth::False);
        assert_eq!(
            eval("!defined(_MSC_VER) && defined(__clang__)"),
            Truth::Unknown
        );
        assert_eq!(eval("defined(MY_FEATURE)"), Truth::Unknown);
        assert_eq!(eval("defined(_WIN32) && defined(MY_FEATURE)"), Truth::False);
        assert_eq!(eval("__cplusplus >= 202002L"), Truth::Unknown);
        assert_eq!(eval("_WIN32"), Truth::False);
        assert_eq!(eval(" 0 || !defined ( _WIN32 ) // comment"), Truth::True);
        assert_eq!(eval("0 != 1"), Truth::Unknown);
        assert_eq!(eval("1 && defined()"), Truth::Unknown);
    }

    #[test]
    fn tracks_branches() {
        let known = Platform::Linux.into();
        let mut c = Conditions::new(&known);
        c.directive("ifdef _WIN32");
        assert!(!c.active());
        c.directive("elif defined(__APPLE__)");
        assert!(!c.active());
        c.directive("else");
        assert!(c.active());
        c.directive("endif");
        assert!(c.active());

        c.directive("ifdef __linux__");
        assert!(c.active());
        c.directive("else");
        assert!(!c.active());
        c.directive("endif");

        c.directive("ifndef MY_HEADER_H"); // header guard: unknown, scanned
        assert!(c.active());
        c.directive("if 0");
        assert!(!c.active());
        c.directive("endif");
        c.directive("endif");
        assert!(c.active());
    }

    #[test]
    fn declared_options_are_always_known() {
        let options = [
            ("WITH_SSL", Some("1")),
            ("WITH_GUI", None),
            ("BACKEND", Some("2")),
            ("NAME", Some("lite")),
        ];
        let known = Known {
            platform: Platform::Linux,
            options: options
                .map(|(name, value)| (name.to_owned(), value.map(str::to_owned)))
                .into(),
        };
        let active = |lines: &[&str]| {
            let mut conditions = Conditions::new(&known);
            for line in lines {
                conditions.directive(line);
            }
            (conditions.active(), conditions.undecided())
        };
        for (condition, on) in [
            ("ifdef WITH_SSL", true),
            ("ifdef WITH_GUI", false),
            ("if WITH_SSL && !WITH_GUI", true),
            ("if defined(WITH_GUI) || defined WITH_SSL", true),
            ("if WITH_GUI", false),
            ("if BACKEND == 2", true),
            ("if BACKEND != 2", false),
            ("if 1 == BACKEND", false),
            ("if WITH_GUI == 0", true),
            ("if defined(NAME)", true),
            ("if !(BACKEND == 1) && !WITH_GUI", true),
        ] {
            assert_eq!(active(&[condition]), (on, false), "{condition}");
            assert_eq!(active(&[condition, "else"]), (!on, false), "{condition}");
        }
        // What easypp cannot evaluate stays undecided.
        for condition in [
            "if BACKEND > 1",
            "if NAME",
            "if NAME == lite",
            "if BACKEND == X",
            // Compares !BACKEND, not BACKEND.
            "if !BACKEND == 1",
            "if !WITH_GUI != 0 && WITH_SSL",
        ] {
            assert_eq!(active(&[condition]), (true, true), "{condition}");
        }
        // The file can still set the macro itself.
        let own = ["ifndef WITH_GUI", "define WITH_GUI 1", "endif"];
        assert!(active(&[&own[..], &["if WITH_GUI"]].concat()).0);
    }

    fn active(platform: Platform, lines: &[&str]) -> bool {
        let known = platform.into();
        let mut conditions = Conditions::new(&known);
        for line in lines {
            conditions.directive(line);
        }
        conditions.active()
    }

    #[test]
    fn a_header_guard_is_not_an_undecided_condition() {
        let undecided = |lines: &[&str]| {
            let known = Platform::Linux.into();
            let mut conditions = Conditions::new(&known);
            for line in lines {
                conditions.directive(line);
            }
            conditions.undecided()
        };
        assert!(!undecided(&["ifndef A_H", "define A_H"]));
        assert!(!undecided(&["if !defined(A_H)", "define A_H 1"]));
        assert!(undecided(&["ifndef A_H", "define A_H", "ifdef HAVE_X"]));
        assert!(undecided(&["ifndef HAVE_X"]));
        assert!(undecided(&["ifndef HAVE_X", "define OTHER"]));
        assert!(undecided(&["ifndef HAVE_X", "define HAVE_X 0", "else"]));
        assert!(!undecided(&["ifdef __linux__"]));
        let varies = ["ifdef HAVE_X", "if __has_include(<x.h>)"];
        assert!(!undecided(&varies));
        assert!(undecided(&[&varies[..], &["endif"]].concat()));
        assert!(!undecided(&["ifndef NDEBUG", "else"]));
    }

    #[test]
    fn each_platform_has_its_own_macros() {
        use Platform::*;
        for (macro_name, defined_on) in [
            ("__linux__", Linux),
            ("__APPLE__", MacOs),
            ("_WIN32", Windows),
        ] {
            let ifdef = format!("ifdef {macro_name}");
            let ifndef = format!("ifndef {macro_name}");
            for platform in [Linux, MacOs, Windows] {
                let own = platform == defined_on;
                assert_eq!(active(platform, &[&ifdef]), own, "{platform:?} {ifdef}");
                assert_eq!(active(platform, &[&ifndef]), !own, "{platform:?} {ifndef}");
            }
        }
        assert!(active(Other, &["ifdef __linux__"]));
        assert!(active(Other, &["ifndef __linux__"]));
        assert!(!active(Other, &["ifdef _WIN32"]));
        // MinGW and MSVC are both possible on Windows.
        for name in ["_MSC_VER", "__MINGW32__", "__GNUC__", "_WIN64", "WIN32"] {
            assert!(active(Windows, &[&format!("ifdef {name}")]), "{name}");
            assert!(active(Windows, &[&format!("ifndef {name}")]), "{name}");
        }
    }

    #[test]
    fn a_file_can_change_a_platform_macro() {
        use Platform::Linux;
        assert!(active(Linux, &["define _WIN32 1", "ifdef _WIN32"]));
        assert!(active(Linux, &["undef __linux__", "ifndef __linux__"]));
        // A change that is not compiled has no effect.
        assert!(!active(
            Linux,
            &["if 0", "define _WIN32", "endif", "ifdef _WIN32"]
        ));
    }

    #[test]
    fn recognizes_targets() {
        use Platform::*;
        for (name, platform) in [
            ("aarch64-linux-gnu", Some(Linux)),
            ("arm-linux-gnueabihf", Some(Linux)),
            ("x86_64-unknown-linux-musl", Some(Linux)),
            ("x86_64-windows-gnu", Some(Windows)),
            ("x86_64-pc-windows-msvc", Some(Windows)),
            ("x86_64-w64-mingw32.static", Some(Windows)),
            ("x86_64-w64-mingw32-g++", Some(Windows)),
            ("aarch64-apple-darwin", Some(MacOs)),
            ("aarch64-macos", Some(MacOs)),
            ("arm64-apple-macos11", Some(MacOs)),
            ("aarch64-linux-android", Some(Other)),
            ("arm-none-eabi-g++", Some(Other)),
            ("aarch64-none-linux-gnu", Some(Linux)),
            ("riscv64-unknown-elf", Some(Other)),
            ("aarch64-macos-none", Some(MacOs)),
            ("x86_64-freebsd", None),
            ("clang++", None),
            ("g++-16", None),
        ] {
            assert_eq!(Platform::named_in(name), platform, "{name}");
        }
    }
}
