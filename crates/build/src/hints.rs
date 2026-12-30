//! Plain-language help for the compiler and linker errors beginners meet most.
//!
//! The compiler's message stays as it is; these are extra `help:` lines
//! computed from what easypp knows about the project.

use crate::project::{BuildInputs, Project};
use easypp_core::{
    layout::{self, BIN_DIR, LIBS_DIR, TESTS_DIR, walk},
    options::Options,
    source::{Lang, has_header_extension, is_header, is_markdown, mask_comments_and_literals},
};
use easypp_deps::system::System;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Clang asks for a bug report when it runs out of space, and hides the reason
/// above a stack trace.
pub fn no_space(output: &str) -> Option<String> {
    ["No space left on device", "Disk quota exceeded"]
        .iter()
        .any(|error| output.contains(error))
        .then(|| {
            "there is no space left on the disk, in your quota or in the temporary folder. \
             This is not a mistake in your code. Free some space and build again."
                .into()
        })
}

/// Help for `fatal error: 'x' file not found`.
pub fn compile(project: &Project, opts: &Options, output: &str) -> Vec<String> {
    if let Some(help) = no_space(output) {
        return vec![help];
    }
    if (output.contains("null character") || output.contains("UTF-16"))
        && let Some(help) = utf16_file(project, output)
    {
        return vec![help];
    }
    let missing: BTreeMap<String, bool> = output
        .lines()
        .filter_map(|line| {
            let line = without_color(line);
            let (place, rest) = line.split_once("fatal error: ")?;
            let name = if let Some((name, _)) = rest.split_once(": No such file or directory") {
                name
            } else {
                rest.strip_prefix('\'')?.split_once("' file not found")?.0
            };
            let file = place.split(".c:").next().unwrap_or(place);
            Some((name.to_string(), file.len() < place.len()))
        })
        .collect();
    if missing.is_empty() {
        return Vec::new();
    }
    let paths: Vec<_> = project_paths(project).collect();
    let system = opts.cross.is_none().then(|| {
        if opts.cache {
            System::detect_cached_host()
        } else {
            System::detect(None)
        }
        .with_choices(opts)
    });
    missing
        .iter()
        .map(|(name, from_c)| {
            system
                .as_ref()
                .and_then(|system| system.cmake_help(name))
                .map_or_else(
                    || missing_header(project, &paths, system.as_ref(), name, *from_c),
                    |help| format!("'{name}' {help}"),
                )
        })
        .collect()
}

/// Include other programs and misplaced sources so hints can explain how to
/// share them. Honor the same hidden paths and exclusions as discovery.
fn project_paths(project: &Project) -> impl Iterator<Item = PathBuf> {
    [LIBS_DIR, BIN_DIR, TESTS_DIR]
        .into_iter()
        .flat_map(|dir| walk(&project.root.join(dir)))
        .filter(|path| !project.excluded(path) && !is_markdown(path))
        .map(|path| path.strip_prefix(&project.root).unwrap().to_owned())
}

/// Windows PowerShell 5 writes UTF-16 with `>`. Only check files named by
/// the compiler. An unrelated UTF-16 file says nothing about this failure.
fn utf16_file(project: &Project, output: &str) -> Option<String> {
    use std::io::Read;
    let file = project_paths(project).find(|path| {
        let Some(name) = path.to_str() else {
            return false;
        };
        let gcc = format!("{name}:");
        let clang = format!("{name}'");
        if !output.lines().any(|line| {
            (line.contains("null character") && line.contains(&gcc))
                || (line.contains("UTF-16") && line.contains(&clang))
        }) {
            return false;
        }
        let mut bom = [0; 2];
        fs::File::open(project.root.join(path))
            .and_then(|mut file| file.read_exact(&mut bom))
            .is_ok()
            && matches!(bom, [0xff, 0xfe] | [0xfe, 0xff])
    })?;
    Some(format!(
        "{} is saved as UTF-16, which the compiler cannot read. Save it as UTF-8 in your editor.",
        file.display()
    ))
}

/// The function of a DLL that GNU ld or LLD could not find.
fn dll_function(symbol: &str) -> Option<&str> {
    symbol
        .strip_prefix("__imp_")
        .or_else(|| symbol.strip_prefix("__declspec(dllimport) "))
}

/// The name in the source of a symbol that the linker reports. On Windows a
/// program without main() lacks WinMain, and functions of a DLL have a prefix.
fn source_name(symbol: &str) -> &str {
    match dll_function(symbol).unwrap_or(symbol) {
        "WinMain" | "wWinMain" => "main",
        name => name,
    }
}

fn without_color(line: &str) -> String {
    let mut parts = line.split('\x1b');
    let mut clean = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let text = part
            .strip_prefix('[')
            .and_then(|code| code.split_once('m'))
            .filter(|(code, _)| {
                code.bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b';')
            })
            .map_or(part, |(_, text)| text);
        clean.push_str(text);
    }
    clean
}

/// Whether the names are one typing mistake apart: a letter missing, added or
/// replaced (a Levenshtein distance of one), or two neighbours swapped.
fn one_mistake_apart(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[same..], &b[same..]);
    let ends = a.iter().rev().zip(b.iter().rev());
    let same = ends.take_while(|(x, y)| x == y).count();
    match (&a[..a.len() - same], &b[..b.len() - same]) {
        ([_], []) | ([], [_]) | ([_], [_]) => true,
        ([a, b], [c, d]) => a == d && b == c,
        _ => false,
    }
}

/// Up to three existing headers that `name` may have meant. One mistake turns
/// a name of one or two letters into too many others.
fn similar_names(name: &str, existing: BTreeSet<String>) -> Vec<String> {
    let stem = Path::new(name).with_extension("");
    if stem.to_string_lossy().chars().count() < 3 {
        return Vec::new();
    }
    let close = existing
        .into_iter()
        .filter(|other| one_mistake_apart(name, other));
    close.take(3).collect()
}

/// Headers the compiler finds in the folder that `name` asks for.
fn installed_headers(system: &System, name: &str, from_c: bool) -> BTreeSet<String> {
    let folder = Path::new(name).parent().unwrap_or(Path::new(""));
    system
        .snapshot()
        .include_dirs
        .iter()
        .flat_map(|dir| layout::sorted_entries(&dir.join(folder)))
        // C++ standard headers have no extension and are no use to C.
        .filter(|path| !from_c || path.extension().is_some())
        .filter(|path| path.is_file())
        .filter_map(|path| Some(folder.join(path.file_name()?).to_str()?.to_owned()))
        .collect()
}

/// The project's headers, each as the last `depth` parts of its path and as a full path.
fn project_headers(paths: &[PathBuf], depth: usize) -> Vec<(String, String)> {
    paths
        .iter()
        .filter(|path| is_header(path))
        .filter_map(|path| {
            let base = path.ancestors().nth(depth)?;
            if ![LIBS_DIR, BIN_DIR, TESTS_DIR]
                .iter()
                .any(|dir| base.starts_with(dir))
            {
                return None;
            }
            let tail = path.strip_prefix(base).ok()?;
            Some((
                tail.to_str()?.replace('\\', "/"),
                path.display().to_string(),
            ))
        })
        .collect()
}

/// Help for one of the project's headers written with the wrong separator,
/// capitals or extension.
fn miswritten_header(name: &str, wanted: &str, headers: &[(String, String)]) -> Option<String> {
    if name.contains('\\') && headers.iter().any(|(tail, _)| tail == wanted) {
        return Some(format!(
            "write '/' between folders, not '\\': #include \"{wanted}\""
        ));
    }
    if let Some((_, place)) = headers
        .iter()
        .find(|(tail, _)| tail.eq_ignore_ascii_case(wanted))
    {
        return Some(format!(
            "'{name}' does not exist, but {place} does. Upper and lower case must match"
        ));
    }
    let stem = |path: &str| Path::new(path).with_extension("");
    headers
        .iter()
        .find(|(tail, _)| stem(tail) == stem(wanted))
        .map(|(_, place)| format!("'{name}' does not exist, but {place} does"))
}

fn missing_header(
    project: &Project,
    paths: &[PathBuf],
    system: Option<&System>,
    name: &str,
    from_c: bool,
) -> String {
    let libraries = project.libs.iter().map(|(name, lib)| (name, &lib.dir));
    if let Some(lib) = crate::project::library_with_file(name, project.exclusions(), libraries) {
        return format!(
            "'{name}' is in library '{lib}'; include it with its folder: #include \"{lib}/{name}\""
        );
    }
    if let Some(header) = paths.iter().find(|path| path.ends_with(name)) {
        let place = header.display();
        return match header.strip_prefix(LIBS_DIR) {
            Ok(path) => format!(
                "'{name}' is at {place}; write its path below {LIBS_DIR}: \"{}\"",
                path.display()
            ),
            Err(_) => {
                format!("'{name}' is at {place}; write its path relative to the file that needs it")
            }
        };
    }
    let wanted = name.replace('\\', "/");
    let headers = project_headers(paths, wanted.split('/').count());
    if let Some(help) = miswritten_header(name, &wanted, &headers) {
        return help;
    }
    // The search list is the C++ compiler's, so C can miss a header that is there.
    if from_c && system.is_some_and(|s| s.has_compiler_header(name) && !s.is_system_header(name)) {
        return format!(
            "'{name}' is a C++ header, but a file that ends in .c is compiled as C. \
             Rename the file to .cpp to use C++"
        );
    }
    // Other build tools often keep headers in include/ or directly in src/.
    if let Some(place) = ["include", "src", "src/include", "."]
        .iter()
        .map(|dir| Path::new(dir).join(&wanted))
        .find(|path| path.is_file())
    {
        let place = place.strip_prefix(".").unwrap_or(&place).display();
        return format!(
            "'{name}' is at {place}, where easypp does not look. Put the header and its source \
             file in a library folder, {LIBS_DIR}/<name>/, and write #include \"<name>/{name}\""
        );
    }
    // A header in src/lib/ is there, but not where easypp reads libraries.
    if !Path::new(LIBS_DIR).is_dir()
        && let Some(help) = layout::misnamed_folder(Path::new("."), LIBS_DIR)
    {
        return format!("'{name}' was not found. {help}");
    }
    // A bare class header can live under any Qt 5 module.
    let qt = Path::new("/usr/include/qt");
    if qt.join(name).exists()
        || fs::read_dir(qt).is_ok_and(|mut entries| {
            entries.any(|e| e.is_ok_and(|module| module.path().join(name).exists()))
        })
    {
        return format!("'{name}' is a Qt 5 header; easypp supports Qt 6 only");
    }
    // Distributions rarely package Unity, so a package search finds nothing.
    if name == crate::unity::HEADER {
        return "'unity.h' is the Unity test framework, which distributions rarely package. \
                Declare it in easypp.conf under [dependencies] as \
                `unity = { git = \"https://github.com/ThrowTheSwitch/Unity.git\", tag = \"v2.7.0\", files = [\"src\", \"LICENSE.txt\"] }`, \
                or write #include <unity/unity.h> if Unity is installed from source."
            .into();
    }
    let mut existing: BTreeSet<_> = headers.into_iter().map(|(tail, _)| tail).collect();
    if let Some(system) = system {
        existing.extend(installed_headers(system, &wanted, from_c));
    }
    let similar = similar_names(&wanted, existing);
    let guess = if similar.is_empty() {
        String::new()
    } else {
        format!("Headers with a similar name: {}. ", similar.join(", "))
    };
    format!(
        "{guess}'{name}' is not part of the project. If it belongs to a library, install its \
         development package{}. `easypp deps add --git URL` adds a library from its Git repository. \
         Run `easypp info --check` to check project dependencies.",
        package_search(name)
    )
}

/// How to find the package that ships a file, on this distribution.
fn package_search(name: &str) -> String {
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"/_.+-".contains(&byte))
        || name.starts_with('-')
    {
        return String::new();
    }
    let os = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let ids: Vec<&str> = os
        .lines()
        .filter_map(|l| l.strip_prefix("ID=").or_else(|| l.strip_prefix("ID_LIKE=")))
        .flat_map(|v| v.trim_matches('"').split_whitespace())
        .collect();
    let file = name.rsplit('/').next().unwrap_or(name);
    let command = if ids.contains(&"arch") {
        format!("pacman -F {file}")
    } else if ids.iter().any(|id| *id == "debian" || *id == "ubuntu") {
        format!("apt-file search {name}")
    } else if ids.iter().any(|id| *id == "fedora" || *id == "rhel") {
        format!("dnf provides '*/{name}'")
    } else if ids.iter().any(|id| id.contains("suse")) {
        format!("zypper search --provides --file-list {file}")
    } else {
        return String::new();
    };
    format!(". To find the package, try `{command}`")
}

/// Help for `undefined reference to ...` (GNU ld) and `undefined symbol: ...` (lld).
pub fn link(
    project: &Project,
    build: &BuildInputs,
    shared: bool,
    output: &str,
    verbose: bool,
) -> Vec<String> {
    if misses_sanitizer_runtime(output) {
        return vec![
            "Debug builds need the compiler's sanitizer runtime. Install compiler-rt on Arch or \
             libclang-rt-<version>-dev on Debian and Ubuntu, or build with `--release`."
                .into(),
        ];
    }
    let symbols: BTreeSet<String> = output
        .lines()
        .filter_map(|line| {
            let line = without_color(line);
            if let Some((_, rest)) = line.split_once("undefined reference to `") {
                return rest
                    .rsplit_once('\'')
                    .map(|(name, _)| source_name(name).to_owned());
            }
            line.split_once("undefined symbol: ")
                .map(|(_, name)| source_name(name.trim()).to_owned())
        })
        .collect();
    let duplicates = duplicate_symbols(output);
    if symbols.is_empty() && duplicates.is_empty() {
        return Vec::new();
    }
    let sources = project_files(project);
    if symbols.is_empty() {
        return duplicates
            .iter()
            .take(5)
            .filter_map(|symbol| defined_twice(symbol, &sources, build))
            .collect();
    }
    let mut hints: Vec<_> = symbols
        .iter()
        .take(5)
        .map(|symbol| {
            defined_elsewhere(symbol, &sources, build, shared)
                .unwrap_or_else(|| undefined(symbol, &sources))
        })
        .collect();
    let mut inferred = BTreeSet::new();
    let mut without_library = BTreeSet::new();
    for (header, dependency) in project
        .linked_inputs(build)
        .flat_map(|inputs| &inputs.header_libraries)
    {
        if let Some(dependency) = dependency {
            inferred.insert(format!("<{header}> → {}", dependency.label()));
        } else {
            without_library.insert(format!("<{header}>"));
        }
    }
    let summary = |items: BTreeSet<String>| {
        let suffix = if items.len() > 6 { ", …" } else { "" };
        items.into_iter().take(6).collect::<Vec<_>>().join(", ") + suffix
    };
    if inferred.is_empty() {
        hints.push("easypp inferred no system libraries from this target's headers.".into());
    } else {
        hints.push(format!(
            "System libraries inferred for this target: {}.",
            summary(inferred)
        ));
    }
    if !without_library.is_empty() {
        hints.push(format!("Headers found without an inferred library: {}. These may be header-only or supplied by the compiler runtime.", summary(without_library)));
    }
    if ["`__imp_", "symbol: __imp_", "symbol: __declspec(dllimport)"]
        .iter()
        .any(|text| output.contains(text))
    {
        hints.push(
            "A function of a Windows library is missing. Include the header that declares it \
             directly, such as <wingdi.h>: <windows.h> stands for many libraries."
                .into(),
        );
    }
    if !build.libs.is_empty() {
        hints.push(format!(
            "Project libraries selected for this target: {}.",
            build.libs.join(", ")
        ));
    }
    if !verbose {
        hints.push("Rerun the same command with `--verbose` to see the linker command.".into());
    }
    hints
}

/// Symbols from `multiple definition of ...` (GNU) and `duplicate symbol: ...`
/// (lld, and mold, which puts the object files first).
fn duplicate_symbols(output: &str) -> BTreeSet<String> {
    output
        .lines()
        .filter_map(|line| {
            let line = without_color(line);
            if let Some((_, rest)) = line.split_once("multiple definition of ") {
                let (name, _) = rest.get(1..)?.split_once('\'')?;
                return Some(name.to_owned());
            }
            let (_, rest) = line.split_once("duplicate symbol: ")?;
            Some(rest.rsplit(": ").next()?.trim().to_owned())
        })
        .collect()
}

/// Help for a function that more than one file of this target defines.
fn defined_twice(symbol: &str, files: &[(PathBuf, String)], build: &BuildInputs) -> Option<String> {
    let name = base_name(symbol);
    let linked = |path: &Path| {
        build.sources.iter().any(|source| source == path)
            || library(path).is_some_and(|name| build.libs.contains(&name))
    };
    let holders: Vec<_> = files
        .iter()
        .filter(|(path, text)| {
            (is_header(path) || linked(path)) && defines(&mask_comments_and_literals(text), &name)
        })
        .map(|(path, _)| path.as_path())
        .collect();
    if symbol == "main" {
        let sources: Vec<_> = holders
            .into_iter()
            .filter(|path| !is_header(path))
            .collect();
        if let Some(path) = sources.iter().find(|path| path.starts_with(LIBS_DIR)) {
            return Some(format!(
                "{} is in a library, so it cannot have a main() of its own. Move that main() \
                 to a file in {BIN_DIR}/ or {TESTS_DIR}/",
                path.display()
            ));
        }
        let [first, second, ..] = sources.as_slice() else {
            return None;
        };
        return Some(format!(
            "{} and {} both have a main(), but a folder is one program with one main(). \
             For separate programs, put each file directly in {BIN_DIR}/ or in a folder of its own",
            first.display(),
            second.display()
        ));
    }
    if class_name(symbol).is_none()
        && let Some(header) = holders.iter().find(|path| is_header(path))
    {
        let header = header.display();
        return Some(if symbol.contains('(') {
            format!(
                "{header} defines '{name}', so every file that includes it gets a copy. Keep only \
                 the declaration there and move the body to a .cpp file, or mark it `inline`"
            )
        } else {
            format!(
                "{header} defines '{name}', so every file that includes it gets a copy. Keep only \
                 the declaration there and move the body to a .c file"
            )
        });
    }
    match holders.as_slice() {
        [first, second, ..] if class_name(symbol).is_none() => Some(format!(
            "{} and {} both define '{name}'. Keep one of them, or rename one if they differ",
            first.display(),
            second.display()
        )),
        _ => None,
    }
}

/// The project library that compiles this file.
fn library(path: &Path) -> Option<String> {
    let mut parts = path.strip_prefix(LIBS_DIR).ok()?.components();
    let name = parts.next()?;
    // A file directly in src/libs belongs to no library.
    parts.next()?;
    Some(name.as_os_str().to_str()?.to_owned())
}

fn misses_sanitizer_runtime(output: &str) -> bool {
    output.lines().any(|line| {
        (line.contains("cannot find") || line.contains("cannot open"))
            && ["clang_rt.asan", "clang_rt.ubsan", "-lasan", "-lubsan"]
                .iter()
                .any(|name| line.contains(name))
    })
}

/// Help for a symbol whose definition is in a project library that this target
/// does not link, or that a shared library may not export.
fn defined_elsewhere(
    symbol: &str,
    files: &[(PathBuf, String)],
    build: &BuildInputs,
    shared: bool,
) -> Option<String> {
    if symbol == "main" {
        return None;
    }
    let virtual_class = symbol
        .strip_prefix("vtable for ")
        .or_else(|| symbol.strip_prefix("typeinfo for "))
        .map(|class| class.rsplit("::").next().unwrap_or(class));
    let name = base_name(symbol);
    let class = class_name(symbol);
    let defined_here = |text: &str| match (virtual_class, class) {
        (Some(class), _) => text.contains(&format!("{class}::")),
        (None, Some(class)) if text.contains(&format!("{class}::{name}")) => true,
        _ => defines(text, &name),
    };
    let own = |path: &Path| {
        let owner = library(path);
        build
            .sources
            .iter()
            .any(|source| source == path || (owner.is_some() && library(source) == owner))
    };
    let definitions: Vec<_> = files
        .iter()
        .filter(|(path, text)| !is_header(path) && defined_here(text))
        .map(|(path, _)| path)
        .collect();
    // A definition this target already compiles is the one that does not match.
    if definitions.iter().any(|path| own(path)) {
        return None;
    }
    let Some((file, owner)) = definitions
        .iter()
        .find_map(|path| Some((path.display(), library(path)?)))
    else {
        return definitions
            .iter()
            .find_map(|path| outside_the_target(symbol, &name, path, files, build));
    };
    if definitions
        .iter()
        .filter_map(|path| library(path))
        .any(|name| build.libs.contains(&name))
    {
        return shared.then(|| {
            format!(
                "`{symbol}` is needed, and {file} defines something called '{name}'. The \
                 shared library {owner} may not export it (-fvisibility=hidden hides what \
                 has no export macro); `--linkage static` can link it. Otherwise make the \
                 definition match the declaration"
            )
        });
    }
    let headers: Vec<_> = files
        .iter()
        .filter(|(path, _)| is_header(path) && library(path).as_ref() == Some(&owner))
        .collect();
    let header = headers
        .iter()
        .find(|(_, text)| mentions(text, &name))
        .or(headers.first());
    let remedy = match header {
        Some((header, _)) => format!("include one of its headers, such as {}", header.display()),
        None => format!("declare it in a header in {LIBS_DIR}/{owner} and include that header"),
    };
    Some(format!(
        "`{symbol}` is needed, and {file} defines something called '{name}', but this target \
         does not link the library {owner}: easypp links the project libraries whose headers \
         are included. Instead of declaring it again, {remedy}"
    ))
}

/// Help for a definition in another program, or in a file that is directly in
/// src/libs and so belongs to no library.
fn outside_the_target(
    symbol: &str,
    name: &str,
    path: &Path,
    files: &[(PathBuf, String)],
    build: &BuildInputs,
) -> Option<String> {
    let file = path.display();
    let stem = path.file_stem()?.to_string_lossy();
    let needed = format!("`{symbol}` is needed, and {file} defines something called '{name}'");
    if path.starts_with(LIBS_DIR) {
        return Some(format!(
            "{needed}, but easypp compiles only libraries that have a folder. Move the file and \
             its header to {LIBS_DIR}/{stem}/ and write #include \"{stem}/<header>\""
        ));
    }
    if !path.starts_with(BIN_DIR) && !path.starts_with(TESTS_DIR) {
        return None;
    }
    let shared = format!("{LIBS_DIR}/{stem}/");
    let has_main = files
        .iter()
        .any(|(other, text)| other == path && defines(text, "main"));
    if has_main {
        return Some(format!(
            "{needed}, but that file belongs to another program. Move the function to a \
             library, such as {LIBS_DIR}/<name>/, so both can use it"
        ));
    }
    let source = build.sources.first()?;
    let base = [BIN_DIR, TESTS_DIR]
        .into_iter()
        .find(|dir| source.starts_with(dir))?;
    let inside = source.strip_prefix(base).ok()?;
    let program = Path::new(inside.components().next()?.as_os_str()).with_extension("");
    let folder = Path::new(base).join(program);
    let together = if source.parent() == Some(Path::new(base)) {
        format!("Put both files in {}/", folder.display())
    } else {
        format!("Move it into {}/", folder.display())
    };
    Some(format!(
        "{needed}, but it is not part of this program: every file directly in {BIN_DIR}/ or \
         {TESTS_DIR}/ is a program of its own. {together}, or make it a library in {shared}"
    ))
}

fn undefined(symbol: &str, files: &[(PathBuf, String)]) -> String {
    if symbol == "main" {
        return "there is no main() function: every file in src/bin/ and src/tests/ \
                (or every folder there) is a program and needs one"
            .into();
    }
    if let Some(class) = symbol
        .strip_prefix("vtable for ")
        .or_else(|| symbol.strip_prefix("typeinfo for "))
    {
        return format!(
            "'{class}' has a virtual function that is declared but never defined; \
             define it (often the first one declared in the class) in a .cpp file"
        );
    }

    let name = base_name(symbol);

    // C++ looking for a C function: the C++ name has parameter types, the C
    // definition does not. Classic when a C header lacks extern "C".
    if symbol.contains('(')
        && let Some((file, _)) = files
            .iter()
            .find(|(p, text)| p.extension().is_some_and(|e| e == "c") && defines(text, &name))
    {
        return format!(
            "`{name}` is defined in C ({}), but C++ code calls it as a C++ function: \
             wrap its declaration in the header in `extern \"C\" {{ ... }}` \
             (inside `#ifdef __cplusplus`)",
            file.display()
        );
    }

    // A member of a class declared in the project (in a header or a .cpp).
    if let Some(class) = class_name(symbol)
        && let Some((file, _)) = files.iter().find(|(_, text)| declares_class(text, class))
    {
        let file = file.display();
        let defined = files
            .iter()
            .any(|(p, text)| !is_header(p) && text.contains(&format!("{class}::{name}")));
        return if name.starts_with('~') {
            format!(
                "the destructor of '{class}' (declared in {file}) is never defined: \
                     write `{class}::{name}() {{ }}` in a .cpp file, or declare it \
                     `= default` in the class"
            )
        } else if defined {
            format!(
                "`{symbol}` is needed, and a .cpp file defines {class}::{name}, but not \
                     with exactly these parameter types or qualifiers (const, ...); make the \
                     definition match the declaration in {file}"
            )
        } else {
            format!(
                "`{symbol}` is declared in class '{class}' ({file}) but never defined: \
                     write `{class}::{name}(...) {{ ... }}` in a .cpp file"
            )
        };
    }

    let declared: Vec<&Path> = files
        .iter()
        .filter(|(p, text)| is_header(p) && mentions(text, &name))
        .map(|(p, _)| p.as_path())
        .collect();
    let defined: Vec<&Path> = files
        .iter()
        .filter(|(p, text)| !is_header(p) && defines(text, &name))
        .map(|(p, _)| p.as_path())
        .collect();
    let list = |paths: &[&Path]| {
        paths
            .iter()
            .take(2)
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };

    let extension = if files.iter().any(|(p, _)| Lang::of(p) == Some(Lang::Cpp)) {
        ".cpp"
    } else {
        ".c"
    };
    match (declared.is_empty(), defined.is_empty()) {
        (false, true) => format!(
            "`{symbol}` is declared in {} but no {extension} file defines it: write its body \
             in a {extension} file of the same library",
            list(&declared)
        ),
        (_, false) => format!(
            "`{symbol}` is needed, and {} defines something called '{name}', but not with \
             exactly this name, namespace and parameter types; make the definition match \
             the declaration",
            list(&defined)
        ),
        (true, true) => format!(
            "`{symbol}` has no matching declaration or definition in the project sources. \
             If it belongs to a library, include that library's header and check the \
             libraries selected for this target"
        ),
    }
}

/// `ns::Class::method(int, int) const` -> `method`; `operator<<` stays as is.
fn base_name(symbol: &str) -> String {
    let without_args = symbol.split('(').next().unwrap_or(symbol);
    if without_args.contains("operator") {
        return without_args
            .rsplit("::")
            .next()
            .unwrap_or(without_args)
            .trim()
            .to_string();
    }
    // Drop template arguments, which may themselves contain `::`.
    let mut plain = String::new();
    let mut depth = 0;
    for c in without_args.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            c if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    plain
        .rsplit("::")
        .next()
        .unwrap_or(&plain)
        .trim()
        .to_string()
}

/// `ns::Shape::area() const` -> `Shape`; `twice(int)` -> None.
fn class_name(symbol: &str) -> Option<&str> {
    let owner = symbol.split('(').next()?.rsplit("::").nth(1)?;
    let class = owner.trim().split('<').next()?;
    (!class.is_empty()).then_some(class)
}

/// `class Shape` or `struct Shape` followed by a body or a base list.
fn declares_class(text: &str, class: &str) -> bool {
    ["class ", "struct "].iter().any(|keyword| {
        text.match_indices(&format!("{keyword}{class}"))
            .any(|(i, m)| {
                let after = text[i + m.len()..].trim_start();
                after.starts_with('{') || after.starts_with(':') || after.starts_with("final")
            })
    })
}

fn parameter_lists<'a>(text: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> {
    text.match_indices(name).filter_map(move |(i, _)| {
        if text[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
            return None;
        }
        text[i + name.len()..].trim_start().strip_prefix('(')
    })
}

fn mentions(text: &str, name: &str) -> bool {
    parameter_lists(text, name).next().is_some()
}

/// `name(...) {` somewhere: a definition rather than a call.
fn defines(text: &str, name: &str) -> bool {
    parameter_lists(text, name).any(|open| {
        let Some((_, tail)) = open.split_once(')') else {
            return false;
        };
        let tail = tail.trim_start();
        ["{", "const", "noexcept", "override", ":"]
            .iter()
            .any(|prefix| tail.starts_with(prefix))
    })
}

/// The project's files, third-party included, with their text.
fn project_files(project: &Project) -> Vec<(PathBuf, String)> {
    let vendors = project
        .libs
        .values()
        .filter(|lib| lib.third_party)
        .flat_map(|lib| project.component_files(&lib.dir));
    let mut out: Vec<_> = project_paths(project)
        .chain(vendors)
        .filter(|path| {
            Lang::of(path).is_some() || has_header_extension(path) || path.extension().is_none()
        })
        .filter_map(|path| {
            let text = fs::read_to_string(project.root.join(&path)).ok()?;
            Some((path, text))
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_missing_unity_at_a_source_dependency() {
        let help = missing_header(&Project::default(), &[], None, "unity.h", false);
        assert!(help.contains("ThrowTheSwitch/Unity.git"), "{help}");
        assert!(help.contains("<unity/unity.h>"), "{help}");
    }

    #[test]
    fn suggests_existing_headers_with_a_similar_name() {
        let similar = |name: &str| {
            let existing = [
                "algorithm",
                "io.h",
                "iostream",
                "istream",
                "map",
                "ostream",
                "sqlite3.h",
                "string",
                "variant",
                "zlib.h",
            ];
            similar_names(name, existing.map(str::to_owned).into()).join(" ")
        };
        for (name, expected) in [
            ("iostrem", "iostream"),
            ("iosstream", "iostream"),
            ("iostteam", "iostream"),
            ("stirng", "string"),
            ("mpa", "map"),
            ("sqlite.h", "sqlite3.h"),
            ("zlb.h", "zlib.h"),
            ("srtign", ""),
            ("QVariant", ""),
            ("ao.h", ""),
        ] {
            assert_eq!(similar(name), expected, "{name}");
        }
    }

    #[test]
    fn explains_a_missing_sanitizer_runtime() {
        for line in [
            "/usr/bin/ld: cannot find /usr/lib/clang/18/lib/linux/libclang_rt.asan-x86_64.a: No such file or directory",
            "ld.lld: error: cannot open /usr/lib/clang/18/lib/linux/libclang_rt.asan-x86_64.a: No such file or directory",
            "/usr/bin/ld: cannot find -lasan: No such file or directory",
        ] {
            let help = link(
                &Project::default(),
                &BuildInputs::default(),
                false,
                line,
                false,
            );
            assert!(help.len() == 1 && help[0].contains("--release"), "{help:?}");
        }
        let other = "/usr/bin/ld: cannot find -lz: No such file or directory";
        assert!(
            link(
                &Project::default(),
                &BuildInputs::default(),
                false,
                other,
                false
            )
            .is_empty()
        );
    }

    #[test]
    fn reads_the_names_of_windows_symbols() {
        for (symbol, name) in [
            ("WinMain", "main"),
            ("__imp_TextOutA", "TextOutA"),
            ("__declspec(dllimport) TextOutA", "TextOutA"),
            ("util(int)", "util(int)"),
        ] {
            assert_eq!(source_name(symbol), name);
        }
    }

    #[test]
    fn names_a_source_saved_as_utf16() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join(BIN_DIR)).unwrap();
        fs::write(root.path().join("src/bin/ok.c"), "int main(void) {}\n").unwrap();
        let mut project = Project::default();
        project.root = root.path().to_owned();
        fs::write(root.path().join("src/bin/wide.c"), b"\xff\xfei\0n\0t\0").unwrap();
        assert_eq!(
            utf16_file(&project, "src/bin/ok.c:1:4: null character"),
            None
        );
        assert_eq!(
            utf16_file(&project, "src/bin/wide.cpp:1:4: null character"),
            None
        );
        let help = utf16_file(&project, "src/bin/wide.c:1:4: null character").unwrap();
        assert_eq!(
            utf16_file(
                &project,
                "fatal error: UTF-16 (LE) byte order mark detected in 'src/bin/wide.c'"
            )
            .as_ref(),
            Some(&help)
        );
        assert!(help.contains("wide.c is saved as UTF-16"), "{help}");
    }

    #[test]
    fn extracts_base_names() {
        assert_eq!(base_name("blockfall::line_score(int, int)"), "line_score");
        assert_eq!(base_name("Foo::bar() const"), "bar");
        assert_eq!(base_name("std::vector<int>::size()"), "size");
        assert_eq!(base_name("twice"), "twice");
        assert_eq!(base_name("ns::Box<std::pair<int, int>>::get()"), "get");
    }

    #[test]
    fn tells_declarations_from_definitions() {
        let header = "int twice(int x);\n";
        let source = "int twice(long x)\n{\n    return 2 * x;\n}\n";
        let call = "int y = twice(3);\n";
        assert!(mentions(header, "twice"));
        assert!(!defines(header, "twice"));
        assert!(defines(source, "twice"));
        assert!(!defines(call, "twice"));
        assert!(!mentions("int thrice(int);", "twice"));
    }

    #[test]
    fn names_the_library_that_holds_an_undefined_symbol() {
        let files = [
            (
                "src/libs/m/m.hpp",
                "int half(int);\nstruct S { virtual int f(); };\n",
            ),
            (
                "src/libs/m/m.cpp",
                "int half(int x) { return x / 2; }\nint S::f() { return 1; }\n",
            ),
            ("src/libs/bare/bare.cpp", "int lone() { return 1; }\n"),
        ]
        .map(|(path, text)| (PathBuf::from(path), text.to_owned()));
        let mut build = BuildInputs {
            sources: vec!["src/bin/app.cpp".into()],
            ..Default::default()
        };
        for symbol in ["half(int)", "S::f()", "vtable for S"] {
            let help = defined_elsewhere(symbol, &files, &build, false).unwrap();
            assert!(help.contains("does not link the library m:"), "{help}");
            assert!(help.contains("src/libs/m/m.hpp"), "{help}");
        }
        let help = defined_elsewhere("lone()", &files, &build, false).unwrap();
        assert!(
            help.contains("declare it in a header in src/libs/bare"),
            "{help}"
        );
        assert_eq!(defined_elsewhere("absent()", &files, &build, false), None);

        // A selected static library contains everything it defines.
        build.libs = vec!["m".into()];
        assert_eq!(defined_elsewhere("half(int)", &files, &build, false), None);
        let help = defined_elsewhere("half(int)", &files, &build, true).unwrap();
        assert!(help.contains("may not export it"), "{help}");

        // While linking the library itself, its own definition does not match.
        let library = BuildInputs {
            sources: vec!["src/libs/m/other.cpp".into()],
            ..Default::default()
        };
        assert_eq!(defined_elsewhere("half(int)", &files, &library, true), None);

        // A tool's main() in a library is no use to another program.
        let tool = vec![(
            PathBuf::from("src/libs/m/tool.c"),
            "int main(void) { return 0; }\n".to_string(),
        )];
        assert_eq!(
            defined_elsewhere("main", &tool, &BuildInputs::default(), false),
            None
        );
    }

    #[test]
    fn explains_undefined_symbols() {
        let files = vec![
            (
                PathBuf::from("src/libs/m/m.hpp"),
                "int twice(int);\nint half(int);\n".to_string(),
            ),
            (
                PathBuf::from("src/libs/m/m.cpp"),
                "int half(long x) { return x / 2; }\n".to_string(),
            ),
        ];
        assert!(undefined("twice(int)", &files).contains("no .cpp file defines it"));
        let c_files = [
            (PathBuf::from("src/libs/m/m.h"), files[0].1.clone()),
            (PathBuf::from("src/libs/m/m.c"), String::new()),
        ];
        assert!(undefined("twice", &c_files).contains("no .c file defines it"));
        assert!(undefined("half(int)", &files).contains("not with exactly this name"));
        assert!(undefined("compress2", &files).contains("no matching declaration or definition"));
        assert!(undefined("main", &files).contains("no main() function"));
        let c_files = vec![(
            PathBuf::from("src/thirdparty/z/z.c"),
            "int zsum(int a)\n{ return a; }\n".to_string(),
        )];
        assert!(undefined("zsum(int)", &c_files).contains("extern \"C\""));
        assert!(undefined("vtable for Shape", &files).contains("virtual function"));

        let classes = vec![(
            PathBuf::from("src/bin/shapes.cpp"),
            "struct Shape {\n    virtual ~Shape();\n    double area() const;\n};\n".to_string(),
        )];
        assert!(undefined("Shape::~Shape()", &classes).contains("destructor of 'Shape'"));
        assert!(undefined("Shape::area() const", &classes).contains("declared in class 'Shape'"));
        assert_eq!(class_name("ns::Shape::area() const"), Some("Shape"));
        assert_eq!(class_name("twice(int)"), None);
    }
}
