use super::support::{Project, have, text};
use std::{fs, process::Command};

const SCRIPT: &str = "sdk/share/mylang/easypp.lua";
const RULE: &str = r#"generator {
  name = "mylangc",
  files = "*.mylang",
  outputs = { "{stem}.mylang.h", "{stem}.mylang.c" },
  depfile = "{stem}.d",
  packages = { "mylang" },
  command = { "{bindir}/mylangc", "{input}", "{output1}", "{output2}", "{depfile}" },
}
"#;

/// A project next to an installed library whose compiler turns `name value`
/// or `import file` into a C function. The generated code needs the library.
fn project(name: &str) -> Project {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::temporary(name);
    let compiler = "sdk/bin/mylangc";
    p.write(
        compiler,
        r#"#!/bin/sh
set -e
read -r name value < "$1"
printf '%s:' "$2" > "$4"
if [ "$name" = import ]; then
    file="${1%/*}/$value"
    printf ' %s' "$file" >> "$4"
    read -r name value < "$file"
fi
echo "int $name(void);" > "$2"
printf '#include "%s"\n#include <mylang/runtime.h>\nint %s(void) { return MYLANG(%s); }\n' \
    "${2##*/}" "$name" "$value" > "$3"
"#,
    )
    .write(
        "sdk/include/mylang/runtime.h",
        "#pragma once\n#define MYLANG(x) (x)\n",
    )
    .write(
        "sdk/lib/pkgconfig/mylang.pc",
        "prefix=${pcfiledir}/../..\nbindir=${prefix}/bin\n\
         easypp_generator=${prefix}/share/mylang/easypp.lua\n\
         Name: mylang\nDescription: language\nVersion: 1\nCflags: -I${prefix}/include\n",
    )
    .write(SCRIPT, RULE)
    .write(
        "easypp.conf",
        "pkg_config_prefix = \"sdk\"\ngenerators = [\"mylang\"]\n",
    )
    .write(
        "src/libs/words/answer.mylang",
        "import ../../../data/answer.txt\n",
    )
    .write("data/answer.txt", "answer 42\n")
    .write(
        "src/bin/demo/main.c",
        "#include <stdio.h>\n#include <words/words.h>\n#include \"local.mylang.h\"\n\
         int main(void) { printf(\"%d %d\\n\", answer(), local()); }\n",
    )
    .write("src/bin/demo/local.mylang", "local 7\n")
    .write("src/libs/words/words.h", "#include \"answer.mylang.h\"\n");
    fs::set_permissions(p.dir.join(compiler), fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn a_library_supplies_the_generator_for_its_files() {
    if !have("pkg-config") {
        return;
    }
    let p = project("library-generator");
    let first = p.ok(&["run", "--release"]);
    for expected in [
        "Generating mylangc src/libs/words/answer.mylang",
        "Generating mylangc src/bin/demo/local.mylang",
        "42 7",
    ] {
        assert!(first.contains(expected), "{first}");
    }
    assert!(!p.ok(&["build", "--release"]).contains("Generating"));
    assert!(
        p.ok(&["info"])
            .contains("mylangc src/bin/demo/local.mylang")
    );

    // The compiler reports the files it reads.
    p.write("data/answer.txt", "answer 43\n");
    let changed = p.ok(&["run", "--release"]);
    assert!(changed.contains("43 7"), "{changed}");
    assert!(!changed.contains("mylangc src/bin/demo"), "{changed}");

    // A new version of the library can describe another command.
    p.ok(&["build", "--release", "--report"]);
    let frozen = [
        "build",
        "--release",
        "--frozen",
        "build/release/build-report.json",
    ];
    p.ok(&frozen);
    p.write(SCRIPT, &RULE.replace("{stem}.d", "{stem}.deps"));
    let rejected = p.fails(&frozen);
    assert!(rejected.contains("library_generators"), "{rejected}");
    let updated = p.ok(&["build", "--release"]);
    assert!(updated.contains("mylangc src/bin/demo"), "{updated}");

    // Without the declaration, the installed script has no effect.
    p.write("easypp.conf", "pkg_config_prefix = \"sdk\"\n");
    assert!(!p.fails(&["build", "--release"]).contains("mylangc"));
    // A library of the project can declare what it needs.
    p.write("src/libs/words/easypp.conf", "generators = [\"mylang\"]\n");
    assert!(p.ok(&["run", "--release"]).contains("43 7"));
}

#[test]
fn installed_and_exported_projects_use_the_generator_of_a_library() {
    if !["pkg-config", "cmake", "ninja"].into_iter().all(have) {
        return;
    }
    let p = project("library-generator-export");
    let prefix = p.dir.join("installed");
    p.ok(&["install", "--release", "--prefix", prefix.to_str().unwrap()]);
    assert!(p.exists("installed/include/words/answer.mylang.h"));

    p.ok(&["export-cmake"]);
    let sdk = p.dir.join("sdk");
    let lists = fs::read_to_string(p.dir.join("CMakeLists.txt")).unwrap();
    assert!(!lists.contains(sdk.to_str().unwrap()), "{lists}");
    let cmake = |args: &[&str]| {
        let output = Command::new("cmake")
            .args(args)
            .current_dir(&p.dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        text(&output)
    };
    cmake(&["-S", ".", "-B", "out", "-G", "Ninja"]);
    let run = || {
        cmake(&["--build", "out"]);
        text(&Command::new(p.dir.join("out/demo")).output().unwrap())
    };
    assert_eq!(run().trim(), "42 7");
}

#[test]
fn a_script_decides_per_file_with_lua() {
    if !have("pkg-config") {
        return;
    }
    let p = project("library-generator-lua");
    p.write(
        SCRIPT,
        r#"local function describe(file)
  if file.read():match("^skip") then return nil end
  local folders = { ["local"] = "src/bin/demo", answer = "src/libs/words" }
  if file.folder ~= folders[file.stem] then error("unexpected folder " .. file.folder) end
  return { outputs = { file.stem .. ".mylang.h", file.stem .. ".mylang.c" } }
end
generator {
  files = { "*.mylang" },
  describe = describe,
  depfile = "{stem}.d",
  packages = "mylang",
  command = { "{bindir}/mylangc", "{input}", "{output1}", "{output2}", "{depfile}" },
}
"#,
    )
    .write("src/bin/demo/notes.mylang", "skip this\n");
    let output = p.ok(&["run", "--release"]);
    assert!(output.contains("42 7"), "{output}");
    assert!(!output.contains("notes.mylang"), "{output}");
}

#[test]
fn problems_with_a_library_generator_name_the_library_and_script() {
    if !have("pkg-config") {
        return;
    }
    let p = project("library-generator-errors");
    let conf = "pkg_config_prefix = \"sdk\"\ngenerators = [\"other\"]\n";
    p.write("easypp.conf", conf);
    let error = p.fails(&["build"]);
    assert!(error.contains("pkg-config cannot find other"), "{error}");
    p.write(
        "sdk/lib/pkgconfig/other.pc",
        "Name: other\nDescription: x\nVersion: 1\n",
    );
    let error = p.fails(&["build"]);
    assert!(
        error.contains("other.pc does not set easypp_generator"),
        "{error}"
    );

    p.write("easypp.conf", &conf.replace("other", "mylang"));
    let error = p.fails(&["build", "--target", "x86_64-linux-musl"]);
    assert!(error.contains("not available for cross targets"), "{error}");
    for (from, to, expected) in [
        (
            "mylangc\",\n",
            "x\",\n  input = 1,\n",
            "unknown field 'input'",
        ),
        (
            "  depfile",
            "  language = \"d\",\n  depfile",
            "language must be \"c\" or \"c++\", not \"d\"",
        ),
        (
            "  depfile",
            "  private = \"x\",\n  depfile",
            "unknown field 'private'",
        ),
        (
            "{bindir}/mylangc",
            "{bindir}/none",
            "/bin/none, which does not exist",
        ),
        (
            "{bindir}/mylangc",
            "no-such-tool",
            "answer.mylang needs no-such-tool; install no-such-tool",
        ),
        ("{output2}", "{output3}", "unknown placeholder {output3}"),
        (
            "{stem}.d",
            "../{stem}.d",
            "must be a path inside the output folder",
        ),
        (
            "{ \"mylang\" }",
            "{ \"absent\" }",
            "needs the absent development package",
        ),
        ("generator {", "generator {{", "easypp.lua:"),
        (RULE, "io.open('x')", "global 'io'"),
        (RULE, "", "the script declares no generator"),
    ] {
        p.write(SCRIPT, &RULE.replacen(from, to, 1));
        let error = p.fails(&["build"]);
        assert!(error.contains(expected), "{expected}: {error}");
        assert!(error.contains("mylang"), "{error}");
        assert!(!error.contains("traceback"), "{error}");
    }
}

/// The compiler copies its input, so the output contains the user's code.
#[test]
fn code_inside_the_input_gets_its_compile_rules_and_the_flags_of_the_script() {
    if !have("pkg-config") {
        return;
    }
    let p = project("library-generator-language");
    let rule = r#"generator {
  files = "*.mylang",
  outputs = { "{stem}.c" },
  command = { "cp", "{input}", "{output1}" },
"#;
    let write = |fields: &str| p.write(SCRIPT, &format!("{rule}{fields}}}\n"));
    fs::remove_dir_all(p.dir.join("src/libs")).unwrap();
    p.write("src/bin/demo/local.h", "#define NEAR 1\n")
        .write(
            "src/bin/demo/local.mylang",
            "#include \"local.h\"\nint local(void) { int unused; return NEAR + RULE; }\n",
        )
        .write(
            "src/bin/demo/main.c",
            "int local(void);\nint main(void) { return local() != 42; }\n",
        )
        .write(
            "easypp.conf",
            "pkg_config_prefix = \"sdk\"\ngenerators = [\"mylang\"]\n\
             [[compile]]\npath = \"src/bin/demo/local.mylang\"\nflags = [\"-DRULE=41\"]\n",
        );
    write("  language = \"c\",\n");
    p.ok(&["run", "--release"]);
    write("  language = \"c\",\n  flags = { \"-Wno-unused-variable\" },\n");
    p.ok(&["run", "--release"]);
    write("  language = \"c\",\n  flags = { \"-Wno-undef\" },\n");
    let error = p.fails(&["build", "--release"]);
    assert!(error.contains("unused variable"), "{error}");
    // Without a language, the headers next to the input are not for its output.
    write("");
    let error = p.fails(&["build", "--release"]);
    assert!(error.contains("'local.h' file not found"), "{error}");

    if have("cmake") && have("ninja") {
        write("  language = \"c\",\n  flags = { \"-Wno-unused-variable\" },\n");
        p.ok(&["export-cmake"]);
        for args in [
            &["-S", ".", "-B", "out", "-G", "Ninja"][..],
            &["--build", "out"],
        ] {
            let output = Command::new("cmake")
                .args(args)
                .current_dir(&p.dir)
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", text(&output));
        }
        let status = Command::new(p.dir.join("out/demo")).status().unwrap();
        assert!(status.success());
    }
}

#[test]
fn inputs_with_the_same_output_are_rejected_before_an_export() {
    if !have("pkg-config") {
        return;
    }
    let p = project("library-generator-duplicate");
    p.write("src/bin/demo/other/local.mylang", "again 1\n");
    let error = p.fails(&["export-cmake"]);
    assert!(
        error.contains("would generate a duplicate mylangc source for 'local'"),
        "{error}"
    );
    assert!(!p.exists("CMakeLists.txt"));
}
