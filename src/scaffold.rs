//! `easypp new` / `easypp init`: writes the standard layout with a tiny example.

use easypp_core::generated;
use rustix::fs::{Mode, mkdirat};
use rustix::io::Errno;
use std::io::ErrorKind;
use std::path::Path;

const DIRS: &[&str] = &[
    "src/thirdparty",
    "src/libs/greeting",
    "src/bin",
    "src/tests",
];

const FILES: &[(&str, &str)] = &[
    (".gitignore", "/build/\n/compile_commands.json\n"),
    (
        "src/thirdparty/README.md",
        "Put third-party code here, one folder per project.\n\
         \n\
         Each folder (or its `include/` sub-folder, if it has one) is added as a\n\
         *system* include path, so warnings inside third-party headers do not\n\
         break your `-Werror` build.\n\
         \n\
         A folder with .c/.cpp files (in the folder itself or in its src/) is\n\
         compiled into a library, without warnings, and linked into whatever\n\
         includes its headers. Files that define main() are skipped.\n",
    ),
    (
        "src/libs/greeting/greeting.hpp",
        r#"#pragma once

#include <string>

namespace greeting {

std::string hello(const std::string& name);

}
"#,
    ),
    (
        "src/libs/greeting/greeting.cpp",
        r#"#include "greeting.hpp"

namespace greeting {

std::string hello(const std::string& name)
{
    return "Hello, " + name + "!";
}

}
"#,
    ),
    (
        "src/bin/hello.cpp",
        r#"// Including a header from src/libs/greeting is all it takes:
// easypp notices it and links the greeting library for you.
#include "greeting/greeting.hpp"

#include <iostream>

int main(int argc, char* argv[])
{
    std::cout << greeting::hello(argc > 1 ? argv[1] : "world") << '\n';
}
"#,
    ),
    (
        "src/tests/greeting_test.cpp",
        r#"// Each file in src/tests is a test program: exit code 0 means it passed.
#include "greeting/greeting.hpp"

#include <cstdio>

int main()
{
    if (greeting::hello("world") != "Hello, world!") {
        std::fprintf(stderr, "unexpected greeting\n");
        return 1;
    }
    return 0;
}
"#,
    ),
];

/// Creates `dir` with the standard layout. Fails if `dir` already exists.
pub fn new_project(dir: &Path) -> Result<(), String> {
    let name = dir
        .file_name()
        .ok_or_else(|| format!("invalid project path '{}'", dir.display()))?;
    let parent = dir.parent().unwrap_or(Path::new("."));
    let create_error = |e: std::io::Error| format!("cannot create {}: {e}", dir.display());
    let parent = generated::open_directory(parent, true).map_err(create_error)?;
    match mkdirat(&parent, name, Mode::from_raw_mode(0o777)) {
        Ok(()) => {}
        Err(Errno::EXIST) => return Err(format!("'{}' already exists", dir.display())),
        Err(error) => return Err(create_error(error.into())),
    }
    write_layout(dir)
}

/// Adds the standard layout to an existing folder that has no `src/` yet.
pub fn init(dir: &Path) -> Result<(), String> {
    let directory = generated::open_directory(dir, false)
        .map_err(|e| format!("cannot open {}: {e}", dir.display()))?;
    match mkdirat(&directory, "src", Mode::from_raw_mode(0o777)) {
        Ok(()) => {}
        Err(Errno::EXIST) => {
            return Err("src/ already exists here; `init` only sets up folders without one".into());
        }
        Err(error) => return Err(format!("cannot create src/: {error}")),
    }
    write_layout(dir)
}

fn write_layout(dir: &Path) -> Result<(), String> {
    for d in DIRS {
        let path = dir.join(d);
        generated::open_directory(&path, true)
            .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    }
    // Editor settings: clangd then formats and lints like `easypp fmt`/`lint`.
    let tidy = crate::tools::tidy_file();
    let config = [
        (".clang-format", crate::tools::FORMAT_STYLE),
        (".clang-tidy", tidy.as_str()),
    ];
    for (name, content) in FILES.iter().copied().chain(config) {
        let path = dir.join(name);
        match generated::publish(&path, content, false) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("cannot write {}: {error}", path.display())),
        }
    }
    Ok(())
}
