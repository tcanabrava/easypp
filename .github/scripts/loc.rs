---
[package]
edition = "2024"
[dependencies]
proc-macro2 = { version = "=1.0.107", features = ["span-locations"] }
syn = { version = "=2.0.119", features = ["full"] }
walkdir = "=2.5.1"
---
// Run cargo +nightly -Zscript .github/scripts/loc.rs [checkout] from the repository root.
use proc_macro2::{TokenStream, TokenTree};
use std::collections::BTreeMap;
use std::path::PathBuf;
use syn::{Item, spanned::Spanned};

// Groups cover their entire contents. Count just the delimiters and visit the children
// so blank lines and comments between tokens do not become code.
fn mark(tokens: TokenStream, lines: &mut [bool]) {
    for token in tokens {
        let span = token.span();
        if let TokenTree::Group(group) = token {
            lines[span.start().line] = true;
            lines[span.end().line] = true;
            mark(group.stream(), lines);
        } else {
            lines[span.start().line..=span.end().line].fill(true);
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| ".".into());
    let mut counts = BTreeMap::<String, [usize; 2]>::new();
    for dir in ["src", "crates"] {
        for entry in walkdir::WalkDir::new(root.join(dir)) {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type().is_file() || path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let key = if dir == "src" {
                "CLI"
            } else {
                path.strip_prefix(&root)?
                    .iter()
                    .nth(1)
                    .and_then(|name| name.to_str())
                    .ok_or("invalid crate name")?
            };
            let counts = counts.entry(key.into()).or_default();
            let text = std::fs::read_to_string(path)?;
            let mut code = vec![false; text.lines().count() + 1];
            let mut tests = vec![entry.file_name() == "tests.rs"; code.len()];
            let tokens = text
                .parse::<TokenStream>()
                .map_err(|e| format!("{}: {e}", path.display()))?;
            mark(tokens.clone(), &mut code);
            let file =
                syn::parse2::<syn::File>(tokens).map_err(|e| format!("{}: {e}", path.display()))?;
            for item in file.items {
                // Project conventions: tests.rs, inline tests modules and standalone
                // test functions or helpers. Keep code shared with non-test builds.
                let test_only = match &item {
                    Item::Mod(m) => m.ident == "tests",
                    Item::Fn(f) => f.attrs.iter().any(|a| {
                        a.path().is_ident("test")
                            || (a.path().is_ident("cfg")
                                && a.parse_args::<syn::Ident>().is_ok_and(|id| id == "test"))
                    }),
                    _ => false,
                };
                if test_only {
                    let span = item.span();
                    tests[span.start().line..=span.end().line].fill(true);
                }
            }
            for (i, line) in text.lines().enumerate() {
                // Rust's tokenizer translates doc comments into attributes.
                if code[i + 1] && !line.trim().is_empty() && !line.trim_start().starts_with("//") {
                    counts[usize::from(tests[i + 1])] += 1;
                }
            }
        }
    }
    let mut total = [0; 2];
    println!("{:<16} {:>10} {:>10}", "Rust", "Production", "Tests");
    for (name, [prod, tests]) in counts {
        println!("{name:<16} {prod:>10} {tests:>10}");
        total[0] += prod;
        total[1] += tests;
    }
    println!("{:<16} {:>10} {:>10}", "Total", total[0], total[1]);
    Ok(())
}
