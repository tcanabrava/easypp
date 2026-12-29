//! Which macros a file can refer to, directly or with a name that `##` puts
//! together, as in `#define WITH(name) WITH_##name`.

use crate::source::mask_comments_and_literals;
use std::collections::{BTreeSet, HashSet};

pub struct MacroNames {
    names: Vec<String>,
    /// Everything that can be a part of one of the names.
    parts: HashSet<Vec<u8>>,
}

/// What one or more files contain that matters to the names.
#[derive(Clone, Debug, Default)]
pub struct Words {
    /// Names that appear as they are.
    whole: BTreeSet<Vec<u8>>,
    /// Parts of names in code. Comments and literals cannot provide them.
    parts: BTreeSet<Vec<u8>>,
}

impl Words {
    pub fn is_empty(&self) -> bool {
        self.whole.is_empty() && self.parts.is_empty()
    }

    pub fn extend(&mut self, other: &Self) {
        self.whole.extend(other.whole.iter().cloned());
        self.parts.extend(other.parts.iter().cloned());
    }
}

impl MacroNames {
    pub fn new<'a>(names: impl IntoIterator<Item = &'a String>) -> Self {
        let names: Vec<_> = names.into_iter().cloned().collect();
        let mut parts = HashSet::new();
        for name in &names {
            let bytes = name.as_bytes();
            for start in 0..bytes.len() {
                parts.extend((start + 1..=bytes.len()).map(|end| bytes[start..end].to_vec()));
            }
        }
        Self { names, parts }
    }

    /// The words of a text that can name one of the macros or a part of it.
    pub fn words(&self, text: &[u8]) -> Words {
        let mut words = Words::default();
        words.parts = self.parts_in(text);
        words.whole = (self.names.iter())
            .map(|name| name.as_bytes())
            .filter(|name| words.parts.contains(*name))
            .map(<[u8]>::to_vec)
            .collect();
        // Masking takes longer, so only do it if there is something to gain.
        let composed = |parts: &BTreeSet<Vec<u8>>| {
            (self.names.iter()).any(|name| {
                let name = name.as_bytes();
                !words.whole.contains(name) && parts.iter().any(|part| name.starts_with(part))
            })
        };
        if composed(&words.parts) {
            let text = String::from_utf8_lossy(text)
                .replace("\\\r\n", "")
                .replace("\\\n", "");
            words.parts = self.parts_in(mask_comments_and_literals(&text).as_bytes());
        }
        words
    }

    fn parts_in(&self, text: &[u8]) -> BTreeSet<Vec<u8>> {
        let mut found = BTreeSet::new();
        let mut word = Vec::new();
        let mut rest = text;
        while let Some((&byte, after)) = rest.split_first() {
            rest = after;
            if byte.is_ascii_alphanumeric() || byte == b'_' {
                word.push(byte);
                continue;
            }
            // The next line continues the word.
            if byte == b'\\' {
                let space = |byte: &u8| matches!(byte, b' ' | b'\t' | b'\r');
                let spaces = after.iter().take_while(|byte| space(byte)).count();
                if let Some(next) = after[spaces..].strip_prefix(b"\n") {
                    rest = next;
                    continue;
                }
            }
            if self.parts.contains(&word) {
                found.insert(std::mem::take(&mut word));
            }
            word.clear();
        }
        if self.parts.contains(&word) {
            found.insert(word);
        }
        found
    }

    /// The names that these words mention or can be put together to.
    pub fn named<'a>(&'a self, words: &Words) -> impl Iterator<Item = &'a str> {
        self.names.iter().map(String::as_str).filter(|name| {
            words.whole.contains(name.as_bytes()) || composes(name.as_bytes(), &words.parts)
        })
    }
}

/// Whether `##` can make the name from these parts. Most headers have template
/// parameters such as `T` or `S`, so at most one word of the name is split.
fn composes(name: &[u8], parts: &BTreeSet<Vec<u8>>) -> bool {
    let letter = |index: usize| name[index].is_ascii_alphabetic();
    // The fewest split words for each prefix of the name.
    let mut splits = vec![usize::MAX; name.len() + 1];
    splits[0] = 0;
    for end in 1..=name.len() {
        for start in 0..end {
            let part = &name[start..end];
            // Numbers can also come from macros such as __GNUC__.
            if splits[start] <= 1 && (parts.contains(part) || part.iter().all(u8::is_ascii_digit)) {
                let split = start > 0 && letter(start - 1) && letter(start);
                splits[end] = splits[end].min(splits[start] + usize::from(split));
            }
        }
    }
    splits[name.len()] <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(text: &str) -> Vec<String> {
        let names = ["WITH_SSL", "WITH_UI_QT", "DB2"].map(String::from);
        let names = MacroNames::new(&names);
        let words = names.words(text.as_bytes());
        names.named(&words).map(String::from).collect()
    }

    #[test]
    fn finds_whole_names_only() {
        assert_eq!(named("#ifdef WITH_SSL\n"), ["WITH_SSL"]);
        assert_eq!(named("WITH_UI_QT"), ["WITH_UI_QT"]);
        assert!(named("WITH_SSLX NO_WITH_SSL WITH_ UI_GTK").is_empty());
        assert!(named("").is_empty());
    }

    #[test]
    fn finds_names_that_are_put_together() {
        assert_eq!(
            named("#define WITH(x) WITH_##x\n#if WITH(SSL)"),
            ["WITH_SSL"]
        );
        assert_eq!(named("CAT(WITH_, UI_, QT)"), ["WITH_UI_QT"]);
        assert_eq!(named("CAT(DB, __COUNTER__)"), ["DB2"]);
        assert_eq!(named("CAT(WITH_S, SL)"), ["WITH_SSL"]);
    }

    #[test]
    fn unrelated_words_are_not_parts() {
        assert!(
            named("template <class W, class I, class T, class H, class S, class L> _").is_empty()
        );
        for text in [
            "// WITH_ or SSL",
            "/* WITH_ */ SSL",
            "WITH_ \"SSL\"",
            "// WITH_ \\\nSSL",
        ] {
            assert!(named(text).is_empty(), "{text}");
        }
        // A whole name counts anywhere, as in a file that another tool reads.
        assert_eq!(named("// WITH_SSL"), ["WITH_SSL"]);
    }

    #[test]
    fn a_name_can_continue_on_the_next_line() {
        for text in ["WITH_\\\nSSL", "WITH_\\\r\nSSL", "WITH_\\ \t\nSSL"] {
            assert_eq!(named(text), ["WITH_SSL"], "{text:?}");
        }
        assert!(named("WITH_\\n SSLX").is_empty());
    }
}
