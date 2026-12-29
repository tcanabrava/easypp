//! What the name in `#include NAME` can stand for.

use crate::cond::{Conditions, Known};
use crate::source::{
    after_keyword, directive, mask_comments_and_literals, without_byte_order_mark,
};
use std::collections::{BTreeSet, HashMap};

/// What follows `#include`, or the value of a macro.
#[derive(Clone, Debug, PartialEq)]
pub enum Operand {
    /// A header, spelled like in `include_tokens()`.
    Header(String),
    /// Another macro.
    Name(String),
    /// Something that only the preprocessor can put together.
    Pieces,
}

fn identifier(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

impl Operand {
    /// Nothing for an empty value, as in a header guard.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim_start();
        let close = match text.chars().next()? {
            '"' => Some('"'),
            '<' => Some('>'),
            _ => None,
        };
        if let Some(close) = close {
            let end = text[1..].find(close);
            return Some(end.map_or(Self::Pieces, |end| Self::Header(text[..=end].into())));
        }
        let end = [text.find("//"), text.find("/*")]
            .into_iter()
            .flatten()
            .min();
        let text = text[..end.unwrap_or(text.len())].trim_end();
        match text {
            "" => None,
            _ if text.chars().all(identifier) => Some(Self::Name(text.into())),
            _ => Some(Self::Pieces),
        }
    }
}

pub type Definitions = HashMap<String, Vec<Operand>>;

/// The headers that an operand can name, and whether some need the
/// preprocessor. A name without a definition comes from outside the project,
/// so it cannot name a project header.
pub fn expand(operand: &Operand, definitions: &Definitions) -> (BTreeSet<String>, bool) {
    let mut headers = BTreeSet::new();
    let mut pieces = false;
    let mut seen = BTreeSet::new();
    let mut pending = vec![operand];
    while let Some(operand) = pending.pop() {
        match operand {
            // Macros between angle brackets are expanded too.
            Operand::Header(header)
                if header.starts_with('<')
                    && header
                        .split(|c| !identifier(c))
                        .any(|word| definitions.contains_key(word)) =>
            {
                pieces = true;
            }
            Operand::Header(header) => {
                headers.insert(header.clone());
            }
            Operand::Name(name) if seen.insert(name) => {
                pending.extend(definitions.get(name).into_iter().flatten());
            }
            Operand::Name(_) => {}
            Operand::Pieces => pieces = true,
        }
    }
    (headers, pieces)
}

/// The macros that a file includes and defines, outside of blocks that are
/// certainly off.
#[derive(Debug, Default)]
pub struct Macros {
    pub includes: Vec<Operand>,
    pub defines: Vec<(String, Operand)>,
}

pub fn read(text: &str, known: &Known) -> Macros {
    let mut macros = Macros::default();
    let text = without_byte_order_mark(text)
        .replace("\\\r\n", "")
        .replace("\\\n", "");
    let masked = mask_comments_and_literals(&text);
    let mut conditions = Conditions::new(known);
    // Masking hides comments, but also the headers that the macros name.
    for (line, masked) in text.lines().zip(masked.lines()) {
        let Some(masked) = directive(masked) else {
            continue;
        };
        if conditions.directive(masked) || !conditions.active() {
            continue;
        }
        let rest = |keyword| {
            after_keyword(masked, keyword)?;
            after_keyword(directive(line)?, keyword)
        };
        if let Some(operand) = rest("include").and_then(Operand::parse) {
            if !matches!(operand, Operand::Header(_)) {
                macros.includes.push(operand);
            }
        } else if let Some(definition) = rest("define") {
            let end = definition.find(|c| !identifier(c));
            let (name, value) = definition.split_at(end.unwrap_or(definition.len()));
            let value = if value.starts_with('(') {
                Some(Operand::Pieces)
            } else {
                Operand::parse(value)
            };
            macros
                .defines
                .extend(value.map(|value| (name.to_owned(), value)));
        }
    }
    macros
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expanded(text: &str, options: &[(&str, bool)]) -> (Vec<String>, bool) {
        let known = Known {
            options: options
                .iter()
                .map(|(name, on)| ((*name).to_owned(), on.then(|| "1".to_owned())))
                .collect(),
            ..Known::default()
        };
        let macros = read(text, &known);
        let mut definitions = Definitions::new();
        for (name, value) in macros.defines {
            definitions.entry(name).or_default().push(value);
        }
        let mut headers = Vec::new();
        let mut pieces = false;
        for operand in &macros.includes {
            let (names, more) = expand(operand, &definitions);
            headers.extend(names);
            pieces |= more;
        }
        (headers, pieces)
    }

    #[test]
    fn follows_the_selected_definitions() {
        let text = "/* #define UI \"no.h\" */\n\
                    #ifdef GTK\n#define UI \"gtk/ui.h\" // GTK\n\
                    #else\n#define UI \\\n <qt/ui.h>\n#endif\n\
                    #define VIEW UI /* alias */\n#include VIEW\n#include <plain.h>\n";
        let only = |name: &str| (vec![name.to_owned()], false);
        assert_eq!(expanded(text, &[("GTK", true)]), only("\"gtk/ui.h"));
        assert_eq!(expanded(text, &[("GTK", false)]), only("<qt/ui.h"));
        assert_eq!(expanded(text, &[]).0, ["\"gtk/ui.h", "<qt/ui.h"]);
    }

    #[test]
    fn leaves_composed_names_to_the_preprocessor() {
        for text in [
            "#define S(x) #x\n#define H S(a/b.h)\n#include H\n",
            "#include HEADER(a)\n",
            "#define DIR a\n#define H <DIR/b.h>\n#include H\n",
        ] {
            assert_eq!(expanded(text, &[]), (vec![], true), "{text}");
        }
        // Package macros, and macros that name each other.
        for text in [
            "#include FT_FREETYPE_H\n",
            "#define A B\n#define B A\n#include A\n",
            "#define GUARD\n#include GUARD\n",
        ] {
            assert_eq!(expanded(text, &[]), (vec![], false), "{text}");
        }
    }
}
