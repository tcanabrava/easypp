//! Finds C++ module declarations and imports in source text.

use crate::cond::{Conditions, Known};
use crate::source::{mask_comments_and_literals, without_byte_order_mark};
use std::collections::BTreeSet;

/// The modules that a source declares and imports.
#[derive(Clone, Default, Debug, serde::Deserialize, serde::Serialize)]
pub struct Unit {
    pub provides: Option<String>,
    pub imports: BTreeSet<String>,
    pub headers: BTreeSet<HeaderUnit>,
}

/// The header in `import "name"` or `import <name>`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize)]
pub struct HeaderUnit {
    pub name: String,
    pub quoted: bool,
}

pub fn parse(text: &str, known: &Known) -> Unit {
    // Skip ordinary sources quickly, then mask comments and literals before
    // looking at statements. Like include discovery, this is not a preprocessor.
    if !text.contains("module") && !text.contains("import") {
        return Unit::default();
    }
    let spliced = without_byte_order_mark(text)
        .replace("\\\r\n", "")
        .replace("\\\n", "");
    let text = mask_comments_and_literals(&spliced);
    let mut conditions = Conditions::new(known);
    let mut code = String::new();
    for line in text.lines() {
        if let Some(directive) = line.trim_start().strip_prefix('#') {
            conditions.directive(directive.trim_start());
        } else if conditions.active() {
            code.push_str(line);
            code.push(' ');
        }
    }

    let mut unit = Unit::default();
    let mut primary = None;
    let mut at_preamble = true;
    let mut depth = 0usize;
    for statement in code.split_inclusive([';', '{', '}']) {
        let statement = statement.trim();
        if statement.ends_with('{') {
            depth += 1;
            at_preamble = false;
            continue;
        }
        if statement.ends_with('}') {
            depth = depth.saturating_sub(1);
            continue;
        }
        let Some(statement) = statement.strip_suffix(';') else {
            continue;
        };
        if depth != 0 || statement.trim() == "module" {
            continue;
        }
        let can_declare_module = std::mem::replace(&mut at_preamble, false);
        let (exported, statement) =
            keyword(statement, "export").map_or((false, statement), |s| (true, s));
        if can_declare_module && let Some(name) = keyword(statement, "module").and_then(module_name)
        {
            primary = Some(name.split(':').next().unwrap().to_string());
            if exported || name.contains(':') {
                unit.provides = Some(name);
            } else {
                // A non-partition implementation unit implicitly imports its interface.
                unit.imports.insert(name);
            }
        } else if let Some(operand) = keyword(statement, "import") {
            if let Some((name, quoted)) = operand
                .strip_prefix('<')
                .and_then(|text| text.split_once('>'))
                .map(|(name, _)| (name, false))
                .or_else(|| {
                    operand
                        .strip_prefix('"')
                        .and_then(|text| text.split_once('"'))
                        .map(|(name, _)| (name, true))
                })
            {
                unit.headers.insert(HeaderUnit {
                    name: name.to_owned(),
                    quoted,
                });
                continue;
            }
            let name = if let Some(partition) = operand.strip_prefix(':') {
                primary
                    .as_ref()
                    .zip(module_name(partition))
                    .map(|(m, p)| format!("{m}:{p}"))
            } else {
                module_name(operand)
            };
            unit.imports.extend(name);
        }
    }
    unit
}

fn keyword<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(word)?;
    (!rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')).then(|| rest.trim_start())
}

fn module_name(text: &str) -> Option<String> {
    let text = text.split_once("[[").map_or(text, |(name, _)| name);
    let mut name = String::new();
    // Dots and colons are separate tokens and may be surrounded by spaces.
    for part in text.split_inclusive(['.', ':']) {
        let delimiter = part.chars().last().filter(|c| matches!(c, '.' | ':'));
        let ident = delimiter
            .map_or(part, |d| &part[..part.len() - d.len_utf8()])
            .trim();
        let mut chars = ident.chars();
        if !chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
            || !chars.all(|c| c.is_alphanumeric() || c == '_')
        {
            return None;
        }
        name.push_str(ident);
        name.extend(delimiter);
    }
    (!name.is_empty() && !name.ends_with(['.', ':'])).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cond::Platform;

    #[test]
    fn declarations_follow_byte_order_marks_and_stray_quotes() {
        assert!(
            parse("\u{feff}import score;\n", &Platform::Linux.into())
                .imports
                .contains("score")
        );
        let unit = parse(
            "module;\n#if 0\ndon't\n#endif\nexport module score;\n",
            &Platform::Linux.into(),
        );
        assert_eq!(unit.provides.as_deref(), Some("score"));
    }
}
