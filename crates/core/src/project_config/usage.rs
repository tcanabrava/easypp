//! Where the code uses the options of a project, to find mistakes in names.

use super::{Description, SourcePattern, excluded};
use crate::layout::{GENERATOR_SCRIPT, THIRDPARTY_DIR, walk};
use crate::macro_names::{MacroNames, Words};
use crate::source::{
    Lang, after_keyword, directive, has_header_extension, mask_comments_and_literals,
    without_byte_order_mark,
};
use crate::toolchain::{self, Flag};
use crate::{parallel, project_config};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// What the macro of a switch looks like when nothing else is declared.
const PREFIX: &str = "WITH_";

#[derive(Default)]
pub struct Usage {
    /// The files that mention each option, by its name. An option that
    /// nothing uses has an empty list.
    pub files: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Options that can have an effect through `paths`, `headers`, the
    /// generator or a name that the preprocessor puts together.
    pub indirect: BTreeSet<String>,
    /// Macros such as `WITH_SSL` that the code tests without an option for
    /// them, and one place that does.
    pub undeclared: BTreeMap<String, (PathBuf, usize)>,
    /// Headers that a choice takes from a package, but that no file includes.
    pub missing_headers: BTreeSet<String>,
}

impl Usage {
    pub fn is_unused(&self, option: &str) -> bool {
        !self.indirect.contains(option)
            && self.files.get(option).is_some_and(|files| files.is_empty())
    }
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
}

/// Text without comments and literals, where each directive is one line.
fn readable(text: &str) -> String {
    let text = without_byte_order_mark(text)
        .replace("\\\r\n", "")
        .replace("\\\n", "");
    mask_comments_and_literals(&text)
}

#[derive(Default)]
struct Found {
    files: Vec<(PathBuf, String)>,
    words: Words,
    tested: BTreeMap<String, (PathBuf, usize)>,
    defined: BTreeSet<String>,
    headers: BTreeSet<String>,
}

/// Searches the sources of the project at `root` for its options.
pub fn usage(root: &Path, options: &[Description], jobs: usize) -> Result<Usage, String> {
    let configuration = project_config::read(root)?;
    let exclude: &[SourcePattern] = &configuration.exclude;
    let files: Vec<_> = walk(&root.join("src"))
        .into_iter()
        .filter(|file| Lang::of(file).is_some() || has_header_extension(file))
        .filter_map(|file| Some(file.strip_prefix(root).ok()?.to_owned()))
        .filter(|file| !excluded(exclude, file))
        .collect();
    let owners: BTreeMap<&str, &str> = (options.iter())
        .flat_map(|option| option.macros().map(|name| (name, option.name.as_str())))
        .collect();
    let macros: Vec<String> = owners.keys().map(|name| (*name).to_owned()).collect();
    let names = MacroNames::new(&macros);
    let headers: BTreeSet<&String> = (options.iter())
        .flat_map(|option| option.headers.iter().map(|(_, header, _)| header))
        .collect();
    let found = Mutex::new(Found::default());
    parallel::for_each(files.iter(), jobs, |file| {
        let Ok(bytes) = fs::read(root.join(file)) else {
            return;
        };
        let text = String::from_utf8_lossy(&bytes);
        let included: Vec<_> = (headers.iter())
            .filter(|header| text.contains(header.as_str()))
            .map(|header| (*header).clone())
            .collect();
        if !included.is_empty() {
            found.lock().unwrap().headers.extend(included);
        }
        let parts = names.words(&bytes);
        if parts.is_empty() && !text.contains(PREFIX) {
            return;
        }
        let code = readable(&text);
        let used: BTreeSet<_> = (words(&code))
            .filter_map(|word| owners.get(word).copied())
            .collect();
        let mut tested = Vec::new();
        let mut defined = Vec::new();
        // Vendored code has macros of its own.
        if !file.starts_with(THIRDPARTY_DIR) {
            for (index, line) in code.lines().enumerate() {
                let Some(line) = directive(line) else {
                    continue;
                };
                if let Some(rest) = after_keyword(line, "define") {
                    defined.extend(words(rest).next().map(str::to_owned));
                } else if ["if", "ifdef", "ifndef", "elif", "elifdef", "elifndef"]
                    .iter()
                    .any(|keyword| after_keyword(line, keyword).is_some())
                {
                    let macros = words(line)
                        .filter(|word| word.len() > PREFIX.len() && word.starts_with(PREFIX))
                        .filter(|word| !owners.contains_key(word));
                    tested.extend(macros.map(|name| (name.to_owned(), index + 1)));
                }
            }
        }
        let mut found = found.lock().unwrap();
        found.words.extend(&parts);
        found.defined.extend(defined);
        (found.files).extend(used.into_iter().map(|name| (file.clone(), name.to_owned())));
        for (name, line) in tested {
            let place = (file.clone(), line);
            let first = found.tested.entry(name).or_insert_with(|| place.clone());
            if place < *first {
                *first = place;
            }
        }
    });
    let found = found.into_inner().unwrap();

    let mut usage = Usage::default();
    for option in options {
        usage.files.insert(option.name.clone(), BTreeSet::new());
        if !option.paths.is_empty() || !option.headers.is_empty() || !option.cuda_sources.is_empty()
        {
            usage.indirect.insert(option.name.clone());
        }
    }
    for (file, option) in found.files {
        usage.files.entry(option).or_default().insert(file);
    }
    for name in names.named(&found.words) {
        usage.indirect.insert(owners[name].to_owned());
    }
    // A generator can ask for an option or copy its macro from any other file.
    if root.join(GENERATOR_SCRIPT).is_file() {
        (usage.indirect).extend(options.iter().map(|option| option.name.clone()));
    } else {
        (usage.missing_headers).extend(headers.into_iter().cloned());
        (usage.missing_headers).retain(|header| !found.headers.contains(header));
    }

    // Flags define macros for the whole project or a part of it.
    let mut flags: Vec<_> = (configuration.compile.iter())
        .flat_map(|rule| rule.flags.iter().cloned())
        .collect();
    for lang in [Lang::C, Lang::Cpp] {
        flags.extend(toolchain::compile_flags(lang).cloned());
    }
    let flags = toolchain::expanded_compile_flags(&flags);
    let flags: BTreeSet<_> = toolchain::compile_args(&flags)
        .filter(|(kind, _)| *kind == Flag::Define)
        .map(|(_, value)| value.split(['=', '(']).next().unwrap_or(value).to_owned())
        .collect();
    usage.undeclared = found.tested;
    usage
        .undeclared
        .retain(|name, _| !found.defined.contains(name) && !flags.contains(name));
    Ok(usage)
}
